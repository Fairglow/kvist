use super::*;
use std::os::unix::{fs::symlink, process::ExitStatusExt};

#[test]
fn phase4_result_record_failure_keeps_successful_unary_usage() {
    result_record_failure(false, false);
}

#[test]
fn phase4_result_record_failure_keeps_successful_stream_usage() {
    result_record_failure(true, false);
}

#[test]
fn phase4_result_record_failure_preserves_provider_error() {
    result_record_failure(false, true);
    result_record_failure(true, true);
}

fn result_record_failure(streaming: bool, failed: bool) {
    struct ReturnedAfterJournalFailure<'a> {
        live: &'a LiveRun,
        calls: &'a std::cell::Cell<u32>,
        failed: bool,
    }
    impl ModelTransport for ReturnedAfterJournalFailure<'_> {
        fn complete(&self, _: &ModelRequest, _: &CancellationToken) -> sav::Result<ModelTurn> {
            self.calls.set(self.calls.get() + 1);
            self.live.finish("injected-result-record-failure").unwrap();
            if self.failed {
                Err(ModelError::ModelProviderStatus { status: 503 })
            } else {
                let mut turn = effect_turn();
                turn.text = "A complete returned proposal, not authorized.".into();
                turn.usage = Some(sav::ModelUsage {
                    input_tokens: 10000,
                    output_tokens: 100,
                    total_tokens: 10100,
                });
                Ok(turn)
            }
        }
        fn stream(
            &self,
            request: &ModelRequest,
            cancellation: &CancellationToken,
            _: &mut dyn FnMut(ModelStreamEvent) -> sav::Result<()>,
        ) -> sav::Result<ModelTurn> {
            self.complete(request, cancellation)
        }
        fn deadline(&self) -> Duration {
            Duration::from_secs(5)
        }
    }
    let fixture = tempfile::tempdir_in(".").unwrap();
    let path = fixture.path().join("result-record.events.jsonl");
    let live = LiveRun::create(&path, "record-failed", "task", "fixture", &[]).unwrap();
    let calls = std::cell::Cell::new(0);
    let budget = TurnBudget::new(Duration::from_secs(30));
    let cancellation = CancellationToken::new();
    let request = ModelRequest {
        model: "fixture".into(),
        messages: vec![sav::ModelMessage::User("task".into())],
        tools: vec![],
        tool_choice: sav::ToolChoice::None,
        reasoning_effort: None,
        output_schema: None,
        max_output_tokens: Some(256),
    };
    let mut tokens = TokenBudget::new(Some(11000));
    let result = complete_turn_counted(
        || {
            Ok(ReturnedAfterJournalFailure {
                live: &live,
                calls: &calls,
                failed,
            })
        },
        &request,
        streaming,
        &[],
        &mut 0,
        &ModelRetry {
            policy: sav::runtime::RetryPolicy::default(),
            budget: &budget,
            cancellation: &cancellation,
            controls: None,
            live: Some(&live),
            phase: "inference",
            model: "fixture",
            endpoint: "fixture",
            redactions: &[],
        },
        &mut tokens,
    );
    let error = result.expect_err("required result recording must fence acceptance");
    assert_eq!(calls.get(), 1, "broken journal allowed another attempt");
    let accounting = tokens.accounting();
    assert_eq!(accounting.returned_attempts, 1);
    if failed {
        assert!(error.to_string().contains("503"), "{error}");
        assert!(error.to_string().contains("record"), "{error}");
        assert!(!accounting.provenance_complete);
        assert_eq!(accounting.uncertain_attempts, 1);
        assert!(accounting.charged_tokens.unwrap() > 256);
    } else {
        assert_eq!(
            tokens.known_usage().map(|usage| usage.total_tokens),
            Some(10100)
        );
        assert_eq!(accounting.charged_tokens, Some(10100));
        assert_eq!(accounting.known_attempts, 1);
        assert_eq!(accounting.uncertain_attempts, 0);
        assert!(accounting.provenance_complete);
    }
    let events = fs::read_to_string(&path).unwrap();
    assert!(!events.contains("\"type\":\"model_result\""));
    assert!(!events.contains("\"type\":\"tool_dispatch\""));
    assert!(!fixture.path().join("src").exists());
}

#[test]
fn generation_completed_stream_repetition_retains_known_usage() {
    assert_completed_repetitive_stream(false);
}

#[test]
fn generation_completed_stream_repetition_keeps_first_cause() {
    assert_completed_repetitive_stream(true);
}

