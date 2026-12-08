#![forbid(unsafe_code)]
//! Command boundary for the Kvist sandbox runner.
//!
//! The executable strictly parses and validates the redefined version-one
//! protocol. It rejects superseded ("legacy"), malformed, oversized, or
//! unknown requests with an actionable diagnostic, and enforces valid requests
//! via Bubblewrap-backed Linux isolation. It never falls back to unconstrained host execution.

use std::fs::File;
use std::io::{self, IsTerminal, Read, Write};
use std::os::unix::fs::{FileTypeExt, OpenOptionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, ExitCode};
use std::sync::Mutex;

use galla::probe::{self, ProbeOutcome};
use galla::protocol::{MAX_REQUEST_BYTES, REQUEST_PROTOCOL};
use galla::session::{self, MAX_SESSION_BYTES};
use galla::validation;
use nix::fcntl::{OFlag, openat};
use nix::sys::stat::{Mode, mkdirat};

mod context;

const PROBE_ARGUMENT: &str = "--kvist-sandbox-probe-v1";
const REQUEST_ARGUMENT: &str = "--kvist-sandbox-request-v1";
const SESSION_ARGUMENT: &str = "--kvist-sandbox-session-v1";
/// The explicit exec keyword. `galla exec <command> <args...>` is the spelled
/// form of the convenience exec mode; a bare `galla <command> <args...>` is
/// equivalent and is the primary form.
const EXEC_ARGUMENT: &str = "exec";
/// The opt-in toolchain root flags. Each flag takes a host directory and
/// mounts it read-only at the expected `$HOME`-relative location (or, for
/// Rust, at the `/rust/*` destinations), so the corresponding tool finds its
/// cache where a normal system would have it.
const RUST_ARGUMENT: &str = "--rust";
const GO_ARGUMENT: &str = "--go";
const NODE_ARGUMENT: &str = "--node";
const PYTHON_ARGUMENT: &str = "--python";

/// Splits the exec command line into the requested toolchain roots and the
/// command.
///
/// A leading `exec` keyword is stripped (it is the explicit form of the exec
/// mode). The `--rust`, `--go`, `--node`, and `--python` flags may each
/// appear anywhere before the command; when present, the following argument
/// is the host root and is removed from the command line. A flag without a
/// following argument is an error.
fn split_exec_command(
    command_line: Vec<std::ffi::OsString>,
) -> Result<(galla::exec::ToolchainRoots, Vec<std::ffi::OsString>), String> {
    // Strip a leading `exec` keyword, if present.
    let mut index = 0;
    if command_line.first().is_some_and(|arg| arg == EXEC_ARGUMENT) {
        index = 1;
    }
    let mut roots = galla::exec::ToolchainRoots::default();
    let mut command = Vec::with_capacity(command_line.len());
    while index < command_line.len() {
        let flag = command_line[index].as_os_str().to_str().unwrap_or("");
        let field = match flag {
            RUST_ARGUMENT => Some(&mut roots.rust),
            GO_ARGUMENT => Some(&mut roots.go),
            NODE_ARGUMENT => Some(&mut roots.node),
            PYTHON_ARGUMENT => Some(&mut roots.python),
            _ => None,
        };
        if let Some(field) = field {
            index += 1;
            let Some(root) = command_line.get(index) else {
                return Err(format!(
                    "the {flag} flag requires a root directory argument"
                ));
            };
            *field = Some(PathBuf::from(root));
        } else {
            command.push(command_line[index].clone());
        }
        index += 1;
    }
    Ok((roots, command))
}

/// The runner log file name inside the scoped log directory.
const RUNNER_LOG_NAME: &str = "runner.log";

/// Emits a runner diagnostic on stderr and records the same line in the
/// scoped runner log.
///
/// The log is a best-effort copy, never a substitute for the diagnostic.
macro_rules! diagnostic {
    ($runner_log:expr, $($arg:tt)*) => {{
        let line = format!($($arg)*);
        eprintln!("{line}");
        $runner_log.record(&line);
    }};
}

