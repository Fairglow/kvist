//! Public-interface regression for the hardened opaque external-agent mode.
//!
//! External agents stay valuable compatibility backends, but they cannot share
//! the trust claims of Kvist-native model and broker execution. These tests pin
//! the public guarantees a host relies on:
//!
//! - an external-agent run is always classified as an opaque external agent and
//!   never mediates tool intents;
//! - the run advertises a coarse-grained assurance tier and records the exact
//!   executable, version, arguments, policy, and workspace;
//! - the selected execution backend must confirm whole-process sandboxing,
//!   credential exclusion, and network exclusion, and the run fails closed when
//!   it cannot (no unconstrained host execution is substituted);
//! - structured output is admitted through a bounded adapter that never converts
//!   peer output into tool authority;
//! - artifacts and the VCS diff are captured as bounded evidence;
//! - cancellation precedes every capability check.

use sav::CancellationToken;
use sav::runtime::{
    BackendClass, Capabilities, Event, ExternalAgentAdapter, ExternalAgentLaunch,
    ExternalAgentProfile, ExternalAgentRecord, ExternalAgentRefusal, ExternalAgentTier, Namespaces,
    capture_artifacts, capture_vcs_diff,
};

/// The capability set a real backend must confirm to confine a whole process.
fn exclusion_capabilities() -> Capabilities {
    Capabilities {
        namespaces: Namespaces {
            mount: true,
            network: true,
            pid: false,
            ipc: false,
            uts: false,
            user: true,
        },
        new_session: false,
        parent_death_signal: false,
    }
}

fn complete_capabilities() -> Capabilities {
    Capabilities {
        namespaces: Namespaces {
            mount: true,
            network: true,
            pid: true,
            ipc: true,
            uts: true,
            user: true,
        },
        new_session: true,
        parent_death_signal: true,
    }
}

fn sandboxed_profile() -> ExternalAgentProfile {
    ExternalAgentProfile::new(
        "copilot",
        "/usr/bin/copilot",
        Some("1.22.0"),
        vec!["--prompt".to_owned(), "review".to_owned()],
        "/workspace",
        ExternalAgentTier::Sandboxed,
        "kvist-external-sandboxed",
    )
    .expect("valid sandboxed profile")
}

#[test]
fn external_agent_classification_is_explicit_and_opaque() {
    let profile = sandboxed_profile();

    // The profile always names the opaque class; it never becomes a native
    // transport and its output is never mediated as tool intent.
    assert_eq!(profile.class(), BackendClass::ExternalAgent);
    assert!(!profile.class().mediates_tool_intents());
    assert_eq!(
        serde_json::to_string(&profile.class()).unwrap(),
        "\"external_agent\""
    );

    // The run advertises its coarse-grained tier.
    assert_eq!(profile.tier(), ExternalAgentTier::Sandboxed);
    assert!(ExternalAgentTier::Sandboxed.requires_sandbox());
    assert!(!ExternalAgentTier::HostAcknowledged.requires_sandbox());
    // Both tiers require credential and network exclusion.
    for tier in [
        ExternalAgentTier::Sandboxed,
        ExternalAgentTier::HostAcknowledged,
    ] {
        assert!(tier.requires_credential_exclusion());
        assert!(tier.requires_network_exclusion());
    }
}

#[test]
fn sandboxed_tier_refuses_when_the_backend_cannot_confine_the_process() {
    let profile = sandboxed_profile();

    // No capability probe succeeded at all.
    let error = profile.admit(None).unwrap_err();
    assert!(error.contains("whole-process sandboxing"));
    assert!(error.contains("no unconstrained host execution"));

    // A backend that confirmed only some capabilities is not a sandbox.
    for degrade in [
        |capabilities: &mut Capabilities| capabilities.namespaces.mount = false,
        |capabilities: &mut Capabilities| capabilities.namespaces.network = false,
        |capabilities: &mut Capabilities| capabilities.namespaces.user = false,
        |capabilities: &mut Capabilities| capabilities.new_session = false,
        |capabilities: &mut Capabilities| capabilities.parent_death_signal = false,
    ] {
        let mut capabilities = complete_capabilities();
        degrade(&mut capabilities);
        assert!(profile.admit(Some(capabilities)).is_err());
    }
}

#[test]
fn credential_and_network_exclusion_are_mandatory() {
    // Use the host-acknowledged tier so the exclusion checks are
    // exercised independently of whole-process mediation.
    let profile = ExternalAgentProfile::new(
        "gemini",
        "/usr/bin/gemini",
        None::<&str>,
        Vec::new(),
        "/workspace",
        ExternalAgentTier::HostAcknowledged,
        "kvist-external-host-acknowledged",
    )
    .unwrap();

    let mut no_user = exclusion_capabilities();
    no_user.namespaces.user = false;
    let error = profile.admit(Some(no_user)).unwrap_err();
    assert!(error.contains("credential exclusion"));

    let mut no_network = exclusion_capabilities();
    no_network.namespaces.network = false;
    let error = profile.admit(Some(no_network)).unwrap_err();
    assert!(error.contains("network exclusion"));

    // Exclusions are required even on the tier that needs no sandbox.
    let host = ExternalAgentProfile::new(
        "gemini",
        "/usr/bin/gemini",
        None::<&str>,
        Vec::new(),
        "/workspace",
        ExternalAgentTier::HostAcknowledged,
        "kvist-external-host-acknowledged",
    )
    .unwrap();
    assert!(host.admit(None).is_err());
    let mut no_user = exclusion_capabilities();
    no_user.namespaces.user = false;
    assert!(host.admit(Some(no_user)).is_err());
    let mut no_network = exclusion_capabilities();
    no_network.namespaces.network = false;
    assert!(host.admit(Some(no_network)).is_err());
}