fn assert_completed_repetitive_stream(later_callback: bool) {
    struct CompletedDespiteInterruption<'a> {
        calls: &'a std::sync::atomic::AtomicUsize,
        later_callback: bool,
    }
    impl ModelTransport for CompletedDespiteInterruption<'_> {
        fn complete(&self, _: &ModelRequest, _: &CancellationToken) -> sav::Result<ModelTurn> {
            panic!("streaming fixture cannot use unary completion");
        }

        fn stream(
            &self,
            _: &ModelRequest,
            cancellation: &CancellationToken,
            on_event: &mut dyn FnMut(ModelStreamEvent) -> sav::Result<()>,
        ) -> sav::Result<ModelTurn> {
            self.calls
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let passage = (0..100)
                .map(|index| format!("investigationword{index} "))
                .collect::<String>();
            assert!(on_event(ModelStreamEvent::TextDelta(passage.repeat(6))).is_err());
            assert!(cancellation.is_cancelled());
            if self.later_callback {
                assert!(
                    on_event(ModelStreamEvent::TextDelta(
                        "A different nonrepetitive assembled answer.".into()
                    ))
                    .is_err()
                );
            }
            let mut turn = effect_turn();
            turn.text = "A different nonrepetitive assembled answer.".into();
            turn.usage = Some(sav::ModelUsage {
                input_tokens: 10000,
                output_tokens: 100,
                total_tokens: 10100,
            });
            Ok(turn)
        }

        fn deadline(&self) -> Duration {
            Duration::from_secs(5)
        }
    }

    let dir = tempfile::tempdir_in(".").unwrap();
    let path = dir.path().join("completed-repetition.events.jsonl");
    let live = LiveRun::create(&path, "completed-repetition", "task", "fixture", &[]).unwrap();
    let parent = CancellationToken::new();
    let controls = sav::runtime::ControlMailbox::default();
    controls.begin_run().unwrap();
    let operation = sav::runtime::Operation::start(&parent, &controls).unwrap();
    let budget = TurnBudget::new(Duration::from_secs(5));
    let request = ModelRequest {
        model: "fixture".into(),
        messages: vec![sav::ModelMessage::User("approved goal ".repeat(1024))],
        tools: vec![],
        tool_choice: sav::ToolChoice::None,
        reasoning_effort: None,
        output_schema: None,
        max_output_tokens: Some(256),
    };
    let calls = std::sync::atomic::AtomicUsize::new(0);
    let mut attempts = 0;
    let mut tokens = TokenBudget::new(Some(11000));
    let result = complete_turn_counted(
        || {
            Ok(CompletedDespiteInterruption {
                calls: &calls,
                later_callback,
            })
        },
        &request,
        true,
        &[],
        &mut attempts,
        &ModelRetry {
            policy: sav::runtime::RetryPolicy::default(),
            budget: &budget,
            cancellation: operation.token(),
            controls: None,
            live: Some(&live),
            phase: "inference",
            model: "fixture",
            endpoint: "fixture",
            redactions: &[],
        },
        &mut tokens,
    );
    assert!(
        matches!(
            result,
            Err(KvistError::Sav(ModelError::RepetitiveGeneration { report }))
                if report.channel == sav::loop_detection::RepetitionChannel::Answer
                    && report.period == 100
        ),
        "the first detected repetition must reject the completed proposal: {result:?}"
    );
    assert_eq!(
        tokens.known_usage().map(|usage| usage.total_tokens),
        Some(10100),
        "successful underlying stream usage was lost during repetition conversion"
    );
    assert!(tokens.preflight(&request).is_err());
    assert_eq!(calls.load(std::sync::atomic::Ordering::Relaxed), 1);
    assert_eq!(attempts, 1);
    assert!(operation.token().is_cancelled());
    assert!(!parent.is_cancelled());
    assert!(!dir.path().join("src").exists());
    live.finish("rejected").unwrap();
    let mut follower = sav::observation::JournalFollower::open(&path).unwrap();
    let records = follower.poll().unwrap();
    assert_eq!(
        records
            .iter()
            .filter(|record| record.event["type"] == "generation_repetition")
            .count(),
        1
    );
    let repetition = records
        .iter()
        .position(|record| record.event["type"] == "generation_repetition")
        .unwrap();
    let accounting = records
        .iter()
        .position(|record| record.event["type"] == "model_accounting")
        .unwrap();
    assert!(repetition < accounting);
    assert_eq!(
        records[repetition].event["data"]["proposals_executed"],
        false
    );
    let data = &records[accounting].event["data"];
    assert_eq!(data["returned_attempts"], 1);
    assert_eq!(data["known_attempts"], 1);
    assert_eq!(data["uncertain_attempts"], 0);
    assert_eq!(data["provenance_complete"], true);
    assert_eq!(data["charged_tokens"], 10100);
    assert_eq!(data["cumulative_usage"]["input_tokens"], 10000);
    assert_eq!(data["cumulative_usage"]["output_tokens"], 100);
    assert_eq!(data["cumulative_usage"]["total_tokens"], 10100);
    assert!(records.iter().any(|record| {
        record.event["type"] == "model_result"
            && record.event["data"]["tool_count"] == 2
            && record.event["data"]["usage"]["total_tokens"] == 10100
    }));
    assert!(!records.iter().any(|record| {
        matches!(
            record.event["type"].as_str(),
            Some("model_retry" | "broker_decision" | "tool_dispatch")
        )
    }));
    assert!(follower.is_finished());
    drop(operation);
    controls.end_run().unwrap();
}

#[test]
fn generation_completed_usage_reconciles_before_early_steering_return() {
    struct ReturnedWithGuidance<'a>(&'a sav::runtime::ControlMailbox);
    impl ModelTransport for ReturnedWithGuidance<'_> {
        fn complete(&self, _: &ModelRequest, _: &CancellationToken) -> sav::Result<ModelTurn> {
            self.0.steer("new constraint").unwrap();
            let mut turn = effect_turn();
            turn.tool_intents.clear();
            turn.finish_reason = sav::FinishReason::Stop;
            turn.usage = Some(sav::ModelUsage {
                input_tokens: 10000,
                output_tokens: 100,
                total_tokens: 10100,
            });
            Ok(turn)
        }
        fn stream(
            &self,
            request: &ModelRequest,
            cancellation: &CancellationToken,
            _: &mut dyn FnMut(ModelStreamEvent) -> sav::Result<()>,
        ) -> sav::Result<ModelTurn> {
            self.complete(request, cancellation)
        }
        fn deadline(&self) -> Duration {
            Duration::from_secs(5)
        }
    }
    let dir = tempfile::tempdir_in(".").unwrap();
    let live = LiveRun::create(
        &dir.path().join("usage.events.jsonl"),
        "steered-usage",
        "task",
        "fixture",
        &[],
    )
    .unwrap();
    let controls = sav::runtime::ControlMailbox::default();
    controls.begin_run().unwrap();
    let cancellation = CancellationToken::new();
    let interrupted = std::sync::atomic::AtomicBool::new(false);
    let budget = TurnBudget::new(Duration::from_secs(5));
    let request = ModelRequest {
        model: "fixture".into(),
        messages: vec![sav::ModelMessage::User("approved goal ".repeat(1024))],
        tools: vec![],
        tool_choice: sav::ToolChoice::None,
        reasoning_effort: None,
        output_schema: None,
        max_output_tokens: Some(256),
    };
    let mut tokens = TokenBudget::new(Some(11000));
    let result = complete_turn_counted(
        || Ok(ReturnedWithGuidance(&controls)),
        &request,
        false,
        &[],
        &mut 0,
        &ModelRetry {
            policy: sav::runtime::RetryPolicy::default(),
            budget: &budget,
            cancellation: &cancellation,
            controls: Some(generation::Controls {
                mailbox: &controls,
                interrupted: &interrupted,
            }),
            live: Some(&live),
            phase: "inference",
            model: "fixture",
            endpoint: "fixture",
            redactions: &[],
        },
        &mut tokens,
    );
    assert!(matches!(
        result,
        Err(KvistError::Sav(ModelError::ModelTransportCancelled))
    ));
    assert_eq!(tokens.known_usage().unwrap().input_tokens, 10000);
    assert_eq!(tokens.known_usage().unwrap().output_tokens, 100);
    let accounting = tokens.accounting();
    assert_eq!(accounting.returned_attempts, 1);
    assert_eq!(accounting.known_attempts, 1);
    assert_eq!(accounting.charged_tokens, Some(10100));
    assert_eq!(accounting.cumulative_usage.unwrap().total_tokens, 10100);
    assert!(accounting.provenance_complete);
    assert!(
        tokens.preflight(&request).is_err(),
        "known completed usage was refunded"
    );
    assert!(interrupted.load(std::sync::atomic::Ordering::Relaxed));
    assert!(!cancellation.is_cancelled());
    controls.end_run().unwrap();
    live.finish("interrupted").unwrap();
}

