//! Forma: proposal lifecycle, canonical digests, drift detection, and store.
//!
//! Operational proposals reside in `<project>/.kvist/proposals/RFC-XXXX/`
//! containing pure CommonMark `proposal.md` and Maerg-owned `metadata.json`
//! (`schema_version: 1`). Status, revisions, digests, review receipts,
//! dispositions, and delivery slices live exclusively in `metadata.json`.

use std::{
    collections::BTreeMap,
    fmt::{self, Write as _},
    fs,
    path::{Path, PathBuf},
};

use chrono::{SecondsFormat, Utc};
use clap::ValueEnum;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{
    KvistError, Result,
    file_io::{read_text_bounded, replace_file_atomically, write_new_file_atomically},
    filesystem::is_link_like,
};

/// Current metadata schema version for Forma proposals.
pub const PROPOSAL_SCHEMA_VERSION: u32 = 1;

/// Relative directory under a project root storing operational Forma proposals.
pub const PROPOSALS_REL_DIR: &str = ".kvist/proposals";

/// Maximum allowed byte size for `proposal.md`. Sanity bound only:
/// a large proposal must still be recordable.
pub const MAX_PROPOSAL_MARKDOWN_BYTES: usize = 2 * 1024 * 1024;

/// Maximum allowed byte size for `metadata.json`.
pub const MAX_METADATA_JSON_BYTES: usize = 512 * 1024;

/// Classification of a Forma proposal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ValueEnum)]
#[serde(rename_all = "snake_case")]
#[value(rename_all = "snake_case")]
pub enum ProposalKind {
    /// Initial vision, architecture, root contract, and topology for a new project.
    GreenfieldProject,
    /// Material product or architectural direction change.
    DirectionChange,
    /// Consumer-visible interface, schema, CLI, or semantic contract change.
    ContractChange,
    /// Adding, splitting, merging, or retiring components.
    TopologyChange,
    /// Direction change escalated from a paused Sovra decision.
    DecisionEscalation,
}

impl fmt::Display for ProposalKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::GreenfieldProject => "greenfield_project",
            Self::DirectionChange => "direction_change",
            Self::ContractChange => "contract_change",
            Self::TopologyChange => "topology_change",
            Self::DecisionEscalation => "decision_escalation",
        })
    }
}

/// Origin of the current proposal revision's content.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ValueEnum)]
#[serde(rename_all = "snake_case")]
#[value(rename_all = "snake_case")]
pub enum ProposalProvenance {
    /// Authored or edited directly by the human operator.
    User,
    /// Drafted by the architect role.
    Architect,
    /// Drafted via navigator assistance.
    Navigator,
}

impl fmt::Display for ProposalProvenance {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::User => "user",
            Self::Architect => "architect",
            Self::Navigator => "navigator",
        })
    }
}

/// Governance lifecycle state of a Forma proposal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ValueEnum)]
#[serde(rename_all = "snake_case")]
#[value(rename_all = "snake_case")]
pub enum ProposalStatus {
    /// Editable draft; no downstream delivery allowed.
    Draft,
    /// Revision frozen for advisory review.
    InReview,
    /// Direction accepted by human operator; unlocks delivery slice staging.
    Accepted,
    /// Direction rejected by human operator (terminal, immutable).
    Rejected,
    /// Withdrawn by human operator (terminal, immutable).
    Withdrawn,
    /// Replaced by a newer accepted proposal (terminal, immutable).
    Superseded,
    /// All non-retired delivery slices verified and closed (terminal, immutable).
    Delivered,
}

impl ProposalStatus {
    /// Returns whether this status is a terminal immutable archive state.
    pub const fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::Rejected | Self::Withdrawn | Self::Superseded | Self::Delivered
        )
    }
}

impl fmt::Display for ProposalStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Draft => "draft",
            Self::InReview => "in_review",
            Self::Accepted => "accepted",
            Self::Rejected => "rejected",
            Self::Withdrawn => "withdrawn",
            Self::Superseded => "superseded",
            Self::Delivered => "delivered",
        })
    }
}

/// Role performing an advisory proposal review.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ValueEnum)]
#[serde(rename_all = "kebab-case")]
#[value(rename_all = "kebab-case")]
pub enum ReviewRole {
    /// System architect role.
    Architect,
    /// Independent security reviewer role.
    SecurityReviewer,
    /// Human operator review.
    Operator,
}

impl fmt::Display for ReviewRole {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Architect => "architect",
            Self::SecurityReviewer => "security-reviewer",
            Self::Operator => "operator",
        })
    }
}

/// Nonbinding advisory review verdict.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ValueEnum)]
#[serde(rename_all = "snake_case")]
#[value(rename_all = "snake_case")]
pub enum ReviewVerdict {
    /// No blocking concerns identified.
    Ready,
    /// Nonbinding concerns recorded for operator consideration.
    ConcernsNoted,
    /// Reviewer advises revising the proposal before acceptance.
    RecommendRevise,
}

impl fmt::Display for ReviewVerdict {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Ready => "ready",
            Self::ConcernsNoted => "concerns_noted",
            Self::RecommendRevise => "recommend_revise",
        })
    }
}

/// Recorded advisory review receipt bound to an exact proposal revision and digest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewReceipt {
    /// Unique identifier for this review entry within the proposal.
    pub review_id: String,
    /// Exact proposal revision reviewed.
    pub revision: u32,
    /// Exact canonical subject digest reviewed.
    pub digest: String,
    /// Role under which the review was performed.
    pub role: ReviewRole,
    /// Reviewer profile or operator identity.
    pub reviewer: String,
    /// Nonbinding advisory verdict.
    pub verdict: ReviewVerdict,
    /// Number of recorded findings.
    pub findings_count: u32,
    /// Optional concise summary of review notes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    /// Digest over the review payload or report.
    pub receipt_digest: String,
    /// RFC 3339 UTC timestamp when review was recorded.
    pub reviewed_at: String,
    /// Optional RFC 3339 UTC timestamp when operator acknowledged the review.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acknowledged_at: Option<String>,
}

/// Explicit operator disposition recorded on acceptance, rejection, withdrawal,
/// superseding, or closure.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Disposition {
    /// Recorded governance decision (`accepted`, `rejected`, `withdrawn`,
    /// `superseded`, or `delivered`).
    pub decision: ProposalStatus,
    /// Exact proposal revision at decision time.
    pub revision: u32,
    /// Exact canonical subject digest at decision time.
    pub digest: String,
    /// Human rationale or closure summary.
    pub rationale: String,
    /// Optional explicit exception recorded when bypassing advisory review.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exception: Option<String>,
    /// Operator identity.
    pub decided_by: String,
    /// RFC 3339 UTC timestamp of decision.
    pub decided_at: String,
}

/// Classification of a Forma delivery slice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ValueEnum)]
#[serde(rename_all = "snake_case")]
#[value(rename_all = "snake_case")]
pub enum DeliverySliceKind {
    /// Root intent and workspace bootstrap files (`VISION.md`, `ARCHITECTURE.md`, `ROOT_CONTRACT.md`, etc.).
    RootDocuments,
    /// Numbered ADR under `docs/decisions/`.
    Adr,
    /// New component directory, build manifest stub, and initial intent bundle.
    ComponentBootstrap,
    /// Maerg `NewWorkPlan` updating an existing component's intent/queue.
    ComponentDelivery,
    /// Linked Sovra `DecisionPlan` resolving a paused task.
    SovraLink,
}

