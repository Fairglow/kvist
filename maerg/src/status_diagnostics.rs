//! Run diagnostics for `kvist status`.
//!
//! Status is read-only and guard-free, so this module only ever
//! *reads* evidence the run already retained: the per-phase
//! trajectory and event journals under `<component>/.kvist/runs`,
//! the attempt journal under `<component>/.kvist-attempts`, and
//! the verification logs under `<component>/.kvist/logs`. It never
//! opens a lock, never authenticates a shelf receipt, and never
//! invokes a model. Anything it cannot observe is reported as
//! `null` rather than inferred.
//!
//! Two views are built from the same evidence:
//!
//! - [`task_runs`] aggregates every retained attempt of one phase
//!   (the most recent attempt in detail, plus a total). This is
//!   what `kvist status COMPONENT TASK` reports.
//! - [`component_runs`] aggregates the same evidence for a whole
//!   component, so `kvist status COMPONENT` can show how the last
//!   pass went without enumerating every run.
//!
//! The event journals are the primary source: `sequence_accounting`
//! carries wall-clock elapsed time, `model_result` carries token
//! usage and timings, `tool_dispatch`/`tool_result`/`tool_failure`
//! carry the tool-call record, and `run_end` carries the
//! disposition. The trajectory journal is used only for the
//! session start instant and the final turn/token totals, which
//! the event journal does not repeat.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

/// Hard bound on how many retained run files one status call will
/// scan. A component that has run for months may hold thousands;
/// status must stay fast, so older evidence is reported through
/// the counts that still fit rather than by reading everything.
const MAX_RUN_FILES: usize = 400;

/// Hard bound on how many lines of one journal are read. A single
/// attempt is bounded by the 256-turn cap, so this is generous.
const MAX_JOURNAL_LINES: usize = 20_000;

/// The tool categories a run is summarised by. `other` catches
/// tools this build does not name; `applied` counts tool results
/// that actually executed, `failed` counts explicit failures and
/// not-executed results, so `applied + failed` need not equal the
/// number of dispatches when a result is ambiguous.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct ToolStats {
    dispatched: usize,
    applied: usize,
    failed: usize,
    by_category: BTreeMap<&'static str, usize>,
}

impl ToolStats {
    fn record_dispatch(&mut self, name: &str) {
        self.dispatched += 1;
        *self.by_category.entry(category_of(name)).or_default() += 1;
    }

    fn record_result(&mut self, applied: bool, _failed: bool) {
        if applied {
            self.applied += 1;
        }
    }
}

/// Maps a tool name to its display category.
fn category_of(name: &str) -> &'static str {
    match name {
        "read_file" => "read",
        "list_files" => "list",
        "search_files" => "search",
        "write_file" | "append_file" | "edit_file" | "apply_patch" => "write",
        "report_result" => "report",
        _ => "other",
    }
}

/// One retained attempt's measured behaviour.
#[derive(Debug, Default, Clone)]
struct AttemptStats {
    /// Session start, epoch seconds, from the trajectory journal.
    started_epoch: Option<u64>,
    /// Wall-clock duration of the attempt, from
    /// `sequence_accounting.elapsed_seconds`; falls back to the
    /// trajectory's first/last timestamps when absent.
    duration_seconds: Option<f64>,
    /// Turn count from the trajectory's `session_finish`.
    turns: Option<u64>,
    /// Token totals from the trajectory's `session_finish`.
    tokens_in: Option<u64>,
    tokens_out: Option<u64>,
    /// Number of `model_result` events carrying timings.
    timed_results: usize,
    /// Summed generation time across timed results, seconds.
    generation_seconds: f64,
    /// Summed prompt-evaluation time, seconds.
    prompt_seconds: f64,
    /// Number of context compactions observed.
    compactions: usize,
    /// Number of context rollovers observed.
    rollovers: usize,
    /// Number of task refocus interventions.
    refocuses: usize,
    /// Number of tool recoveries (argument revisions).
    tool_recoveries: usize,
    /// Disposition from `run_end`, when present.
    disposition: Option<String>,
    /// Whether the trajectory's `session_finish` reported success.
    success: Option<bool>,
    tools: ToolStats,
    /// Model name from the last `model_result`, when present.
    model: Option<String>,
}