#[test]
fn host_turn_checks_cancellation_and_expiry_before_transport_construction() {
    let dir = tempfile::tempdir().expect("workspace");
    let profile =
        tests::test_profile("curl --json '{\"model\":\"fixture\"}' 'http://127.0.0.1:1/api/chat'");
    let live = LiveRun::create(
        &dir.path().join("events.jsonl"),
        "budget",
        "task",
        "fixture",
        &[],
    )
    .expect("live run");
    for native in [false, true] {
        let mut choice =
            select_model_choice(&profile, crate::config::Role::Developer, None).expect("choice");
        if native {
            choice.native = Some(sav::registry::NativeModel::new(
                LocalModelProvider::Ollama,
                "http://127.0.0.1:1".into(),
                "fixture".into(),
            ));
        }
        for cancelled in [false, true] {
            let token = CancellationToken::new();
            if cancelled {
                token.cancel();
            }
            let budget = TurnBudget::new(Duration::ZERO);
            let request = ModelRequest {
                model: "fixture".into(),
                messages: vec![sav::ModelMessage::User("task".into())],
                tools: vec![],
                tool_choice: sav::ToolChoice::None,
                reasoning_effort: None,
                output_schema: None,
                max_output_tokens: None,
            };
            let error = execute_host_turn(
                &choice,
                &profile,
                &tests::test_execution_request(dir.path()),
                &budget,
                &[],
                &request,
                8192,
                &token,
                &live,
                &mut 0,
                &mut TokenBudget::new(None),
                None,
            )
            .expect_err("no transport work after cancellation or expiry");
            assert!(
                if cancelled {
                    matches!(error, KvistError::Sav(ModelError::ModelTransportCancelled))
                } else {
                    matches!(error, KvistError::Sav(ModelError::ModelTransportTimedOut))
                },
                "{error:?}"
            );
        }
    }
}

#[test]
fn selected_context_is_bounded_and_never_follows_links_or_expands_source() {
    let dir = tempfile::tempdir_in(".").expect("workspace");
    let root = dir.path().canonicalize().expect("absolute workspace");
    let selected = [PathBuf::from("/workspace/component/REQUIREMENTS.md")];
    let mut request = tests::test_execution_request(&root);
    request.context_paths = &selected;
    let artifact = root.join("REQUIREMENTS.md");
    fs::write(&artifact, "chosen context").expect("artifact");
    let prepared = context::system_context(&request, "").expect("context");
    assert!(prepared.system.contains("REQUIREMENTS.md"));
    assert!(!prepared.system.contains("chosen context"));

    fs::remove_file(&artifact).expect("remove");
    fs::write(root.join("outside"), "must not follow").expect("outside");
    symlink(root.join("outside"), &artifact).expect("link");
    assert!(context::system_context(&request, "").is_err());
    fs::remove_file(&artifact).expect("remove link");
    fs::write(
        &artifact,
        vec![b'a'; crate::component_documents::MAX_COMPONENT_DOCUMENT_BYTES as usize + 1],
    )
    .expect("large artifact");
    assert!(context::system_context(&request, "").is_err());
    fs::write(&artifact, [0xff]).expect("invalid UTF-8");
    assert!(context::system_context(&request, "").is_err());

    let source = [root.join("outside")];
    request.context_paths = &source;
    assert!(context::system_context(&request, "").is_err());

    let parent = root.join("linked-parent");
    symlink(&root, &parent).expect("directory link");
    request.target_dir = &parent;
    request.context_paths = &selected;
    assert!(context::system_context(&request, "").is_err());
}

#[test]
fn dependency_source_locations_are_initial_instructions_not_task_text() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("pnpm-lock.yaml"), "lockfileVersion: '9.0'").unwrap();
    fs::create_dir_all(root.join(".kvist/vendored-js")).unwrap();
    fs::write(root.join(".kvist/vendored-js/index"), "cache marker").unwrap();
    let source = root.join("node_modules/.pnpm/example@2.0.0/node_modules/example");
    fs::create_dir_all(&source).unwrap();
    fs::write(
        source.join("index.js"),
        "module.exports = 'vendor sentinel';",
    )
    .unwrap();
    let request = tests::test_execution_request(root);
    let mut prepared = context::system_context(&request, "").unwrap();
    let deps =
        authoring::dependencies::DependencySources::select(root, &CancellationToken::new(), None)
            .unwrap();
    prepared
        .add_dependency_sources(&deps, request.prompt)
        .unwrap();
    assert!(
        prepared
            .system
            .contains("`/workspace/dependencies/node_modules`")
    );
    assert!(prepared.system.contains("project's lockfile"));
    assert!(!prepared.system.contains("vendor sentinel"));
    assert!(!prepared.system.contains(root.to_str().unwrap()));
    assert!(!request.prompt.contains("/workspace/dependencies"));
    let mut turn = effect_turn();
    turn.tool_intents.truncate(1);
    turn.tool_intents[0].name = "read_file".into();
    turn.tool_intents[0].arguments = serde_json::json!({
        "path":"/workspace/dependencies/node_modules/.pnpm/example@2.0.0/node_modules/example/index.js",
        "start_line":1,
        "end_line":1
    });
    let plan = authoring::authorize_turn_with_context(
        root,
        &turn,
        &BrokerPolicy::default(),
        &prepared.documents,
        &deps,
    );
    assert!(
        plan.reads[0]
            .content
            .contains("module.exports = 'vendor sentinel';")
    );
}

#[test]
fn large_selected_artifacts_fit_a_small_initial_prompt_but_remain_bounded() {
    let dir = tempfile::tempdir_in(".").expect("workspace");
    let root = dir.path().canonicalize().expect("absolute workspace");
    let names = ["REQUIREMENTS.md", "CONTRACT.md", "DESIGN.md", "IMPL.md"];
    let mut selected = Vec::new();
    for name in names {
        fs::write(
            root.join(name),
            vec![b'a'; crate::component_documents::MAX_COMPONENT_DOCUMENT_BYTES as usize],
        )
        .expect("artifact");
        selected.push(Path::new("/workspace/component").join(name));
    }
    let mut request = tests::test_execution_request(&root);
    request.context_paths = &selected;
    let prepared = context::system_context(&request, "").expect("exactly 4 MiB");
    let mut model_request = ModelRequest {
        model: "fixture".into(),
        messages: vec![
            sav::ModelMessage::System(prepared.system),
            sav::ModelMessage::User(request.prompt.into()),
        ],
        tools: authoring::authoring_tool_definitions(),
        tool_choice: sav::ToolChoice::Auto,
        reasoning_effort: None,
        output_schema: None,
        max_output_tokens: None,
    };
    let mut manager = sav::runtime::ContextManager::new(8192, 4);
    assert_eq!(manager.prepare(&mut model_request, 256).expect("fit"), None);
    let bytes = serde_json::to_vec(&model_request).unwrap().len();
    assert!(bytes < 10 * 1024, "initial request = {bytes} bytes");

    fs::write(root.join("ROOT_CONTRACT.md"), "one byte beyond aggregate").expect("root");
    // 4 artifacts at the per-document cap fill MAX_CONTEXT_BYTES; any
    // further document exceeds the aggregate bound.
    let mut extended = selected.clone();
    extended.push("/workspace/context/ROOT_CONTRACT.md".into());
    let mounts = [sandbox::ReadOnlyMount::file(
        root.join("ROOT_CONTRACT.md"),
        "/workspace/context/ROOT_CONTRACT.md",
    )];
    request.context_paths = &extended;
    request.read_only_mounts = &mounts;
    assert!(context::system_context(&request, "").is_err());
}

