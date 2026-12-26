use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};

use super::{AttemptWriteScope, TaskSource, VerificationResult, digest};

/// One located compiler/clippy diagnostic: the `error[…]:` summary line
/// and its `--> path:row:col` location, kept so a single repair round
/// can fix several distinct errors instead of discovering them one
/// verification at a time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct LocatedError {
    pub(super) line: String,
    pub(super) path: PathBuf,
    pub(super) row: usize,
    pub(super) column: usize,
}

pub(super) struct FailureSites {
    paths: BTreeSet<PathBuf>,
    unknown: bool,
    pub(super) first_located_error: Option<String>,
    first_location: Option<(PathBuf, usize, usize)>,
    pub(super) located_errors: Vec<LocatedError>,
}

impl FailureSites {
    pub(super) fn observe(
        source: TaskSource<'_>,
        command: &str,
        stdout: &str,
        stderr: &str,
    ) -> Self {
        let mut sites = Self {
            paths: BTreeSet::new(),
            unknown: stdout.contains("[... middle omitted ...]")
                || stderr.contains("[... middle omitted ...]"),
            first_located_error: None,
            first_location: None,
            located_errors: Vec::new(),
        };
        // Helpers take `&mut FailureSites` as an argument rather than
        // capturing it, so the main body can mutate `sites` between calls.
        fn insert(sites: &mut FailureSites, path: PathBuf) {
            if sites.paths.len() < 32 || sites.paths.contains(&path) {
                sites.paths.insert(path);
            } else {
                sites.unknown = true;
            }
        }
        // Record one located diagnostic for repair diagnostics. Bounded
        // so a pathological stderr cannot grow the repair prompt, and
        // de-duplicated by (path, row, column) so a re-emitted error
        // does not consume a slot.
        fn record_error(
            sites: &mut FailureSites,
            source: TaskSource<'_>,
            line: &str,
            path: &str,
            row: usize,
            column: usize,
        ) {
            let Some(project_path) = project_path(source, path) else {
                return;
            };
            if sites.located_errors.iter().any(|error| {
                error.path == project_path && error.row == row && error.column == column
            }) {
                return;
            }
            if sites.located_errors.len() < 16 {
                sites.located_errors.push(LocatedError {
                    line: line.to_owned(),
                    path: project_path,
                    row,
                    column,
                });
            }
        }
        let add = |sites: &mut FailureSites, path: &str| match project_path(source, path) {
            Some(path) => insert(sites, path),
            None => sites.unknown = true,
        };
        let format = matches!(command, "cargo fmt" | "cargo fmt --check");
        if format {
            for location in stdout
                .lines()
                .filter_map(|line| line.strip_prefix("Diff in "))
            {
                add(
                    &mut sites,
                    location
                        .strip_suffix(':')
                        .and_then(path_before_coordinate)
                        .unwrap_or_default(),
                );
            }
        }
        if format
            || command.starts_with("cargo clippy ")
            || command.starts_with("cargo build ")
            || command.starts_with("cargo check ")
        {
            let mut located_error = false;
            let mut lines = stderr.lines().peekable();
            while let Some(line) = lines.next() {
                let summary = line.starts_with("error: could not compile `")
                    || line.starts_with("error: aborting due to");
                if format && line.starts_with("Error ") {
                    add(&mut sites, "");
                }
                if !summary && (line.starts_with("error[") || line.starts_with("error:")) {
                    match lines
                        .peek()
                        .and_then(|line| line.trim_start().strip_prefix("--> "))
                        .and_then(diagnostic_location)
                    {
                        Some((path, row, column)) => {
                            located_error = true;
                            add(&mut sites, path);
                            record_error(&mut sites, source, line, path, row, column);
                            if sites.first_located_error.is_none() {
                                sites.first_located_error = Some(line.to_owned());
                                sites.first_location =
                                    project_path(source, path).map(|path| (path, row, column));
                            }
                        }
                        None => add(&mut sites, ""),
                    }
                }
            }
            if format && !stderr.trim().is_empty() && !located_error {
                sites.unknown = true;
            }
        } else if command.starts_with("cargo test ") {
            // Two classes of test failures are attributable by location:
            // panics marking an outer host-lane prerequisite, and compile
            // failures of test targets reported as located `error:`
            // diagnostics on stderr. An ordinary assertion panic in a
            // public suite can expose a defect in the implementation
            // under test, so it stays in scope regardless of where the
            // assertion lives. A failure whose location cannot be mapped
            // into the project stays unknown (conservative: treated as
            // the task's own problem).
            let cases = failed_cases(stdout);
            let has_failed_result = stdout
                .lines()
                .any(|line| line.starts_with("test result: FAILED."));
            let mut located_any = false;
            for evidence in cases.values() {
                let location = evidence
                    .and_then(|(location, message)| {
                        let message = message?;
                        // An ordinary assertion in a public suite can expose a
                        // defect in the implementation; it is not a prerequisite.
                        message
                            .contains("requires the outer Linux host Rust lane")
                            .then_some(location)
                    })
                    .and_then(|location| location.strip_suffix(':'))
                    .and_then(path_before_coordinate)
                    .and_then(path_before_coordinate);
                match location.and_then(|path| project_path(source, path)) {
                    Some(path) => {
                        located_any = true;
                        insert(&mut sites, path);
                    }
                    None => add(&mut sites, ""),
                }
            }
            // Test targets that do not compile report located `error:`
            // diagnostics on stderr instead of a `test result: FAILED.`
            let mut stderr_lines = stderr.lines().peekable();
            while let Some(line) = stderr_lines.next() {
                let summary = line.starts_with("error: could not compile `")
                    || line.starts_with("error: aborting due to");
                if !summary && (line.starts_with("error[") || line.starts_with("error:")) {
                    match stderr_lines
                        .peek()
                        .and_then(|line| line.trim_start().strip_prefix("--> "))
                        .and_then(diagnostic_location)
                    {
                        Some((path, row, column)) => {
                            record_error(&mut sites, source, line, path, row, column);
                            match project_path(source, path) {
                                Some(path) => {
                                    located_any = true;
                                    insert(&mut sites, path);
                                }
                                None => add(&mut sites, ""),
                            }
                        }
                        None => add(&mut sites, ""),
                    }
                }
            }
            if !located_any && (!has_failed_result || cases.is_empty()) {
                add(&mut sites, "");
            }
        } else {
            sites.unknown = true;
        }
        sites
    }