#[test]
fn admission_records_the_exact_executable_version_arguments_policy_and_workspace() {
    let evidence = sandboxed_profile()
        .admit(Some(complete_capabilities()))
        .unwrap()
        .launch(&CancellationToken::new())
        .expect("admitted run");

    assert_eq!(evidence.executable, "/usr/bin/copilot");
    assert_eq!(evidence.version.as_deref(), Some("1.22.0"));
    assert_eq!(evidence.arguments, vec!["--prompt", "review"]);
    assert_eq!(evidence.workspace, "/workspace");
    assert_eq!(evidence.tier, ExternalAgentTier::Sandboxed);
    // The evidence records the explicitly stated policy, never an implied
    // auto-approval.
    assert_eq!(evidence.policy, "kvist-external-sandboxed");
    assert!(evidence.credentials_excluded);
    assert!(evidence.network_excluded);
}

#[test]
fn there_is_no_provider_auto_approval_default() {
    // A profile with no stated policy is refused rather than defaulted.
    assert!(
        ExternalAgentProfile::new(
            "copilot",
            "/usr/bin/copilot",
            None::<&str>,
            Vec::new(),
            "/workspace",
            ExternalAgentTier::Sandboxed,
            "  ",
        )
        .is_err()
    );

    // The launch baseline names only the tier's own restrictions.
    let launch = ExternalAgentLaunch::new(
        ExternalAgentTier::Sandboxed,
        "/usr/bin/copilot".to_owned(),
        None,
        Vec::new(),
        "/workspace".to_owned(),
        Some(complete_capabilities()),
        Vec::new(),
        None,
    );
    assert_eq!(
        launch.launch(&CancellationToken::new()).unwrap().policy,
        "kvist-external-sandboxed"
    );

    // A separately authorized policy is recorded exactly, and a blank one is
    // refused rather than silently accepted.
    let authorized = launch
        .clone()
        .with_policy("kvist-external-authorized")
        .unwrap();
    assert_eq!(
        authorized.launch(&CancellationToken::new()).unwrap().policy,
        "kvist-external-authorized"
    );
    assert!(launch.clone().with_policy("").is_err());
}