#[test]
fn selected_queue_context_contains_only_exact_authored_task_fields() {
    let dir = tempfile::tempdir().expect("workspace");
    let template = crate::artifacts::root_artifacts()
        .iter()
        .find(|artifact| artifact.relative_path == "src/TODOS.yaml")
        .unwrap();
    let mut queue = crate::task_queue::parse(template.contents).unwrap();
    let mut previous = Vec::<String>::new();
    for (id, kind) in [
        ("selected", "test"),
        ("implementation", "implementation"),
        ("audit", "security-audit"),
        ("review", "compliance-review"),
    ] {
        queue.tasks.push(serde_json::from_value(serde_json::json!({
            "id":id, "kind":kind, "title":format!("title {id}"),
            "description":format!("description {id}"),
            "context":if id == "selected" { "exact selected context".into() } else { "unrelated history ".repeat(200).trim().to_owned() },
            "purpose":"fixture purpose", "expected_outcome":"fixture result",
            "requirements":["REQUIREMENTS.md#REQ-FIXTURE", "ROOT_CONTRACT.md#Root-rules"], "depends_on":previous,
            "status":"pending",
            "timestamps":{"created_at":"2026-01-01T00:00:00Z","updated_at":"2026-01-01T00:00:00Z","completed_at":null},
            "blocked_reason":null
        })).unwrap());
        previous = vec![id.to_owned()];
    }
    let contents = crate::task_queue::serialize(&queue).unwrap();
    fs::write(dir.path().join("TODOS.yaml"), &contents).unwrap();
    let mut request = tests::test_execution_request(dir.path());
    fs::write(
        dir.path().join("REQUIREMENTS.md"),
        format!(
            "## REQ-FIXTURE\n\nThe linked clause.\n\n## Unrelated\n{}",
            "large unrelated intent\n".repeat(10_000)
        ),
    )
    .unwrap();
    fs::write(dir.path().join("IMPL.md"), "# Past observations\n").unwrap();
    let root_contract = dir.path().join("ROOT_CONTRACT.md");
    fs::write(&root_contract, "# Project\n\n## Root rules\n\nRoot text.\n").unwrap();
    let root_alias = "/workspace/context/ROOT_CONTRACT.md";
    let mounts = [sandbox::ReadOnlyMount::file(root_contract, root_alias)];
    let selected = [
        PathBuf::from("/workspace/component/TODOS.yaml"),
        PathBuf::from("/workspace/component/REQUIREMENTS.md"),
        PathBuf::from("/workspace/component/IMPL.md"),
        PathBuf::from(root_alias),
    ];
    request.context_paths = &selected;
    request.read_only_mounts = &mounts;
    request.task_id = "selected";
    let prepared = context::system_context(&request, "private model preference").unwrap();
    let system = &prepared.system;
    assert!(system.contains("TASK_BRIEF.json") && system.contains("MODEL_GUIDANCE.txt"));
    assert!(system.contains("path` and line"));
    assert!(system.contains("`report_result` alone with a file changed"));
    assert!(system.contains("`request_information` alone"));
    for unrelated in [
        "grep",
        "KVIST_TASK_BLOCKED:",
        "white-box",
        "black-box",
        "IMPL.md",
    ] {
        assert!(!system.contains(unrelated), "{system}");
    }
    assert!(prepared.documents.contains_key("IMPL.md"));
    assert!(!system.contains("exact selected context"));
    assert!(!system.contains("private model preference"));
    assert!(!system.contains("The linked clause"));
    let brief = &prepared.documents["TASK_BRIEF.json"];
    assert!(brief.contains("exact selected context"));
    assert!(brief.contains("REQUIREMENTS.md#REQ-FIXTURE"));
    assert!(!brief.contains("The linked clause"));
    let definition: serde_json::Value = serde_json::from_str(brief).unwrap();
    assert_eq!(
        definition["reference_lines"],
        serde_json::json!([
            {"reference":"REQUIREMENTS.md#REQ-FIXTURE","path":"REQUIREMENTS.md","line":1},
            {"reference":"ROOT_CONTRACT.md#Root-rules","path":root_alias,"line":3}
        ])
    );
    assert!(!system.contains("large unrelated intent"));
    assert!(!system.contains("unrelated history"));
    assert!(!system.contains("requirements_revision"));
    assert!(!system.contains("timestamps"));
    assert!(system.len() < 2048, "{} bytes", system.len());
    fs::write(
        dir.path().join("REQUIREMENTS.md"),
        "## REQ-FIXTURE\n\nThis clause is the entire file.\n",
    )
    .unwrap();
    let system = context::system_context(&request, "").unwrap().system;
    assert!(system.contains("REQUIREMENTS.md"));
    assert!(!system.contains("This clause is the entire file"));
    request.task_id = "absent";
    assert!(context::system_context(&request, "").is_err());
    request.task_id = "selected";
    fs::write(
        dir.path().join("TODOS.yaml"),
        contents.replace("schema_version: 1", "schema_version: 99"),
    )
    .unwrap();
    assert!(context::system_context(&request, "").is_err());
}

#[test]
fn selected_context_rejects_an_oversize_escaped_task_without_truncating_it() {
    let dir = tempfile::tempdir().unwrap();
    let mut request = tests::test_execution_request(dir.path());
    let previously_rejected = "\"".repeat(5000);
    request.prompt = &previously_rejected;
    assert!(context::system_context(&request, "").is_ok());
    let escaped = "\"".repeat(context::MAX_INITIAL_MESSAGE_BYTES / 2 + 1);
    request.prompt = &escaped;
    let error = context::system_context(&request, "")
        .err()
        .expect("reject oversize escaped prompt");
    assert!(error.to_string().contains("256 KiB"), "{error}");
}