/// Progress status of an individual delivery slice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ValueEnum)]
#[serde(rename_all = "snake_case")]
#[value(rename_all = "snake_case")]
pub enum DeliverySliceStatus {
    /// Slice defined but not yet staged.
    Unscheduled,
    /// Exact preview staged as a frozen `ActionDescriptor`.
    Staged,
    /// Applied to Maerg's authoritative store / task ledger.
    Scheduled,
    /// Tasks actively executing.
    InProgress,
    /// Blocked on a prerequisite, pause, or recovery fence.
    Blocked,
    /// Verified complete.
    Completed,
    /// Explicitly retired/cancelled.
    Retired,
}

/// A single ordered delivery slice derived from an accepted Forma proposal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeliverySlice {
    /// Stable slice identifier within the proposal.
    pub slice_id: String,
    /// Typed slice kind determining the authoritative Maerg target.
    pub kind: DeliverySliceKind,
    /// Target component path, or `None` for project-root / ADR slices.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_component: Option<String>,
    /// Deterministic delivery sequence position (1-based).
    pub sequence_order: u32,
    /// Prerequisite `slice_id` entries that must complete before this slice.
    #[serde(default)]
    pub depends_on: Vec<String>,
    /// Independent slice progress status.
    pub status: DeliverySliceStatus,
    /// Optional Maerg plan identifier once staged/applied.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan_id: Option<String>,
    /// Optional SHA-256 digest of the frozen plan preview.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan_digest: Option<String>,
    /// Public task IDs created or updated by this slice.
    #[serde(default)]
    pub linked_tasks: Vec<String>,
}

/// Cross-link connecting a Forma proposal to a paused Sovra decision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SovraLink {
    /// Component owning the paused task.
    pub component: String,
    /// Paused task public ID.
    pub task_id: String,
    /// Optional Sovra decision plan ID bound to this proposal revision.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision_plan_id: Option<String>,
    /// Proposal revision bound to the Sovra decision.
    pub bound_revision: u32,
}

/// Authoritative typed metadata persisted at `.kvist/proposals/RFC-XXXX/metadata.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProposalMetadata {
    /// Metadata schema version (`1`).
    pub schema_version: u32,
    /// Canonical proposal identifier (`RFC-0001`).
    pub proposal_id: String,
    /// Monotonic revision counter starting at `1`.
    pub revision: u32,
    /// Canonical subject digest over identity, revision, metadata, and `content_sha256`.
    pub digest: String,
    /// SHA-256 digest of the raw UTF-8 bytes of `proposal.md`.
    pub content_sha256: String,
    /// Human-readable title.
    pub title: String,
    /// Classification of the proposal.
    pub kind: ProposalKind,
    /// Sorted, deduplicated list of affected components.
    #[serde(default)]
    pub target_components: Vec<String>,
    /// Origin of the current revision.
    pub provenance: ProposalProvenance,
    /// Governance lifecycle state.
    pub status: ProposalStatus,
    /// RFC 3339 UTC creation timestamp.
    pub created_at: String,
    /// RFC 3339 UTC last-modified timestamp.
    pub updated_at: String,
    /// Optional Git/worktree identity snapshot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_fingerprint: Option<String>,
    /// Baseline artifact revisions captured at review/acceptance.
    #[serde(default)]
    pub baseline_revisions: BTreeMap<String, String>,
    /// Multi-role advisory review receipts bound to exact `(revision, digest)`.
    #[serde(default)]
    pub review_receipts: Vec<ReviewReceipt>,
    /// Explicit human disposition once decided.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disposition: Option<Disposition>,
    /// Optional earlier proposal ID superseded by this proposal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supersedes: Option<String>,
    /// Optional newer accepted proposal ID that superseded this proposal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub superseded_by: Option<String>,
    /// Linked Sovra decisions coordinated with this proposal.
    #[serde(default)]
    pub linked_decisions: Vec<SovraLink>,
    /// Related ADR identifiers (e.g., `docs/decisions/0021-...`).
    #[serde(default)]
    pub related_adrs: Vec<String>,
    /// Ordered delivery slices derived from this proposal.
    #[serde(default)]
    pub delivery_slices: Vec<DeliverySlice>,
}

/// Complete loaded proposal including live `proposal.md` bytes and drift detection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProposalRecord {
    /// Parsed `metadata.json`.
    pub metadata: ProposalMetadata,
    /// Live UTF-8 content read from `proposal.md`.
    pub content_markdown: String,
    /// SHA-256 digest of the live `proposal.md` bytes on disk.
    pub observed_content_sha256: String,
    /// Whether `proposal.md` has been edited outside Kvist since the last sync.
    pub drift_detected: bool,
    /// Relative path to the proposal directory within the project.
    pub proposal_dir: String,
}

/// Compact summary returned by `forma.list` / `kvist proposal list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProposalSummary {
    /// Canonical proposal identifier (`RFC-0001`).
    pub proposal_id: String,
    /// Current recorded revision.
    pub revision: u32,
    /// Current canonical subject digest.
    pub digest: String,
    /// Human-readable title.
    pub title: String,
    /// Proposal kind.
    pub kind: ProposalKind,
    /// Current governance status.
    pub status: ProposalStatus,
    /// Affected components.
    pub target_components: Vec<String>,
    /// Provenance of current revision.
    pub provenance: ProposalProvenance,
    /// Whether live `proposal.md` differs from `metadata.content_sha256`.
    pub drift_detected: bool,
    /// Count of review receipts matching the current `(revision, digest)`.
    pub current_reviews: usize,
    /// Total delivery slices and completed count.
    pub slices_total: usize,
    /// Completed delivery slices count.
    pub slices_completed: usize,
    /// Last updated timestamp.
    pub updated_at: String,
}

/// Filter options for listing proposals.
#[derive(Debug, Clone, Default)]
pub struct ListFilter {
    /// Optional status filter.
    pub status: Option<ProposalStatus>,
    /// Optional target component filter.
    pub component: Option<String>,
    /// Include terminal states (`delivered`, `rejected`, `withdrawn`, `superseded`).
    pub include_closed: bool,
}

/// Canonical JSON projection hashed for `metadata.digest`.
///
/// Field declaration order MUST remain strictly alphabetical so `serde_json`
/// produces deterministic canonical JSON bytes across all builds.
#[derive(Serialize)]
struct CanonicalSubject<'a> {
    content_sha256: &'a str,
    kind: ProposalKind,
    proposal_id: &'a str,
    revision: u32,
    schema_version: u32,
    target_components: &'a [String],
    title: &'a str,
}

/// Computes `sha256:<64 lowercase hex>` over arbitrary bytes.
pub fn compute_content_sha256(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    format!("sha256:{}", hex::encode(digest))
}

/// Normalizes a list of target component names (trimmed, non-empty, sorted, deduplicated).
pub fn normalize_target_components(components: &[String]) -> Vec<String> {
    let mut normalized: Vec<String> = components
        .iter()
        .map(|item| item.trim().to_owned())
        .filter(|item| !item.is_empty())
        .collect();
    normalized.sort();
    normalized.dedup();
    normalized
}