impl AttemptStats {
    /// Prefill speed: prompt tokens evaluated per second.
    fn prompt_tokens_per_second(&self) -> Option<f64> {
        let tokens = self.tokens_in?;
        if self.prompt_seconds <= 0.0 {
            return None;
        }
        Some(tokens as f64 / self.prompt_seconds)
    }

    /// Generation speed: output tokens per second.
    fn generation_tokens_per_second(&self) -> Option<f64> {
        let tokens = self.tokens_out?;
        if self.generation_seconds <= 0.0 {
            return None;
        }
        Some(tokens as f64 / self.generation_seconds)
    }
}

/// A retained run file pair for one phase.
#[derive(Debug, Clone)]
struct RunFiles {
    /// Phase id (the file-name stem before the final `_`).
    task_id: String,
    /// Timestamp string from the file name (RFC 3339, no underscore).
    timestamp: String,
    trajectory: Option<PathBuf>,
    events: Option<PathBuf>,
    log: Option<PathBuf>,
}

/// Discovers retained run files for one component, newest first,
/// capped at [`MAX_RUN_FILES`].
fn discover_runs(component_dir: &Path) -> Vec<RunFiles> {
    let runs_dir = component_dir.join(".kvist").join("runs");
    let logs_dir = component_dir.join(".kvist").join("logs");
    let mut by_base: BTreeMap<String, RunFiles> = BTreeMap::new();
    let mut read_names = |dir: &Path, suffix: &str, slot: fn(&mut RunFiles, PathBuf)| {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            let Some(base) = name.strip_suffix(suffix) else {
                continue;
            };
            let Some((task_id, timestamp)) = base.rsplit_once('_') else {
                continue;
            };
            if task_id.is_empty() || timestamp.is_empty() {
                continue;
            }
            let entry = by_base.entry(base.to_owned()).or_insert_with(|| RunFiles {
                task_id: task_id.to_owned(),
                timestamp: timestamp.to_owned(),
                trajectory: None,
                events: None,
                log: None,
            });
            slot(entry, path);
        }
    };
    read_names(&runs_dir, ".trajectory.jsonl", |slot, path| {
        slot.trajectory = Some(path);
    });
    read_names(&runs_dir, ".events.jsonl", |slot, path| {
        slot.events = Some(path);
    });
    // Attempt logs are named `verify-<task-id>-<random>.log`,
    // not by run base. Attach one to the run whose task id is
    // the longest prefix of the log stem; a log with no matching
    // retained run is left to `verification_logs`, which lists
    // logs by prefix independently.
    if let Ok(entries) = fs::read_dir(&logs_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            let Some(stem) = name
                .strip_prefix("verify-")
                .and_then(|n| n.strip_suffix(".log"))
            else {
                continue;
            };
            let best = by_base
                .values()
                .filter(|slot| {
                    stem.strip_prefix(&slot.task_id)
                        .is_some_and(|rest| rest.starts_with('-') && !rest[1..].is_empty())
                })
                .max_by_key(|slot| slot.task_id.len());
            if let Some(best) = best {
                let key = format!("{}_{}", best.task_id, best.timestamp);
                if let Some(slot) = by_base.get_mut(&key) {
                    slot.log = Some(path);
                }
            }
        }
    }
    let mut runs: Vec<RunFiles> = by_base.into_values().collect();
    // The file-name timestamp is fixed-width RFC 3339, so
    // lexicographic order is chronological order.
    runs.sort_by(|a, b| b.timestamp.cmp(&a.timestamp));
    runs.truncate(MAX_RUN_FILES);
    runs
}

/// Reads up to [`MAX_JOURNAL_LINES`] JSON lines from `path`.
/// Malformed lines are skipped: journals are append-only evidence
/// and a torn last line must not hide the rest of the run.
fn read_journal(path: &Path) -> Vec<Value> {
    let Ok(contents) = fs::read_to_string(path) else {
        return Vec::new();
    };
    contents
        .lines()
        .take(MAX_JOURNAL_LINES)
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .collect()
}

fn event_of(line: &Value) -> Option<(&str, &Value)> {
    let event = line.get("event")?;
    let kind = event.get("type")?.as_str()?;
    Some((kind, event.get("data").unwrap_or(&Value::Null)))
}

