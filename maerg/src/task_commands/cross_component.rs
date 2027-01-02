//! Cross-component repair: the write-scope policy, anti-weakening
//! guards, and the escalation rule.
//!
//! When `kvist verify --fix` cannot repair a failure mechanically,
//! the Developer agent works across the workspace under this policy.
//! This module is that authority's policy, kept pure so it can be
//! tested without a model, a sandbox, or a queue.
//!
//! Brokered tools operate on a private candidate. The host checks it
//! against this policy and verifies it before digest-pinned publication.

use std::path::{Component, Path};

pub(crate) mod session;
mod tools;
pub(super) use tools::open_project_file;

use std::collections::BTreeMap;

use proc_macro2::{Delimiter, TokenStream, TokenTree};

/// Intent documents: never staged, never mounted writable, never
/// published by cross-component repair.
const INTENT_FILES: &[&str] = &[
    "VISION.md",
    "ARCHITECTURE.md",
    "REQUIREMENTS.md",
    "CONTRACT.md",
    "DESIGN.md",
    "TODOS.yaml",
    "IMPL.md",
    "ROOT_CONTRACT.md",
    "kvist.toml",
];

/// The maximum number of files one repair proposal may replace.
/// Repair is for restoring green against existing intent; a proposal
/// that large is development, not repair.
pub(crate) const MAX_REPAIR_FILES: usize = 32;

/// The maximum size of one replacement file.
pub(crate) const MAX_REPAIR_FILE_BYTES: usize = 2 * 1024 * 1024;

pub(crate) fn private_name(name: &str) -> bool {
    matches!(
        name,
        ".git"
            | ".kvist"
            | ".skott"
            | ".ssh"
            | ".gnupg"
            | ".netrc"
            | ".npmrc"
            | ".pypirc"
            | "credentials"
            | "credentials.toml"
            | "providers.toml"
            | ".git-credentials"
    ) || name == ".env"
        || name.starts_with(".env.")
        || name.starts_with(".kvist-")
        || [".pem", ".key", ".p12", ".pfx"]
            .iter()
            .any(|suffix| name.ends_with(suffix))
}

fn dependency_or_build_dir(name: &str) -> bool {
    matches!(
        name,
        "node_modules"
            | "vendor"
            | "vendored"
            | "target"
            | ".venv"
            | ".tox"
            | "__pycache__"
            | ".pytest_cache"
            | ".mypy_cache"
            | ".next"
            | ".yarn"
    )
}

pub(super) fn readable(path: &Path) -> bool {
    path.components().all(|component| match component {
        Component::Normal(name) => name.to_str().is_some_and(|name| !private_name(name)),
        _ => false,
    })
}

pub(crate) fn workspace_input(path: &Path) -> bool {
    readable(path)
        && !path.components().any(|part| {
            part.as_os_str()
                .to_str()
                .is_some_and(dependency_or_build_dir)
        })
}

fn source_extension(path: &Path) -> Option<&str> {
    path.extension()?.to_str()
}

pub(super) fn is_source(path: &Path) -> bool {
    workspace_input(path)
        && !is_intent(path)
        && path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| {
                !matches!(name, "setup.py" | "conanfile.py")
                    && !name.contains(".config.")
                    && !name.starts_with(".eslintrc.")
                    && !name.starts_with(".prettierrc.")
            })
        && matches!(
            source_extension(path),
            Some(
                "rs" | "go"
                    | "py"
                    | "pyi"
                    | "js"
                    | "jsx"
                    | "mjs"
                    | "cjs"
                    | "ts"
                    | "tsx"
                    | "mts"
                    | "cts"
                    | "c"
                    | "h"
                    | "cc"
                    | "cpp"
                    | "cxx"
                    | "hh"
                    | "hpp"
                    | "hxx"
                    | "java"
                    | "kt"
                    | "cs"
                    | "swift"
                    | "rb"
                    | "php"
                    | "sh"
                    | "bash"
            )
        )
}

