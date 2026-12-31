use super::*;

#[test]
fn printed_decision_component_words_are_unambiguous_paths() {
    for name in [
        "show", "options", "discuss", "plan", "apply", "actions", "do", "help", "-child",
    ] {
        let (value, rest) = sav::split_raw_command(&component_argument(Path::new(name))).unwrap();
        assert_eq!(value, format!("./{name}"));
        assert!(rest.is_empty());
    }
    assert_eq!(
        sav::split_raw_command(&component_argument(Path::new("maerg")))
            .unwrap()
            .0,
        "maerg"
    );
}

#[test]
fn catalogs_support_more_than_three_choices_and_reject_ambiguous_ids() {
    let mut catalog = Alternatives {
        summary: "Choose an investigated approach.".into(),
        options: (0..8)
            .map(|id| Alternative {
                id: format!("option-{id}"),
                title: "Approach".into(),
                consequences: "Preserve guarantees; schedule verification.".into(),
                recommendation: "Advisory; compare evidence.".into(),
            })
            .collect(),
    };
    assert!(validate_alternatives(&catalog).is_ok());
    catalog.options[1].id = catalog.options[0].id.clone();
    assert!(validate_alternatives(&catalog).is_err());
    catalog.options[1].id = "../uncontrolled".into();
    assert!(validate_alternatives(&catalog).is_err());
}