/// Aggregates one attempt from its trajectory and event journals.
fn aggregate_attempt(files: &RunFiles) -> AttemptStats {
    let mut stats = AttemptStats::default();
    if let Some(trajectory) = &files.trajectory {
        for line in read_journal(trajectory) {
            match line.get("event").and_then(Value::as_str) {
                Some("session_start") => {
                    if let Some(ts) = line.get("timestamp").and_then(Value::as_u64) {
                        stats.started_epoch = Some(ts);
                    }
                }
                Some("session_finish") => {
                    stats.turns = line.get("total_turns").and_then(Value::as_u64);
                    stats.success = line.get("success").and_then(Value::as_bool);
                    // The trajectory carries only a combined total;
                    // the in/out split comes from the event journal.
                    if stats.tokens_in.is_none() {
                        stats.tokens_in = line.get("total_tokens").and_then(Value::as_u64);
                    }
                }
                _ => {}
            }
        }
    }
    if let Some(events) = &files.events {
        let mut elapsed: Option<f64> = None;
        // A failed call is reported twice: as a `tool_result`
        // marked not-executed and as a `tool_failure` event.
        // Count each call once, keyed by its call id.
        let mut failed_calls: BTreeSet<String> = BTreeSet::new();
        for line in read_journal(events) {
            let Some((kind, data)) = event_of(&line) else {
                continue;
            };
            match kind {
                "model_result" => {
                    if let Some(usage) = data.get("usage") {
                        stats.tokens_in = usage.get("input_tokens").and_then(Value::as_u64);
                        stats.tokens_out = usage.get("output_tokens").and_then(Value::as_u64);
                    }
                    if let Some(model) = data.get("model").and_then(Value::as_str) {
                        stats.model = Some(model.to_owned());
                    }
                    if let Some(timings) = data.get("timings") {
                        stats.timed_results += 1;
                        stats.generation_seconds += timings
                            .get("generation_seconds")
                            .and_then(Value::as_f64)
                            .unwrap_or(0.0);
                        stats.prompt_seconds += timings
                            .get("prompt_seconds")
                            .and_then(Value::as_f64)
                            .unwrap_or(0.0);
                    }
                }
                "model_accounting" => {
                    // Cumulative usage of this attempt is the
                    // authoritative in/out split when present.
                    if let Some(known) = data.get("known_usage") {
                        if let Some(input) = known.get("input_tokens").and_then(Value::as_u64) {
                            stats.tokens_in = Some(input);
                        }
                        if let Some(output) = known.get("output_tokens").and_then(Value::as_u64) {
                            stats.tokens_out = Some(output);
                        }
                    }
                }
                "tool_dispatch" => {
                    if let Some(name) = data.get("name").and_then(Value::as_str) {
                        stats.tools.record_dispatch(name);
                    }
                }
                "tool_result" => {
                    let call_id = data.get("call_id").and_then(Value::as_str).unwrap_or("");
                    let failed = data
                        .get("not_executed")
                        .and_then(Value::as_bool)
                        .unwrap_or(false)
                        || data.get("applied").and_then(Value::as_bool) == Some(false);
                    let applied = data.get("applied").and_then(Value::as_bool) == Some(true);
                    if failed && failed_calls.insert(call_id.to_owned()) {
                        stats.tools.failed += 1;
                    }
                    stats.tools.record_result(applied, false);
                }
                "tool_failure" => {
                    let call_id = data.get("call_id").and_then(Value::as_str).unwrap_or("");
                    if failed_calls.insert(call_id.to_owned()) {
                        stats.tools.failed += 1;
                    }
                }
                "context_compaction" => stats.compactions += 1,
                "context_rollover" => stats.rollovers += 1,
                "task_refocus" => stats.refocuses += 1,
                "tool_recovery" => stats.tool_recoveries += 1,
                "sequence_accounting" => {
                    elapsed = data.get("elapsed_seconds").and_then(Value::as_f64);
                }
                "run_end" => {
                    if let Some(disposition) = data.get("disposition").and_then(Value::as_str) {
                        stats.disposition = Some(disposition.to_owned());
                    }
                }
                _ => {}
            }
        }
        stats.duration_seconds = elapsed;
    }
    stats
}

/// Parses a run file-name timestamp back to an epoch second.
/// Run files stamp with dashes in the time part
/// (`2026-12-30T08-12-23Z`), not RFC 3339 colons, so normalise
/// the time part before parsing.
fn parse_rfc3339_epoch(timestamp: &str) -> Option<u64> {
    let (date, time) = timestamp.split_once('T')?;
    let time = time.strip_suffix('Z').unwrap_or(time);
    let mut parts = time.split('-');
    let (hours, minutes, seconds) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() {
        return None;
    }
    let normalised = format!("{date}T{hours}:{minutes}:{seconds}Z");
    let datetime = chrono::DateTime::parse_from_rfc3339(&normalised).ok()?;
    u64::try_from(datetime.timestamp()).ok()
}

