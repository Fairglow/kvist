use super::*;

#[test]
fn named_cases_must_pass_and_no_other_case_may_fail() {
    let expected = vec!["tests::empty_queue".to_owned()];
    let red = "running 2 tests\ntest tests::empty_queue ... FAILED\ntest tests::existing ... ok\n\nfailures:\n\ntest result: FAILED. 1 passed; 1 failed; 0 ignored;";
    assert!(!matches_result(red, &expected));
    assert!(!matches_result(
        &red.replace("tests::existing ... ok", "tests::existing ... FAILED"),
        &expected
    ));
    assert!(!matches_result("error: could not compile", &expected));
    assert!(!matches_result(
        "test tests::empty_queue ... ignored",
        &expected
    ));
    assert!(matches_result(
        "running 1 test\ntest tests::empty_queue ... ok\n\ntest result: ok. 1 passed; 0 failed;",
        &expected
    ));
}

#[test]
fn observed_cases_distinguishes_unobserved_from_failed() {
    let expected = vec![
        "unit::case".to_owned(),
        "integration::case".to_owned(),
        "other::case".to_owned(),
    ];
    // A unit-only run observes the unit case and never runs the
    // integration case: the latter is absent, not failed.
    let stdout =
        "test unit::case ... ok\ntest other::case ... FAILED\ntest result: ok. 1 passed; 0 failed;";
    let observed = observed_cases(stdout, &expected);
    assert_eq!(observed.get("unit::case"), Some(&"ok"));
    assert_eq!(observed.get("other::case"), Some(&"FAILED"));
    assert!(!observed.contains_key("integration::case"));
    // An empty run observes nothing.
    assert!(observed_cases("", &expected).is_empty());
}

#[test]
fn bare_case_names_match_qualified_libtest_paths() {
    // Regression: the 2026-12-24 run blocked `task-run-quality`
    // although its named case passed as
    // `detached_task_shelves::contract_task_run_quality`. Queues
    // name cases by short function name; libtest reports the
    // qualified path for submodule cases.
    let expected = vec!["contract_task_run_quality".to_owned()];
    let stdout = "running 1 test\n\
        test detached_task_shelves::contract_task_run_quality ... ok\n\
        \ntest result: ok. 1 passed; 0 failed;";
    assert!(matches_result(stdout, &expected));
    let observed = observed_cases(stdout, &expected);
    assert_eq!(
        observed.get("detached_task_shelves::contract_task_run_quality"),
        Some(&"ok")
    );
    // A qualified expectation still requires the exact path.
    assert!(!matches_result(
        stdout,
        &["other::contract_task_run_quality".into()]
    ));
    // Two distinct qualified names satisfying one bare case are
    // ambiguous, not evidence.
    let ambiguous = "test a::contract_task_run_quality ... ok\n\
        test b::contract_task_run_quality ... ok\n\
        test result: ok. 2 passed; 0 failed;";
    assert!(!matches_result(ambiguous, &expected));
}

#[test]
fn ambiguous_case_names_across_test_binaries_are_not_evidence() {
    let case = "test tests::empty_queue ... ok\n";
    let stdout = format!("{case}{case}\ntest result: ok. 2 passed; 0 failed;");
    assert!(!matches_result(&stdout, &["tests::empty_queue".into()]));
}