/// The scope-aware destination for runner logs.
///
/// CONTRACT.md#scope-aware-runtime-state-routing routes runner logs by scope:
/// inside an identified project root, logs go to `<project>/.kvist/logs/`;
/// outside a project root, logs go to `$XDG_STATE_HOME/kvist/` (with the XDG
/// default `~/.local/state` when the variable is absent). Arbitrary working
/// directories never receive an uncoordinated `.kvist/` tree: standalone
/// execution never creates `.kvist/` in the working directory.
#[derive(Debug, PartialEq, Eq)]
enum RuntimeScope {
    /// The working directory is inside an identified project root; the root
    /// holds the `.kvist/logs/` destination.
    Project(PathBuf),
    /// No project root was identified; the XDG state directory holds the
    /// `kvist/` destination.
    Standalone(PathBuf),
}

/// Resolves the runtime state scope from a working directory.
///
/// The nearest ancestor with `kvist.toml` or `.kvist/` identifies the
/// project root. `config.toml` alone is not a project marker. Working outside
/// every project root is standalone scope and resolves against the XDG state
/// root, which defaults to `~/.local/state` when `XDG_STATE_HOME` is unset,
/// per the XDG Base Directory convention the contract relies on.
fn runtime_scope(
    working_directory: Option<&Path>,
    xdg_state_home: Option<&Path>,
    home: Option<&Path>,
) -> Option<RuntimeScope> {
    if let Some(working_directory) = working_directory {
        for directory in working_directory.ancestors() {
            if directory
                .join("kvist.toml")
                .symlink_metadata()
                .is_ok_and(|metadata| metadata.is_file())
                || directory
                    .join(".kvist")
                    .symlink_metadata()
                    .is_ok_and(|metadata| metadata.is_dir())
            {
                return Some(RuntimeScope::Project(directory.to_path_buf()));
            }
        }
    }
    let absolute = |path: &&Path| {
        path.is_absolute() && !path.components().any(|part| part == Component::ParentDir)
    };
    xdg_state_home
        .filter(absolute)
        .map(Path::to_path_buf)
        .or_else(|| home.filter(absolute).map(|home| home.join(".local/state")))
        .map(RuntimeScope::Standalone)
}

fn open_log_directory(parent: &File, name: &str) -> io::Result<File> {
    match mkdirat(parent, name, Mode::S_IRWXU) {
        Ok(()) | Err(nix::errno::Errno::EEXIST) => {}
        Err(error) => return Err(error.into()),
    }
    Ok(openat(
        parent,
        name,
        OFlag::O_RDONLY | OFlag::O_DIRECTORY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
        Mode::empty(),
    )?
    .into())
}

/// Mirrors a runner diagnostic line into the scoped runner log.
struct RunnerLog(Mutex<Option<File>>);

impl RunnerLog {
    /// Resolves the destination from the current scope and opens (creating)
    /// the log file. Must run before diagnostics are emitted.
    fn initialize(scoped: bool) -> Self {
        let file = if scoped {
            match runtime_scope(
                std::env::current_dir().ok().as_deref(),
                std::env::var_os("XDG_STATE_HOME").as_deref().map(Path::new),
                std::env::var_os("HOME").as_deref().map(Path::new),
            ) {
                Some(scope) => return Self::open(scope),
                None => {
                    eprintln!(
                        "galla: runner log disabled; set XDG_STATE_HOME to a writable absolute directory or set HOME to an absolute directory"
                    );
                    None
                }
            }
        } else {
            None
        };
        Self(Mutex::new(file))
    }

    /// Builds the scoped log for a resolved scope, creating the log directory
    /// and the log file. An unusable destination degrades to no log, never to
    /// a protocol change.
    fn open(scope: RuntimeScope) -> Self {
        let file = match Self::open_file(&scope) {
            Ok(file) => Some(file),
            Err(error) => {
                let destination = match scope {
                    RuntimeScope::Project(_) => "the project's .kvist/logs",
                    RuntimeScope::Standalone(_) => {
                        "$XDG_STATE_HOME/kvist (or $HOME/.local/state/kvist)"
                    }
                };
                eprintln!(
                    "galla: runner log unavailable in {destination}: {error}; check that the log directory is writable and the log is a regular file"
                );
                None
            }
        };
        Self(Mutex::new(file))
    }

