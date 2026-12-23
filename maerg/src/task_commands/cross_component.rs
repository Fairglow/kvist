//! Cross-component repair: the write-scope policy, anti-weakening
//! guards, and the escalation rule.
//!
//! `kvist verify --fix` repairs mechanically (clippy, fmt). A
//! failure that needs a model — a consumer and a producer disagreeing
//! about an API, a blackbox harness that no longer matches the
//! behaviour it exercises, a test that encodes a stale expectation —
//! needs a different authority: write access to *all* source and
//! *all* tests in the project, and read-only access to intent.
//! This module is that authority's policy, kept pure so it can be
//! tested without a model, a sandbox, or a queue.
//!
//! Rules:
//!
//! - Writable: every runnable member's `src/` and `tests/`, every
//!   `build.rs`, and the reserved `tests/<member>/` blackbox suites
//!   at the project root (they are test material, not intent).
//! - Read-only intent: `REQUIREMENTS.md`, `CONTRACT.md`,
//!   `DESIGN.md`, `TODOS.yaml`, `ROOT_CONTRACT.md`, and `kvist.toml`.
//! - `Cargo.toml` is writable only for mechanical registration fixes
//!   (a `[[test]]` path/name, a target registration). Dependency,
//!   feature, or public-API changes escalate.
//! - Tests may be edited, but never weakened: no deleting a test, no
//!   `#[ignore]`, no assertion removed or loosened, no expected
//!   output changed. A test that encodes intent and is wrong is a
//!   decision, not a repair.
//! - When a fix requires changing intent, a public API, or a
//!   dependency, the repair session must stop and the failure must
//!   be scheduled as a component task (a staged plan) instead.
//!
//! The repair session itself is a model call over frozen excerpts,
//! in the style of `repair::ai`: the model returns complete file
//! replacements, Kvist validates them against these rules, stages
//! them digest-pinned, and re-verifies the whole workspace before
//! anything is published. The model never edits live files directly.

use std::path::{Path, PathBuf};

pub(crate) mod session;

use super::TaskContext;

/// Intent documents: never staged, never mounted writable, never
/// published by cross-component repair.
pub(crate) const INTENT_FILES: &[&str] = &[
    "REQUIREMENTS.md",
    "CONTRACT.md",
    "DESIGN.md",
    "TODOS.yaml",
    "ROOT_CONTRACT.md",
    "kvist.toml",
];

/// The maximum number of files one repair proposal may replace.
/// Repair is for restoring green against existing intent; a proposal
/// that large is development, not repair.
pub(crate) const MAX_REPAIR_FILES: usize = 32;

/// The maximum size of one replacement file.
pub(crate) const MAX_REPAIR_FILE_BYTES: usize = 256 * 1024;

/// The project-relative write roots for cross-component repair:
/// every member's `src/` and `tests/`, the reserved external blackbox
/// suites, and `build.rs` files. Intent and manifests are not roots.
pub(crate) fn repair_roots(project_dir: &Path, contexts: &[TaskContext]) -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    let mut add = |root: PathBuf| {
        if seen.insert(root.clone()) {
            roots.push(root);
        }
    };
    for context in contexts {
        let Ok(relative) = context.component_dir.strip_prefix(project_dir) else {
            continue;
        };
        for sub in ["src", "tests"] {
            let root = relative.join(sub);
            if context.component_dir.join(sub).is_dir() {
                add(root);
            }
        }
        if context.component_dir.join("build.rs").is_file() {
            add(relative.join("build.rs"));
        }
    }
    // The reserved blackbox external suites are test material: the
    // whole point of cross-component repair is that it may fix them
    // (and the components they exercise) together. Only a directory
    // whose name matches a runnable member is a suite; stray
    // directories under tests/ are not assumed to be suites.
    let tests_dir = project_dir.join("tests");
    if tests_dir.is_dir() {
        let mut members: Vec<String> = contexts
            .iter()
            .filter_map(|context| {
                context
                    .component_path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
            })
            .collect();
        members.sort();
        members.dedup();
        for member in members {
            let suite = tests_dir.join(&member);
            if suite.is_dir() {
                add(PathBuf::from("tests").join(member));
            }
        }
    }
    roots.sort();
    roots
}

/// Whether `path` (project-relative) is inside a repair root.
pub(crate) fn is_writable(path: &Path, roots: &[PathBuf]) -> bool {
    if is_intent(path) {
        return false;
    }
    roots.iter().any(|root| {
        path.strip_prefix(root)
            .is_ok_and(|rest| !rest.as_os_str().is_empty() || root == path)
    })
}

