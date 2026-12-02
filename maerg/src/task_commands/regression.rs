//! Explicitly approved Rust regression evidence, separate from process success.

use std::collections::BTreeMap;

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
        if expected.iter().any(|case| case == name) && cases.insert(name, result).is_some() {
            return false;
        }
    }
    summaries > 0
        && expected
            .iter()
            .all(|name| cases.get(name.as_str()) == Some(&"ok"))
}

#[cfg(test)]
mod tests;