#[test]
fn selected_contract_snapshot_only_resolves_exact_read_aliases() {
    let dir = tempfile::tempdir().unwrap();
    let mut request = tests::test_execution_request(dir.path());
    let approved = "/workspace/context/ROOT_CONTRACT.md";
    let unselected = "/workspace/context/PARENT_CONTRACT.md";
    let root = dir.path().join("root-contract.md");
    fs::write(&root, "# Root\nGoverning detail\n").unwrap();
    let mounts = [sandbox::ReadOnlyMount::file(root.clone(), approved)];
    let selected = [PathBuf::from(approved)];
    request.context_paths = &selected;
    request.read_only_mounts = &mounts;
    let prepared = context::system_context(&request, "").unwrap();
    assert!(prepared.system.contains(approved));
    assert!(!prepared.system.contains("Governing detail"));
    fs::write(&root, "changed after selection").unwrap();
    let mut turn = effect_turn();
    turn.tool_intents = [
        ("read_file", approved),
        ("read_file", unselected),
        (
            "read_file",
            "/workspace/context/../context/ROOT_CONTRACT.md",
        ),
        ("list_files", approved),
    ]
    .into_iter()
    .enumerate()
    .map(|(index, (name, path))| sav::ToolIntent {
        id: format!("context-{index}"),
        provider_id: None,
        name: name.into(),
        arguments: serde_json::json!({"path":path}),
    })
    .collect();
    let plan = authoring::authorize_turn_with_context(
        request.target_dir,
        &turn,
        &BrokerPolicy::default(),
        &prepared.documents,
        &Default::default(),
    );
    assert_eq!(plan.dropped.len(), 1);
    assert_eq!(plan.dropped[0].call_id, "context-2");
    assert_eq!(plan.reads.len(), 3);
    assert!(plan.reads[0].content.contains("Governing detail"));
    assert!(!plan.reads[0].content.contains("changed after selection"));
    for read in &plan.reads[1..] {
        assert_eq!(read.outcome, ReadOutcome::ArgumentRevision);
        assert!(!read.content.contains("Governing detail"));
    }
}

fn effect_turn() -> ModelTurn {
    ModelTurn {
        text: "apply two writes".into(),
        reasoning: None,
        tool_intents: (1..=2)
            .map(|index| sav::ToolIntent {
                id: format!("private-value-call-{index}"),
                provider_id: None,
                name: "write_file".into(),
                arguments: serde_json::json!({
                    "destination":format!("src/private-value-{index}.rs"),"content":"fn fixture() {}"
                }),
            })
            .collect(),
        finish_reason: sav::FinishReason::ToolCalls,
        provider: LocalModelProvider::Ollama,
        model: "fixture".into(),
        response_id: None,
        provider_request_id: None,
        timings: None,
        usage: Some(sav::ModelUsage {
            input_tokens: 11,
            output_tokens: 7,
            total_tokens: 18,
        }),
    }
}

fn effect_result(cancelled: bool) -> sandbox::ExecutionResult {
    sandbox::ExecutionResult {
        output: std::process::Output {
            status: std::process::ExitStatus::from_raw(0),
            stdout: vec![],
            stderr: vec![],
        },
        timed_out: false,
        output_limit_exceeded: false,
        cancelled,
    }
}

#[test]
fn phase3_terminal_dispatch_failure_precedes_loop_protection() {
    let dir = tempfile::tempdir_in(".").expect("workspace");
    let root = dir.path().canonicalize().expect("absolute workspace");
    fs::create_dir(root.join("src")).expect("source");
    ensure_logs_directory(&root).expect("state");
    let request = tests::test_execution_request(&root);
    let live = LiveRun::create(
        &root.join("events.jsonl"),
        "effects",
        "fixture",
        "fixture",
        &[],
    )
    .expect("live");
    let controls = sav::runtime::ControlMailbox::default();
    controls.begin_run().expect("begin");
    let token = CancellationToken::new();
    let steering = RunControls {
        mailbox: &controls,
        cancellation: &token,
        live: &live,
        redactions: &[],
    };
    let mut turn = effect_turn();
    turn.tool_intents[1].arguments = turn.tool_intents[0].arguments.clone();
    let plan = authoring::authorize_turn(&root, &turn, &BrokerPolicy::default());
    let mut tracker = sav::loop_detection::ToolLoopTracker::default();
    let mut records = Vec::new();
    let mut dispatched = 0;
    let report = apply_authoring_effects_with(
        &request,
        request.target_dir,
        &BrokerPolicy::default(),
        &plan,
        &turn,
        "failed-effects",
        &live,
        &steering,
        &mut records,
        Some(&mut tracker),
        None,
        |_| {
            dispatched += 1;
            let mut result = effect_result(false);
            result.output.status = std::process::ExitStatus::from_raw(1 << 8);
            result.output.stderr = b"original terminal dispatcher failure".to_vec();
            Ok(result)
        },
    )
    .expect("record completed failure");
    assert!(
        report.is_none(),
        "loop protection overrode the hard failure"
    );
    assert_eq!(dispatched, 1, "later effects followed a terminal failure");
    assert_eq!(records.len(), 1);
    assert!(!records[0].applied);
    assert!(records[0].uncertain);
    assert!(
        records[0]
            .detail
            .contains("original terminal dispatcher failure")
    );
    assert_eq!(
        fs::read_dir(root.join(".kvist/authoring"))
            .expect("staging")
            .count(),
        0
    );
}

fn edit_batch_turn() -> ModelTurn {
    ModelTurn {
        text: "apply an edit batch".into(),
        reasoning: None,
        tool_intents: [
            sav::ToolIntent {
                id: "edit-first".into(),
                provider_id: None,
                name: "edit_file".into(),
                arguments: serde_json::json!({
                    "destination": "src/batch.txt",
                    "replace": "alpha",
                    "content": "beta"
                }),
            },
            sav::ToolIntent {
                id: "edit-second".into(),
                provider_id: None,
                name: "edit_file".into(),
                arguments: serde_json::json!({
                    "destination": "src/batch.txt",
                    "replace": "omega",
                    "content": "end"
                }),
            },
        ]
        .into_iter()
        .collect(),
        finish_reason: sav::FinishReason::ToolCalls,
        provider: LocalModelProvider::Ollama,
        model: "fixture".into(),
        response_id: None,
        provider_request_id: None,
        timings: None,
        usage: Some(sav::ModelUsage {
            input_tokens: 11,
            output_tokens: 7,
            total_tokens: 18,
        }),
    }
}