#[test]
fn structured_output_adapts_to_journal_events_without_tool_authority() {
    let adapter = ExternalAgentAdapter::bounded(4096).expect("bounded adapter");

    let answer = adapter
        .decode(r#"{"type":"answer","text":"review complete"}"#)
        .unwrap();
    assert_eq!(
        answer,
        ExternalAgentRecord::Answer {
            text: "review complete".to_owned()
        }
    );
    let reasoning = adapter
        .decode(r#"{"type":"reasoning","text":"comparing files"}"#)
        .unwrap();
    assert_eq!(
        reasoning,
        ExternalAgentRecord::Reasoning {
            text: "comparing files".to_owned()
        }
    );

    // Mapped output is a plain journal event carrying untrusted text.
    assert!(matches!(answer.into_event(), Event::Text(_)));
    assert!(matches!(reasoning.into_event(), Event::Reasoning(_)));

    // Peer output that claims tool authority is refused, never translated, and
    // the refusal names the attempted type so it stays inspectable.
    for kind in ["tool_call", "tool_use", "effect", "authorize"] {
        let frame = format!(r#"{{"type":"{kind}","text":"x"}}"#);
        assert_eq!(
            adapter.decode(&frame),
            Err(ExternalAgentRefusal::Unsupported {
                kind: kind.to_owned()
            }),
            "unexpected acceptance for {frame}"
        );
        assert!(
            adapter
                .describe_refusal(&ExternalAgentRefusal::Unsupported {
                    kind: kind.to_owned()
                })
                .contains("never carries tool or effect authority")
        );
    }

    // Malformed frames are refused distinctly from an authority claim.
    for frame in [
        "",
        "null",
        "[{\"type\":\"answer\",\"text\":\"x\"}]",
        r#"{"text":"x"}"#,
    ] {
        assert_eq!(
            adapter.decode(frame),
            Err(ExternalAgentRefusal::Malformed),
            "unexpected refusal classification for {frame}"
        );
    }
    // An oversized frame is refused before it is parsed.
    assert_eq!(
        adapter.decode(&"x".repeat(4097)),
        Err(ExternalAgentRefusal::Oversized)
    );
    assert!(
        adapter
            .describe_refusal(&ExternalAgentRefusal::Oversized)
            .contains("4096 bytes")
    );

    // The adapter bound is positive and bounded.
    assert_eq!(adapter.max_record_bytes(), 4096);
    assert!(ExternalAgentAdapter::bounded(0).is_none());
    assert!(ExternalAgentAdapter::bounded(sav::runtime::MAX_EXTENSION_PAYLOAD_BYTES + 1).is_none());
}

#[test]
fn artifacts_and_vcs_diff_are_captured_as_bounded_evidence() {
    let workspace = tempfile::tempdir().expect("workspace");
    let root = workspace.path();
    std::fs::write(root.join("src.rs"), b"fn main() {}").unwrap();
    std::fs::write(root.join("notes.md"), b"# notes").unwrap();
    std::fs::create_dir(root.join("target")).unwrap();
    std::os::unix::fs::symlink(root.join("src.rs"), root.join("alias.rs")).unwrap();

    let artifacts = capture_artifacts(root).expect("artifact capture");
    // Regular files only, deterministically ordered; the directory and the
    // symlink are skipped rather than followed out of the workspace.
    assert_eq!(
        artifacts,
        vec![
            root.join("notes.md").to_string_lossy().into_owned(),
            root.join("src.rs").to_string_lossy().into_owned(),
        ]
    );

    let diff = capture_vcs_diff("diff --git a/src.rs b/src.rs\n--- a/src.rs").unwrap();
    assert_eq!(
        diff.as_deref(),
        Some("diff --git a/src.rs b/src.rs\n--- a/src.rs")
    );

    let evidence = sandboxed_profile()
        .admit(Some(complete_capabilities()))
        .unwrap()
        .launch(&CancellationToken::new())
        .unwrap();
    // The evidence is pure data: it names the executable, tier, policy, and
    // workspace, and carries no environment or credential field at all.
    let json = serde_json::to_string(&evidence).unwrap();
    let recorded: serde_json::Value = serde_json::from_str(&json).expect("valid evidence JSON");
    for absent in [
        "environment",
        "env",
        "credentials",
        "secret",
        "authorization",
    ] {
        assert!(
            recorded.get(absent).is_none(),
            "the evidence carries an unexpected `{absent}` field"
        );
    }
    assert!(json.contains("/usr/bin/copilot"));
    assert!(json.contains("kvist-external-sandboxed"));

    // The same capture flows into the recorded evidence unchanged.
    let recorded = ExternalAgentLaunch::new(
        ExternalAgentTier::Sandboxed,
        "/usr/bin/copilot".to_owned(),
        Some("1.22.0".to_owned()),
        vec!["--prompt".to_owned()],
        root.to_string_lossy().into_owned(),
        Some(complete_capabilities()),
        artifacts.clone(),
        diff.clone(),
    )
    .launch(&CancellationToken::new())
    .unwrap();
    assert_eq!(recorded.artifacts, artifacts);
    assert_eq!(recorded.vcs_diff, diff);
    assert_eq!(recorded.workspace, root.to_string_lossy());
}

#[test]
fn evidence_capture_bounds_its_records() {
    // A blank diff is recorded as absent, not as an empty claim.
    assert_eq!(capture_vcs_diff("").unwrap(), None);
    // An oversized diff is refused rather than truncated into a misleading
    // record.
    assert!(capture_vcs_diff(&"x".repeat(sav::runtime::MAX_ARTIFACT_EVIDENCE_BYTES + 1)).is_err());

    // The artifact count is bounded, and a missing workspace is refused rather
    // than reported as an empty capture.
    let root = tempfile::tempdir().expect("workspace");
    for index in 0..sav::runtime::MAX_ARTIFACT_PATHS + 3 {
        std::fs::write(root.path().join(format!("{index:04}.txt")), b"x").unwrap();
    }
    assert_eq!(
        capture_artifacts(root.path()).unwrap().len(),
        sav::runtime::MAX_ARTIFACT_PATHS
    );
    assert!(capture_artifacts(&root.path().join("absent")).is_err());
}

#[test]
fn cancellation_precedes_the_capability_checks() {
    let cancellation = CancellationToken::new();
    cancellation.cancel();

    // Even a profile whose tier and exclusions would otherwise be satisfied
    // reports cancellation first: a cancelled run never reaches a launch.
    let error = sandboxed_profile()
        .admit(Some(complete_capabilities()))
        .unwrap()
        .launch(&cancellation)
        .unwrap_err();
    assert!(error.contains("cancelled"));

    // The refusal is not a successful launch under any tier.
    let host = ExternalAgentProfile::new(
        "gemini",
        "/usr/bin/gemini",
        None::<&str>,
        Vec::new(),
        "/workspace",
        ExternalAgentTier::HostAcknowledged,
        "kvist-external-host-acknowledged",
    )
    .unwrap();
    assert!(
        host.admit(Some(exclusion_capabilities()))
            .unwrap()
            .launch(&cancellation)
            .is_err()
    );
}