    fn writable(path: &Path, write_scope: &[AttemptWriteScope], flat: bool) -> bool {
        write_scope.iter().any(|scope| {
            path.strip_prefix(&scope.path).is_ok_and(|relative| {
                !relative.as_os_str().is_empty()
                    && (!flat || crate::contract_tests::only_name(relative).is_some())
            })
        })
    }

    pub(super) fn external_only(&self, write_scope: &[AttemptWriteScope], flat: bool) -> bool {
        !self.unknown
            && !self.paths.is_empty()
            && self
                .paths
                .iter()
                .all(|path| !Self::writable(path, write_scope, flat))
    }

    /// Located failure sites, project-relative, for failure signatures.
    /// Empty when nothing could be located (including the unknown
    /// case), so callers fall back to a diagnostic-line signature.
    pub(super) fn located_paths(&self) -> Vec<PathBuf> {
        if self.unknown {
            return Vec::new();
        }
        self.paths.iter().cloned().collect()
    }

    /// Every located site is an integration target (under a `tests/`
    /// directory) rather than whitebox unit material in `src/`, and
    /// no site is inside the attempt's approved write scope. A site
    /// the attempt itself may edit is `Introduced` even under
    /// `tests/` — a compile error in a contract-test task's own
    /// newly added regression test is this attempt's fault, not
    /// pre-existing integration breakage, and must be repairable
    /// here rather than deferred to the whole-workspace pass. An
    /// unlocated failure is not integration-only: it stays the
    /// attempt's own problem.
    pub(super) fn integration_only(&self, write_scope: &[AttemptWriteScope]) -> bool {
        !self.unknown
            && !self.paths.is_empty()
            && self.paths.iter().all(|path| {
                path.components()
                    .any(|component| component.as_os_str() == "tests")
                    && !Self::writable(path, write_scope, false)
            })
    }

    pub(super) fn suite_compile_diagnostic(
        &self,
        command: &str,
        write_scope: &[AttemptWriteScope],
    ) -> Option<String> {
        if self.unknown
            || !self
                .paths
                .iter()
                .all(|path| Self::writable(path, write_scope, true))
        {
            return None;
        }
        let (path, row, column) = self.first_location.as_ref()?;
        let label = self
            .first_located_error
            .as_deref()?
            .strip_prefix("error[")
            .and_then(|line| line.split_once("]:"))
            .and_then(|(code, _)| {
                let digits = code.strip_prefix('E')?;
                (digits.len() == 4 && digits.bytes().all(|byte| byte.is_ascii_digit()))
                    .then_some(code)
            })
            .unwrap_or(if matches!(command, "cargo fmt" | "cargo fmt --check") {
                "Rust parse error"
            } else {
                "Rust compile error"
            });
        Some(format!(
            "{label} at tests/{}:{row}:{column}",
            path.file_name()?.to_str()?,
        ))
    }

    /// Every located compiler/clippy diagnostic, one per line, in the
    /// flat-suite address the repair agent reads with `read_file`
    /// (`tests/<file>`) or, outside a flat suite, the project-relative
    /// path. Bounded to the collected errors (at most 16); `None` when
    /// nothing was located, so callers fall back to the raw excerpt.
    /// Feeding all distinct errors at once is what lets one repair
    /// round fix several of them instead of one per verification.
    pub(super) fn located_diagnostics(&self, flat: bool) -> Option<String> {
        if self.located_errors.is_empty() {
            return None;
        }
        let mut out = String::from("Located compiler diagnostics (fix all of them in this round):");
        for error in &self.located_errors {
            let address = if flat {
                match error.path.file_name().and_then(|name| name.to_str()) {
                    Some(name) => format!("tests/{name}"),
                    None => error.path.display().to_string(),
                }
            } else {
                error.path.display().to_string()
            };
            out.push_str(&format!(
                "\n- {} at {address}:{}:{}",
                error.line, error.row, error.column
            ));
        }
        Some(out)
    }