    fn open_file(scope: &RuntimeScope) -> io::Result<File> {
        let directory = match scope {
            RuntimeScope::Project(root) => {
                let state = open_log_directory(&File::open(root)?, ".kvist")?;
                open_log_directory(&state, "logs")?
            }
            RuntimeScope::Standalone(state) => {
                std::fs::create_dir_all(state)?;
                open_log_directory(&File::open(state)?, "kvist")?
            }
        };
        let file = File::from(openat(
            &directory,
            RUNNER_LOG_NAME,
            OFlag::O_WRONLY
                | OFlag::O_APPEND
                | OFlag::O_CREAT
                | OFlag::O_NOFOLLOW
                | OFlag::O_NONBLOCK
                | OFlag::O_CLOEXEC,
            Mode::S_IRUSR | Mode::S_IWUSR,
        )?);
        if !file.metadata()?.is_file() {
            return Err(io::Error::other("runner.log is not a regular file"));
        }
        Ok(file)
    }

    fn record(&self, line: &str) {
        let mut slot = match self.0.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        if let Some(file) = slot.as_mut()
            && let Err(error) = writeln!(file, "{line}")
        {
            eprintln!(
                "galla: runner log disabled after a write failure: {error}; check the scoped log destination"
            );
            *slot = None;
        }
    }
}

/// Whether the invocation is the isolated in-sandbox payload helper, which
/// must never write host-side routing state into its sandbox working
/// directory.
fn arguments_is_isolated_payload() -> bool {
    std::env::args_os()
        .nth(1)
        .is_some_and(|first| first.as_os_str() == galla::private_network::ARGUMENT)
}

fn main() -> ExitCode {
    // Scope-aware runtime state routing
    // (CONTRACT.md#scope-aware-runtime-state-routing): resolve the runner log
    // destination from the project scope and the XDG state root before any
    // diagnostics are initialized, so every runner diagnostic reaches the
    // scoped log without changing protocol stdout. The isolated payload
    // helper already runs inside the sandbox and never writes a host-side
    // scoped log, so sandbox working directories never receive routing state.
    let runner_log = RunnerLog::initialize(!arguments_is_isolated_payload());
    let arguments = std::env::args_os().skip(1).collect::<Vec<_>>();
    let Some(first) = arguments.first() else {
        diagnostic!(runner_log, "galla: a protocol mode argument is required");
        return ExitCode::from(2);
    };

    // The three protocol modes are fixed tokens that take no further
    // arguments. Anything else is a command line for the exec mode.
    match first.as_os_str().to_str() {
        Some(galla::private_network::ARGUMENT) => match isolated_payload(&arguments[1..]) {
            Ok(code) => ExitCode::from(code),
            Err(error) => {
                diagnostic!(runner_log, "galla: cannot start isolated payload: {error}");
                ExitCode::from(3)
            }
        },
        Some(PROBE_ARGUMENT) | Some(REQUEST_ARGUMENT) | Some(SESSION_ARGUMENT) => {
            if arguments.len() > 1 {
                diagnostic!(
                    runner_log,
                    "galla: exactly one protocol mode argument is accepted"
                );
                return ExitCode::from(2);
            }

            match first.as_os_str().to_str() {
                Some(PROBE_ARGUMENT) => run_probe(&runner_log),
                Some(REQUEST_ARGUMENT) => run_request(&runner_log),
                _ => run_session(&runner_log),
            }
        }
        _ => {
            let (roots, command) = match split_exec_command(arguments) {
                Ok(pair) => pair,
                Err(reason) => {
                    diagnostic!(runner_log, "galla: {reason}");
                    return ExitCode::from(2);
                }
            };
            run_exec(command, roots, &runner_log)
        }
    }
}