/// Computes the deterministic canonical subject digest for a Forma proposal.
pub fn compute_subject_digest(
    schema_version: u32,
    proposal_id: &str,
    revision: u32,
    title: &str,
    kind: ProposalKind,
    target_components: &[String],
    content_sha256: &str,
) -> Result<String> {
    let normalized = normalize_target_components(target_components);
    let subject = CanonicalSubject {
        content_sha256,
        kind,
        proposal_id,
        revision,
        schema_version,
        target_components: &normalized,
        title,
    };
    let canonical = serde_json::to_vec(&subject).map_err(|error| KvistError::FormaViolation {
        reason: format!("could not encode canonical proposal subject for `{proposal_id}`: {error}"),
    })?;
    Ok(compute_content_sha256(&canonical))
}

/// Validates that `id` conforms to canonical `RFC-NNNN` format (at least 4 ASCII digits, > 0).
pub fn validate_proposal_id(id: &str) -> Result<u32> {
    let Some(digits) = id.strip_prefix("RFC-") else {
        return Err(KvistError::FormaViolation {
            reason: format!(
                "invalid proposal ID `{id}`: expected canonical `RFC-NNNN` format (for example `RFC-0001`)"
            ),
        });
    };
    if digits.len() < 4 || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(KvistError::FormaViolation {
            reason: format!(
                "invalid proposal ID `{id}`: expected `RFC-` followed by at least 4 ASCII digits"
            ),
        });
    }
    let number: u32 = digits.parse().map_err(|_| KvistError::FormaViolation {
        reason: format!("invalid proposal ID `{id}`: numeric suffix out of range"),
    })?;
    if number == 0 {
        return Err(KvistError::FormaViolation {
            reason: format!("invalid proposal ID `{id}`: numbering starts at `RFC-0001`"),
        });
    }
    Ok(number)
}

/// Formats a positive sequence number as canonical `RFC-NNNN`.
pub fn format_proposal_id(number: u32) -> String {
    format!("RFC-{number:04}")
}

/// Returns the canonical proposals root `<project_dir>/.kvist/proposals`.
pub fn proposals_root(project_dir: &Path) -> PathBuf {
    project_dir.join(PROPOSALS_REL_DIR)
}

/// Returns the canonical directory `<project_dir>/.kvist/proposals/<id>`.
pub fn proposal_dir(project_dir: &Path, id: &str) -> Result<PathBuf> {
    validate_proposal_id(id)?;
    Ok(proposals_root(project_dir).join(id))
}

fn now_rfc3339() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true)
}

fn reject_symlink(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) if is_link_like(&meta) => Err(KvistError::FormaViolation {
            reason: format!(
                "refusing symlink in Forma proposal store: `{}`",
                path.display()
            ),
        }),
        Ok(_) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(KvistError::Io {
            operation: "inspect Forma path",
            path: path.to_path_buf(),
            source,
        }),
    }
}

fn ensure_proposals_root(project_dir: &Path) -> Result<PathBuf> {
    let kvist_dir = project_dir.join(".kvist");
    reject_symlink(&kvist_dir)?;
    let root = proposals_root(project_dir);
    reject_symlink(&root)?;
    fs::create_dir_all(&root).map_err(|source| KvistError::Io {
        operation: "create Forma proposals directory",
        path: root.clone(),
        source,
    })?;
    Ok(root)
}

/// Computes the next unused canonical `RFC-NNNN` identifier in the project store.
pub fn next_proposal_id(project_dir: &Path) -> Result<String> {
    let root = proposals_root(project_dir);
    reject_symlink(&root)?;
    if !root.exists() {
        return Ok(format_proposal_id(1));
    }
    let mut max_num = 0u32;
    for entry in fs::read_dir(&root).map_err(|source| KvistError::Io {
        operation: "read Forma proposals directory",
        path: root.clone(),
        source,
    })? {
        let entry = entry.map_err(|source| KvistError::Io {
            operation: "read Forma proposal entry",
            path: root.clone(),
            source,
        })?;
        let name = entry.file_name();
        if let Some(name_str) = name.to_str()
            && let Ok(num) = validate_proposal_id(name_str)
        {
            max_num = max_num.max(num);
        }
    }
    let next = max_num
        .checked_add(1)
        .ok_or_else(|| KvistError::FormaViolation {
            reason: "proposal ID sequence overflow".into(),
        })?;
    Ok(format_proposal_id(next))
}

/// Renders the default CommonMark template for a new proposal.
pub fn proposal_template(title: &str, kind: ProposalKind, target_components: &[String]) -> String {
    let targets = if target_components.is_empty() {
        "project-wide".to_owned()
    } else {
        target_components.join(", ")
    };
    let mut out = String::new();
    let _ = writeln!(out, "# {title}");
    let _ = writeln!(out);
    let _ = writeln!(out, "## Problem, scope, and recommendation");
    let _ = writeln!(out);
    let _ = writeln!(out, "- **Kind:** `{kind}`");
    let _ = writeln!(out, "- **Targets:** {targets}");
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "[Describe the desired outcome, explicit non-goals, alternatives considered, and why this direction is preferred.]"
    );
    let _ = writeln!(out);
    let _ = writeln!(out, "## Baseline and impact");
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "[Describe the current baseline, affected components and consumers, root/component artifacts impacted, and any superseded work.]"
    );
    let _ = writeln!(out);
    let _ = writeln!(out, "## Behavior and authority");
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "[Describe the operator workflow, ownership boundaries, persistent effects, failure modes, and recovery expectations.]"
    );
    let _ = writeln!(out);
    let _ = writeln!(out, "## Delivery and exit criteria");
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "[List independently deliverable slices, dependencies, and objective verification criteria.]"
    );
    out
}

fn validate_metadata_integrity(dir_id: &str, metadata: &ProposalMetadata) -> Result<()> {
    if metadata.schema_version != PROPOSAL_SCHEMA_VERSION {
        return Err(KvistError::FormaViolation {
            reason: format!(
                "proposal `{dir_id}` uses unsupported schema_version {} (expected {PROPOSAL_SCHEMA_VERSION})",
                metadata.schema_version
            ),
        });
    }
    if metadata.proposal_id != dir_id {
        return Err(KvistError::FormaViolation {
            reason: format!(
                "proposal directory `{dir_id}` does not match metadata proposal_id `{}`",
                metadata.proposal_id
            ),
        });
    }
    if metadata.revision == 0 {
        return Err(KvistError::FormaViolation {
            reason: format!("proposal `{dir_id}` has invalid revision 0"),
        });
    }
    if metadata.title.trim().is_empty() {
        return Err(KvistError::FormaViolation {
            reason: format!("proposal `{dir_id}` has an empty title"),
        });
    }
    let expected_digest = compute_subject_digest(
        metadata.schema_version,
        &metadata.proposal_id,
        metadata.revision,
        &metadata.title,
        metadata.kind,
        &metadata.target_components,
        &metadata.content_sha256,
    )?;
    if metadata.digest != expected_digest {
        return Err(KvistError::FormaViolation {
            reason: format!(
                "proposal `{dir_id}` metadata digest mismatch (recorded `{}`, expected `{expected_digest}`)",
                metadata.digest
            ),
        });
    }
    Ok(())
}

fn persist_metadata(dir: &Path, metadata: &ProposalMetadata, create_only: bool) -> Result<()> {
    let path = dir.join("metadata.json");
    reject_symlink(&path)?;
    let mut encoded =
        serde_json::to_string_pretty(metadata).map_err(|error| KvistError::FormaViolation {
            reason: format!("could not encode metadata.json: {error}"),
        })?;
    let _ = writeln!(encoded);
    if create_only {
        write_new_file_atomically(&path, &encoded)
    } else {
        replace_file_atomically(&path, &encoded)
    }
}