    pub(super) fn describe(&self, write_scope: &[AttemptWriteScope], flat: bool) -> String {
        self.paths
            .iter()
            .map(|path| {
                let scope = if Self::writable(path, write_scope, flat) {
                    "inside approved write scope"
                } else {
                    "outside approved write scope; fix in the owning component or suite"
                };
                format!("- `{}`: {scope}", path.display())
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    pub(super) fn includes_suite(&self, suite: &Path) -> bool {
        self.paths
            .iter()
            .any(|path| crate::contract_tests::immediate_file(suite, path))
    }
}

fn path_before_coordinate(location: &str) -> Option<&str> {
    let (path, coordinate) = location.rsplit_once(':')?;
    (coordinate.parse::<usize>().ok()? > 0).then_some(path)
}

fn diagnostic_location(location: &str) -> Option<(&str, usize, usize)> {
    let (location, column) = location.rsplit_once(':')?;
    let (path, row) = location.rsplit_once(':')?;
    let (row, column) = (row.parse().ok()?, column.parse().ok()?);
    (row > 0 && column > 0).then_some((path, row, column))
}

fn project_path(source: TaskSource<'_>, path: &str) -> Option<PathBuf> {
    if path.is_empty() || path.len() > 4096 || path.chars().any(char::is_control) {
        return None;
    }
    let path = Path::new(path);
    if path.is_absolute() {
        return rust_source_path(path.strip_prefix("/rust/project").ok()?);
    }
    let component = source.component_dir.strip_prefix(source.project_dir).ok()?;
    let present = |path: &PathBuf| source.project_dir.join(path).is_file();
    let project_relative = rust_source_path(path).filter(present);
    let component_relative = rust_source_path(&component.join(path)).filter(present);
    match (project_relative, component_relative) {
        (Some(project), Some(component)) if project != component => None,
        (project, component) => project.or(component),
    }
}

fn rust_source_path(path: &Path) -> Option<PathBuf> {
    let mut relative = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir if relative.pop() => {}
            Component::Normal(name) if !name.to_string_lossy().starts_with('.') => {
                relative.push(name);
            }
            _ => return None,
        }
    }
    (relative.extension()? == "rs").then_some(relative)
}

/// Re-derive the located diagnostics for a failed verification and
/// render every distinct error, or `None` when the result carries no
/// located diagnostic (the caller then falls back to the raw
/// failure details). Pure function of the verification result, so
/// the repair path can call it without holding the earlier
/// `FailureSites` observation in scope.
pub(super) fn located_diagnostics_for(
    result: &VerificationResult,
    source: TaskSource<'_>,
    _suite: Option<&Path>,
    flat: bool,
) -> Option<String> {
    FailureSites::observe(source, &result.command, &result.stdout, &result.stderr)
        .located_diagnostics(flat)
}

pub(super) fn broker_diagnostics(
    outcome: &VerificationResult,
    source: TaskSource<'_>,
    suite: Option<&Path>,
) -> VerificationResult {
    let workspace_component = source
        .component_dir
        .strip_prefix(source.project_dir)
        .ok()
        .and_then(Path::to_str)
        .unwrap_or_default()
        .trim_matches(['.', '/']);
    let suite = suite.and_then(|path| path.strip_prefix(source.project_dir).ok());
    let mut outcome = outcome.clone();
    for stream in [&mut outcome.stdout, &mut outcome.stderr] {
        let mut rewritten = String::with_capacity(stream.len());
        for line in stream.split_inclusive('\n') {
            let trimmed = line.trim_start();
            let location = ["--> ", "::: ", "Diff in "]
                .into_iter()
                .find_map(|marker| trimmed.strip_prefix(marker))
                .or_else(|| {
                    (trimmed.starts_with("thread '") || trimmed.starts_with("- "))
                        .then(|| trimmed.split_once(" panicked at ").map(|(_, path)| path))
                        .flatten()
                });
            if let Some(location) = location
                && let Some((file, tail)) = location.split_once(':')
                && let Some(path) = project_path(source, file)
            {
                let alias = match suite {
                    Some(suite) => path.strip_prefix(suite).ok().and_then(|relative| {
                        crate::contract_tests::only_name(relative)
                            .map(|name| Path::new("tests").join(name))
                    }),
                    None => path
                        .strip_prefix(workspace_component)
                        .ok()
                        .and_then(|relative| {
                            (relative.starts_with("src") || relative.starts_with("tests"))
                                .then(|| relative.to_owned())
                        }),
                };
                if let Some(alias) = alias.and_then(|path| path.into_os_string().into_string().ok())
                {
                    rewritten.push_str(&line[..line.len() - location.len()]);
                    rewritten.push_str(&alias);
                    rewritten.push(':');
                    rewritten.push_str(tail);
                    continue;
                }
            }
            rewritten.push_str(line);
        }
        *stream = rewritten;
    }
    outcome
}

/// Bounded history for one attempt, not a global cache or a resource allowance.
#[derive(Default)]
pub(super) struct RepairHistory {
    signatures: std::collections::BTreeSet<String>,
    causes: Vec<String>,
}

impl RepairHistory {
    pub(super) fn recurring(
        &mut self,
        outcome: &VerificationResult,
        revisions: &(String, String),
    ) -> bool {
        // Every complete outcome field matters, not just a stderr tail.
        let signature = serde_json::json!({
            "command":outcome.command, "success":outcome.success,
            "exit_code":outcome.exit_code, "timed_out":outcome.timed_out,
            "output_limit_exceeded":outcome.output_limit_exceeded,
            "process_limit_exceeded":outcome.process_limit_exceeded,
            "nested_sandbox":outcome.nested_sandbox,
            "cancelled":outcome.cancelled, "stdout":outcome.stdout,
            "stderr":outcome.stderr, "revisions":revisions,
        });
        !self
            .signatures
            .insert(digest(signature.to_string().as_bytes()))
    }