#[test]
fn edit_batch_records_one_result_per_participating_call() {
    let dir = tempfile::tempdir_in(".").expect("workspace");
    let root = dir.path().canonicalize().expect("absolute workspace");
    fs::create_dir(root.join("src")).expect("source");
    ensure_logs_directory(&root).expect("state");
    fs::write(root.join("src/batch.txt"), "alpha\nmid\nomega\n").expect("fixture");
    let request = tests::test_execution_request(&root);
    let live = LiveRun::create(
        &root.join("events.jsonl"),
        "edit-batch",
        "fixture",
        "fixture",
        &[],
    )
    .expect("live");
    let controls = sav::runtime::ControlMailbox::default();
    controls.begin_run().expect("begin");
    let token = CancellationToken::new();
    let steering = RunControls {
        mailbox: &controls,
        cancellation: &token,
        live: &live,
        redactions: &[],
    };
    let turn = edit_batch_turn();
    let plan = authoring::authorize_turn(&root, &turn, &BrokerPolicy::default());
    assert_eq!(
        plan.effects.len(),
        1,
        "two edits must compose into one batch"
    );
    assert!(plan.dropped.is_empty());
    let mut tracker = sav::loop_detection::ToolLoopTracker::default();
    let mut records = Vec::new();
    let mut dispatched = 0;
    let report = apply_authoring_effects_with(
        &request,
        request.target_dir,
        &BrokerPolicy::default(),
        &plan,
        &turn,
        "edit-batch",
        &live,
        &steering,
        &mut records,
        Some(&mut tracker),
        None,
        |staged| {
            dispatched += 1;
            let ack = authoring::apply::apply_intent(&root, staged)?;
            let mut result = effect_result(false);
            result.output.stdout = ack.into_bytes();
            Ok(result)
        },
    )
    .expect("record batch outcome");
    assert!(report.is_none(), "no loop report for a clean batch");
    assert_eq!(dispatched, 1, "one dispatch for the composed batch");
    assert_eq!(records.len(), 2, "one result per participating model call");
    assert_eq!(records[0].call_id, "edit-first");
    assert_eq!(records[1].call_id, "edit-second");
    for record in &records {
        assert!(record.applied, "batch applied: {}", record.detail);
        assert!(!record.uncertain);
        assert!(record.changed);
        assert_eq!(
            record
                .revisions
                .as_ref()
                .map(|(b, a)| (b.is_some(), a.len())),
            Some((true, 64))
        );
    }
    assert_eq!(
        records[0].revisions, records[1].revisions,
        "every participating call reports the same batch revision"
    );
    assert_eq!(
        fs::read_to_string(root.join("src/batch.txt")).expect("edited"),
        "beta\nmid\nend\n",
        "the composed batch must commit ordered dependent edits once"
    );
    assert_eq!(
        fs::read_dir(root.join(".kvist/authoring"))
            .expect("staging")
            .count(),
        0
    );
}

#[test]
fn edit_batch_stale_revision_records_a_confirmed_no_write_for_every_call() {
    let dir = tempfile::tempdir_in(".").expect("workspace");
    let root = dir.path().canonicalize().expect("absolute workspace");
    fs::create_dir(root.join("src")).expect("source");
    ensure_logs_directory(&root).expect("state");
    fs::write(root.join("src/batch.txt"), "alpha\nmid\nomega\n").expect("fixture");
    let request = tests::test_execution_request(&root);
    let live = LiveRun::create(
        &root.join("events.jsonl"),
        "edit-batch-stale",
        "fixture",
        "fixture",
        &[],
    )
    .expect("live");
    let controls = sav::runtime::ControlMailbox::default();
    controls.begin_run().expect("begin");
    let token = CancellationToken::new();
    let steering = RunControls {
        mailbox: &controls,
        cancellation: &token,
        live: &live,
        redactions: &[],
    };
    let turn = edit_batch_turn();
    let plan = authoring::authorize_turn(&root, &turn, &BrokerPolicy::default());
    assert_eq!(plan.effects.len(), 1);
    let mut tracker = sav::loop_detection::ToolLoopTracker::default();
    let mut records = Vec::new();
    let report = apply_authoring_effects_with(
        &request,
        request.target_dir,
        &BrokerPolicy::default(),
        &plan,
        &turn,
        "edit-batch-stale",
        &live,
        &steering,
        &mut records,
        Some(&mut tracker),
        None,
        |staged| {
            fs::write(root.join("src/batch.txt"), "drifted\n").expect("drift after authorization");
            let ack = authoring::apply::apply_intent(&root, staged)?;
            let mut result = effect_result(false);
            result.output.stdout = ack.into_bytes();
            Ok(result)
        },
    )
    .expect("record confirmed rejection");
    assert!(
        report.is_none(),
        "a confirmed no-write rejection is not a loop"
    );
    assert_eq!(records.len(), 2, "every participating call gets a result");
    assert_eq!(records[0].call_id, "edit-first");
    assert_eq!(records[1].call_id, "edit-second");
    for record in &records {
        assert!(
            !record.applied,
            "stale batch wrote nothing: {}",
            record.detail
        );
        assert!(!record.uncertain, "a confirmed rejection is not uncertain");
        assert!(!record.changed);
        assert!(
            record.detail.contains("changed after authorization"),
            "rejection must steer: {}",
            record.detail
        );
        assert!(
            record
                .detail
                .contains("None of the edits in this batch were written")
        );
    }
    assert_eq!(
        fs::read_to_string(root.join("src/batch.txt")).expect("unchanged"),
        "drifted\n",
        "the drifted revision must not be overwritten"
    );
    assert_eq!(
        fs::read_dir(root.join(".kvist/authoring"))
            .expect("staging")
            .count(),
        0
    );
}