fn isolated_payload(arguments: &[std::ffi::OsString]) -> io::Result<u8> {
    if !PathBuf::from(galla::context::SANDBOX_MARKER).is_dir() {
        return Err(io::Error::other("isolated payload requires a sandbox"));
    }
    galla::private_network::restrict_pathname_sockets().map_err(|error| {
        io::Error::other(format!(
            "pathname socket isolation requires Linux Landlock ABI 9: {error}"
        ))
    })?;
    let mut environment = Vec::new();
    let mut arguments = arguments;
    while let [flag, name, value, rest @ ..] = arguments
        && flag == "--env"
    {
        environment.push((name, value));
        arguments = rest;
    }
    let (program, argv) = arguments
        .split_first()
        .ok_or_else(|| io::Error::other("missing payload"))?;
    if program == galla::session_relay::HELPER_ARGUMENT {
        let mut args = argv.iter().map(|arg| {
            arg.to_str()
                .ok_or_else(|| io::Error::other("invalid relay argument"))
        });
        let fd = args
            .next()
            .transpose()?
            .and_then(|fd| fd.parse::<i32>().ok())
            .filter(|fd| *fd >= 3)
            .ok_or_else(|| io::Error::other("missing relay descriptor"))?;
        let args = args
            .map(|arg| arg.map(str::to_owned))
            .collect::<io::Result<Vec<_>>>()?;
        return galla::session_relay::run(fd, &args, &environment);
    }
    Err(Command::new(program)
        .args(argv)
        .env_clear()
        .envs(environment)
        .exec())
}

/// Runs the convenience exec mode: `galla <command> <args...>` (or the
/// explicit `galla exec <command> <args...>`).
///
/// The command line is resolved to an absolute host path, the current working
/// directory is mounted read-write at `/workspace`, and the standard system
/// tree is mounted read-only. The resulting authoring-phase request is
/// enforced through the same Bubblewrap-backed isolation as the one-shot
/// request mode. The no-nesting guard, backend identity, and host-code
/// protection all apply unchanged.
fn run_exec(
    command_line: Vec<std::ffi::OsString>,
    roots: galla::exec::ToolchainRoots,
    runner_log: &RunnerLog,
) -> ExitCode {
    if let Err(reason) = context::require_host() {
        diagnostic!(runner_log, "galla: {reason}");
        return ExitCode::from(3);
    }

    if command_line.is_empty() {
        diagnostic!(
            runner_log,
            "galla: exec mode requires a command; usage: galla [--rust <root>] [--go <root>] [--node <root>] [--python <root>] <command> <args...>"
        );
        return ExitCode::from(2);
    }

    let Some(bwrap_path) = galla::probe::locate_backend() else {
        diagnostic!(
            runner_log,
            "galla: no Bubblewrap backend found on PATH or standard locations"
        );
        return ExitCode::from(3);
    };

    // When a Rust root is mounted, the Rust bin directories are searched so
    // that `cargo`, `rustc`, etc. resolve from the host Rust installation.
    let extra_dirs = roots.extra_dirs();
    let argv = match galla::exec::resolve_argv(&command_line, &extra_dirs) {
        Ok(argv) => argv,
        Err(reason) => {
            diagnostic!(runner_log, "galla: {reason}");
            return ExitCode::from(2);
        }
    };

    let workdir = match std::env::current_dir().and_then(|path| path.canonicalize()) {
        Ok(workdir) => workdir,
        Err(error) => {
            diagnostic!(
                runner_log,
                "galla: cannot resolve the current working directory: {error}"
            );
            return ExitCode::from(2);
        }
    };
    let runner_path = match std::fs::read_link("/proc/self/exe") {
        Ok(path) => path,
        Err(error) => {
            diagnostic!(
                runner_log,
                "galla: cannot determine the runner binary path: {error}"
            );
            return ExitCode::from(2);
        }
    };
    let runner_digest = match galla::probe::file_sha256(&runner_path) {
        Ok(digest) => digest,
        Err(error) => {
            diagnostic!(
                runner_log,
                "galla: cannot compute the runner binary digest: {error}"
            );
            return ExitCode::from(2);
        }
    };
    let backend_digest = match galla::probe::file_sha256(&bwrap_path) {
        Ok(digest) => digest,
        Err(error) => {
            diagnostic!(
                runner_log,
                "galla: cannot compute the backend digest: {error}"
            );
            return ExitCode::from(2);
        }
    };

    let mut request = match galla::exec::build_request_with_toolchains(
        &argv,
        &workdir,
        &bwrap_path,
        &backend_digest,
        &runner_digest,
        &roots,
    ) {
        Ok(request) => request,
        Err(reason) => {
            diagnostic!(runner_log, "galla: {reason}");
            return ExitCode::from(2);
        }
    };

    let interactive =
        io::stdin().is_terminal() && io::stdout().is_terminal() && io::stderr().is_terminal();
    if interactive {
        let term = match std::env::var("TERM") {
            Ok(term) if !term.is_empty() => term,
            Ok(_) | Err(std::env::VarError::NotPresent) => "dumb".to_owned(),
            Err(std::env::VarError::NotUnicode(_)) => {
                diagnostic!(
                    runner_log,
                    "galla: TERM must be valid UTF-8 for interactive exec"
                );
                return ExitCode::from(2);
            }
        };
        request.environment.insert("TERM".to_owned(), term);
    }
    if let Err(error) = validation::validate(&request) {
        diagnostic!(runner_log, "galla: {error}");
        return ExitCode::from(2);
    }

    if interactive {
        galla::enforcement::run_terminal(request)
    } else {
        galla::enforcement::run(request)
    }
}