    pub(super) fn remember(&mut self, cause: &str, redactions: &[String]) {
        // Five ordinary outcomes, four repairs, and two focused recoveries
        // with their outcomes. The current cause is reported separately on a stop.
        if self.causes.len() < 13 {
            self.causes.push(super::redact_bounded(
                cause.to_owned(),
                redactions,
                super::MAX_VERIFICATION_EVIDENCE_BYTES / 10,
            ));
        }
    }

    pub(super) fn cause(&self) -> String {
        self.causes
            .iter()
            .rev()
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join("\n\n")
    }
}

pub(super) fn resource_guidance(serial: bool) -> &'static str {
    if serial {
        "Kvist is already using one Cargo job and one libtest thread for this attempt. That does not limit pools or subprocesses started by the code under test."
    } else {
        "The approved verifier controls its own parallelism; the model cannot change its sandbox limits."
    }
}

pub(super) const PROCESS_RECOVERY_ACTION: &str = "Use the preserved edits and inspect only task-owned code for excessive worker pools, nested parallel jobs, or children that are not joined/reaped. Bound their concurrency or lifetime where the evidence supports it. Do not skip, ignore, or weaken checks or change sandbox policy. If no task-owned fix is supported, report the concrete prerequisite rather than guessing.";

pub(super) const NESTING_RECOVERY_ACTION: &str = "Run portable assertions directly in the existing sandbox. Preserve assertions that genuinely launch Galla in an established, mandatory outer Linux host lane, if the approved scope permits. Do not skip, ignore, or weaken assertions to hide failures, change named regression expectations, remove the nesting marker, or change sandbox policy. If the required host lane is outside task scope, report that prerequisite.";

/// The refusal after the one focused test-environment recovery. The required
/// outer host lane leads, because the approved in-sandbox verifier's authority
/// and capture bounds are not task-owned. Retained evidence follows it.
pub(super) const REPEATED_NESTING_PREREQUISITE: &str = "Required outer host lane: this refusal needs a Linux host lane established and mandated outside the approved Galla sandbox. The approved verifier, its authority, and its capture bounds are unchanged, and this refusal is not evidence that the native assertion ran. Retain the verification evidence already on record and report that prerequisite instead of nesting another runner.";

/// Authoring steer for Rust components whose approved verification runs inside
/// the Galla sandbox: teach the correct test lane before a nested refusal can
/// occur. The runner's authority is unchanged; this is guidance, not a policy.
pub(super) const AUTHORING_NESTING_GUIDANCE: &str = "Verification runs inside the approved Galla sandbox. Do not launch Galla from protected tests; run portable assertions directly, or report the required outer host-lane prerequisite instead of nesting another runner.";

pub(super) fn reports_nesting(stdout: &[u8], stderr: &[u8]) -> bool {
    let diagnostic = galla::context::NESTING_DIAGNOSTIC.as_bytes();
    [stdout, stderr].into_iter().any(|stream| {
        stream
            .windows(diagnostic.len())
            .any(|window| window == diagnostic)
    })
}

pub(super) fn failure_excerpt(value: String, redactions: &[String], limit: usize) -> String {
    let value = super::redact_bounded(value, redactions, usize::MAX);
    if value.len() <= limit {
        return value;
    }
    // Error-first: a failing cargo lane buries the actionable
    // `error[…]:` diagnostics under hundreds of `Compiling …` /
    // `Checking …` lines. Surface every located error block (the
    // `error[…]:` summary plus its following location, caret and
    // help lines) first, then the head/tail of the remaining output.
    // The error set is bounded by the limit; with no errors, fall
    // back to the head/tail split.
    let mut errors = String::new();
    let mut lines = value.lines().peekable();
    while let Some(line) = lines.next() {
        if line.starts_with("error[") || line.starts_with("error:") {
            let mut block = line.to_owned();
            for next in lines.by_ref().take_while(|next| {
                !next.starts_with("error[")
                    && !next.starts_with("error:")
                    && !next.starts_with("warning:")
                    && !next.starts_with("   Compiling ")
                    && !next.starts_with("    Checking ")
            }) {
                block.push('\n');
                block.push_str(next);
            }
            if errors.len() + block.len() + 1 > limit {
                break;
            }
            errors.push_str(&block);
            errors.push('\n');
        }
    }
    if !errors.is_empty() {
        if errors.len() >= limit {
            return errors[..errors.floor_char_boundary(limit)].to_owned();
        }
        let mut out = format!("{errors}\n[... earlier output omitted ...]\n");
        let remaining = limit.saturating_sub(out.len());
        if remaining > 0 {
            let head = value.floor_char_boundary(remaining / 2);
            let tail = value.ceil_char_boundary(value.len() - (remaining - remaining / 2));
            out.push_str(&value[..head]);
            out.push_str("\n[... middle omitted ...]\n");
            out.push_str(&value[tail..]);
            return out[..out.floor_char_boundary(limit)].to_owned();
        }
        return out;
    }
    const OMITTED: &str = "\n[... middle omitted ...]\n";
    if limit <= OMITTED.len() {
        return value[..value.floor_char_boundary(limit)].to_owned();
    }
    let available = limit - OMITTED.len();
    let head = value.floor_char_boundary(available / 2);
    let tail = value.ceil_char_boundary(value.len() - (available - available / 2));
    format!("{}{OMITTED}{}", &value[..head], &value[tail..])
}