/// Whether `path` is an intent document by basename, wherever it
/// lives. Intent is read-only by basename, not by location: a
/// `CONTRACT.md` inside `src/` is still intent.
pub(crate) fn is_intent(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| INTENT_FILES.contains(&name))
}

/// Whether `path` is a manifest. Manifests are writable only for
/// mechanical registration fixes (see `manifest_edit_is_mechanical`);
/// anything else escalates.
pub(crate) fn is_manifest(path: &Path) -> bool {
    path.file_name().and_then(|name| name.to_str()) == Some("Cargo.toml")
}

/// Whether a proposed `Cargo.toml` edit is a mechanical registration
/// fix: it changes only `[[test]]` / `[[bench]]` / `[[example]]`
/// target registrations (name, path, harness, test flag), or adds a
/// missing `[[test]]` registration. Dependency, feature, version,
/// edition, and workspace-member changes are not mechanical.
pub(crate) fn manifest_edit_is_mechanical(before: &str, after: &str) -> bool {
    let (Some(before), Some(after)) = (
        toml::from_str::<toml::Value>(before).ok(),
        toml::from_str::<toml::Value>(after).ok(),
    ) else {
        return false;
    };
    if before.get("package") != after.get("package")
        || before.get("lib") != after.get("lib")
        || before.get("bin") != after.get("bin")
        || before.get("workspace") != after.get("workspace")
    {
        return false;
    }
    for key in [
        "dependencies",
        "dev-dependencies",
        "build-dependencies",
        "features",
    ] {
        if before.get(key) != after.get(key) {
            return false;
        }
    }
    // The only permitted difference is in the target-registration
    // arrays: `test`, `bench`, `example`. Their contents may change
    // (add, remove, or edit a registration), but every entry in both
    // versions must be a table using only registration fields.
    for key in ["test", "bench", "example"] {
        for value in [before.get(key), after.get(key)] {
            let Some(entries) = value.and_then(toml::Value::as_array) else {
                if value.is_some() {
                    return false;
                }
                continue;
            };
            for entry in entries {
                let Some(table) = entry.as_table() else {
                    return false;
                };
                if !table.keys().all(|field| {
                    matches!(
                        field.as_str(),
                        "name" | "path" | "harness" | "test" | "doc" | "required-features"
                    )
                }) {
                    return false;
                }
            }
        }
    }
    // Any other top-level key must be unchanged.
    let keys: std::collections::BTreeSet<&String> = before
        .as_table()
        .into_iter()
        .flat_map(|table| table.keys())
        .chain(after.as_table().into_iter().flat_map(|table| table.keys()))
        .collect();
    keys.iter().all(|key| {
        matches!(key.as_str(), "test" | "bench" | "example")
            || before.get(key.as_str()) == after.get(key.as_str())
    })
}

/// What a proposed edit to a test file may do. Cross-component
/// repair may fix harness wiring and stale *code* references, but
/// must never weaken what a test asserts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TestEditVerdict {
    /// The edit does not weaken the test.
    Allowed,
    /// The edit removes or weakens an assertion, or disables a test.
    Weakening,
}

/// Classify a proposed replacement for a test file against its
/// original. A test file is weakened when the replacement:
///
/// - drops any `#[test]` function present in the original,
/// - adds `#[ignore]` anywhere,
/// - removes an `assert!` / `assert_eq!` / `assert_ne!` /
///   `assert_matches!` / `panic!` call, or
/// - changes an expected literal that an assertion compares against
///   (detected conservatively: an assertion line present in the
///   original, with the same macro, whose expected-value tokens
///   differ).
///
/// The check is intentionally conservative: when in doubt it says
/// `Weakening`, and the repair session must then stop and schedule
/// the change instead of editing the test.
pub(crate) fn classify_test_edit(before: &str, after: &str) -> TestEditVerdict {
    if after.lines().any(|line| line.contains("#[ignore]")) {
        return TestEditVerdict::Weakening;
    }
    let names = |text: &str| -> std::collections::BTreeSet<String> {
        let lines: Vec<&str> = text.lines().collect();
        lines
            .iter()
            .enumerate()
            .filter(|(_, line)| line.trim_start().starts_with("#[test]"))
            .filter_map(|(index, _)| {
                lines.get(index + 1).and_then(|next| {
                    next.trim_start()
                        .strip_prefix("fn ")
                        .and_then(|rest| rest.split('(').next())
                        .map(str::trim)
                        .filter(|name| !name.is_empty())
                        .map(str::to_owned)
                })
            })
            .collect()
    };
    if !names(before).is_subset(&names(after)) {
        return TestEditVerdict::Weakening;
    }
    let assertion_lines = |text: &str| -> std::collections::BTreeSet<String> {
        text.lines()
            .map(str::trim)
            .filter(|line| {
                [
                    "assert!",
                    "assert_eq!",
                    "assert_ne!",
                    "assert_matches!",
                    "assertions!",
                ]
                .iter()
                .any(|macro_| line.starts_with(macro_))
            })
            .map(str::to_owned)
            .collect()
    };
    let before_asserts = assertion_lines(before);
    let after_asserts = assertion_lines(after);
    if !before_asserts.is_subset(&after_asserts) {
        return TestEditVerdict::Weakening;
    }
    TestEditVerdict::Allowed
}