fn run_probe(runner_log: &RunnerLog) -> ExitCode {
    match probe::probe() {
        ProbeOutcome::Confirmed(response) => match serde_json::to_string(&response) {
            Ok(json) => {
                println!("{json}");
                ExitCode::SUCCESS
            }
            Err(error) => {
                diagnostic!(
                    runner_log,
                    "galla: cannot serialize probe response: {error}"
                );
                ExitCode::from(2)
            }
        },
        ProbeOutcome::Unavailable { reason } => {
            diagnostic!(runner_log, "galla: {reason}");
            ExitCode::from(3)
        }
    }
}

fn run_request(runner_log: &RunnerLog) -> ExitCode {
    if let Err(reason) = context::require_host() {
        diagnostic!(runner_log, "galla: {reason}");
        return ExitCode::from(3);
    }

    let mut buffer = Vec::new();
    let mut handle = io::stdin().lock().take((MAX_REQUEST_BYTES as u64) + 1);
    if let Err(error) = handle.read_to_end(&mut buffer) {
        diagnostic!(
            runner_log,
            "galla: cannot read the request from standard input: {error}"
        );
        return ExitCode::from(2);
    }

    // Name a protocol mismatch before the strict parser rejects an unknown
    // session block. The session mode is a separate, explicit protocol mode
    // beside the one-shot request; feeding session launch metadata to request
    // mode must fail closed with the protocol mismatch named, not with an
    // opaque unknown-field diagnostic.
    if let Some(reason) = request_protocol_mismatch(&buffer) {
        diagnostic!(runner_log, "galla: {reason}");
        return ExitCode::from(2);
    }

    match validation::parse_and_validate(&buffer) {
        Ok(request) => galla::enforcement::run(request),
        Err(error) => {
            diagnostic!(runner_log, "galla: {error}");
            ExitCode::from(2)
        }
    }
}

/// Names a protocol mismatch for a one-shot request that carries a different
/// protocol identifier, without trusting the rest of the payload.
///
/// The strict parser rejects an unknown session block before the protocol
/// check can run, so this lightweight pre-check reads only the `protocol`
/// field. A missing field, a non-string value, or a non-object top level is
/// not a mismatch: the strict parser names those with its own diagnostic.
fn request_protocol_mismatch(buffer: &[u8]) -> Option<String> {
    // An oversized buffer is named by the strict parser as `TooLarge`; the
    // pre-check must not shadow that diagnostic with a protocol mismatch.
    if buffer.len() > MAX_REQUEST_BYTES {
        return None;
    }
    let value = serde_json::from_slice::<serde_json::Value>(buffer).ok()?;
    let protocol = value.get("protocol")?.as_str()?;
    (protocol != REQUEST_PROTOCOL)
        .then(|| format!("protocol must be `{REQUEST_PROTOCOL}`, not `{protocol}`"))
}