/// Loads a single proposal record by ID, computing live `proposal.md` drift.
pub fn get_proposal(project_dir: &Path, id: &str) -> Result<ProposalRecord> {
    let dir = proposal_dir(project_dir, id)?;
    reject_symlink(&project_dir.join(".kvist"))?;
    reject_symlink(&proposals_root(project_dir))?;
    reject_symlink(&dir)?;
    if !dir.is_dir() {
        return Err(KvistError::FormaViolation {
            reason: format!(
                "proposal `{id}` was not found under `{}`",
                proposals_root(project_dir).display()
            ),
        });
    }
    let metadata_path = dir.join("metadata.json");
    let markdown_path = dir.join("proposal.md");
    reject_symlink(&metadata_path)?;
    reject_symlink(&markdown_path)?;

    let raw_meta =
        read_text_bounded(&metadata_path, MAX_METADATA_JSON_BYTES).map_err(|source| {
            KvistError::Io {
                operation: "read Forma metadata.json",
                path: metadata_path.clone(),
                source,
            }
        })?;
    let metadata: ProposalMetadata =
        serde_json::from_str(&raw_meta).map_err(|error| KvistError::FormaViolation {
            reason: format!(
                "invalid Forma metadata at `{}`: {error}",
                metadata_path.display()
            ),
        })?;
    validate_metadata_integrity(id, &metadata)?;

    let content_markdown =
        read_text_bounded(&markdown_path, MAX_PROPOSAL_MARKDOWN_BYTES).map_err(|source| {
            KvistError::Io {
                operation: "read Forma proposal.md",
                path: markdown_path.clone(),
                source,
            }
        })?;
    let observed_content_sha256 = compute_content_sha256(content_markdown.as_bytes());
    let drift_detected = observed_content_sha256 != metadata.content_sha256;

    Ok(ProposalRecord {
        metadata,
        content_markdown,
        observed_content_sha256,
        drift_detected,
        proposal_dir: format!("{PROPOSALS_REL_DIR}/{id}"),
    })
}

/// Lists proposals in deterministic ID order with live drift detection.
pub fn list_proposals(project_dir: &Path, filter: &ListFilter) -> Result<Vec<ProposalSummary>> {
    let root = proposals_root(project_dir);
    reject_symlink(&project_dir.join(".kvist"))?;
    reject_symlink(&root)?;
    if !root.exists() {
        return Ok(Vec::new());
    }
    let mut ids: Vec<(u32, String)> = Vec::new();
    for entry in fs::read_dir(&root).map_err(|source| KvistError::Io {
        operation: "list Forma proposals",
        path: root.clone(),
        source,
    })? {
        let entry = entry.map_err(|source| KvistError::Io {
            operation: "read Forma proposal directory entry",
            path: root.clone(),
            source,
        })?;
        let path = entry.path();
        reject_symlink(&path)?;
        let Some(name) = entry.file_name().to_str().map(ToOwned::to_owned) else {
            return Err(KvistError::FormaViolation {
                reason: format!("non-UTF-8 entry in `{}`", root.display()),
            });
        };
        if !path.is_dir() {
            return Err(KvistError::FormaViolation {
                reason: format!(
                    "unexpected non-directory `{name}` in `{}`: proposals must use canonical `.kvist/proposals/RFC-XXXX/{{proposal.md,metadata.json}}` layout",
                    root.display()
                ),
            });
        }
        let seq = validate_proposal_id(&name)?;
        ids.push((seq, name));
    }
    ids.sort_by_key(|(seq, _)| *seq);

    let mut summaries = Vec::new();
    for (_, id) in ids {
        let record = get_proposal(project_dir, &id)?;
        let meta = &record.metadata;
        if let Some(wanted) = filter.status {
            if meta.status != wanted {
                continue;
            }
        } else if !filter.include_closed && meta.status.is_terminal() {
            continue;
        }
        if let Some(component) = filter.component.as_deref()
            && !meta.target_components.iter().any(|c| c == component)
        {
            continue;
        }
        let current_reviews = meta
            .review_receipts
            .iter()
            .filter(|r| r.revision == meta.revision && r.digest == meta.digest)
            .count();
        let slices_completed = meta
            .delivery_slices
            .iter()
            .filter(|s| s.status == DeliverySliceStatus::Completed)
            .count();
        summaries.push(ProposalSummary {
            proposal_id: meta.proposal_id.clone(),
            revision: meta.revision,
            digest: meta.digest.clone(),
            title: meta.title.clone(),
            kind: meta.kind,
            status: meta.status,
            target_components: meta.target_components.clone(),
            provenance: meta.provenance,
            drift_detected: record.drift_detected,
            current_reviews,
            slices_total: meta.delivery_slices.len(),
            slices_completed,
            updated_at: meta.updated_at.clone(),
        });
    }
    Ok(summaries)
}

/// Creates a new draft proposal in `.kvist/proposals/RFC-XXXX/`.
pub fn create_proposal(
    project_dir: &Path,
    title: &str,
    kind: ProposalKind,
    target_components: &[String],
    explicit_id: Option<&str>,
    initial_markdown: Option<&str>,
    provenance: ProposalProvenance,
) -> Result<ProposalRecord> {
    let title = title.trim();
    if title.is_empty() {
        return Err(KvistError::FormaViolation {
            reason: "proposal title must not be empty".into(),
        });
    }
    let root = ensure_proposals_root(project_dir)?;
    let id = match explicit_id {
        Some(raw) => {
            validate_proposal_id(raw)?;
            raw.to_owned()
        }
        None => next_proposal_id(project_dir)?,
    };
    let dir = root.join(&id);
    if dir.exists() {
        return Err(KvistError::FormaViolation {
            reason: format!("proposal `{id}` already exists at `{}`", dir.display()),
        });
    }
    let normalized_targets = normalize_target_components(target_components);
    let content = match initial_markdown {
        Some(text) => {
            if text.trim().is_empty() {
                return Err(KvistError::FormaViolation {
                    reason: "proposal Markdown content must not be empty".into(),
                });
            }
            if text.len() > MAX_PROPOSAL_MARKDOWN_BYTES {
                return Err(KvistError::FormaViolation {
                    reason: format!(
                        "proposal Markdown exceeds {MAX_PROPOSAL_MARKDOWN_BYTES}-byte limit"
                    ),
                });
            }
            text.to_owned()
        }
        None => proposal_template(title, kind, &normalized_targets),
    };
    let content_sha256 = compute_content_sha256(content.as_bytes());
    let digest = compute_subject_digest(
        PROPOSAL_SCHEMA_VERSION,
        &id,
        1,
        title,
        kind,
        &normalized_targets,
        &content_sha256,
    )?;
    let timestamp = now_rfc3339();
    let metadata = ProposalMetadata {
        schema_version: PROPOSAL_SCHEMA_VERSION,
        proposal_id: id.clone(),
        revision: 1,
        digest,
        content_sha256,
        title: title.to_owned(),
        kind,
        target_components: normalized_targets,
        provenance,
        status: ProposalStatus::Draft,
        created_at: timestamp.clone(),
        updated_at: timestamp,
        worktree_fingerprint: None,
        baseline_revisions: BTreeMap::new(),
        review_receipts: Vec::new(),
        disposition: None,
        supersedes: None,
        superseded_by: None,
        linked_decisions: Vec::new(),
        related_adrs: Vec::new(),
        delivery_slices: Vec::new(),
    };

    fs::create_dir(&dir).map_err(|source| KvistError::Io {
        operation: "create proposal directory",
        path: dir.clone(),
        source,
    })?;
    write_new_file_atomically(&dir.join("proposal.md"), &content)?;
    persist_metadata(&dir, &metadata, true)?;
    get_proposal(project_dir, &id)
}