fn failed_cases(value: &str) -> BTreeMap<&str, Option<(&str, Option<&str>)>> {
    let mut cases: BTreeMap<_, _> = value
        .lines()
        .filter_map(|line| {
            Some((
                line.strip_prefix("test ")?.strip_suffix(" ... FAILED")?,
                None,
            ))
        })
        .collect();
    let mut lines = value.lines().peekable();
    while let Some(line) = lines.next() {
        let Some((thread, location)) = line
            .trim_start()
            .strip_prefix("thread '")
            .and_then(|line| line.split_once("'"))
            .and_then(|(thread, rest)| Some((thread, rest.split_once(" panicked at ")?.1)))
        else {
            continue;
        };
        if let Some(evidence) = cases.get_mut(thread) {
            let message = lines.peek().copied().map(str::trim).filter(|line| {
                !line.is_empty()
                    && !["---- ", "thread ", "note: "]
                        .iter()
                        .any(|prefix| line.starts_with(prefix))
            });
            *evidence = Some((location, message));
        }
    }
    cases
}

pub(super) fn failed_test_output(value: String, redactions: &[String], limit: usize) -> String {
    use std::fmt::Write as _;

    let value = super::redact_bounded(value, redactions, usize::MAX);
    let cases = failed_cases(&value);

    let mut summary = format!("Failing libtest cases ({} observed):\n", cases.len());
    let mut shown = 0;
    for (case, evidence) in &cases {
        let mut entry = format!("- {}", crate::bark::truncate(case, 180));
        if let Some((location, message)) = evidence {
            let _ = write!(
                entry,
                " panicked at {}",
                crate::bark::truncate(location, 160)
            );
            if let Some(message) = message {
                let _ = write!(entry, " {}", crate::bark::truncate(message, 220));
            }
        }
        if summary.len() + entry.len() + 1 > (limit / 2).min(4096) {
            break;
        }
        summary.push_str(&entry);
        summary.push('\n');
        shown += 1;
    }
    if shown == 0 {
        return failure_excerpt(value, &[], limit);
    }
    if shown < cases.len() {
        let _ = writeln!(summary, "... {} additional case(s)", cases.len() - shown);
    }
    summary.push('\n');
    let excerpt = failure_excerpt(value, &[], limit.saturating_sub(summary.len()));
    summary.push_str(&excerpt);
    summary
}

