//! Process-level interrupt registry shared by the maerg and the runtime.
//!
//! A single `sigaction` handler for SIGINT and SIGTERM records an atomic
//! interrupt flag and forwards the signal to the currently active child
//! process group. Supervision loops (the maerg sandbox supervisor and the
//! host supervisor) register their process group while a child runs and poll
//! the flag between supervision steps.
//!
//! The handler only performs async-signal-safe operations: atomic stores and
//! a `killpg` call. It never allocates, locks, or formats.

use std::sync::Once;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};

use nix::sys::signal::{Signal, killpg};
use nix::unistd::Pid;

/// Set when SIGINT or SIGTERM arrives while the process is running.
static INTERRUPT_REQUESTED: AtomicBool = AtomicBool::new(false);

/// Process group of the currently supervised child; zero means none.
static ACTIVE_PROCESS_GROUP: AtomicI64 = AtomicI64::new(0);

/// Installs the handler exactly once per process.
static HANDLER_INSTALLED: Once = Once::new();

/// Signal handler body. Must stay async-signal-safe.
extern "C" fn signal_handler(_signal: i32) {
    INTERRUPT_REQUESTED.store(true, Ordering::SeqCst);
    let pgid = ACTIVE_PROCESS_GROUP.load(Ordering::SeqCst);
    if pgid > 0
        && let Ok(pgid) = i32::try_from(pgid)
    {
        let _ = killpg(Pid::from_raw(pgid), Signal::SIGINT);
    }
}

/// Installs the shared SIGINT/SIGTERM handler, idempotently.
///
/// # Safety contract
///
/// Unsafe is limited to the two `nix::sigaction` calls below: this API requires
/// its caller to establish signal-handler safety. Their invariants are:
///
/// - `signal_handler` performs only async-signal-safe operations (atomic
///   stores and `killpg`); it never allocates, locks, formats, or calls
///   into non-async-signal-safe runtime state.
/// - Installation is attempted once per process (`Once`), so these installs
///   cannot race each other, and the handler has static lifetime.
/// - `SA_RESTART` allows restartable system calls to resume; supervision loops
///   observe the interrupt through
///   [`take_interrupted`] on their next bounded poll.
///
/// Installation failures are logged and leave the existing signal disposition
/// unchanged. Tests cover idempotence, flag handling, and process-group
/// forwarding, not a general proof of signal safety.
pub fn install_handler() {
    HANDLER_INSTALLED.call_once(|| {
        use nix::sys::signal::{SaFlags, SigAction, SigHandler, SigSet, sigaction};
        let action = SigAction::new(
            SigHandler::Handler(signal_handler),
            SaFlags::SA_RESTART,
            SigSet::empty(),
        );
        // SAFETY: see the safety contract on this function.
        if let Err(error) = unsafe { sigaction(Signal::SIGINT, &action) } {
            tracing::warn!(
                ?error,
                "could not install SIGINT handler; existing signal disposition is unchanged"
            );
        }
        // SAFETY: see the safety contract on this function.
        if let Err(error) = unsafe { sigaction(Signal::SIGTERM, &action) } {
            tracing::warn!(
                ?error,
                "could not install SIGTERM handler; existing signal disposition is unchanged"
            );
        }
    });
}

/// Returns and clears the interrupt flag.
pub fn take_interrupted() -> bool {
    INTERRUPT_REQUESTED.swap(false, Ordering::SeqCst)
}

/// Registers the active child process group for signal forwarding.
pub fn set_active_process_group(pgid: i32) {
    ACTIVE_PROCESS_GROUP.store(i64::from(pgid), Ordering::SeqCst);
}

/// Clears the active child process group registration.
pub fn clear_active_process_group() {
    ACTIVE_PROCESS_GROUP.store(0, Ordering::SeqCst);
}

/// Clears the registration only when it still holds `pgid`, so a dropped
/// scope cannot clobber a newer registration.
pub fn clear_active_process_group_if(pgid: i32) -> bool {
    ACTIVE_PROCESS_GROUP
        .compare_exchange(i64::from(pgid), 0, Ordering::SeqCst, Ordering::SeqCst)
        .is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{process::Command, sync::Mutex};

    static INTERRUPT_TEST: Mutex<()> = Mutex::new(());

    #[test]
    fn install_handler_is_idempotent_and_flag_round_trips() {
        let _guard = INTERRUPT_TEST
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        install_handler();
        install_handler();
        // The flag is process-global: other tests' SignalCancellation
        // pollers legitimately consume it, so drain any residue
        // before exercising the round-trip rather than asserting it
        // starts clear.
        let _ = take_interrupted();
        INTERRUPT_REQUESTED.store(true, Ordering::SeqCst);
        assert!(take_interrupted());
        assert!(!take_interrupted());
    }

    #[test]
    fn handler_forwards_to_the_active_process_group() {
        use std::{
            os::unix::process::{CommandExt, ExitStatusExt},
            process::Stdio,
        };

        let _guard = INTERRUPT_TEST
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        // Drain any residue left by other tests' SignalCancellation
        // pollers before forwarding, so the flag state is ours alone.
        let _ = take_interrupted();
        // Keep the child blocked on a pipe rather than on a shell utility from PATH.
        let mut command = Command::new("/bin/sh");
        command
            .arg("-c")
            .arg("read")
            .stdin(Stdio::piped())
            .process_group(0);
        let mut child = command.spawn().expect("spawn sh read");
        let stdin = child.stdin.take().expect("child stdin");
        let pgid = i32::try_from(child.id()).expect("child id fits");
        // `process_group(0)` is applied by the child before exec;
        // wait until its group is established, or `killpg` can
        // race the `setpgid` and miss under load.
        for _ in 0..100 {
            if nix::unistd::getpgid(Some(nix::unistd::Pid::from_raw(pgid)))
                .is_ok_and(|group| group.as_raw() == pgid)
            {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        set_active_process_group(pgid);

        signal_handler(2);

        // Wait for the signal to take effect before closing stdin:
        // dropping stdin first lets `read` return EOF and the shell
        // exit 0 before the pending SIGINT is handled. If the
        // forwarder is broken, fall back to closing stdin so the
        // test fails on the assertion instead of hanging.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let status = loop {
            match child.try_wait().expect("poll child") {
                Some(status) => break status,
                None if std::time::Instant::now() < deadline => {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                None => {
                    drop(stdin);
                    break child.wait().expect("wait for child");
                }
            }
        };
        clear_active_process_group();
        // The child's death by SIGINT proves forwarding. The global
        // interrupt flag is deliberately not asserted here: other
        // tests' `SignalCancellation` pollers legitimately consume
        // it, so its state is not stable under parallel execution.
        // The flag round-trip is covered by the sibling test. Drain
        // the flag on exit so this test never leaks a spurious
        // cancellation into a parallel test.
        let _ = take_interrupted();
        assert_eq!(status.signal(), Some(2));
    }
}