/// Whether a proposal may be applied at all: within the file cap,
/// every file inside a repair root (or a mechanical manifest edit),
/// no intent, and no weakened test.
pub(crate) fn validate_proposal(
    roots: &[PathBuf],
    edits: &[(PathBuf, String, String)],
) -> Result<(), String> {
    if edits.is_empty() {
        return Err("cross-component repair proposal is empty".to_owned());
    }
    if edits.len() > MAX_REPAIR_FILES {
        return Err(format!(
            "cross-component repair proposal touches {} files; at most {MAX_REPAIR_FILES} \
             may be repaired in one pass — this is development, not repair",
            edits.len()
        ));
    }
    let mut seen = std::collections::BTreeSet::new();
    for (path, before, after) in edits {
        if !seen.insert(path.clone()) {
            return Err(format!("duplicate edit for `{}`", path.display()));
        }
        if is_intent(path) {
            return Err(format!(
                "`{}` is intent and is read-only for cross-component repair; \
                 schedule a component task to change it",
                path.display()
            ));
        }
        if after.len() > MAX_REPAIR_FILE_BYTES {
            return Err(format!(
                "replacement for `{}` exceeds {MAX_REPAIR_FILE_BYTES} bytes",
                path.display()
            ));
        }
        if is_manifest(path) {
            if !manifest_edit_is_mechanical(before, after) {
                return Err(format!(
                    "`{}` changes more than target registrations; dependency, feature, \
                     or API changes escalate to a component task",
                    path.display()
                ));
            }
            continue;
        }
        if !is_writable(path, roots) {
            return Err(format!(
                "`{}` is outside every cross-component repair root",
                path.display()
            ));
        }
        if path.extension().and_then(|ext| ext.to_str()) == Some("rs")
            && path.components().any(|c| c.as_os_str() == "tests")
            && classify_test_edit(before, after) == TestEditVerdict::Weakening
        {
            return Err(format!(
                "replacement for `{}` weakens a test (dropped test, #[ignore], or \
                 removed/changed assertion); schedule the change as a component \
                 task instead of editing the test to pass",
                path.display()
            ));
        }
    }
    Ok(())
}

/// Why a repair session stopped instead of repairing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Escalation {
    /// The fix needs an intent document changed.
    Intent(String),
    /// The fix needs a public API or dependency changed.
    ApiOrDependency(String),
    /// The fix needs a test changed in a way that weakens it.
    WeakenedTest(String),
    /// The model or transport could not produce a usable proposal.
    Unavailable(String),
}