#[test]
fn manual_drafts_cannot_mint_queue_lifecycle_fields() {
    assert!(strict_parse::<Draft>(r#"{"schema_version":1,"rationale":"retry","documents":{},"tasks":[],"disposition":"resolve","status":"completed"}"#).is_err());
    assert!(strict_parse::<TaskDefinition>(r#"{"id":"task","title":"title","description":"description","context":"context","purpose":"purpose","expected_outcome":"outcome","kind":"test","depends_on":[],"requirements":[],"timestamps":{}}"#).is_err());
    assert!(strict_parse::<Draft>(r#"{"schema_version":1,"rationale":"retry","documents":{},"tasks":[],"disposition":"cancelled"}"#).is_err());
    assert!(strict_parse::<Draft>(r#"{"schema_version":1,"rationale":"retry","documents":{},"tasks":[],"disposition":"resolve"}"#).is_ok());
}

#[test]
fn concurrent_support_does_not_drop_history_or_change_controlled_files() {
    let temporary = tempfile::tempdir().unwrap();
    let component = temporary.path().join("component");
    fs::create_dir(&component).unwrap();
    let queue = component.join("TODOS.yaml");
    fs::write(&queue, "unchanged controlled queue").unwrap();
    let context = TaskContext {
        project_dir: temporary.path().to_path_buf(),
        component_path: PathBuf::from("component"),
        component_dir: component.clone(),
    };
    let conversation = Conversation {
        schema_version: 1,
        capture: "frozen".into(),
        task_id: "paused".into(),
        exchanges: vec![Exchange {
            question: "Why?".into(),
            answer: "Advisory reason.".into(),
        }],
    };
    save_support(
        &context,
        "discussion",
        &conversation,
        "# Discussion",
        None,
        || Ok(()),
    )
    .unwrap();
    assert!(
        save_support(
            &context,
            "discussion",
            &conversation,
            "# Stale answer",
            None,
            || Ok(())
        )
        .is_err()
    );
    assert_eq!(
        fs::read_to_string(component.join(DIRECTORY).join("discussion.md")).unwrap(),
        "# Discussion"
    );
    assert_eq!(
        fs::read_to_string(queue).unwrap(),
        "unchanged controlled queue"
    );
}

#[test]
fn bounded_decision_input_rejects_links_and_invalid_utf8() {
    let temporary = tempfile::tempdir().unwrap();
    let path = temporary.path().join("draft.json");
    fs::write(&path, [0xff]).unwrap();
    assert!(bounded_read(&path).is_err());
    fs::write(&path, "{}").unwrap();
    let linked = temporary.path().join("linked");
    fs::hard_link(&path, &linked).unwrap();
    assert!(bounded_read(&linked).is_err());
    #[cfg(unix)]
    {
        let symlink = temporary.path().join("symlink");
        std::os::unix::fs::symlink(&path, &symlink).unwrap();
        assert!(bounded_read(&symlink).is_err());
    }
}

fn paused_task(reason: Option<&str>) -> Task {
    let mut task: Task = serde_yaml::from_str(
        "id: t\ntitle: Choose a direction\ndescription: Pick the revised scope. More detail follows here.\ncontext: c\npurpose: p\nexpected_outcome: o\nkind: implementation\nstatus: awaiting-decision\ndepends_on: []\nrequirements: []\ntimestamps:\n  created_at: '2026-01-01T00:00:00Z'\n  updated_at: '2026-01-01T00:00:00Z'\n  completed_at: null\nblocked_reason: null\n",
    )
    .unwrap();
    task.blocked_reason = reason.map(str::to_owned);
    task
}

#[test]
fn decision_overview_is_short_and_assesses_worthiness() {
    let task = paused_task(Some(
        "The agent proposed a manifest change that conflicts with the host registration. Human-readable summary: needs a ruling.",
    ));
    let overview = decision_overview(&task, true, None);
    assert_eq!(overview["about"], "Pick the revised scope");
    assert_eq!(
        overview["why_paused"],
        "The agent proposed a manifest change that conflicts with the host registration"
    );
    assert_eq!(overview["worth_user_attention"], true);
    // No options yet: not worth deciding until options exist.
    let overview = decision_overview(&task, false, None);
    assert_eq!(overview["worth_user_attention"], false);
    // No reason recorded: dismiss rather than decide blind.
    let overview = decision_overview(&paused_task(None), true, None);
    assert_eq!(overview["worth_user_attention"], false);
    assert_eq!(overview["options_generated"], true);
    let summary = decision_summary(
        Path::new("maerg"),
        &task,
        &decision_overview(&task, true, None),
    );
    assert!(summary.contains("Worth attention: yes"), "{summary}");
    assert!(summary.contains("decide:"), "{summary}");
    let summary = decision_summary(
        Path::new("maerg"),
        &paused_task(None),
        &decision_overview(&paused_task(None), true, None),
    );
    assert!(summary.contains("dismiss:"), "{summary}");
    // A stored architect assessment is authoritative over the
    // provisional facts: a `human` verdict needs a ruling even
    // with no options yet, and a `remediable` verdict flags a
    // still-paused task for dismissal.
    let human = Assessment {
        schema_version: 1,
        capture: "decision-x".into(),
        task_id: "t".into(),
        verdict: AssessmentVerdict::Human,
        reason: "A real tradeoff only the human can settle.".into(),
        guidance: String::new(),
        applied: false,
        authentication_tag: String::new(),
    };
    let overview = decision_overview(&task, false, Some(&human));
    assert_eq!(overview["worth_user_attention"], true);
    assert_eq!(overview["assessment"]["verdict"], "human");
    let mut remediable = human.clone();
    remediable.verdict = AssessmentVerdict::Remediable;
    remediable.guidance = "Proceed with the registered path.".into();
    let overview = decision_overview(&task, true, Some(&remediable));
    assert_eq!(overview["worth_user_attention"], false);
}

#[test]
fn assessment_tag_binds_the_verdict_and_applied_flag() {
    let mut assessment = Assessment {
        schema_version: 1,
        capture: "decision-x".into(),
        task_id: "t".into(),
        verdict: AssessmentVerdict::Remediable,
        reason: "Intent settles the direction.".into(),
        guidance: "Proceed.".into(),
        applied: false,
        authentication_tag: String::new(),
    };
    let tag = assessment_tag(&assessment, b"secret");
    assessment.applied = true;
    assert_ne!(tag, assessment_tag(&assessment, b"secret"));
    assert_ne!(tag, assessment_tag(&assessment, b"other"));
}

#[test]
fn first_sentence_caps_long_reasons() {
    let long = format!("{} tail.", "word ".repeat(80));
    let sentence = first_sentence(&long);
    assert!(sentence.chars().count() <= 200, "{sentence}");
    assert!(sentence.ends_with('…'), "{sentence}");
    assert_eq!(first_sentence(""), "");
    assert_eq!(first_sentence("One sentence."), "One sentence.");
    assert_eq!(first_sentence("First. Second."), "First");
}

#[test]
fn shell_token_emits_whitespace_free_names_unquoted_and_quotes_unsafe_values() {
    // Whitespace-free names are emitted unquoted, so quoting is unnecessary.
    assert_eq!(shell_token("galla"), "galla");
    assert_eq!(
        shell_token("enable-native-e2e-security-audit"),
        "enable-native-e2e-security-audit"
    );
    assert_eq!(shell_token("./galla"), "./galla");
    // Unsafe values (whitespace, metacharacters, dash-prefixed) stay quoted.
    assert_eq!(shell_token("-child's name"), "'-child'\\''s name'");
    assert_eq!(shell_token("a b"), "'a b'");
    assert_eq!(shell_token("a;b"), "'a;b'");
    assert_eq!(shell_token(""), "''");
}

#[test]
fn deterministic_manifest_path_options_only_for_pure_path_rewrites() {
    // A pure `[[test]]` path rewrite yields deterministic options
    // naming the registered path; a dependency change in the same
    // proposal does not.
    let temporary = tempfile::tempdir().unwrap();
    let component = temporary.path().join("maerg");
    let proposals = component.join(".kvist/authoring/proposals");
    fs::create_dir_all(&proposals).unwrap();
    fs::write(
        component.join("Cargo.toml"),
        "[package]\nname = \"maerg\"\n[[test]]\nname = \"kvist-contract\"\npath = \"../tests/maerg/contract.rs\"\n",
    )
    .unwrap();
    let patch = "--- a/Cargo.toml\n+++ b/Cargo.toml\n@@ -19,3 +19,3 @@\n [[test]]\n name = \"kvist-contract\"\n-path = \"../tests/maerg/contract.rs\"\n+path = \"tests/contract.rs\"\n";
    fs::write(
        proposals.join("proposal.json"),
        serde_json::json!({"summary": "Proposed modification to component Cargo.toml", "why": "x", "patch": patch}).to_string(),
    )
    .unwrap();
    let context = TaskContext {
        project_dir: temporary.path().to_path_buf(),
        component_path: PathBuf::from("maerg"),
        component_dir: component.clone(),
    };
    // The detector only reads the context, not the task; a
    // deserialized placeholder is enough.
    let task: Task = serde_yaml::from_str(
        "id: t\ntitle: t\ndescription: d\ncontext: c\npurpose: p\nexpected_outcome: o\nkind: implementation\nstatus: awaiting-decision\ndepends_on: []\nrequirements: []\ntimestamps:\n  created_at: '2026-01-01T00:00:00Z'\n  updated_at: '2026-01-01T00:00:00Z'\n  completed_at: null\nblocked_reason: null\n",
    )
    .unwrap();
    let alternatives =
        deterministic_manifest_path_options(&context, &task).expect("deterministic options");
    assert!(
        alternatives
            .summary
            .contains("`../tests/maerg/contract.rs`")
    );
    assert_eq!(alternatives.options.len(), 2);
    assert_eq!(alternatives.options[0].id, "keep-registered-path");

    // A dependency change with the same test target in the diff is
    // not a pure path rewrite and stays model-advisory.
    fs::write(
        proposals.join("proposal.json"),
        serde_json::json!({"summary": "Proposed modification to component Cargo.toml", "why": "x", "patch": "--- a/Cargo.toml\n+++ b/Cargo.toml\n [[test]]\n name = \"kvist-contract\"\n-path = \"../tests/maerg/contract.rs\"\n+path = \"tests/contract.rs\"\n+serde = \"2\"\n"}).to_string(),
    )
    .unwrap();
    assert!(deterministic_manifest_path_options(&context, &task).is_none());
}
