use super::*;
use serde_json::json;

#[test]
fn information_request_blocks_after_path_and_proposal_corrections() {
    let dir = tempfile::tempdir_in(".").expect("workspace");
    fs::create_dir(dir.path().join("src")).expect("source");
    let (result, calls) = resilience_run_with_text(dir.path(), "", |index, request| {
        let ask = json!({"function":{"name":"request_information","arguments":{
            "need":"Where is private-value named in the fixture?",
            "checked":"The operator path was outside the broker.",
            "unblocks":"Write the missing test."
        }}});
        match index {
            1 => read_call("/workspace/reference/README.md"),
            2 => {
                json!([{"function":{"name":"list_files","arguments":{"path":"/workspace/reference"}}}])
            }
            3 => json!([{"function":{"name":"bash","arguments":{}}}]),
            4 => json!([ask, {"function":{"name":"write_file","arguments":{
                "destination":"src/withheld.rs","content":"must not run"
            }}}]),
            5 => {
                assert!(
                    request
                        .to_string()
                        .contains("Call `request_information` alone")
                );
                json!([ask])
            }
            _ => panic!("unexpected inference {index}"),
        }
    });
    assert_eq!(calls, 5);
    assert!(!result.success && !result.surfaced_decision, "{result:?}");
    assert!(result.stderr.contains("Where is"), "{result:?}");
    assert!(result.stderr.contains("Write the missing test."));
    assert!(!result.stderr.contains("private-value"));
    assert!(!dir.path().join("src/withheld.rs").exists());
    let events = events(dir.path());
    assert!(events.contains("\"type\":\"information_requested\""));
    assert!(events.contains("blocked_information"));
    assert!(!events.contains("private-value"));
}

#[test]
fn information_preflight_blocks_before_any_provider_connection() {
    let dir = tempfile::tempdir_in(".").expect("workspace");
    let queue = r#"
schema_version: 1
component:
  requirements_revision: "sha256:0000000000000000000000000000000000000000000000000000000000000000"
  contract_revision: "sha256:0000000000000000000000000000000000000000000000000000000000000000"
  design_revision: "sha256:0000000000000000000000000000000000000000000000000000000000000000"
  parent_contract: null
  revalidation:
    state: current
    checked_at: "2026-01-01T00:00:00Z"
    stale_since: null
    causes: []
tasks:
  - id: "fixture-task"
    title: "Test with a required fixture"
    description: "Use the fixture."
    context: "The fixture is required."
    purpose: "Verify preflight."
    expected_outcome: "The fixture is read."
    kind: implementation
    status: pending
    depends_on: []
    requirements: []
    required_read_paths: ["fixtures/required.txt"]
    timestamps:
      created_at: "2026-01-01T00:00:00Z"
      updated_at: "2026-01-01T00:00:00Z"
      completed_at: null
    blocked_reason: null
"#;
    fs::write(dir.path().join("TODOS.yaml"), queue).expect("task queue");
    let listener = TcpListener::bind("127.0.0.1:0").expect("listener");
    listener.set_nonblocking(true).expect("nonblocking");
    let endpoint = format!("http://{}", listener.local_addr().expect("address"));
    let selected = shared_profile(&endpoint, 65536);
    let result = execute_agent(
        &selected,
        &SandboxConfig {
            runner: "/usr/bin/true".into(),
            backend: "/usr/bin/true".into(),
            environment_allowlist: vec![],
            max_stack_bytes: None,
            acquisition: Default::default(),
        },
        None,
        None,
        AgentExecutionRequest {
            project_root: dir.path(),
            vcs_selection: VcsSelection::Git,
            prompt: "Use the required fixture.",
            context_paths: &["/workspace/component/TODOS.yaml".into()],
            read_only_mounts: &[],
            target_dir: dir.path(),
            task_id: "fixture-task",
            stream_output: false,
            role: Role::Developer,
            policy_identity: "fixture",
        },
    )
    .expect("retained prerequisite stop");
    assert!(!result.success && !result.surfaced_decision);
    assert!(
        result.stderr.contains("fixtures/required.txt"),
        "{result:?}"
    );
    assert!(result.stderr.contains("No model was invoked."));
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    assert!(events(dir.path()).contains("\"type\":\"required_input_unavailable\""));
}

fn events(root: &Path) -> String {
    let event_path = fs::read_dir(root.join(".kvist/runs"))
        .expect("run evidence")
        .map(|entry| entry.expect("run entry").path())
        .find(|path| path.to_string_lossy().ends_with(".events.jsonl"))
        .expect("live event journal");
    fs::read_to_string(event_path).expect("event contents")
}