pub(super) fn failure_details(outcome: &VerificationResult, redactions: &[String]) -> String {
    let stdout = failure_excerpt(outcome.stdout.clone(), redactions, 16384);
    let stderr = failure_excerpt(outcome.stderr.clone(), redactions, 16384);
    format!("--- Verification Stdout ---\n{stdout}\n--- Verification Stderr ---\n{stderr}\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::task_commands::TaskContext;

    #[test]
    fn located_diagnostics_collects_all_distinct_errors() {
        // Two distinct compile errors in one stderr must both be
        // reported, addressed in the flat-suite form, with a
        // duplicate of the first not consuming a second slot.
        let project = tempfile::tempdir().unwrap();
        let component_dir = project.path().join("maerg");
        std::fs::create_dir_all(project.path().join("tests/maerg")).unwrap();
        std::fs::write(project.path().join("tests/maerg/contract.rs"), "// suite\n").unwrap();
        let context = TaskContext {
            project_dir: project.path().to_owned(),
            component_dir,
            component_path: "maerg".into(),
        };
        let stderr = concat!(
            "   Compiling kvist-maerg v0.3.3 (/rust/project/maerg)\n",
            "error[E0277]: expected function signature `fn(_) -> _`\n",
            "   --> /rust/project/tests/maerg/contract.rs:115:26\n",
            "error[E0603]: module `model` is private\n",
            "   --> /rust/project/tests/maerg/contract.rs:372:14\n",
            "error[E0277]: expected function signature `fn(_) -> _`\n",
            "   --> /rust/project/tests/maerg/contract.rs:115:26\n",
            "error: could not compile `kvist-maerg` (test \"kvist-contract\") due to 2 previous errors\n",
        );
        let sites = FailureSites::observe(
            context.source(),
            "cargo check --offline --locked --all-targets",
            "",
            stderr,
        );
        let diagnostics = sites
            .located_diagnostics(true)
            .expect("located diagnostics");
        assert_eq!(
            sites.located_errors.len(),
            2,
            "duplicate error de-duplicated"
        );
        assert!(
            diagnostics.contains("error[E0277]")
                && diagnostics.contains("tests/contract.rs:115:26")
        );
        assert!(
            diagnostics.contains("error[E0603]")
                && diagnostics.contains("tests/contract.rs:372:14")
        );
        assert_eq!(diagnostics.matches("error[E0277]").count(), 1);
        // Non-flat addressing uses the project-relative path.
        let project_diagnostics = sites.located_diagnostics(false).unwrap();
        assert!(project_diagnostics.contains("tests/maerg/contract.rs:115:26"));
    }

    #[test]
    fn failure_excerpt_leads_with_error_blocks_not_compile_log() {
        // A failing lane's excerpt must surface the error blocks
        // first, not a head/tail split of `Compiling …` lines.
        let mut value = String::new();
        for index in 0..140 {
            value.push_str(&format!("   Compiling dep-{index} v1.0.0\n"));
        }
        value.push_str(
            "error[E0716]: temporary value dropped while borrowed\n   --> /rust/project/tests/maerg/contract.rs:705:23\n   | help: consider using a `let` binding\nerror: could not compile `kvist-maerg` (test \"kvist-contract\") due to 1 previous error\n",
        );
        let excerpt = failure_excerpt(value, &[], 2800);
        assert!(
            excerpt.starts_with("error[E0716]"),
            "excerpt must lead with the error block: {excerpt}"
        );
        assert!(excerpt.contains("tests/maerg/contract.rs:705:23"));
        assert!(excerpt.len() <= 2800);
    }

    #[test]
    fn an_external_rust_error_is_not_a_local_repair() {
        let project = tempfile::tempdir().unwrap();
        let component_dir = project.path().join("maerg");
        let context = TaskContext {
            project_dir: project.path().to_owned(),
            component_dir,
            component_path: "maerg".into(),
        };
        let scope = [AttemptWriteScope {
            path: "maerg/src".into(),
            pre_digest: String::new(),
        }];
        let external = "error[E0308]: mismatched types\n --> /rust/project/blad/src/viewer.rs:12:8\nerror: could not compile `kvist-blad` (lib) due to 1 previous error\n";
        let observe = |stderr: &str| {
            FailureSites::observe(
                context.source(),
                "cargo build --offline --locked",
                "",
                stderr,
            )
        };
        assert!(observe(external).external_only(&scope, false));
        assert!(
            observe(external)
                .describe(&scope, false)
                .contains("blad/src/viewer.rs")
        );
        assert!(
            !observe(&format!(
                "{external}\nerror[E0432]: bad import\n --> /rust/project/maerg/src/lib.rs:3:7"
            ))
            .external_only(&scope, false)
        );
        assert!(
            !observe(&format!(
                "{external}\nerror: failed to run custom build command"
            ))
            .external_only(&scope, false)
        );
        assert!(
            !observe(&format!("{external}\n[... middle omitted ...]\n"))
                .external_only(&scope, false)
        );
        let format = FailureSites::observe(
            context.source(),
            "cargo fmt --check",
            "Diff in /rust/project/tests/maerg/contract.rs:43:\n",
            "",
        );
        assert!(format.external_only(&scope, false));
        assert!(format.includes_suite(Path::new("tests/maerg")));
        assert!(!format.external_only(
            &[AttemptWriteScope {
                path: "tests/maerg".into(),
                pre_digest: String::new(),
            }],
            true
        ));
        for root in [&context.project_dir, &context.component_dir] {
            std::fs::create_dir_all(root.join("src")).unwrap();
            std::fs::write(root.join("src/lib.rs"), "").unwrap();
        }
        assert!(
            !observe("error: ambiguous relative location\n --> src/lib.rs:1:1")
                .external_only(&scope, false)
        );
    }

    #[test]
    fn rustfmt_parse_errors_are_attributed_only_when_every_error_has_a_known_path() {
        let context = TaskContext {
            project_dir: "/project".into(),
            component_dir: "/project/maerg".into(),
            component_path: "maerg".into(),
        };
        let scope = [AttemptWriteScope {
            path: "maerg/src".into(),
            pre_digest: String::new(),
        }];
        let parse = "error: this file contains an unclosed delimiter\n   --> /rust/project/tests/maerg/contract.rs:317:2\n";
        let observe = |stdout: &str, stderr: &str| {
            FailureSites::observe(context.source(), "cargo fmt --check", stdout, stderr)
        };
        assert!(observe("", parse).external_only(&scope, false));
        assert!(observe("", parse).includes_suite(Path::new("tests/maerg")));
        assert!(
            !observe("Diff in /rust/project/maerg/src/lib.rs:1:\n", parse)
                .external_only(&scope, false)
        );
        assert!(
            !observe(
                "",
                &format!("{parse}error: rustfmt failed for unknown reasons")
            )
            .external_only(&scope, false)
        );
        assert!(!observe("Diff in incomplete header\n", parse).external_only(&scope, false));
    }

    #[test]
    fn source_blind_compile_diagnostic_admits_only_owned_locations_and_error_code() {
        let context = TaskContext {
            project_dir: "/project".into(),
            component_dir: "/project/maerg".into(),
            component_path: "maerg".into(),
        };
        let scope = [AttemptWriteScope {
            path: "tests/maerg".into(),
            pre_digest: String::new(),
        }];
        let command = "cargo clippy --all-targets";
        let diagnose = |stderr: &str| {
            FailureSites::observe(context.source(), command, "", stderr)
                .suite_compile_diagnostic(command, &scope)
        };
        let owned = "error[E0308]: free-form diagnostic\n --> /rust/project/tests/maerg/contract.rs:8:12\n  | implementation excerpt\n";
        assert_eq!(
            diagnose(owned).as_deref(),
            Some("E0308 at tests/contract.rs:8:12")
        );
        assert_eq!(
            diagnose(&owned.replace("error[E0308]", "error")).as_deref(),
            Some("Rust compile error at tests/contract.rs:8:12")
        );
        assert_eq!(
            diagnose(&format!(
                "{owned}error: external\n --> /rust/project/maerg/src/lib.rs:3:7\n"
            )),
            None
        );
    }

    #[test]
    fn test_compile_failures_outside_the_write_scope_are_external() {
        let project = tempfile::tempdir().unwrap();
        let component_dir = project.path().join("maerg");
        let context = TaskContext {
            project_dir: project.path().to_owned(),
            component_dir,
            component_path: "maerg".into(),
        };
        std::fs::create_dir_all(project.path().join("tests/maerg")).unwrap();
        std::fs::write(project.path().join("tests/maerg/contract.rs"), "").unwrap();
        let scope = [AttemptWriteScope {
            path: "maerg/src".into(),
            pre_digest: String::new(),
        }];
        let observe = |stdout: &str, stderr: &str| {
            FailureSites::observe(
                context.source(),
                "cargo test --offline --locked",
                stdout,
                stderr,
            )
        };
        // A compile failure of a test target is attributed by its
        // diagnostic location, so another component's broken suite does
        // not hold this task back.
        let compile = "error[E0308]: mismatched types\n --> /rust/project/tests/maerg/contract.rs:317:2\nerror: could not compile `kvist-maerg` (test \"kvist-contract\") due to 1 previous error\n";
        let sites = observe("", compile);
        assert!(
            sites.external_only(&scope, false),
            "{}",
            sites.describe(&scope, false)
        );
        assert!(
            sites
                .describe(&scope, false)
                .contains("tests/maerg/contract.rs")
        );
        // An ordinary assertion panic stays in scope even when it is
        // located outside the write scope: the suite may expose a defect
        // in the implementation under test.
        let assertion = "test suite::case ... FAILED\nthread 'suite::case' (1) panicked at /rust/project/tests/maerg/contract.rs:12:8:\nassertion failed\ntest result: FAILED. 0 passed; 1 failed\n";
        assert!(!observe(assertion, "").external_only(&scope, false));
    }

    fn outcome() -> VerificationResult {
        VerificationResult {
            success: false,
            command: "test".into(),
            exit_code: Some(1),
            timed_out: false,
            output_limit_exceeded: false,
            cancelled: false,
            process_limit_exceeded: false,
            nested_sandbox: false,
            tests_failed: false,
            named_unobserved: Vec::new(),
            stdout: "failure".into(),
            stderr: String::new(),
        }
    }

    #[test]
    fn broker_diagnostics_rebase_owned_locations_without_rewriting_external_paths() {
        let project = tempfile::tempdir().unwrap();
        let context = TaskContext {
            project_dir: project.path().to_owned(),
            component_dir: project.path().join("maerg"),
            component_path: "maerg".into(),
        };
        std::fs::create_dir_all(context.component_dir.join("src")).unwrap();
        std::fs::write(context.component_dir.join("src/lib.rs"), "").unwrap();
        let outcome = VerificationResult {
            stdout: "Diff in /rust/project/maerg/tests/cli.rs:15:\n".into(),
            stderr: " --> maerg/src/lib.rs:3:7\n ::: /rust/project/blad/src/lib.rs:4:2\n".into(),
            ..outcome()
        };
        let rebased = broker_diagnostics(&outcome, context.source(), None);
        assert_eq!(rebased.stdout, "Diff in tests/cli.rs:15:\n");
        assert_eq!(
            rebased.stderr,
            " --> src/lib.rs:3:7\n ::: /rust/project/blad/src/lib.rs:4:2\n"
        );
    }

    #[test]
    fn failed_external_fixture_gets_an_owner_but_assertions_do_not() {
        let project = tempfile::tempdir().unwrap();
        let context = TaskContext {
            project_dir: project.path().to_owned(),
            component_dir: project.path().join("maerg"),
            component_path: "maerg".into(),
        };
        let suite = project.path().join("tests/maerg");
        std::fs::create_dir_all(&suite).unwrap();
        std::fs::write(suite.join("detached.rs"), "").unwrap();
        let scope = [AttemptWriteScope {
            path: "maerg/src".into(),
            pre_digest: String::new(),
        }];
        let output = |message: &str| {
            format!(
                "test detached::fixture ... FAILED\nthread 'detached::fixture' (5) panicked at tests/maerg/detached.rs:880:5:\n{message}\ntest result: FAILED. 0 passed; 1 failed\n"
            )
        };
        let prerequisite = output(
            "detached shelf fixture requires the outer Linux host Rust lane: launch `/usr/bin/rustup show active-toolchain`: No such file or directory (os error 2)",
        );
        let observe = |stdout: &str| {
            FailureSites::observe(
                context.source(),
                "cargo test --offline --locked",
                stdout,
                "",
            )
        };
        let sites = observe(&prerequisite);
        assert!(sites.external_only(&scope, false));
        assert!(
            sites
                .describe(&scope, false)
                .contains("tests/maerg/detached.rs")
        );
        assert!(
            !observe(&output(
                "assertion failed: implementation behaved incorrectly"
            ))
            .external_only(&scope, false)
        );
        assert!(
            !observe(&output("called `Result::unwrap()` on an `Err` value: Os { code: 2, kind: NotFound, message: \"No such file or directory\" }"))
                .external_only(&scope, false)
        );
        assert!(
            !observe(&format!("{prerequisite}\ntest second ... FAILED"))
                .external_only(&scope, false)
        );

        let outcome = VerificationResult {
            stdout: prerequisite,
            ..outcome()
        };
        let writer = broker_diagnostics(&outcome, context.source(), Some(&suite));
        assert!(
            writer
                .stdout
                .contains("panicked at tests/detached.rs:880:5:")
        );
        let implementer = broker_diagnostics(&outcome, context.source(), None);
        assert_eq!(implementer.stdout, outcome.stdout);
    }

    #[test]
    fn failure_excerpt_keeps_final_assertions_and_redacts_across_clip_boundaries() {
        let input = format!(
            "cargo test\n{}{}\nassertion failed: final case\n",
            "secret".repeat(38),
            "é".repeat(50)
        );
        let excerpt = failure_excerpt(input, &["secret".into()], 100);
        assert!(excerpt.len() <= 100);
        assert!(!excerpt.contains("secret"));
        assert!(excerpt.starts_with("cargo test\n"));
        assert!(excerpt.ends_with("assertion failed: final case\n"));
    }

    #[test]
    fn failed_test_output_finds_panics_in_the_clipped_middle() {
        let passing = "test passing ... ok\n".repeat(200);
        let raw = format!(
            "{passing}test fixture::denial ... FAILED\n{passing}\
             thread 'fixture::denial' (5) panicked at tests/example.rs:7:9:\n\
             assertion failed with secret\n{passing}test result: FAILED. 400 passed; 1 failed\n"
        );
        let output = failed_test_output(raw, &["secret".into()], 700);
        assert!(output.starts_with("Failing libtest cases (1 observed):"));
        assert!(
            output.contains("fixture::denial panicked at tests/example.rs:7:9: assertion failed")
        );
        assert!(output.contains("test result: FAILED."));
        assert!(!output.contains("secret"));
        assert!(output.len() <= 700);
    }

    #[test]
    fn phase4_recurrence_binds_every_complete_outcome_field_and_revisions() {
        let original = outcome();
        let revisions = ("source".to_owned(), "tests".to_owned());
        let mut history = RepairHistory::default();
        assert!(!history.recurring(&original, &revisions));
        for changed in [
            VerificationResult {
                command: "other test".into(),
                ..original.clone()
            },
            VerificationResult {
                exit_code: Some(2),
                ..original.clone()
            },
            VerificationResult {
                success: true,
                ..original.clone()
            },
            VerificationResult {
                timed_out: true,
                ..original.clone()
            },
            VerificationResult {
                output_limit_exceeded: true,
                ..original.clone()
            },
            VerificationResult {
                cancelled: true,
                ..original.clone()
            },
            VerificationResult {
                stdout: "new stdout".into(),
                ..original.clone()
            },
            VerificationResult {
                stderr: "new stderr".into(),
                ..original.clone()
            },
        ] {
            assert!(!history.recurring(&changed, &revisions));
            assert!(history.recurring(&changed, &revisions));
        }
        assert!(!history.recurring(&original, &("changed source".into(), "tests".into())));
        assert!(!history.recurring(&original, &("source".into(), "changed tests".into())));
        assert!(
            history.recurring(&original, &revisions),
            "cycling back is not progress"
        );
    }

    #[test]
    fn authoring_guidance_steers_to_the_lane_without_weakening_authority() {
        // Teach the correct lane before a nested refusal can occur.
        assert!(AUTHORING_NESTING_GUIDANCE.contains("Do not launch Galla from protected tests"));
        // Steer toward portable assertions in the existing sandbox.
        assert!(AUTHORING_NESTING_GUIDANCE.contains("portable assertions"));
        // A required host lane is a reported prerequisite, never an invitation to nest.
        assert!(AUTHORING_NESTING_GUIDANCE.contains("outer host-lane prerequisite"));
        // The steer never relaxes the recovery bounds: no skipping or weakening.
        assert!(!AUTHORING_NESTING_GUIDANCE.contains("skip"));
        assert!(!AUTHORING_NESTING_GUIDANCE.contains("ignore"));
    }

    #[test]
    fn reports_nesting_matches_only_the_full_galla_diagnostic() {
        let diagnostic = galla::context::NESTING_DIAGNOSTIC;
        // The complete diagnostic is detected on either stream.
        assert!(reports_nesting(diagnostic.as_bytes(), b""));
        assert!(reports_nesting(b"", diagnostic.as_bytes()));
        // The diagnostic embedded in surrounding harness output is detected.
        assert!(reports_nesting(
            format!("test result: FAILED\n{diagnostic}\n").as_bytes(),
            b"",
        ));
        // A truncated diagnostic (a proper prefix) is not the full signal.
        let prefix: String = diagnostic
            .chars()
            .take(diagnostic.chars().count() - 1)
            .collect();
        assert!(!reports_nesting(prefix.as_bytes(), b""));
        assert!(!reports_nesting(b"", prefix.as_bytes()));
        // Empty or unrelated output never reports nesting.
        assert!(!reports_nesting(b"", b""));
        assert!(!reports_nesting(
            b"test result: FAILED. 0 passed; 1 failed",
            b""
        ));
    }
}