/// Reconciles external edits to `proposal.md` (or metadata updates) into a new
/// `user`-authored revision, returning `in_review` or `accepted` proposals to `draft`.
pub fn sync_proposal(
    project_dir: &Path,
    id: &str,
    new_title: Option<&str>,
    new_targets: Option<&[String]>,
) -> Result<ProposalRecord> {
    let record = get_proposal(project_dir, id)?;
    let mut meta = record.metadata;
    if meta.status.is_terminal() {
        return Err(KvistError::FormaViolation {
            reason: format!(
                "cannot sync `{id}`: status `{}` is an immutable terminal archive state",
                meta.status
            ),
        });
    }
    if record.content_markdown.trim().is_empty() {
        return Err(KvistError::FormaViolation {
            reason: format!("cannot sync `{id}`: proposal.md is empty"),
        });
    }
    let title = match new_title {
        Some(t) => {
            let trimmed = t.trim();
            if trimmed.is_empty() {
                return Err(KvistError::FormaViolation {
                    reason: "proposal title must not be empty".into(),
                });
            }
            trimmed.to_owned()
        }
        None => meta.title.clone(),
    };
    let targets = match new_targets {
        Some(t) => normalize_target_components(t),
        None => meta.target_components.clone(),
    };
    let changed = record.drift_detected || title != meta.title || targets != meta.target_components;
    if !changed {
        return Err(KvistError::FormaViolation {
            reason: format!("proposal `{id}` has no unsynced changes"),
        });
    }

    meta.revision = meta
        .revision
        .checked_add(1)
        .ok_or_else(|| KvistError::FormaViolation {
            reason: format!("revision counter overflow on `{id}`"),
        })?;
    meta.title = title;
    meta.target_components = targets;
    meta.content_sha256 = record.observed_content_sha256;
    meta.digest = compute_subject_digest(
        meta.schema_version,
        &meta.proposal_id,
        meta.revision,
        &meta.title,
        meta.kind,
        &meta.target_components,
        &meta.content_sha256,
    )?;
    meta.provenance = ProposalProvenance::User;
    meta.status = ProposalStatus::Draft;
    meta.disposition = None;
    meta.updated_at = now_rfc3339();

    let dir = proposal_dir(project_dir, id)?;
    persist_metadata(&dir, &meta, false)?;
    get_proposal(project_dir, id)
}

/// Imports an external Markdown file as a new proposal or a new revision of an existing proposal.
/// The source file is never modified or removed.
pub fn import_proposal(
    project_dir: &Path,
    source_file: &Path,
    into_id: Option<&str>,
    title: Option<&str>,
    kind: ProposalKind,
    target_components: &[String],
) -> Result<ProposalRecord> {
    let content =
        read_text_bounded(source_file, MAX_PROPOSAL_MARKDOWN_BYTES).map_err(|source| {
            KvistError::Io {
                operation: "read external proposal Markdown for import",
                path: source_file.to_path_buf(),
                source,
            }
        })?;
    if content.trim().is_empty() {
        return Err(KvistError::FormaViolation {
            reason: format!(
                "cannot import `{}`: Markdown content is empty",
                source_file.display()
            ),
        });
    }

    match into_id {
        None => {
            let inferred_title = title
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .map(ToOwned::to_owned)
                .or_else(|| extract_h1_title(&content))
                .ok_or_else(|| KvistError::FormaViolation {
                    reason:
                        "provide `--title` or begin the imported Markdown with an `# H1` heading"
                            .into(),
                })?;
            create_proposal(
                project_dir,
                &inferred_title,
                kind,
                target_components,
                None,
                Some(&content),
                ProposalProvenance::User,
            )
        }
        Some(id) => {
            let record = get_proposal(project_dir, id)?;
            let mut meta = record.metadata;
            if meta.status.is_terminal() {
                return Err(KvistError::FormaViolation {
                    reason: format!(
                        "cannot import into `{id}`: status `{}` is an immutable terminal archive state",
                        meta.status
                    ),
                });
            }
            let dir = proposal_dir(project_dir, id)?;
            replace_file_atomically(&dir.join("proposal.md"), &content)?;
            meta.revision =
                meta.revision
                    .checked_add(1)
                    .ok_or_else(|| KvistError::FormaViolation {
                        reason: format!("revision counter overflow on `{id}`"),
                    })?;
            if let Some(t) = title.map(str::trim).filter(|t| !t.is_empty()) {
                meta.title = t.to_owned();
            }
            if !target_components.is_empty() {
                meta.target_components = normalize_target_components(target_components);
            }
            meta.content_sha256 = compute_content_sha256(content.as_bytes());
            meta.digest = compute_subject_digest(
                meta.schema_version,
                &meta.proposal_id,
                meta.revision,
                &meta.title,
                meta.kind,
                &meta.target_components,
                &meta.content_sha256,
            )?;
            meta.provenance = ProposalProvenance::User;
            meta.status = ProposalStatus::Draft;
            meta.disposition = None;
            meta.updated_at = now_rfc3339();
            persist_metadata(&dir, &meta, false)?;
            get_proposal(project_dir, id)
        }
    }
}

fn extract_h1_title(markdown: &str) -> Option<String> {
    markdown
        .lines()
        .map(str::trim)
        .find_map(|line| line.strip_prefix("# "))
        .map(str::trim)
        .filter(|title| !title.is_empty())
        .map(ToOwned::to_owned)
}

fn require_zero_drift(record: &ProposalRecord, action: &str) -> Result<()> {
    if record.drift_detected {
        return Err(KvistError::FormaViolation {
            reason: format!(
                "cannot {action} `{}`: `proposal.md` has unsynced edits (recorded `{}`, observed `{}`); run `kvist proposal sync {}` first",
                record.metadata.proposal_id,
                record.metadata.content_sha256,
                record.observed_content_sha256,
                record.metadata.proposal_id
            ),
        });
    }
    Ok(())
}

/// Freezes a zero-drift `draft` proposal into `in_review` for advisory review.
pub fn submit_for_review(project_dir: &Path, id: &str) -> Result<ProposalRecord> {
    let record = get_proposal(project_dir, id)?;
    require_zero_drift(&record, "submit")?;
    let mut meta = record.metadata;
    if meta.status != ProposalStatus::Draft {
        return Err(KvistError::FormaViolation {
            reason: format!(
                "cannot submit `{id}` for review: expected status `draft`, found `{}`",
                meta.status
            ),
        });
    }
    meta.status = ProposalStatus::InReview;
    meta.updated_at = now_rfc3339();
    let dir = proposal_dir(project_dir, id)?;
    persist_metadata(&dir, &meta, false)?;
    get_proposal(project_dir, id)
}