/// Runs the explicit, versioned session mode.
///
/// The session mode reads bounded launch metadata on a dedicated descriptor,
/// never through argv and never through standard input. The embedding host
/// (Skott) holds the session and cancellation capability and passes the
/// metadata on a file descriptor named by the `KVIST_SESSION_FD` environment
/// variable. When the descriptor is absent or unreadable, the runner fails
/// closed: it never falls back to one-shot behavior or host execution, and it
/// emits no payload stdout.
fn run_session(runner_log: &RunnerLog) -> ExitCode {
    if let Err(reason) = context::require_host() {
        diagnostic!(runner_log, "galla: {reason}");
        return ExitCode::from(3);
    }

    let Some(descriptor) = std::env::var("KVIST_SESSION_FD")
        .ok()
        .and_then(|value| value.parse::<i32>().ok())
        .filter(|value| *value >= 3)
    else {
        diagnostic!(
            runner_log,
            "galla: session mode requires the KVIST_SESSION_FD environment variable naming the dedicated launch-metadata descriptor"
        );
        return ExitCode::from(2);
    };

    // Reopen the dedicated file from offset zero, independent of the host's
    // current position after writing the launch metadata.
    let file = match std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(format!("/proc/self/fd/{descriptor}"))
    {
        Ok(file) => file,
        Err(error) => {
            diagnostic!(
                runner_log,
                "galla: cannot open the session launch-metadata descriptor {descriptor}: {error}"
            );
            return ExitCode::from(2);
        }
    };
    if let Err(error) = nix::unistd::close(descriptor) {
        diagnostic!(
            runner_log,
            "galla: cannot close the inherited metadata descriptor: {error}"
        );
        return ExitCode::from(2);
    }
    if !file.metadata().is_ok_and(|metadata| metadata.is_file()) {
        diagnostic!(runner_log, "galla: session metadata must be a regular file");
        return ExitCode::from(2);
    }

    let mut handle = std::io::BufReader::new(file).take((MAX_SESSION_BYTES as u64) + 1);
    let mut buffer = Vec::new();
    if let Err(error) = handle.read_to_end(&mut buffer) {
        diagnostic!(
            runner_log,
            "galla: cannot read the session launch metadata from descriptor {descriptor}: {error}"
        );
        return ExitCode::from(2);
    }
    drop(handle);

    match session::parse_and_validate(&buffer) {
        Ok(launch) => match session_control(descriptor) {
            Ok((shutdown, relay)) => galla::enforcement::run_session(launch, shutdown, relay),
            Err(error) => {
                diagnostic!(
                    runner_log,
                    "galla: invalid session shutdown descriptor: {error}"
                );
                ExitCode::from(2)
            }
        },
        Err(error) => {
            diagnostic!(runner_log, "galla: {error}");
            ExitCode::from(2)
        }
    }
}

fn session_control(metadata_fd: i32) -> io::Result<(Option<std::fs::File>, Option<i32>)> {
    let control = descriptor_from_env("KVIST_SESSION_SHUTDOWN_FD")?;
    let relay = descriptor_from_env("KVIST_SESSION_RELAY_FD")?;
    if [control, relay].contains(&Some(metadata_fd)) || (control.is_some() && control == relay) {
        return Err(io::Error::other("session descriptors must be distinct"));
    }
    let pipe = if let Some(descriptor) = control {
        let pipe = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(format!("/proc/self/fd/{descriptor}"))?;
        nix::unistd::close(descriptor)?;
        if !pipe.metadata()?.file_type().is_fifo() {
            return Err(io::Error::other("expected a pipe"));
        }
        Some(pipe)
    } else {
        None
    };
    Ok((pipe, relay))
}

