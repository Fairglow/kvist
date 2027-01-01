//! Public Maerg contract integration cases.

#[cfg(target_os = "linux")]
mod detached_task_shelves;
#[cfg(target_os = "linux")]
mod krona;
#[cfg(target_os = "linux")]
mod protected_authoring;
#[cfg(target_os = "linux")]
mod task_run_quality;

#[cfg(target_os = "linux")]
fn install_fixture_rust_tools(installation: &std::path::Path) -> std::path::PathBuf {
    use std::{fs, os::unix::fs::PermissionsExt};

    let bin = installation.join("bin");
    fs::create_dir_all(&bin).unwrap();
    fs::create_dir_all(installation.join("lib/rustlib")).unwrap();
    for tool in [
        "cargo",
        "rustc",
        "rustdoc",
        "cargo-fmt",
        "rustfmt",
        "cargo-clippy",
        "clippy-driver",
    ] {
        let path = bin.join(tool);
        fs::write(
            &path,
            format!(
                "#!/bin/sh\ncase \"$1\" in --version|-V|-vV) printf '%s\\n' '{tool} 1.95.0 (fixture)' ;; *) exit 1 ;; esac\n# original\n"
            ),
        )
        .unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }
    bin
}

#[test]
fn task_queue_uses_implementation_then_contract_tests() {
    let task = |id, kind, depends_on| {
        format!(
            r#"  - id: {id}
    title: Check the public queue contract
    description: Exercise the documented task ordering.
    context: This is an independent integration fixture.
    purpose: Protect queue consumers from incompatible lifecycle changes.
    expected_outcome: The implementation precedes the public tests.
    kind: {kind}
    status: pending
    depends_on: {depends_on}
    requirements: [REQUIREMENTS.md#REQ-TASK-QUEUE]
    timestamps:
      created_at: 2026-11-29T12:00:00Z
      updated_at: 2026-11-29T12:00:00Z
      completed_at: null
    blocked_reason: null
"#
        )
    };
    let header = r#"schema_version: 1
component:
  requirements_revision: sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa
  contract_revision: sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb
  design_revision: sha256:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc
  parent_contract: null
  revalidation:
    state: current
    checked_at: 2026-11-29T12:00:00Z
    stale_since: null
    causes: []
tasks:
"#;
    let implementation = task("implement-code", "implementation", "[]");
    let independent = task(
        "contract-tests",
        "contract-test\n    regression_tests: [task_queue_uses_implementation_then_contract_tests]",
        "[implement-code]",
    );
    let ready = format!("{header}{implementation}{independent}");
    assert!(maerg::task_queue::parse(&ready).is_ok());
    let bad = format!(
        "{header}{implementation}{}",
        independent.replace("[implement-code]", "[]")
    );
    let error = maerg::task_queue::parse(&bad).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("must depend on a preceding implementation task")
    );
}

#[test]
fn decision_responses_only_offer_current_approvals() {
    exercise_decision_responses(false);
}

#[test]
fn krona_applies_only_the_focused_exact_decision() {
    exercise_decision_responses(true);
}