/// Records an advisory review receipt bound to the exact current `(revision, digest)`.
pub fn record_review(
    project_dir: &Path,
    id: &str,
    role: ReviewRole,
    reviewer: &str,
    verdict: ReviewVerdict,
    findings_count: u32,
    summary: Option<&str>,
) -> Result<ProposalRecord> {
    let record = get_proposal(project_dir, id)?;
    require_zero_drift(&record, "review")?;
    let mut meta = record.metadata;
    if meta.status != ProposalStatus::InReview {
        return Err(KvistError::FormaViolation {
            reason: format!(
                "cannot review `{id}`: expected status `in_review`, found `{}` (run `kvist proposal submit {id}` first)",
                meta.status
            ),
        });
    }
    let reviewer = reviewer.trim();
    if reviewer.is_empty() {
        return Err(KvistError::FormaViolation {
            reason: "reviewer identity must not be empty".into(),
        });
    }
    let review_seq = meta.review_receipts.len() + 1;
    let review_id = format!("rev-{review_seq:04}");
    let clean_summary = summary
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let receipt_input = format!(
        "{}|{}|{}|{}|{}|{}|{}",
        review_id,
        meta.revision,
        meta.digest,
        role,
        reviewer,
        verdict,
        clean_summary.as_deref().unwrap_or("")
    );
    let receipt_digest = compute_content_sha256(receipt_input.as_bytes());
    let timestamp = now_rfc3339();
    meta.review_receipts.push(ReviewReceipt {
        review_id,
        revision: meta.revision,
        digest: meta.digest.clone(),
        role,
        reviewer: reviewer.to_owned(),
        verdict,
        findings_count,
        summary: clean_summary,
        receipt_digest,
        reviewed_at: timestamp.clone(),
        acknowledged_at: None,
    });
    meta.updated_at = timestamp;
    let dir = proposal_dir(project_dir, id)?;
    persist_metadata(&dir, &meta, false)?;
    get_proposal(project_dir, id)
}

fn verify_exact_revision_and_digest(
    meta: &ProposalMetadata,
    revision: u32,
    digest: &str,
    action: &str,
) -> Result<()> {
    if meta.revision != revision || meta.digest != digest {
        return Err(KvistError::FormaViolation {
            reason: format!(
                "cannot {action} `{}`: revision/digest mismatch (expected revision {} digest `{}`, got revision {revision} digest `{digest}`)",
                meta.proposal_id, meta.revision, meta.digest
            ),
        });
    }
    Ok(())
}

/// Operator-only acceptance of proposal direction bound to exact `(revision, digest)`.
/// Acceptance mutates zero living intent documents or task queues.
pub fn accept_proposal(
    project_dir: &Path,
    id: &str,
    revision: u32,
    digest: &str,
    rationale: &str,
    exception: Option<&str>,
) -> Result<ProposalRecord> {
    let record = get_proposal(project_dir, id)?;
    require_zero_drift(&record, "accept")?;
    let mut meta = record.metadata;
    if meta.status != ProposalStatus::InReview {
        return Err(KvistError::FormaViolation {
            reason: format!(
                "cannot accept `{id}`: expected status `in_review`, found `{}`",
                meta.status
            ),
        });
    }
    verify_exact_revision_and_digest(&meta, revision, digest, "accept")?;
    let rationale = rationale.trim();
    if rationale.is_empty() {
        return Err(KvistError::FormaViolation {
            reason: "acceptance requires a non-empty `--rationale`".into(),
        });
    }
    let timestamp = now_rfc3339();
    for receipt in &mut meta.review_receipts {
        if receipt.revision == meta.revision
            && receipt.digest == meta.digest
            && receipt.acknowledged_at.is_none()
        {
            receipt.acknowledged_at = Some(timestamp.clone());
        }
    }
    meta.status = ProposalStatus::Accepted;
    meta.disposition = Some(Disposition {
        decision: ProposalStatus::Accepted,
        revision: meta.revision,
        digest: meta.digest.clone(),
        rationale: rationale.to_owned(),
        exception: exception
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned),
        decided_by: "operator".into(),
        decided_at: timestamp.clone(),
    });
    meta.updated_at = timestamp;
    let dir = proposal_dir(project_dir, id)?;
    persist_metadata(&dir, &meta, false)?;
    get_proposal(project_dir, id)
}

/// Operator-only rejection of a proposal direction (transitions to immutable archive).
pub fn reject_proposal(
    project_dir: &Path,
    id: &str,
    revision: u32,
    digest: &str,
    rationale: &str,
) -> Result<ProposalRecord> {
    let record = get_proposal(project_dir, id)?;
    require_zero_drift(&record, "reject")?;
    let mut meta = record.metadata;
    if meta.status != ProposalStatus::InReview {
        return Err(KvistError::FormaViolation {
            reason: format!(
                "cannot reject `{id}`: expected status `in_review`, found `{}`",
                meta.status
            ),
        });
    }
    verify_exact_revision_and_digest(&meta, revision, digest, "reject")?;
    let rationale = rationale.trim();
    if rationale.is_empty() {
        return Err(KvistError::FormaViolation {
            reason: "rejection requires a non-empty `--rationale`".into(),
        });
    }
    let timestamp = now_rfc3339();
    meta.status = ProposalStatus::Rejected;
    meta.disposition = Some(Disposition {
        decision: ProposalStatus::Rejected,
        revision: meta.revision,
        digest: meta.digest.clone(),
        rationale: rationale.to_owned(),
        exception: None,
        decided_by: "operator".into(),
        decided_at: timestamp.clone(),
    });
    meta.updated_at = timestamp;
    let dir = proposal_dir(project_dir, id)?;
    persist_metadata(&dir, &meta, false)?;
    get_proposal(project_dir, id)
}

/// Operator-only withdrawal of a `draft`, `in_review`, or `accepted` proposal.
pub fn withdraw_proposal(project_dir: &Path, id: &str, rationale: &str) -> Result<ProposalRecord> {
    let record = get_proposal(project_dir, id)?;
    let mut meta = record.metadata;
    if meta.status.is_terminal() {
        return Err(KvistError::FormaViolation {
            reason: format!(
                "cannot withdraw `{id}`: status `{}` is already terminal",
                meta.status
            ),
        });
    }
    let rationale = rationale.trim();
    if rationale.is_empty() {
        return Err(KvistError::FormaViolation {
            reason: "withdrawal requires a non-empty `--rationale`".into(),
        });
    }
    if meta.delivery_slices.iter().any(|s| {
        matches!(
            s.status,
            DeliverySliceStatus::InProgress | DeliverySliceStatus::Blocked
        )
    }) {
        return Err(KvistError::FormaViolation {
            reason: format!(
                "cannot withdraw `{id}` while delivery slices are in_progress or blocked; settle or retire slices first"
            ),
        });
    }
    let timestamp = now_rfc3339();
    meta.status = ProposalStatus::Withdrawn;
    meta.disposition = Some(Disposition {
        decision: ProposalStatus::Withdrawn,
        revision: meta.revision,
        digest: meta.digest.clone(),
        rationale: rationale.to_owned(),
        exception: None,
        decided_by: "operator".into(),
        decided_at: timestamp.clone(),
    });
    meta.updated_at = timestamp;
    let dir = proposal_dir(project_dir, id)?;
    persist_metadata(&dir, &meta, false)?;
    get_proposal(project_dir, id)
}