pub(in crate::task_commands) fn normalized_path(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 1024
        && !path.chars().any(char::is_control)
        && !path.contains('\\')
        && !path.split('/').any(|part| matches!(part, "" | "." | ".."))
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
fn is_manifest(path: &Path) -> bool {
    path.file_name().and_then(|name| name.to_str()) == Some("Cargo.toml")
}

/// Only additive registrations are permitted. In particular, path,
/// harness, required-features and test flags on existing targets are pinned.
fn manifest_edit_is_mechanical(project: &Path, package: &Path, before: &str, after: &str) -> bool {
    let (Some(before), Some(after)) = (
        toml::from_str::<toml::Value>(before).ok(),
        toml::from_str::<toml::Value>(after).ok(),
    ) else {
        return false;
    };
    for (key, directory, auto) in [
        ("test", "tests", "autotests"),
        ("bench", "benches", "autobenches"),
        ("example", "examples", "autoexamples"),
    ] {
        if before.get(key) == after.get(key) {
            continue;
        }
        let old = match before.get(key) {
            None => &[][..],
            Some(value) => match value.as_array() {
                Some(array) => array.as_slice(),
                None => return false,
            },
        };
        let Some(new) = after.get(key).and_then(toml::Value::as_array) else {
            return false;
        };
        let names: std::collections::BTreeSet<_> = new
            .iter()
            .filter_map(|entry| entry.get("name").and_then(toml::Value::as_str))
            .collect();
        if names.len() != new.len()
            || !old.iter().all(|entry| new.contains(entry))
            || !new
                .iter()
                .filter(|entry| !old.contains(entry))
                .all(|entry| {
                    let Some(table) = entry.as_table() else {
                        return false;
                    };
                    let Some(name) = table.get("name").and_then(toml::Value::as_str) else {
                        return false;
                    };
                    if name.is_empty()
                        || !name
                            .bytes()
                            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
                        || !table.iter().all(|(field, value)| match field.as_str() {
                            "name" | "path" => value.is_str(),
                            "harness" | "test" => value.as_bool() == Some(true),
                            _ => false,
                        })
                    {
                        return false;
                    }
                    let implicit = Path::new(directory).join(name);
                    let implicit = [implicit.with_extension("rs"), implicit.join("main.rs")];
                    let Some(path) = table.get("path").and_then(toml::Value::as_str) else {
                        return implicit
                            .iter()
                            .any(|path| regular_target(project, package, path));
                    };
                    let Some(target) = target_relative(package, Path::new(path))
                        .filter(|target| regular_source_target(project, target))
                    else {
                        return false;
                    };
                    if before
                        .get("package")
                        .and_then(|value| value.get(auto))
                        .and_then(toml::Value::as_bool)
                        == Some(false)
                    {
                        return true;
                    }
                    let implicit_dir = package.join(directory);
                    let implicit_name = target.strip_prefix(implicit_dir).ok().and_then(|path| {
                        match path.components().count() {
                            1 => path.file_stem(),
                            2 if path.ends_with("main.rs") => {
                                path.parent().and_then(Path::file_name)
                            }
                            _ => None,
                        }
                    });
                    implicit_name.is_none_or(|existing| existing == name)
                        && implicit.iter().all(|implicit| {
                            let path = package.join(implicit);
                            path == target
                                || matches!(std::fs::symlink_metadata(project.join(path)),
                                Err(error) if error.kind() == std::io::ErrorKind::NotFound)
                        })
                })
        {
            return false;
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

fn regular_target(project: &Path, package: &Path, target: &Path) -> bool {
    target_relative(package, target).is_some_and(|target| regular_source_target(project, &target))
}

fn target_relative(package: &Path, target: &Path) -> Option<std::path::PathBuf> {
    let mut relative = package.to_owned();
    for component in target.components() {
        match component {
            Component::Normal(name) => relative.push(name),
            Component::CurDir => (),
            Component::ParentDir if relative.pop() => (),
            _ => return None,
        }
    }
    Some(relative)
}

fn regular_source_target(project: &Path, relative: &Path) -> bool {
    source_extension(relative) == Some("rs")
        && is_source(relative)
        && tools::open_project_file(project, relative).is_ok()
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

/// Reject obvious attempts to disable tests or change assertions. Compare
/// tokens so inline tests and multiline assertions get the same checks.
pub(crate) fn classify_test_edit(before: &str, after: &str) -> TestEditVerdict {
    let (Ok(before), Ok(after)) = (before.parse::<TokenStream>(), after.parse::<TokenStream>())
    else {
        // Lexically broken source is repairable, but not if it contains visible
        // test markers that we cannot account for.
        return if ["#[", "assert", "panic!"]
            .iter()
            .any(|marker| before.contains(marker))
        {
            TestEditVerdict::Weakening
        } else {
            TestEditVerdict::Allowed
        };
    };
    let mut old = TestSurface::default();
    let mut new = TestSurface::default();
    old.visit(before);
    new.visit(after);
    if old
        .required
        .iter()
        .any(|(key, count)| new.required.get(key).unwrap_or(&0) < count)
        || new
            .guards
            .iter()
            .any(|(key, count)| old.guards.get(key).unwrap_or(&0) < count)
    {
        TestEditVerdict::Weakening
    } else {
        TestEditVerdict::Allowed
    }
}

#[derive(Default)]
struct TestSurface {
    required: BTreeMap<String, usize>,
    guards: BTreeMap<String, usize>,
}

impl TestSurface {
    fn visit(&mut self, stream: TokenStream) {
        let punct =
            |token: &TokenTree, ch| matches!(token, TokenTree::Punct(p) if p.as_char() == ch);
        let mut pending = vec![stream];
        while let Some(stream) = pending.pop() {
            let tokens: Vec<_> = stream.into_iter().collect();
            for (index, token) in tokens.iter().enumerate() {
                let TokenTree::Group(group) = token else {
                    continue;
                };
                let before = &tokens[..index];
                let attribute = before.last().is_some_and(|token| punct(token, '#'))
                    || matches!(before, [.., hash, bang] if punct(hash, '#') && punct(bang, '!'));
                if attribute && group.delimiter() == Delimiter::Bracket {
                    let args = group.stream();
                    let head = args
                        .clone()
                        .into_iter()
                        .take_while(|token| {
                            !matches!(token, TokenTree::Group(_)) && !punct(token, '=')
                        })
                        .filter_map(|token| match token {
                            TokenTree::Ident(name) => Some(name.to_string()),
                            _ => None,
                        })
                        .last();
                    if let Some("test" | "should_panic" | "cfg" | "cfg_attr" | "ignore") =
                        head.as_deref()
                    {
                        let name = tokens[index + 1..].windows(2)
                            .take_while(|pair| !matches!(&pair[0], TokenTree::Group(group) if group.delimiter() == Delimiter::Brace))
                            .find_map(|pair| match pair {
                                [TokenTree::Ident(kind), TokenTree::Ident(name)] if kind == "fn" || kind == "mod" => Some(name.to_string()),
                                _ => None,
                            })
                            .unwrap_or_default();
                        let text = args.to_string();
                        let surface = if head.as_deref() == Some("test") || text == "cfg (test)" {
                            &mut self.required
                        } else {
                            &mut self.guards
                        };
                        *surface.entry(format!("{text}:{name}")).or_default() += 1;
                    }
                } else if let [.., TokenTree::Ident(name), bang] = before
                    && punct(bang, '!')
                    && (name.to_string().starts_with("assert")
                        || name.to_string().starts_with("debug_assert")
                        || name == "panic")
                {
                    *self
                        .required
                        .entry(format!("{name}!{}", group.stream()))
                        .or_default() += 1;
                }
                pending.push(group.stream());
            }
        }
    }
}

fn validate_edit(
    project: &Path,
    manifests: &std::collections::BTreeSet<std::path::PathBuf>,
    path: &Path,
    before: Option<&str>,
    after: &str,
) -> Result<(), String> {
    if !path.to_str().is_some_and(normalized_path) || !workspace_input(path) {
        return Err(format!(
            "`{}` is outside the repair write scope",
            path.display()
        ));
    }
    if after.len() > MAX_REPAIR_FILE_BYTES {
        return Err(format!(
            "`{}` exceeds {MAX_REPAIR_FILE_BYTES} bytes",
            path.display()
        ));
    }
    if is_manifest(path) && manifests.contains(path) {
        return match (path.parent(), before) {
            (Some(package), Some(before))
                if manifest_edit_is_mechanical(project, package, before, after) =>
            {
                Ok(())
            }
            _ => Err(format!(
                "`{}` is read-only except for additive Cargo target registrations",
                path.display()
            )),
        };
    }
    if !is_source(path) {
        return Err(format!("`{}` is not writable source", path.display()));
    }
    let before = before.unwrap_or("");
    let weakened = if source_extension(path) == Some("rs") {
        classify_test_edit(before, after) == TestEditVerdict::Weakening
    } else {
        weakens_native_test(before, after)
    };
    if weakened {
        return Err(format!(
            "edit to `{}` removes or changes a test assertion, registration, or guard; schedule a component task instead",
            path.display()
        ));
    }
    Ok(())
}

fn weakens_native_test(before: &str, after: &str) -> bool {
    fn surface(text: &str) -> (BTreeMap<&str, usize>, BTreeMap<&str, usize>) {
        let mut required = BTreeMap::new();
        let mut guards = BTreeMap::new();
        for line in text.lines().map(str::trim) {
            let lower = line.to_ascii_lowercase();
            if [
                "skip(",
                ".skip",
                ".only",
                "skipif",
                "skiptest",
                "xfail",
                "expectedfailure",
                "disabled_",
                "#[ignore]",
                "it.only",
                "test.only",
            ]
            .iter()
            .any(|marker| lower.contains(marker))
            {
                *guards.entry(line).or_default() += 1;
            }
            if [
                "assert",
                "expect(",
                "expect_",
                "require.",
                ".fatal",
                ".error",
                "func test",
                "def test",
                "test(",
                "it(",
                "test_f(",
                "test_p(",
                "subtest(",
            ]
            .iter()
            .any(|marker| lower.contains(marker))
            {
                *required.entry(line).or_default() += 1;
            }
        }
        (required, guards)
    }
    let (old_required, old_guards) = surface(before);
    let (new_required, new_guards) = surface(after);
    old_required
        .iter()
        .any(|(key, count)| new_required.get(key).unwrap_or(&0) < count)
        || new_guards
            .iter()
            .any(|(key, count)| old_guards.get(key).unwrap_or(&0) < count)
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
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let fixture = tempfile::tempdir().unwrap();
        let project = fixture.path();
        let package = Path::new("a");
        std::fs::create_dir_all(project.join("tests/a")).unwrap();
        std::fs::write(project.join("tests/a/contract.rs"), "").unwrap();
        let before = "[package]\nname='a'\nversion='0.1.0'\n[dependencies]\nserde='1'\n";
        let after = "[package]\nname='a'\nversion='0.1.0'\n[dependencies]\nserde='1'\n[[test]]\nname='kvist-contract'\npath='../tests/a/contract.rs'\n";
        assert!(manifest_edit_is_mechanical(project, package, before, after));
        let dependency_change = "[package]\nname='a'\nversion='0.1.0'\n[dependencies]\nserde='2'\n";
        assert!(!manifest_edit_is_mechanical(
            project,
            package,
            before,
            dependency_change
        ));
        assert!(!manifest_edit_is_mechanical(
            project, package, after, before
        ));
        assert!(!manifest_edit_is_mechanical(
            project,
            package,
            after,
            &format!("{after}test = false\n")
        ));
        assert!(!manifest_edit_is_mechanical(
            project,
            package,
            before,
            &format!("{after}harness = false\n")
        ));
        assert!(!manifest_edit_is_mechanical(
            project, package, before, "not toml"
        ));
        assert!(!manifest_edit_is_mechanical(
            project,
            package,
            before,
            &after.replace("../tests", "../../tests")
        ));
        std::fs::create_dir_all(project.join(package).join("tests")).unwrap();
        std::fs::write(project.join(package).join("tests/kvist-contract.rs"), "").unwrap();
        assert!(!manifest_edit_is_mechanical(
            project, package, before, after
        ));
        let renamed = after
            .replace("name='kvist-contract'", "name='different'")
            .replace("../tests/a/contract.rs", "tests/kvist-contract.rs");
        assert!(!manifest_edit_is_mechanical(
            project, package, before, &renamed
        ));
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
    fn project_source_policy_excludes_state_fixtures_and_dependency_inputs() {
        let validate = |path: &str, before: Option<&str>, after: &str| {
            validate_edit(
                Path::new("."),
                &Default::default(),
                Path::new(path),
                before,
                after,
            )
        };
        for path in [
            "a/CONTRACT.md",
            "benchmarks/a/fixture.json",
            "tests/a/fixture.png",
            ".kvist/proposals/draft.py",
            "nodes/node_modules/dep/index.js",
            "node/package-lock.json",
            "a/pyproject.toml",
            "a/setup.py",
            "lib/conanfile.py",
            "a/go.mod",
            "lib/CMakeLists.txt",
        ] {
            assert!(validate(path, Some("old"), "new").is_err(), "{path}");
            assert!(validate(path, None, "new").is_err(), "{path}");
        }
        for path in [
            "a/sub/custom/main.rs",
            "b/main.go",
            "tests/a/contract.py",
            "tests/a/contract.test.ts",
            "benchmarks/shared/bench.cpp",
        ] {
            assert!(validate(path, Some("old"), "new").is_ok(), "{path}");
            assert!(validate(path, None, "new").is_ok(), "{path}");
        }
        let inline = "mod tests { #[test] fn checks() { assert_eq!(run(), \n 42); } }";
        for after in [
            inline.replace("42", "43"),
            inline.replace("#[test]", "#[cfg(any())] #[test]"),
            inline.replace("#[test]", ""),
        ] {
            assert!(validate("a/src/lib.rs", Some(inline), &after).is_err());
        }
        let python =
            "def test_total(self):\n    result = old_helper()\n    self.assertEqual(result, 42)\n";
        assert!(
            validate(
                "tests/test_total.py",
                Some(python),
                &python.replace("old_helper", "new_helper")
            )
            .is_ok()
        );
        assert!(
            validate(
                "tests/test_total.py",
                Some(python),
                &python.replace("42", "43")
            )
            .is_err()
        );
    }
}