#[test]
fn edit_batch_uncertain_dispatch_retains_the_recovery_fence_for_every_call() {
    let dir = tempfile::tempdir_in(".").expect("workspace");
    let root = dir.path().canonicalize().expect("absolute workspace");
    fs::create_dir(root.join("src")).expect("source");
    ensure_logs_directory(&root).expect("state");
    fs::write(root.join("src/batch.txt"), "alpha\nmid\nomega\n").expect("fixture");
    let request = tests::test_execution_request(&root);
    let live = LiveRun::create(
        &root.join("events.jsonl"),
        "edit-batch-uncertain",
        "fixture",
        "fixture",
        &[],
    )
    .expect("live");
    let controls = sav::runtime::ControlMailbox::default();
    controls.begin_run().expect("begin");
    let token = CancellationToken::new();
    let steering = RunControls {
        mailbox: &controls,
        cancellation: &token,
        live: &live,
        redactions: &[],
    };
    let turn = edit_batch_turn();
    let plan = authoring::authorize_turn(&root, &turn, &BrokerPolicy::default());
    assert_eq!(plan.effects.len(), 1);
    let mut tracker = sav::loop_detection::ToolLoopTracker::default();
    let mut records = Vec::new();
    let report = apply_authoring_effects_with(
        &request,
        request.target_dir,
        &BrokerPolicy::default(),
        &plan,
        &turn,
        "edit-batch-uncertain",
        &live,
        &steering,
        &mut records,
        Some(&mut tracker),
        None,
        |_| {
            // The applier ran but its acknowledgment never reached the host:
            // the write outcome is uncertain and must not be replayed.
            let mut result = effect_result(false);
            result.output.stdout = vec![];
            Ok(result)
        },
    )
    .expect("record uncertain batch outcome");
    assert!(report.is_none(), "an uncertain batch is not a loop");
    assert_eq!(records.len(), 2, "every participating call gets a result");
    assert_eq!(records[0].call_id, "edit-first");
    assert_eq!(records[1].call_id, "edit-second");
    for record in &records {
        assert!(!record.applied);
        assert!(
            record.uncertain,
            "a missing acknowledgment leaves the write uncertain: {}",
            record.detail
        );
        assert!(!record.changed);
        assert!(
            record.detail.contains("may have mutated"),
            "uncertain dispatch keeps the fence: {}",
            record.detail
        );
        assert!(
            record.detail.contains("do not replay"),
            "uncertain dispatch forbids replay: {}",
            record.detail
        );
    }
    assert_eq!(
        fs::read_to_string(root.join("src/batch.txt")).expect("unchanged"),
        "alpha\nmid\nomega\n",
        "the host must not re-stage or rewrite after an uncertain batch"
    );
    assert_eq!(
        fs::read_dir(root.join(".kvist/authoring"))
            .expect("staging")
            .count(),
        0
    );
}

#[test]
fn partial_effects_and_usage_survive_cancellation_and_later_dispatch_failure() {
    for interruption in [
        "between-effects",
        "second-dispatch-error",
        "second-projection-refusal",
        "first-request-rejection",
        "second-request-rejection",
        "cancelled-dispatch",
    ] {
        let dir = tempfile::tempdir_in(".").expect("workspace");
        let root = dir.path().canonicalize().expect("absolute workspace");
        fs::create_dir(root.join("src")).expect("source directory");
        ensure_logs_directory(&root).expect("state");
        fs::create_dir(root.join(".kvist/runs")).expect("runs");
        let request = tests::test_execution_request(&root);
        let live = LiveRun::create(
            &root.join("events.jsonl"),
            "effects",
            "fixture",
            "fixture",
            &[],
        )
        .expect("live");
        let controls = sav::runtime::ControlMailbox::default();
        controls.begin_run().expect("begin");
        let token = CancellationToken::new();
        let steering = RunControls {
            mailbox: &controls,
            cancellation: &token,
            live: &live,
            redactions: &[],
        };
        let turn = effect_turn();
        let plan = authoring::authorize_turn(&root, &turn, &BrokerPolicy::default());
        assert_eq!(plan.effects.len(), 2);
        let mut retained = RunTurn {
            turn,
            reads: vec![],
            effects: vec![],
            drops: vec![],
            surfaced_decisions: vec![],
            accepted_requests: vec![],
            result_report: None,
        };
        let mut calls = 0;
        let error = apply_authoring_effects_with(
            &request,
            request.target_dir,
            &BrokerPolicy::default(),
            &plan,
            &retained.turn,
            "effects",
            &live,
            &steering,
            &mut retained.effects,
            None,
            None,
            |staged| {
                calls += 1;
                if interruption == "between-effects" {
                    token.cancel();
                }
                if calls == 2 && interruption == "second-dispatch-error" {
                    return Err(KvistError::AuthoringEffectFailed {
                        call_id: "second".into(),
                        reason: "injected dispatch failure".into(),
                    });
                }
                if calls == 2 && interruption == "second-projection-refusal" {
                    return Err(KvistError::AuthoringCargoContextUnavailable {
                        component: root.clone(),
                        workspace: root.clone(),
                        source: Box::new(KvistError::SandboxUnavailable {
                            runner: "fixture".into(),
                            reason: "source entry is a Unix socket".into(),
                        }),
                    });
                }
                if (calls == 1 && interruption == "first-request-rejection")
                    || (calls == 2 && interruption == "second-request-rejection")
                {
                    return Err(KvistError::AuthoringSandboxRequestRejected {
                        component: root.clone(),
                        source: galla::validation::ProtocolError::Invalid {
                            detail: "grant destination is reserved".into(),
                        },
                    });
                }
                let mut result = effect_result(interruption == "cancelled-dispatch" && calls == 2);
                if !result.cancelled {
                    result.output.stdout =
                        authoring::apply::apply_intent(&root, staged)?.into_bytes();
                }
                Ok(result)
            },
        )
        .expect_err("must preserve explicit interruption");
        let first_rejected = interruption == "first-request-rejection";
        let uncertain_dispatch =
            matches!(interruption, "second-dispatch-error" | "cancelled-dispatch");
        assert_eq!(retained.effects[0].applied, !first_rejected);
        assert!(!retained.effects[0].uncertain);
        assert_eq!(
            root.join("src/private-value-1.rs").exists(),
            !first_rejected
        );
        assert!(!root.join("src/private-value-2.rs").exists());
        assert_eq!(
            calls,
            if interruption == "between-effects" || first_rejected {
                1
            } else {
                2
            }
        );
        if calls == 2 {
            assert_eq!(retained.effects[1].uncertain, uncertain_dispatch);
            assert!(!retained.effects[1].applied);
        }
        assert_eq!(
            fs::read_dir(root.join(".kvist/authoring"))
                .expect("staging")
                .count(),
            0
        );

        let mut profile = tests::test_profile("");
        profile.max_output_bytes = 8192;
        let log = root.join("outcome.log");
        let mut file = fs::File::create(&log).expect("log");
        let redactions = vec!["private-value".into(), "write_file".into()];
        let mut tokens = TokenBudget::new(None);
        tokens.finish(0, retained.turn.usage);
        let mut history =
            RunHistory::start(&request, "effects", &redactions, profile.max_output_bytes)
                .expect("history");
        history.record(&retained).expect("retain turn");
        let result = history
            .finish(
                &log,
                &mut file,
                Some(&TurnFailure::from_kvist_error(&error)),
                &tokens,
            )
            .expect("retain evidence");
        assert!(!result.success);
        assert_eq!(result.tokens_input, Some(11));
        assert_eq!(result.tokens_output, Some(7));
        let text = fs::read_to_string(log).expect("log");
        assert_eq!(text.contains("applied [REDACTED]"), !first_rejected);
        assert!(!text.contains("private-value"));
        let trajectory = root.join(".kvist/runs/effects.trajectory.jsonl");
        let raw = fs::read_to_string(&trajectory).expect("trajectory");
        assert!(!raw.contains("private-value"));
        assert!(!raw.contains("write_file"));
        let replay = sav::replay_trajectory(&trajectory, None).expect("replay");
        assert_eq!(replay.tool_calls_count, calls);
        let dispatches: Vec<_> = replay
            .events
            .iter()
            .filter_map(|event| match event {
                sav::TrajectoryEvent::ToolDispatch { call_id, tool, .. } => Some((call_id, tool)),
                _ => None,
            })
            .collect();
        let results: Vec<_> = replay
            .events
            .iter()
            .filter_map(|event| match event {
                sav::TrajectoryEvent::ToolResult { call_id, tool, .. } => Some((call_id, tool)),
                _ => None,
            })
            .collect();
        assert_eq!(
            dispatches, results,
            "diagnostic identities must map consistently"
        );
        assert_eq!(replay.final_success, Some(false));
        let mutations = replay
            .events
            .iter()
            .filter(|event| {
                matches!(
                    event,
                    sav::TrajectoryEvent::ToolResult {
                        state_mutated: true,
                        ..
                    }
                )
            })
            .count();
        assert_eq!(
            mutations,
            usize::from(!first_rejected) + usize::from(uncertain_dispatch)
        );
        assert_eq!(raw.contains("may have mutated"), uncertain_dispatch);
    }
}