/// Operator-only superseding of an `accepted` proposal by a newer `accepted` proposal.
pub fn supersede_proposal(
    project_dir: &Path,
    id: &str,
    by_id: &str,
    rationale: &str,
) -> Result<ProposalRecord> {
    if id == by_id {
        return Err(KvistError::FormaViolation {
            reason: format!("proposal `{id}` cannot supersede itself"),
        });
    }
    let record = get_proposal(project_dir, id)?;
    require_zero_drift(&record, "supersede")?;
    let mut meta = record.metadata;
    if meta.status != ProposalStatus::Accepted {
        return Err(KvistError::FormaViolation {
            reason: format!(
                "cannot supersede `{id}`: expected status `accepted`, found `{}`",
                meta.status
            ),
        });
    }
    let successor = get_proposal(project_dir, by_id)?;
    require_zero_drift(&successor, "supersede with successor")?;
    let mut successor_meta = successor.metadata;
    if successor_meta.status != ProposalStatus::Accepted {
        return Err(KvistError::FormaViolation {
            reason: format!(
                "successor `{by_id}` must be `accepted` before superseding `{id}` (found `{}`)",
                successor_meta.status
            ),
        });
    }
    let rationale = rationale.trim();
    if rationale.is_empty() {
        return Err(KvistError::FormaViolation {
            reason: "superseding requires a non-empty `--rationale`".into(),
        });
    }
    let timestamp = now_rfc3339();
    meta.status = ProposalStatus::Superseded;
    meta.superseded_by = Some(by_id.to_owned());
    meta.disposition = Some(Disposition {
        decision: ProposalStatus::Superseded,
        revision: meta.revision,
        digest: meta.digest.clone(),
        rationale: rationale.to_owned(),
        exception: None,
        decided_by: "operator".into(),
        decided_at: timestamp.clone(),
    });
    meta.updated_at = timestamp.clone();

    successor_meta.supersedes = Some(id.to_owned());
    successor_meta.updated_at = timestamp;

    persist_metadata(&proposal_dir(project_dir, id)?, &meta, false)?;
    persist_metadata(&proposal_dir(project_dir, by_id)?, &successor_meta, false)?;
    get_proposal(project_dir, id)
}

/// Operator-only closure marking an `accepted` proposal `delivered` once all
/// non-retired delivery slices are `completed`.
pub fn close_proposal(project_dir: &Path, id: &str, summary: &str) -> Result<ProposalRecord> {
    let record = get_proposal(project_dir, id)?;
    require_zero_drift(&record, "close")?;
    let mut meta = record.metadata;
    if meta.status != ProposalStatus::Accepted {
        return Err(KvistError::FormaViolation {
            reason: format!(
                "cannot close `{id}` as delivered: expected status `accepted`, found `{}`",
                meta.status
            ),
        });
    }
    let summary = summary.trim();
    if summary.is_empty() {
        return Err(KvistError::FormaViolation {
            reason: "closing a proposal requires a non-empty `--summary`".into(),
        });
    }
    let incomplete: Vec<&str> = meta
        .delivery_slices
        .iter()
        .filter(|s| {
            !matches!(
                s.status,
                DeliverySliceStatus::Completed | DeliverySliceStatus::Retired
            )
        })
        .map(|s| s.slice_id.as_str())
        .collect();
    if !incomplete.is_empty() {
        return Err(KvistError::FormaViolation {
            reason: format!(
                "cannot close `{id}`: delivery slices still incomplete: {}",
                incomplete.join(", ")
            ),
        });
    }
    let timestamp = now_rfc3339();
    meta.status = ProposalStatus::Delivered;
    meta.disposition = Some(Disposition {
        decision: ProposalStatus::Delivered,
        revision: meta.revision,
        digest: meta.digest.clone(),
        rationale: summary.to_owned(),
        exception: None,
        decided_by: "operator".into(),
        decided_at: timestamp.clone(),
    });
    meta.updated_at = timestamp;
    let dir = proposal_dir(project_dir, id)?;
    persist_metadata(&dir, &meta, false)?;
    get_proposal(project_dir, id)
}

/// Renders a Markdown summary table for human CLI/Blad display.
pub fn render_list_markdown(items: &[ProposalSummary]) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "# Forma Proposals");
    let _ = writeln!(out);
    if items.is_empty() {
        let _ = writeln!(out, "No matching proposals found in `.kvist/proposals/`.");
        return out;
    }
    let _ = writeln!(
        out,
        "| ID | Rev | Status | Kind | Targets | Drift | Reviews | Slices | Title |"
    );
    let _ = writeln!(
        out,
        "| :--- | ---: | :--- | :--- | :--- | :--- | ---: | ---: | :--- |"
    );
    for item in items {
        let targets = if item.target_components.is_empty() {
            "-".to_owned()
        } else {
            item.target_components.join(", ")
        };
        let drift = if item.drift_detected {
            "DRIFT (sync required)"
        } else {
            "clean"
        };
        let _ = writeln!(
            out,
            "| `{}` | {} | `{}` | `{}` | {} | {} | {} | {}/{} | {} |",
            item.proposal_id,
            item.revision,
            item.status,
            item.kind,
            targets,
            drift,
            item.current_reviews,
            item.slices_completed,
            item.slices_total,
            item.title,
        );
    }
    out
}