/// Formats an epoch second as an RFC 3339 UTC instant, or `null`.
fn epoch_rfc3339(epoch: u64) -> Option<String> {
    let datetime = chrono::DateTime::from_timestamp(epoch as i64, 0)?;
    Some(datetime.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
}

/// File modification time of `path`, as an RFC 3339 instant.
fn modified_rfc3339(path: &Path) -> Option<String> {
    let modified = fs::metadata(path).ok()?.modified().ok()?;
    let epoch = modified.duration_since(UNIX_EPOCH).ok()?.as_secs();
    epoch_rfc3339(epoch)
}

fn duration_value(seconds: Option<f64>) -> Value {
    seconds.map_or(Value::Null, |seconds| json!({ "seconds": seconds }))
}

fn attempt_value(stats: &AttemptStats, files: &RunFiles) -> Value {
    let stopped = files
        .events
        .as_ref()
        .and_then(|path| modified_rfc3339(path))
        .or_else(|| {
            files
                .trajectory
                .as_ref()
                .and_then(|path| modified_rfc3339(path))
        });
    json!({
        "started_at": stats.started_epoch.and_then(epoch_rfc3339),
        "stopped_at": stopped,
        "duration": duration_value(stats.duration_seconds),
        "turns": stats.turns,
        "success": stats.success,
        "disposition": stats.disposition,
        "model": stats.model,
        "tokens": {
            "input": stats.tokens_in,
            "output": stats.tokens_out,
            "total": match (stats.tokens_in, stats.tokens_out) {
                (Some(input), Some(output)) => Some(input + output),
                _ => None,
            },
        },
        "speed": {
            "prompt_tokens_per_second": stats.prompt_tokens_per_second(),
            "generation_tokens_per_second": stats.generation_tokens_per_second(),
        },
        "compactions": stats.compactions,
        "rollovers": stats.rollovers,
        "refocuses": stats.refocuses,
        "tool_recoveries": stats.tool_recoveries,
        "tools": {
            "dispatched": stats.tools.dispatched,
            "applied": stats.tools.applied,
            "failed": stats.tools.failed,
            "by_category": stats.tools.by_category,
        },
        "trajectory": files.trajectory.as_ref().map(|path| path.display().to_string()),
        "events": files.events.as_ref().map(|path| path.display().to_string()),
        "log": files.log.as_ref().map(|path| path.display().to_string()),
    })
}

/// Whether a run file pair is an authoring attempt worth
/// summarising. `kvist decision … options` (and other advisory
/// reads) leave an events journal without a trajectory; those
/// are not attempts, and counting them would make a fresh
/// decision-options probe look like the latest attempt.
fn is_attempt(files: &RunFiles) -> bool {
    files.trajectory.is_some()
}

/// Summarises every retained attempt of one phase, newest first.
/// `phase_id` is the queue-local task id (for example
/// `bark-shell-implement-code`), which is what run files name.
pub fn task_runs(component_dir: &Path, phase_id: &str) -> Value {
    let runs: Vec<RunFiles> = discover_runs(component_dir)
        .into_iter()
        .filter(|run| run.task_id == phase_id && is_attempt(run))
        .collect();
    if runs.is_empty() {
        return json!({ "attempts": 0, "latest": Value::Null, "totals": Value::Null });
    }
    let mut attempts = Vec::new();
    let mut total_turns = 0u64;
    let mut total_tokens_in = 0u64;
    let mut total_tokens_out = 0u64;
    let mut total_duration = 0.0f64;
    let mut total_tools = 0usize;
    let mut total_failed = 0usize;
    let mut total_compactions = 0usize;
    let mut successes = 0usize;
    for files in &runs {
        let stats = aggregate_attempt(files);
        total_turns += stats.turns.unwrap_or(0);
        total_tokens_in += stats.tokens_in.unwrap_or(0);
        total_tokens_out += stats.tokens_out.unwrap_or(0);
        total_duration += stats.duration_seconds.unwrap_or(0.0);
        total_tools += stats.tools.dispatched;
        total_failed += stats.tools.failed;
        total_compactions += stats.compactions;
        successes += usize::from(stats.success == Some(true));
        attempts.push(attempt_value(&stats, files));
    }
    json!({
        "attempts": runs.len(),
        "latest": attempts.first().cloned().unwrap_or(Value::Null),
        "attempts_detail": attempts,
        "totals": {
            "turns": total_turns,
            "tokens_input": total_tokens_in,
            "tokens_output": total_tokens_out,
            "duration_seconds": total_duration,
            "tools_dispatched": total_tools,
            "tools_failed": total_failed,
            "compactions": total_compactions,
            "successful_attempts": successes,
        },
    })
}

/// How far back the level-2 roll-up reaches, in seconds. A
/// blanket `task run` pass is what a human wants to summarise;
/// unbounded history would make the numbers describe months, not
/// the last pass. Attempts older than this are still reachable
/// at level 3.
const ROLLUP_WINDOW_SECONDS: u64 = 12 * 60 * 60;

/// Summarises the retained attempts of a whole component from
/// the last [`ROLLUP_WINDOW_SECONDS`]: how many phases were
/// attempted, how many succeeded, and the token/turn totals,
/// plus the newest attempt per phase. This is the level-2
/// roll-up; per-phase detail stays at level 3.
pub fn component_runs(component_dir: &Path, limit: usize) -> Value {
    let runs: Vec<RunFiles> = discover_runs(component_dir)
        .into_iter()
        .filter(is_attempt)
        .filter(|run| {
            // File-name timestamps are RFC 3339; keep runs whose
            // timestamp string is not older than the window by
            // comparing against the current instant rendered the
            // same way. Unparseable stamps stay in: evidence is
            // better than silence.
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            let cutoff = now.saturating_sub(ROLLUP_WINDOW_SECONDS);
            let Some(epoch) = parse_rfc3339_epoch(&run.timestamp) else {
                return true;
            };
            epoch >= cutoff
        })
        .collect();
    let mut phases: BTreeSet<&str> = BTreeSet::new();
    let mut successes = 0usize;
    let mut total_turns = 0u64;
    let mut total_tokens_in = 0u64;
    let mut total_tokens_out = 0u64;
    let mut total_duration = 0.0f64;
    let mut total_tools = 0usize;
    let mut total_failed = 0usize;
    let mut total_compactions = 0usize;
    let mut latest: Vec<Value> = Vec::new();
    let mut seen_phase: BTreeSet<&str> = BTreeSet::new();
    for files in &runs {
        phases.insert(&files.task_id);
        let stats = aggregate_attempt(files);
        total_turns += stats.turns.unwrap_or(0);
        total_tokens_in += stats.tokens_in.unwrap_or(0);
        total_tokens_out += stats.tokens_out.unwrap_or(0);
        total_duration += stats.duration_seconds.unwrap_or(0.0);
        total_tools += stats.tools.dispatched;
        total_failed += stats.tools.failed;
        total_compactions += stats.compactions;
        successes += usize::from(stats.success == Some(true));
        if seen_phase.insert(&files.task_id) && latest.len() < limit {
            let mut value = attempt_value(&stats, files);
            value["phase"] = json!(files.task_id);
            latest.push(value);
        }
    }
    json!({
        "attempts": runs.len(),
        "phases_attempted": phases.len(),
        "successful_attempts": successes,
        "totals": {
            "turns": total_turns,
            "tokens_input": total_tokens_in,
            "tokens_output": total_tokens_out,
            "duration_seconds": total_duration,
            "tools_dispatched": total_tools,
            "tools_failed": total_failed,
            "compactions": total_compactions,
        },
        "latest_by_phase": latest,
    })
}

/// The newest verification log for a phase, when one exists.
/// Verification logs are named `verify-<run>-<random>.log` and are
/// retained under `<component>/.kvist/logs`.
pub fn verification_logs(component_dir: &Path, phase_id: &str) -> Vec<String> {
    let logs_dir = component_dir.join(".kvist").join("logs");
    let prefix = format!("verify-{phase_id}-");
    let mut paths: Vec<PathBuf> = Vec::new();
    if let Ok(entries) = fs::read_dir(&logs_dir) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with(&prefix) && name.ends_with(".log") {
                paths.push(entry.path());
            }
        }
    }
    paths.sort_by(|a, b| {
        let modified = |path: &Path| fs::metadata(path).and_then(|m| m.modified()).ok();
        modified(b).cmp(&modified(a))
    });
    paths
        .iter()
        .take(3)
        .map(|path| path.display().to_string())
        .collect()
}