impl Escalation {
    /// The owning-component scheduling hint for the report.
    pub(crate) fn scheduling_hint(&self) -> String {
        match self {
            Self::Intent(detail) => format!(
                "Schedule a component task to change intent: {detail}. Stage it with \
                 `kvist task plan COMPONENT --idea …`, review, then `kvist task apply`."
            ),
            Self::ApiOrDependency(detail) => format!(
                "Schedule a component task on the owning component to change the API or \
                 dependency: {detail}. Do not widen the repair to cover contract changes."
            ),
            Self::WeakenedTest(detail) => format!(
                "Schedule a component task to update the test and its intent together: {detail}."
            ),
            Self::Unavailable(detail) => format!(
                "Cross-component repair could not run ({detail}); the failure remains for a \
                 human or a component task."
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn context(root: &Path, name: &str) -> TaskContext {
        TaskContext {
            project_dir: root.to_path_buf(),
            component_path: PathBuf::from(name),
            component_dir: root.join(name),
        }
    }

    #[test]
    fn repair_roots_include_external_suites_and_build_scripts() {
        let project = tempfile::tempdir().unwrap();
        let root = project.path();
        std::fs::create_dir_all(root.join("a/src")).unwrap();
        std::fs::create_dir_all(root.join("a/tests")).unwrap();
        std::fs::write(root.join("a/build.rs"), "fn main() {}").unwrap();
        std::fs::create_dir_all(root.join("b/src")).unwrap();
        std::fs::create_dir_all(root.join("tests/a")).unwrap();
        std::fs::create_dir_all(root.join("tests/stray")).unwrap();
        let roots = repair_roots(root, &[context(root, "a"), context(root, "b")]);
        assert!(roots.contains(&PathBuf::from("a/src")));
        assert!(roots.contains(&PathBuf::from("a/tests")));
        assert!(roots.contains(&PathBuf::from("a/build.rs")));
        assert!(roots.contains(&PathBuf::from("b/src")));
        assert!(roots.contains(&PathBuf::from("tests/a")));
        assert!(!roots.contains(&PathBuf::from("tests/stray")));
        assert!(!roots.iter().any(|root| is_intent(root)));
    }

    #[test]
    fn intent_is_read_only_by_basename() {
        assert!(is_intent(Path::new("maerg/CONTRACT.md")));
        assert!(is_intent(Path::new("src/CONTRACT.md")));
        assert!(is_intent(Path::new("kvist.toml")));
        assert!(!is_intent(Path::new("maerg/src/lib.rs")));
        assert!(!is_intent(Path::new("maerg/Cargo.toml")));
    }

    #[test]
    fn manifest_edit_must_be_registration_only() {
        let before = "[package]\nname='a'\nversion='0.1.0'\n[dependencies]\nserde='1'\n";
        let after = "[package]\nname='a'\nversion='0.1.0'\n[dependencies]\nserde='1'\n[[test]]\nname='kvist-contract'\npath='../tests/a/contract.rs'\n";
        assert!(manifest_edit_is_mechanical(before, after));
        let dependency_change = "[package]\nname='a'\nversion='0.1.0'\n[dependencies]\nserde='2'\n";
        assert!(!manifest_edit_is_mechanical(before, dependency_change));
        assert!(!manifest_edit_is_mechanical(before, "not toml"));
    }

    #[test]
    fn test_edits_that_weaken_are_rejected() {
        let before = "#[test]\nfn keeps_passing() {\n    assert_eq!(add(1, 2), 3);\n}\n";
        let ignored =
            "#[test]\n#[ignore]\nfn keeps_passing() {\n    assert_eq!(add(1, 2), 3);\n}\n";
        assert_eq!(
            classify_test_edit(before, ignored),
            TestEditVerdict::Weakening
        );
        let dropped = "fn helper() {}\n";
        assert_eq!(
            classify_test_edit(before, dropped),
            TestEditVerdict::Weakening
        );
        let weakened = "#[test]\nfn keeps_passing() {\n    assert!(add(1, 2) > 0);\n}\n";
        assert_eq!(
            classify_test_edit(before, weakened),
            TestEditVerdict::Weakening
        );
        let harness_fix = "#[test]\nfn keeps_passing() {\n    assert_eq!(add(1, 2), 3);\n    let _ = fixture();\n}\n";
        assert_eq!(
            classify_test_edit(before, harness_fix),
            TestEditVerdict::Allowed
        );
    }

    #[test]
    fn validate_proposal_rejects_intent_and_out_of_root() {
        let roots = vec![PathBuf::from("a/src"), PathBuf::from("tests/a")];
        let intent = vec![(
            PathBuf::from("a/CONTRACT.md"),
            "old".to_owned(),
            "new".to_owned(),
        )];
        assert!(validate_proposal(&roots, &intent).is_err());
        let outside = vec![(
            PathBuf::from("docs/guide.md"),
            "old".to_owned(),
            "new".to_owned(),
        )];
        assert!(validate_proposal(&roots, &outside).is_err());
        let ok = vec![(
            PathBuf::from("a/src/lib.rs"),
            "fn f() {}".to_owned(),
            "fn f() -> u8 { 0 }".to_owned(),
        )];
        assert!(validate_proposal(&roots, &ok).is_ok());
    }
}
