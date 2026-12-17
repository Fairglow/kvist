//! Tests that define the runner installation boundary before it is trusted on
//! another host.
//!
//! Each project's `kvist.toml` pins an absolute `[sandbox] runner` path.
//! A fresh checkout must be able to configure the runner from the documented
//! example. These tests verify:
//!
//! 1. An absent configured runner produces an actionable diagnostic that names
//!    the installation step and the configured `[sandbox] runner` path.
//! 2. The documented installation policy references the example `[sandbox]`
//!    runner path and the descriptor-bound validation that follows it.

use std::path::{Path, PathBuf};

use maerg::config::{AcquisitionConfig, SandboxConfig, VcsSelection};
use maerg::{KvistError, sandbox::runner_identity};

/// The maerg component directory, where the component documentation lives.
fn component_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// A minimal sandbox configuration whose runner path does not exist on this
/// host, mirroring a fresh checkout where the configured runner has not been
/// installed.
fn absent_runner_config() -> SandboxConfig {
    SandboxConfig {
        runner: "/nonexistent/galla-install-policy-runner".to_owned(),
        backend: "/usr/bin/bwrap".to_owned(),
        environment_allowlist: Vec::new(),
        max_stack_bytes: None,
        acquisition: AcquisitionConfig::default(),
    }
}

/// An absent configured runner must produce an actionable diagnostic that
/// names the installation step and the configured `[sandbox] runner` path.
#[test]
fn absent_configured_runner_diagnostic_names_installation_step_and_path() {
    let config = absent_runner_config();
    let project_root = component_dir();
    let error = runner_identity(&config, &project_root, VcsSelection::Auto)
        .expect_err("an absent configured runner must fail closed");
    let KvistError::SandboxUnavailable { runner, reason } = error else {
        panic!("an absent configured runner must fail with SandboxUnavailable, not `{error:?}`");
    };
    // The diagnostic must name the installation step.
    assert!(
        reason.to_lowercase().contains("install"),
        "the absent-runner diagnostic must name the installation step; \
         it did not mention installing the runner: `{reason}`"
    );
    // The diagnostic must name the configured runner path.
    assert!(
        reason.contains(&config.runner),
        "the absent-runner diagnostic must name the configured [sandbox] runner \
         path `{}` so the operator knows what to install; it named `{runner}` \
         with reason `{reason}`",
        config.runner
    );
}

/// The documented installation policy must reference the configured
/// `[sandbox]` runner path and the descriptor-bound validation that follows it.
#[test]
fn documented_installation_policy_references_runner_path_and_descriptor_bound_validation() {
    let guide = include_str!("../README.md");
    let (_, example) = guide
        .split_once("```toml\n[sandbox]\n")
        .expect("installation guide must show a [sandbox] TOML example");
    let (settings, _) = example.split_once("\n```").expect("end of TOML example");
    let sandbox: toml::Value = toml::from_str(settings).expect("parse sandbox example settings");
    let runner = Path::new(
        sandbox["runner"]
            .as_str()
            .expect("the example must configure a runner path"),
    );
    assert!(
        runner.is_absolute() && runner.file_name().is_some_and(|name| name == "galla"),
        "the example must install the galla binary at an absolute path: {runner:?}"
    );

    // The installation policy must reference the descriptor-bound validation
    // that follows installation.
    assert!(
        guide.contains("descriptor-bound"),
        "the documented installation policy must reference the descriptor-bound \
         validation that follows installation, so the policy does not weaken \
         the approval-bound identity check"
    );
}