fn exercise_decision_responses(apply_in_krona: bool) {
    use serde_json::{Value, json};
    use std::{collections::BTreeSet, fs, process::Command};

    const TASK: &str = "paused-phase";
    const TITLE: &str = "Confirm the selected behavior";
    const REASON: &str = "Fixture operator direction is needed";
    const OBSOLETE_TITLE: &str = "Obsolete selected behavior";
    const CURRENT_TITLE: &str = "Current selected behavior";

    let scratch = tempfile::tempdir_in(".").unwrap();
    let home = scratch.path().canonicalize().unwrap();
    let _provider = apply_in_krona.then(|| krona::workspace_provider(&home));
    let project = home.join("project");
    fs::create_dir(&project).unwrap();
    let run = |program: &str, args: &[&str]| {
        Command::new(program)
            .args(args)
            .current_dir(&project)
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", &home)
            .env("XDG_CONFIG_HOME", home.join("config"))
            .env("XDG_STATE_HOME", home.join("state"))
            .env("XDG_DATA_HOME", home.join("data"))
            .env("XDG_CACHE_HOME", home.join("cache"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap()
    };
    let checked = |program: &str, args: &[&str]| {
        let output = run(program, args);
        assert!(output.status.success(), "{program} {args:?}: {output:?}");
        output
    };
    let kvist = env!("CARGO_BIN_EXE_kvist");
    checked("git", &["init", "--quiet"]);
    checked(kvist, &["init"]);
    fs::write(project.join("providers.toml"), "schema_version = 1\n").unwrap();
    let config = project.join("kvist.toml");
    fs::write(
        &config,
        format!(
            "{}\n[agent.registry]\npath = \"providers.toml\"\n\
             \n[agent.roles.architect]\nprofile = \"offline-fixture\"\n",
            fs::read_to_string(&config).unwrap()
        ),
    )
    .unwrap();

    let queue = project.join("src/TODOS.yaml");
    let template = fs::read_to_string(&queue).unwrap();
    let (header, _) = template.split_once("tasks: []").unwrap();
    fs::write(
        &queue,
        format!(
            r#"{header}tasks:
  - id: {TASK}
    title: {TITLE}
    description: Exercise the documented decision workflow.
    context: This is an independent integration fixture.
    purpose: Protect queue consumers from stale approvals.
    expected_outcome: An obsolete approval cannot amend the queue.
    kind: implementation
    status: pending
    depends_on: []
    requirements: [REQUIREMENTS.md#Purpose-and-scope]
    timestamps:
      created_at: 2026-11-29T12:00:00Z
      updated_at: 2026-11-29T12:00:00Z
      completed_at: null
    blocked_reason: null
"#
        ),
    )
    .unwrap();
    let source = project.join("src/src/behavior.rs");
    fs::create_dir_all(source.parent().unwrap()).unwrap();
    fs::write(&source, "pub const BEHAVIOR: &str = \"before\";\n").unwrap();
    checked("git", &["add", "."]);
    checked(
        "git",
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--quiet",
            "-m",
            "Baseline decision inputs",
        ],
    );
    checked(kvist, &["task", "transition", "src", TASK, "in-progress"]);
    checked(
        kvist,
        &[
            "task",
            "transition",
            "src",
            TASK,
            "awaiting-decision",
            "--reason",
            REASON,
        ],
    );
    let read_queue = || fs::read_to_string(&queue).unwrap();
    let paused_queue = read_queue();

    let decision = |args: &[&str]| {
        let mut command = vec!["decision", "src"];
        command.extend_from_slice(args);
        command.push("--json");
        let output = checked(kvist, &command);
        let response: Value = serde_json::from_slice(&output.stdout).unwrap();
        response["result"].clone()
    };
    let stage = |title: &str| {
        let draft = json!({
            "schema_version": 1,
            "rationale": "Use the selected title for this phase.",
            "documents": {},
            "tasks": [{"action": "update", "task": {
                "id": TASK,
                "title": title,
                "description": "Exercise the documented decision workflow.",
                "context": "This is an independent integration fixture.",
                "purpose": "Protect queue consumers from stale approvals.",
                "expected_outcome": "An obsolete approval cannot amend the queue.",
                "kind": "implementation",
                "depends_on": [],
                "requirements": ["REQUIREMENTS.md#Purpose-and-scope"]
            }}],
            "disposition": "resolve"
        });
        fs::write(
            project.join("draft.json"),
            serde_json::to_vec(&draft).unwrap(),
        )
        .unwrap();
        let plan = decision(&[
            "plan",
            "--task",
            TASK,
            "--import",
            "draft.json",
            "--review-exception",
            "This disposable contract test runs without an advisory model.",
        ]);
        assert_eq!(
            read_queue(),
            paused_queue,
            "staging must not edit the queue"
        );
        plan
    };
    let numbers = |response: &Value| {
        response["actions"]
            .as_array()
            .unwrap_or_else(|| panic!("missing decision actions: {response}"))
            .iter()
            .map(|action| action["number"].as_u64().unwrap())
            .collect::<BTreeSet<_>>()
    };
    let apply_number = |plan: &Value| {
        let action = plan["actions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|action| {
                action["command"].as_str().is_some_and(|command| {
                    command.contains(" apply ") && !command.contains("--continue")
                })
            })
            .unwrap_or_else(|| panic!("missing approval without continuation: {plan}"));
        action["number"].as_u64().unwrap().to_string()
    };
    let assert_paused = |show: &Value| {
        let details = show["details"].as_object().unwrap();
        assert_eq!(details["title"].as_str(), Some(TITLE), "{show}");
        assert_eq!(
            details["status"].as_str(),
            Some("awaiting-decision"),
            "{show}"
        );
        assert_eq!(details["reason"].as_str(), Some(REASON), "{show}");
        // The saved brief is available without model access: the
        // `saved: true` marker identifies it, and its text carries
        // the pause reason and the task's purpose from the queue.
        let brief = details["brief"].as_object().unwrap_or_else(|| {
            panic!("show must carry a saved brief without model access: {show}")
        });
        assert_eq!(brief["saved"].as_bool(), Some(true), "{show}");
        assert_eq!(brief["task_id"].as_str(), Some(TASK), "{show}");
        assert_eq!(brief["title"].as_str(), Some(TITLE), "{show}");
        let text = brief["text"].as_str().unwrap_or("");
        assert!(text.contains(REASON), "brief text misses reason: {show}");
        assert!(
            text.contains("Protect queue consumers from stale approvals."),
            "brief text misses purpose: {show}"
        );
    };
    // The human (non-JSON) show renders the same brief as a
    // `## Saved brief` section; the JSON payload carries it in
    // `details.brief` instead of `message`.
    let human_show = checked(kvist, &["decision", "src", "show", TASK]);
    let human_text = String::from_utf8_lossy(&human_show.stdout);
    assert!(
        human_text.contains("## Saved brief"),
        "human show must render the saved brief: {human_text}"
    );
    assert!(
        human_text.contains(REASON),
        "human saved brief must carry the pause reason: {human_text}"
    );
    assert!(
        human_text.contains("Protect queue consumers from stale approvals."),
        "human saved brief must carry the task purpose: {human_text}"
    );

    assert_paused(&decision(&["show", TASK]));
    let old_plan = stage(OBSOLETE_TITLE);
    let old_numbers = numbers(&old_plan);
    let old_number = apply_number(&old_plan);
    assert!(old_numbers.is_subset(&numbers(&decision(&["actions"]))));
    assert!(old_numbers.is_subset(&numbers(&decision(&["show", TASK]))));

    fs::write(&source, "pub const BEHAVIOR: &str = \"after\";\n").unwrap();
    let actions = decision(&["actions"]);
    let show = decision(&["show", TASK]);
    assert_paused(&show);
    assert!(
        old_numbers.is_disjoint(&numbers(&actions)),
        "actions offered obsolete approvals: {actions}"
    );
    assert!(
        old_numbers.is_disjoint(&numbers(&show)),
        "show offered obsolete approvals: {show}"
    );
    assert_eq!(
        read_queue(),
        paused_queue,
        "inspection must not edit the queue"
    );

    let current_plan = stage(CURRENT_TITLE);
    let current_number = apply_number(&current_plan);
    let actions = numbers(&decision(&["actions"]));
    assert!(old_numbers.is_disjoint(&actions));
    assert!(numbers(&current_plan).is_subset(&actions));

    let denied = run(kvist, &["decision", "src", "do", &old_number, "--json"]);
    assert!(
        !denied.status.success(),
        "obsolete approval ran: {denied:?}"
    );
    assert_eq!(
        read_queue(),
        paused_queue,
        "a refused number edited the queue"
    );

    if apply_in_krona {
        let mut krona = krona::Terminal::start(&home, &project, &[]);
        krona.see("Project status");
        let plan_id = current_plan["plan_id"].as_str().unwrap();
        let receipt = project.join(format!("src/.kvist/decisions/{plan_id}.applied.json"));
        let git_head = run("git", &["rev-parse", "--verify", "HEAD"]);
        let review = format!("Preview the decision plan {plan_id}\r");
        krona.send(&review);
        krona.see("TRUSTED DECISION");
        krona.send(b"\x1b[200~\x19\x1b[201~");
        krona.see("Approval deferred");
        assert_eq!(read_queue(), paused_queue, "paste must not approve");
        assert!(!receipt.exists());

        krona.send(b"\x1bOP");
        krona.send(&review);
        krona.see("TRUSTED DECISION");
        krona.send(b"\x1bOP"); // F1 disarms the confirmation.
        krona.see("Approval deferred");
        krona.send(b"\x1bOR\x19"); // Returning and pressing Ctrl+Y cannot re-arm it.
        krona.see("Deterministic decision plan");
        assert_eq!(
            read_queue(),
            paused_queue,
            "returning to a previously focused panel must not approve"
        );
        assert!(!receipt.exists());

        krona.send(b"\x1bOP");
        krona.send(&review);
        krona.see("TRUSTED DECISION");
        krona.send(b"\x02");
        krona.see("Tab / Shift+Tab complete");
        krona.send(b"\x1bOR");
        krona.send(b"\x19");
        krona.see("Deterministic decision plan");
        assert_eq!(read_queue(), paused_queue, "Bark must not re-arm a plan");
        assert!(!receipt.exists());

        krona.send(b"\x1bOP");
        krona.send(&review);
        krona.see("TRUSTED DECISION");
        let design = project.join("src/DESIGN.md");
        let original = fs::read(&design).unwrap();
        fs::write(&design, [original.as_slice(), b"\n"].concat()).unwrap();
        krona.send(b"\x19");
        krona.see("Action outcome not confirmed");
        assert_eq!(read_queue(), paused_queue, "drifted plan changed the queue");
        assert!(!receipt.exists());
        fs::write(design, original).unwrap();

        krona.send(b"\x1bOP");
        krona.send(&review);
        krona.see("TRUSTED DECISION");
        krona.send(b"\x19");
        krona.see("Decision recorded");
        let receipt_bytes = fs::read(&receipt).unwrap();
        let record: Value = serde_json::from_slice(&receipt_bytes).unwrap();
        assert_eq!(record["execution_accepted"], false);
        assert_eq!(record["git_published"], false);
        krona.send(b"\x1bOP");
        krona.send(&review);
        krona.see("already has an applied receipt");
        assert_eq!(fs::read(receipt).unwrap(), receipt_bytes);
        let head_after = run("git", &["rev-parse", "--verify", "HEAD"]);
        assert_eq!(git_head.status, head_after.status);
        assert_eq!(git_head.stdout, head_after.stdout);
    } else {
        decision(&["do", &current_number]);
    }
    let applied = read_queue();
    assert!(applied.contains(CURRENT_TITLE), "{applied}");
    assert!(!applied.contains(OBSOLETE_TITLE), "{applied}");
}