fn descriptor_from_env(name: &str) -> io::Result<Option<i32>> {
    match std::env::var(name) {
        Ok(value) => value
            .parse::<i32>()
            .ok()
            .filter(|fd| *fd >= 3)
            .map(Some)
            .ok_or_else(|| io::Error::other("expected an inherited descriptor above stderr")),
        Err(std::env::VarError::NotPresent) => Ok(None),
        Err(error) => Err(io::Error::other(error)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entries(directory: &Path) -> Vec<String> {
        std::fs::read_dir(directory)
            .expect("scoped log directory")
            .map(|entry| {
                entry
                    .expect("directory entry")
                    .file_name()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect()
    }

    fn log_contents(path: &Path) -> String {
        std::fs::read_to_string(path).expect("runner log")
    }

    /// Project scope: a managed project root routes the diagnostic into
    /// `<project>/.kvist/logs/`, and the same line reaches stderr with the
    /// protocol streams unchanged.
    #[test]
    fn project_scope_routes_the_diagnostic_to_the_project_log_directory() {
        let managed = tempfile::tempdir().unwrap();
        let root = managed.path().canonicalize().unwrap();
        std::fs::create_dir(root.join(".kvist")).unwrap();
        let working = root.join("nested").join("component");
        std::fs::create_dir_all(&working).unwrap();

        let isolated = tempfile::tempdir().unwrap();
        let scope = runtime_scope(Some(&working), Some(isolated.path()), None).unwrap();
        assert_eq!(scope, RuntimeScope::Project(root.clone()));

        let runner_log = RunnerLog::open(scope);
        runner_log.record("galla: scoped routing diagnostic");

        let contents = log_contents(&root.join(".kvist").join("logs").join(RUNNER_LOG_NAME));
        assert!(
            contents.contains("galla: scoped routing diagnostic"),
            "the scoped log must carry the diagnostic, got {contents:?}"
        );
    }

    /// Standalone scope: an isolated XDG state root receives the log under
    /// `<state>/kvist/`, and the working directory never receives a `.kvist/`
    /// tree.
    #[test]
    fn standalone_scope_routes_to_xdg_state_without_directory_pollution() {
        let working = tempfile::tempdir().unwrap();
        let working = working.path().canonicalize().unwrap();
        let state = tempfile::tempdir().unwrap();

        let scope = runtime_scope(Some(&working), Some(state.path()), None).unwrap();
        assert_eq!(scope, RuntimeScope::Standalone(state.path().to_path_buf()));

        let runner_log = RunnerLog::open(scope);
        runner_log.record("galla: scoped routing diagnostic");

        let contents = log_contents(&state.path().join("kvist").join(RUNNER_LOG_NAME));
        assert!(
            contents.contains("galla: scoped routing diagnostic"),
            "the scoped log must carry the diagnostic, got {contents:?}"
        );
        assert!(
            !working.join(".kvist").exists(),
            "standalone execution must not create .kvist/ in the working directory"
        );
        assert_eq!(
            entries(&working),
            Vec::<String>::new(),
            "standalone execution must leave the working directory untouched"
        );
    }

    /// The two fixtures resolve to their scoped destinations from the same
    /// diagnostic line, and neither route touches the working directory of
    /// the other fixture.
    #[test]
    fn the_same_diagnostic_reaches_each_scoped_destination() {
        let managed = tempfile::tempdir().unwrap();
        let root = managed.path().canonicalize().unwrap();
        std::fs::create_dir(root.join(".kvist")).unwrap();
        let standalone = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        let working = standalone.path().canonicalize().unwrap();

        let project_log = RunnerLog::open(runtime_scope(Some(&root), None, None).unwrap());
        let standalone_log =
            RunnerLog::open(runtime_scope(Some(&working), Some(state.path()), None).unwrap());
        project_log.record("galla: shared routing diagnostic");
        standalone_log.record("galla: shared routing diagnostic");

        assert!(
            log_contents(&root.join(".kvist").join("logs").join(RUNNER_LOG_NAME))
                .contains("galla: shared routing diagnostic")
        );
        assert!(
            log_contents(&state.path().join("kvist").join(RUNNER_LOG_NAME))
                .contains("galla: shared routing diagnostic")
        );
        assert_eq!(
            entries(&working),
            Vec::<String>::new(),
            "the standalone working directory must not receive a .kvist/ tree"
        );
    }

    /// A marker file (the contract's `kvist.toml`) also identifies a project
    /// root, so a log inside the project never leaks into the XDG root.
    #[test]
    fn kvist_toml_identifies_the_project_root() {
        let managed = tempfile::tempdir().unwrap();
        let root = managed.path().canonicalize().unwrap();
        std::fs::write(root.join("kvist.toml"), "").unwrap();
        let state = tempfile::tempdir().unwrap();

        let scope = runtime_scope(Some(&root), Some(state.path()), None).unwrap();
        assert_eq!(scope, RuntimeScope::Project(root.clone()));
        RunnerLog::open(scope).record("galla: project marker");
        assert!(root.join(".kvist/logs/runner.log").exists());
    }
}