/// Renders a single proposal record as Markdown for human CLI/Blad display.
pub fn render_record_markdown(record: &ProposalRecord) -> String {
    let meta = &record.metadata;
    let targets = if meta.target_components.is_empty() {
        "project-wide".to_owned()
    } else {
        meta.target_components.join(", ")
    };
    let mut out = String::new();
    let _ = writeln!(out, "# {}: {}", meta.proposal_id, meta.title);
    let _ = writeln!(out);
    let _ = writeln!(out, "- **Status:** `{}`", meta.status);
    let _ = writeln!(out, "- **Kind:** `{}`", meta.kind);
    let _ = writeln!(out, "- **Revision:** `{}`", meta.revision);
    let _ = writeln!(out, "- **Digest:** `{}`", meta.digest);
    let _ = writeln!(out, "- **Targets:** {targets}");
    let _ = writeln!(out, "- **Provenance:** `{}`", meta.provenance);
    let _ = writeln!(out, "- **Path:** `{}`", record.proposal_dir);
    if record.drift_detected {
        let _ = writeln!(
            out,
            "- **Drift:** UNSYNCED EDITS DETECTED (`{}` -> `{}`) — run `kvist proposal sync {}`",
            meta.content_sha256, record.observed_content_sha256, meta.proposal_id
        );
    }
    if let Some(disposition) = &meta.disposition {
        let _ = writeln!(
            out,
            "- **Disposition:** `{}` by `{}` at `{}` — {}",
            disposition.decision,
            disposition.decided_by,
            disposition.decided_at,
            disposition.rationale
        );
    }
    if !meta.review_receipts.is_empty() {
        let _ = writeln!(out);
        let _ = writeln!(out, "## Review Receipts");
        let _ = writeln!(out);
        for receipt in &meta.review_receipts {
            let _ = writeln!(
                out,
                "- `{}` (rev {}, role `{}`, reviewer `{}`): `{}` ({} findings){}",
                receipt.review_id,
                receipt.revision,
                receipt.role,
                receipt.reviewer,
                receipt.verdict,
                receipt.findings_count,
                receipt
                    .summary
                    .as_deref()
                    .map(|s| format!(" — {s}"))
                    .unwrap_or_default()
            );
        }
    }
    let _ = writeln!(out);
    let _ = writeln!(out, "---");
    let _ = writeln!(out);
    out.push_str(&record.content_markdown);
    if !out.ends_with(char::from(b'\n')) {
        let _ = writeln!(out);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn canonical_digest_is_deterministic_and_target_order_independent() {
        let content_hash = compute_content_sha256(
            b"# Test
",
        );
        let a = compute_subject_digest(
            1,
            "RFC-0001",
            1,
            "Test Title",
            ProposalKind::DirectionChange,
            &["skott".into(), "maerg".into(), "maerg".into()],
            &content_hash,
        )
        .expect("digest a");
        let b = compute_subject_digest(
            1,
            "RFC-0001",
            1,
            "Test Title",
            ProposalKind::DirectionChange,
            &["maerg".into(), "skott".into()],
            &content_hash,
        )
        .expect("digest b");
        assert_eq!(a, b);
        assert!(a.starts_with("sha256:"));
        assert_eq!(a.len(), 7 + 64);
    }

    #[test]
    fn validate_proposal_id_rejects_malformed_and_traversal() {
        assert_eq!(validate_proposal_id("RFC-0001").unwrap(), 1);
        assert_eq!(validate_proposal_id("RFC-10000").unwrap(), 10000);
        assert!(validate_proposal_id("RFC-0000").is_err());
        assert!(validate_proposal_id("PRP-001").is_err());
        assert!(validate_proposal_id("RFC-001").is_err());
        assert!(validate_proposal_id("../RFC-0001").is_err());
        assert!(validate_proposal_id("RFC-0001-slug").is_err());
    }

    #[test]
    fn external_edit_causes_drift_blocks_submit_and_accept_and_syncs_cleanly() {
        let dir = tempdir().expect("tempdir");
        let created = create_proposal(
            dir.path(),
            "Greenfield Rust Workspace",
            ProposalKind::GreenfieldProject,
            &["maerg".into()],
            None,
            None,
            ProposalProvenance::User,
        )
        .expect("create");
        assert_eq!(created.metadata.proposal_id, "RFC-0001");
        assert_eq!(created.metadata.revision, 1);
        assert!(!created.drift_detected);

        // User edits proposal.md directly outside Kvist.
        let md_path = dir.path().join(".kvist/proposals/RFC-0001/proposal.md");
        fs::write(
            &md_path,
            "# Greenfield Rust Workspace

User direct edit.
",
        )
        .expect("direct edit");

        let drifted = get_proposal(dir.path(), "RFC-0001").expect("load drifted");
        assert!(drifted.drift_detected);

        // Submit must fail closed while drifted.
        let err = submit_for_review(dir.path(), "RFC-0001").unwrap_err();
        assert_eq!(err.exit_code(), 5);

        // Sync reconciles user edit into revision 2.
        let synced = sync_proposal(dir.path(), "RFC-0001", None, None).expect("sync");
        assert!(!synced.drift_detected);
        assert_eq!(synced.metadata.revision, 2);
        assert_eq!(synced.metadata.provenance, ProposalProvenance::User);
        assert_eq!(synced.metadata.status, ProposalStatus::Draft);
        assert_ne!(synced.metadata.digest, created.metadata.digest);
    }

    #[test]
    fn full_lifecycle_review_accept_and_close_enforces_exact_digest_and_immutability() {
        let dir = tempdir().expect("tempdir");
        let created = create_proposal(
            dir.path(),
            "Internal Task Ledger",
            ProposalKind::ContractChange,
            &["maerg".into()],
            None,
            None,
            ProposalProvenance::Architect,
        )
        .expect("create");

        // Cannot accept directly from draft.
        let err = accept_proposal(
            dir.path(),
            "RFC-0001",
            1,
            &created.metadata.digest,
            "premature",
            None,
        )
        .unwrap_err();
        assert_eq!(err.exit_code(), 5);

        let in_review = submit_for_review(dir.path(), "RFC-0001").expect("submit");
        assert_eq!(in_review.metadata.status, ProposalStatus::InReview);

        let _ = record_review(
            dir.path(),
            "RFC-0001",
            ReviewRole::Architect,
            "operator",
            ReviewVerdict::Ready,
            0,
            Some("Clean boundaries"),
        )
        .expect("review 1");
        let reviewed = record_review(
            dir.path(),
            "RFC-0001",
            ReviewRole::SecurityReviewer,
            "sec-bot",
            ReviewVerdict::ConcernsNoted,
            1,
            Some("Check zip-bomb limits"),
        )
        .expect("review 2");
        assert_eq!(reviewed.metadata.review_receipts.len(), 2);

        // Wrong digest rejected with exit code 5.
        let err = accept_proposal(
            dir.path(),
            "RFC-0001",
            1,
            "sha256:0000000000000000000000000000000000000000000000000000000000000000",
            "wrong digest",
            None,
        )
        .unwrap_err();
        assert_eq!(err.exit_code(), 5);

        let accepted = accept_proposal(
            dir.path(),
            "RFC-0001",
            1,
            &reviewed.metadata.digest,
            "Approved for delivery planning",
            None,
        )
        .expect("accept");
        assert_eq!(accepted.metadata.status, ProposalStatus::Accepted);
        assert!(
            accepted
                .metadata
                .review_receipts
                .iter()
                .all(|r| r.acknowledged_at.is_some())
        );

        let closed = close_proposal(dir.path(), "RFC-0001", "All slices verified").expect("close");
        assert_eq!(closed.metadata.status, ProposalStatus::Delivered);

        // Terminal proposals are immutable and hidden from default active list.
        let active = list_proposals(dir.path(), &ListFilter::default()).expect("list active");
        assert!(active.is_empty());
        let all = list_proposals(
            dir.path(),
            &ListFilter {
                include_closed: true,
                ..ListFilter::default()
            },
        )
        .expect("list all");
        assert_eq!(all.len(), 1);
        assert_eq!(
            withdraw_proposal(dir.path(), "RFC-0001", "too late")
                .unwrap_err()
                .exit_code(),
            5
        );
    }

    #[test]
    fn import_external_markdown_preserves_source_and_supports_new_revision() {
        let dir = tempdir().expect("tempdir");
        let external = dir.path().join("user-notes.md");
        let text = "# Custom Caching Strategy

Written in Vim.
";
        fs::write(&external, text).expect("write external");

        let imported = import_proposal(
            dir.path(),
            &external,
            None,
            None,
            ProposalKind::DirectionChange,
            &["roetter".into()],
        )
        .expect("import new");
        assert_eq!(imported.metadata.proposal_id, "RFC-0001");
        assert_eq!(imported.metadata.title, "Custom Caching Strategy");
        assert_eq!(imported.metadata.provenance, ProposalProvenance::User);
        assert_eq!(fs::read_to_string(&external).unwrap(), text);

        // Import updated file as revision 2.
        let text_v2 = "# Custom Caching Strategy v2

Refined details.
";
        fs::write(&external, text_v2).expect("write external v2");
        let rev2 = import_proposal(
            dir.path(),
            &external,
            Some("RFC-0001"),
            Some("Custom Caching Strategy v2"),
            ProposalKind::DirectionChange,
            &[],
        )
        .expect("import rev2");
        assert_eq!(rev2.metadata.revision, 2);
        assert_eq!(rev2.metadata.title, "Custom Caching Strategy v2");
        assert_eq!(rev2.metadata.target_components, vec!["roetter"]);
    }
}