/// The attempt journal path for a phase, when the journal exists.
pub fn attempt_journal(component_dir: &Path, phase_id: &str) -> Option<String> {
    let path = component_dir
        .join(".kvist-attempts")
        .join(format!("{phase_id}.jsonl"));
    path.is_file().then(|| path.display().to_string())
}

/// The human-readable attention brief for a phase, when one was
/// written. Attention files are named `<phase-id>.md` and
/// superseded briefs are hash-named siblings in the same directory.
pub fn attention_brief(component_dir: &Path, phase_id: &str) -> Option<String> {
    let path = component_dir
        .join(".kvist")
        .join("attention")
        .join(format!("{phase_id}.md"));
    path.is_file().then(|| path.display().to_string())
}

/// How long a run lasted, as a `Duration`, for callers that want
/// the arithmetic rather than the JSON view. Kept for tests and
/// for future callers; status itself reports seconds.
#[allow(dead_code)]
pub fn duration_of(seconds: f64) -> Duration {
    Duration::from_secs_f64(seconds.max(0.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path, contents: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }

    /// Run-file stamp for the fixture: one minute before the
    /// current instant, in the dash-separated time format run
    /// files use. `component_runs` only rolls up runs inside its
    /// 12-hour window, so a fixed historical stamp ages out of
    /// that window and the roll-up test fails with time.
    fn fixture_stamp() -> String {
        let epoch = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|elapsed| elapsed.as_secs().saturating_sub(60))
            .unwrap_or(0);
        epoch_rfc3339(epoch)
            .unwrap_or_default()
            .replacen(':', "-", 2)
    }

    fn fixture() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let component = dir.path().join("maerg");
        let runs = component.join(".kvist").join("runs");
        let stamp = fixture_stamp();
        write(
            &runs.join(format!("task-a-implement-code_{stamp}.trajectory.jsonl")),
            concat!(
                "{\"event\":\"session_start\",\"session_id\":\"s1\",\"task_id\":\"task-a-implement-code\",\"timestamp\":1798610000}\n",
                "{\"event\":\"turn_start\",\"turn\":1,\"timestamp\":1798610001}\n",
                "{\"event\":\"turn_finish\",\"turn\":1,\"output_tokens\":10,\"finish_reason\":\"stop\"}\n",
                "{\"event\":\"session_finish\",\"session_id\":\"s1\",\"task_id\":\"task-a-implement-code\",\"total_turns\":2,\"total_tokens\":120,\"success\":true}\n",
            ),
        );
        write(
            &runs.join(format!("task-a-implement-code_{stamp}.events.jsonl")),
            concat!(
                "{\"schema_version\":1,\"run_id\":\"r1\",\"sequence\":1,\"event\":{\"type\":\"model_result\",\"data\":{\"model\":\"m1\",\"usage\":{\"input_tokens\":100,\"output_tokens\":20,\"total_tokens\":120},\"timings\":{\"prompt_seconds\":2.0,\"generation_seconds\":1.0}}}}\n",
                "{\"schema_version\":1,\"run_id\":\"r1\",\"sequence\":2,\"event\":{\"type\":\"model_accounting\",\"data\":{\"known_usage\":{\"input_tokens\":100,\"output_tokens\":20,\"total_tokens\":120},\"cumulative_usage\":{\"input_tokens\":100,\"output_tokens\":20,\"total_tokens\":120}}}}\n",
                "{\"schema_version\":1,\"run_id\":\"r1\",\"sequence\":3,\"event\":{\"type\":\"tool_dispatch\",\"data\":{\"name\":\"read_file\"}}}\n",
                "{\"schema_version\":1,\"run_id\":\"r1\",\"sequence\":4,\"event\":{\"type\":\"tool_result\",\"data\":{\"name\":\"read_file\",\"applied\":true}}}\n",
                "{\"schema_version\":1,\"run_id\":\"r1\",\"sequence\":5,\"event\":{\"type\":\"tool_failure\",\"data\":{\"name\":\"write_file\"}}}\n",
                "{\"schema_version\":1,\"run_id\":\"r1\",\"sequence\":6,\"event\":{\"type\":\"context_compaction\",\"data\":{}}}\n",
                "{\"schema_version\":1,\"run_id\":\"r1\",\"sequence\":7,\"event\":{\"type\":\"sequence_accounting\",\"data\":{\"elapsed_seconds\":60.0}}}\n",
                "{\"schema_version\":1,\"run_id\":\"r1\",\"sequence\":8,\"event\":{\"type\":\"run_end\",\"data\":{\"disposition\":\"completed\"}}}\n",
            ),
        );
        write(
            &component
                .join(".kvist")
                .join("logs")
                .join("verify-task-a-implement-code-abc123.log"),
            "verification output\n",
        );
        dir
    }

    #[test]
    fn task_runs_aggregates_trajectory_and_events() {
        let dir = fixture();
        let component = dir.path().join("maerg");
        let value = task_runs(&component, "task-a-implement-code");
        assert_eq!(value["attempts"], 1);
        let latest = &value["latest"];
        assert_eq!(latest["started_at"], "2026-12-30T05:53:20Z");
        assert_eq!(latest["duration"]["seconds"], 60.0);
        assert_eq!(latest["turns"], 2);
        assert_eq!(latest["success"], true);
        assert_eq!(latest["disposition"], "completed");
        assert_eq!(latest["tokens"]["input"], 100);
        assert_eq!(latest["tokens"]["output"], 20);
        assert_eq!(latest["tokens"]["total"], 120);
        assert_eq!(latest["speed"]["prompt_tokens_per_second"], 50.0);
        assert_eq!(latest["speed"]["generation_tokens_per_second"], 20.0);
        assert_eq!(latest["compactions"], 1);
        assert_eq!(latest["tools"]["dispatched"], 1);
        assert_eq!(latest["tools"]["applied"], 1);
        assert_eq!(latest["tools"]["failed"], 1);
        assert_eq!(latest["tools"]["by_category"]["read"], 1);
        assert!(latest["log"].as_str().unwrap().ends_with(".log"));
        assert_eq!(value["totals"]["turns"], 2);
    }

    #[test]
    fn run_file_timestamps_parse_dash_time_parts() {
        assert_eq!(
            parse_rfc3339_epoch("2026-12-30T08-12-23Z"),
            Some(1798618343)
        );
        assert_eq!(parse_rfc3339_epoch("2026-12-30T08:12:23Z"), None);
        assert_eq!(parse_rfc3339_epoch("not-a-timestamp"), None);
    }

    #[test]
    fn task_runs_reports_no_attempts_without_inference() {
        let dir = fixture();
        let component = dir.path().join("maerg");
        let value = task_runs(&component, "never-ran");
        assert_eq!(value["attempts"], 0);
        assert_eq!(value["latest"], Value::Null);
    }

    #[test]
    fn component_runs_rolls_up_phases() {
        let dir = fixture();
        let component = dir.path().join("maerg");
        let value = component_runs(&component, 5);
        assert_eq!(value["attempts"], 1);
        assert_eq!(value["phases_attempted"], 1);
        assert_eq!(value["successful_attempts"], 1);
        assert_eq!(
            value["latest_by_phase"][0]["phase"],
            "task-a-implement-code"
        );
    }

    #[test]
    fn component_runs_excludes_attempts_outside_the_window() {
        // A retained attempt stamped two days ago must stay
        // reachable at level 3 but fall out of the level-2
        // roll-up, whose window is 12 hours.
        let dir = fixture();
        let component = dir.path().join("maerg");
        let runs = component.join(".kvist").join("runs");
        write(
            &runs.join("task-a-implement-code_2020-01-01T00-00-00Z.trajectory.jsonl"),
            "{\"event\":\"session_finish\",\"session_id\":\"s0\",\"task_id\":\"task-a-implement-code\",\"total_turns\":1,\"total_tokens\":10,\"success\":true}\n",
        );
        let value = component_runs(&component, 5);
        assert_eq!(value["attempts"], 1);
        assert_eq!(value["totals"]["turns"], 2);
        let level_three = task_runs(&component, "task-a-implement-code");
        assert_eq!(level_three["attempts"], 2);
    }

    #[test]
    fn verification_logs_lists_newest_first() {
        let dir = fixture();
        let component = dir.path().join("maerg");
        let logs = verification_logs(&component, "task-a-implement-code");
        assert_eq!(logs.len(), 1);
        assert!(logs[0].ends_with("verify-task-a-implement-code-abc123.log"));
        assert!(verification_logs(&component, "other").is_empty());
    }
}
