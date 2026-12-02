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
fn ambiguous_case_names_across_test_binaries_are_not_evidence() {
    let case = "test tests::empty_queue ... ok\n";
    let stdout = format!("{case}{case}\ntest result: ok. 2 passed; 0 failed;");
    assert!(!matches_result(&stdout, &["tests::empty_queue".into()]));
}
