//! Explicitly approved Rust regression evidence, separate from process success.

use std::collections::BTreeMap;

/// The named cases that actually ran in `stdout`, mapped to their
/// libtest result (`ok`, `FAILED`, `ignored`, …).
///
/// Unlike [`matches_result`], this makes no claim about the rest of
/// the run: a stage that never ran a case (for example a unit-only
/// stage asked about an integration test) reports it as absent
/// instead of failing the whole verification. Callers use this to
/// tell "the case ran and failed" from "the case was not observed".
/// Whether a libtest-reported name satisfies a named case.
///
/// Task queues name cases by their short function name
/// (`contract_task_run_quality`), while libtest reports the full
/// path (`detached_task_shelves::contract_task_run_quality`) when
/// the case lives in a submodule of the suite crate. A bare name
/// matches any reported path whose final segment is that name; a
/// qualified name matches only itself. Uniqueness is enforced by
/// the callers: a name observed more than once (for example the
/// same short name in two binaries) is not evidence.
fn case_matches(expected: &str, reported: &str) -> bool {
    if expected.contains("::") {
        expected == reported
    } else {
        reported.rsplit("::").next() == Some(expected)
    }
}

pub(super) fn observed_cases<'a>(
    stdout: &'a str,
    expected: &'a [String],
) -> BTreeMap<&'a str, &'a str> {
    let mut cases = BTreeMap::new();
    for line in stdout.lines() {
        let Some((name, result)) = line
            .strip_prefix("test ")
            .and_then(|s| s.rsplit_once(" ... "))
        else {
            continue;
        };
        if expected.iter().any(|case| case_matches(case, name)) {
            cases.insert(name, result);
        }
    }
    cases
}

pub(super) fn matches_result(stdout: &str, expected: &[String]) -> bool {
    let mut cases = BTreeMap::new();
    let mut summaries = 0;
    for line in stdout.lines() {
        if let Some(summary) = line.strip_prefix("test result: ") {
            let Some((result, counts)) = summary.split_once(". ") else {
                return false;
            };
            let Some(count) = counts
                .split(';')
                .nth(1)
                .map(str::trim)
                .and_then(|part| part.strip_suffix(" failed"))
                .and_then(|count| count.parse::<usize>().ok())
            else {
                return false;
            };
            if (result, count) != ("ok", 0) {
                return false;
            }
            summaries += 1;
        }
        let Some((name, result)) = line
            .strip_prefix("test ")
            .and_then(|s| s.rsplit_once(" ... "))
        else {
            continue;
        };
        if result == "FAILED" {
            return false;
        }
        if expected.iter().any(|case| case_matches(case, name))
            && cases.insert(name, result).is_some()
        {
            return false;
        }
    }
    if summaries == 0 {
        return false;
    }
    // Every expected case must have exactly one observed `ok`
    // under a name it satisfies (bare names match the final
    // segment of a qualified libtest path). Two different reported
    // names satisfying one bare case is ambiguous evidence.
    expected.iter().all(|name| {
        let hits: Vec<(&str, &str)> = cases
            .iter()
            .filter(|(reported, _)| case_matches(name, reported))
            .map(|(reported, result)| (*reported, *result))
            .collect();
        hits.len() == 1 && hits[0].1 == "ok"
    })
}

#[cfg(test)]
mod tests;