#[test]
fn gateway_probe_observes_precancelled_tokens_without_connecting() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("listener");
    listener.set_nonblocking(true).expect("nonblocking");
    let token = CancellationToken::new();
    token.cancel();
    let endpoint = format!("http://{}", listener.local_addr().expect("address"));
    assert!(matches!(
        probe_gateway_reachable(&endpoint, &TurnBudget::new(Duration::from_secs(10)), &token),
        Err(KvistError::Sav(ModelError::ModelTransportCancelled))
    ));
    assert_eq!(
        listener.accept().expect_err("no connection").kind(),
        io::ErrorKind::WouldBlock
    );
}

#[test]
fn outcome_reports_known_cumulative_usage_without_treating_missing_reports_as_zero() {
    let dir = tempfile::tempdir_in(".").expect("workspace");
    let root = dir.path().canonicalize().expect("absolute workspace");
    fs::create_dir_all(root.join(".kvist/runs")).expect("runs");
    let mut turns = Vec::new();
    let mut tokens = TokenBudget::new(None);
    for usage in [
        Some(sav::ModelUsage {
            input_tokens: 11,
            output_tokens: 7,
            total_tokens: 18,
        }),
        None,
        Some(sav::ModelUsage {
            input_tokens: 0,
            output_tokens: 0,
            total_tokens: 0,
        }),
        Some(sav::ModelUsage {
            input_tokens: 13,
            output_tokens: 5,
            total_tokens: 18,
        }),
    ] {
        tokens.finish(0, usage);
        let mut turn = effect_turn();
        turn.usage = usage;
        turn.tool_intents.clear();
        turn.finish_reason = sav::FinishReason::Stop;
        turns.push(RunTurn {
            turn,
            reads: vec![],
            effects: vec![],
            drops: vec![],
            surfaced_decisions: vec![],
            accepted_requests: vec![],
            result_report: None,
        });
    }
    let mut profile = tests::test_profile("");
    profile.max_output_bytes = 8192;
    let request = tests::test_execution_request(&root);
    let path = root.join("usage.log");
    let mut log = fs::File::create(&path).expect("log");
    tokens.uncertain_attempts = 2;
    let mut history =
        RunHistory::start(&request, "usage", &[], profile.max_output_bytes).expect("history");
    for turn in &turns {
        history.record(turn).expect("retain turn");
    }
    let result = history
        .finish(&path, &mut log, None, &tokens)
        .expect("recorded");
    assert_eq!(result.tokens_input, Some(24));
    assert_eq!(result.tokens_output, Some(12));
    let text = fs::read_to_string(path).expect("text");
    assert!(text.contains("reported turns=3, unavailable turns=1"));
    assert!(text.contains("unknown attempts=2"));
    let replay = sav::replay_trajectory(&root.join(".kvist/runs/usage.trajectory.jsonl"), None)
        .expect("trajectory");
    assert!(replay.events.iter().any(|event| matches!(
        event,
        sav::TrajectoryEvent::PromptEval {
            turn: 2,
            new_tokens: None,
            ..
        }
    )));
    assert!(replay.events.iter().any(|event| matches!(
        event,
        sav::TrajectoryEvent::PromptEval {
            turn: 3,
            new_tokens: Some(0),
            ..
        }
    )));
    assert!(replay.events.iter().any(|event| matches!(
        event,
        sav::TrajectoryEvent::SessionFinish {
            total_tokens: 36,
            ..
        }
    )));
}

#[test]
fn provider_call_ids_cannot_select_evidence_filenames_or_escape_their_directory() {
    let dir = tempfile::tempdir_in(".").expect("workspace");
    let root = dir.path().canonicalize().expect("absolute workspace");
    for call_id in [
        "../escape".to_owned(),
        root.join("absolute").display().to_string(),
        "line\nbreak/é".into(),
    ] {
        let decision = ProposedDecision {
            call_id: call_id.clone(),
            summary: "decision".into(),
            why: "reason".into(),
            patch: None,
        };
        let dependency = DependencyRequest {
            call_id: call_id.clone(),
            name: "fixture".into(),
            origin: "https://example.invalid".into(),
            reason: None,
        };
        let proposal =
            record_decision_evidence(&root, &decision, &[], "fixture:0:0").expect("safe proposal");
        let request = record_dependency_evidence(&root, &dependency, &[]).expect("safe dependency");
        assert_eq!(
            proposal.parent(),
            Some(root.join(".kvist/authoring/proposals").as_path())
        );
        assert_eq!(
            request.parent(),
            Some(root.join(".kvist/authoring/dependencies").as_path())
        );
        for path in [proposal, request] {
            let name = path.file_name().expect("name").to_str().expect("UTF-8");
            assert_eq!(name.len(), 69, "SHA-256 hex plus .json");
            assert!(name[..64].bytes().all(|byte| byte.is_ascii_hexdigit()));
            let stored: serde_json::Value =
                serde_json::from_str(&fs::read_to_string(path).expect("payload")).expect("JSON");
            assert_eq!(
                stored["call_id"], call_id,
                "payload identity remains operationally unchanged"
            );
        }
    }
    assert!(!root.join(".kvist/authoring/escape.json").exists());
    assert!(!root.join("absolute.json").exists());
}
