use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

use serde_json::Value;
use tempfile::tempdir;

fn kvist_bin() -> &'static str {
    env!("CARGO_BIN_EXE_kvist")
}

fn init_temp_project() -> tempfile::TempDir {
    let dir = tempdir().expect("create temp project");
    let out = Command::new(kvist_bin())
        .args(["init", dir.path().to_str().expect("utf8 path")])
        .output()
        .expect("run kvist init");
    assert!(
        out.status.success(),
        "kvist init failed: stdout={} stderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    dir
}

fn run_kvist(project: &Path, args: &[&str]) -> Output {
    let mut full: Vec<&str> = Vec::with_capacity(args.len() + 3);
    full.push("--json");
    full.extend_from_slice(args);
    full.push("--project");
    full.push(project.to_str().expect("utf8 path"));
    Command::new(kvist_bin())
        .args(&full)
        .output()
        .expect("run kvist")
}

fn parse_json(output: &Output) -> Value {
    let stdout = String::from_utf8_lossy(&output.stdout);
    serde_json::from_str(&stdout).unwrap_or_else(|error| {
        panic!(
            "invalid JSON stdout ({error}): stdout={stdout} stderr={}",
            String::from_utf8_lossy(&output.stderr)
        )
    })
}

#[test]
fn cli_end_to_end_lifecycle_drift_sync_review_accept_and_close() {
    let project = init_temp_project();

    // 1. Create RFC-0001
    let out = run_kvist(
        project.path(),
        &[
            "proposal",
            "new",
            "Greenfield Rust Bootstrap",
            "--kind",
            "greenfield_project",
            "--target",
            "maerg",
        ],
    );
    assert!(out.status.success(), "new failed: {:?}", out);
    let created = parse_json(&out);
    let meta = &created["proposal"]["metadata"];
    assert_eq!(meta["proposal_id"], "RFC-0001");
    assert_eq!(meta["revision"], 1);
    assert_eq!(meta["status"], "draft");
    assert_eq!(created["proposal"]["drift_detected"], false);

    // 2. Direct user edit to proposal.md outside Kvist triggers drift detection
    let md_path = project.path().join(".kvist/proposals/RFC-0001/proposal.md");
    fs::write(
        &md_path,
        "# Greenfield Rust Bootstrap

Edited directly by the operator in Vim.
",
    )
    .expect("direct edit");

    let show_drifted = run_kvist(project.path(), &["proposal", "show", "RFC-0001"]);
    assert!(show_drifted.status.success());
    let drifted_json = parse_json(&show_drifted);
    assert_eq!(drifted_json["proposal"]["drift_detected"], true);

    // Submitting while drifted MUST fail closed with Exit Code 5.
    let submit_drifted = run_kvist(project.path(), &["proposal", "submit", "RFC-0001"]);
    assert_eq!(submit_drifted.status.code(), Some(5));

    // 3. Sync reconciles user edit into revision 2
    let synced_out = run_kvist(project.path(), &["proposal", "sync", "RFC-0001"]);
    assert!(synced_out.status.success(), "sync failed: {:?}", synced_out);
    let synced = parse_json(&synced_out);
    assert_eq!(synced["proposal"]["drift_detected"], false);
    assert_eq!(synced["proposal"]["metadata"]["revision"], 2);
    assert_eq!(synced["proposal"]["metadata"]["provenance"], "user");
    let rev2_digest = synced["proposal"]["metadata"]["digest"]
        .as_str()
        .expect("digest")
        .to_owned();

    // 4. Submit -> multi-role reviews
    let submitted = run_kvist(project.path(), &["proposal", "submit", "RFC-0001"]);
    assert!(submitted.status.success());
    assert_eq!(
        parse_json(&submitted)["proposal"]["metadata"]["status"],
        "in_review"
    );

    let rev1 = run_kvist(
        project.path(),
        &[
            "proposal",
            "review",
            "RFC-0001",
            "--role",
            "architect",
            "--verdict",
            "ready",
            "--summary",
            "Boundaries verified",
        ],
    );
    assert!(rev1.status.success());

    let rev2 = run_kvist(
        project.path(),
        &[
            "proposal",
            "review",
            "RFC-0001",
            "--role",
            "security-reviewer",
            "--verdict",
            "concerns_noted",
            "--findings",
            "1",
            "--summary",
            "Ensure O_NOFOLLOW on all store reads",
        ],
    );
    assert!(rev2.status.success());
    assert_eq!(
        parse_json(&rev2)["proposal"]["metadata"]["review_receipts"]
            .as_array()
            .unwrap()
            .len(),
        2
    );

    // 5. Wrong digest on accept fails with Exit Code 5
    let bad_accept = run_kvist(
        project.path(),
        &[
            "proposal",
            "accept",
            "RFC-0001",
            "--revision",
            "2",
            "--digest",
            "sha256:0000000000000000000000000000000000000000000000000000000000000000",
            "--rationale",
            "wrong digest",
        ],
    );
    assert_eq!(bad_accept.status.code(), Some(5));

    // Exact revision + digest succeeds
    let accepted = run_kvist(
        project.path(),
        &[
            "proposal",
            "accept",
            "RFC-0001",
            "--revision",
            "2",
            "--digest",
            &rev2_digest,
            "--rationale",
            "Approved greenfield direction",
        ],
    );
    assert!(accepted.status.success(), "accept failed: {:?}", accepted);
    assert_eq!(
        parse_json(&accepted)["proposal"]["metadata"]["status"],
        "accepted"
    );

    // 6. Close as delivered -> immutable archive, hidden from default list, shown with --all
    let closed = run_kvist(
        project.path(),
        &[
            "proposal",
            "close",
            "RFC-0001",
            "--summary",
            "Delivered and verified",
        ],
    );
    assert!(closed.status.success());
    assert_eq!(
        parse_json(&closed)["proposal"]["metadata"]["status"],
        "delivered"
    );

    let active_list = parse_json(&run_kvist(project.path(), &["proposal", "list"]));
    assert_eq!(active_list["total_count"], 0);

    let all_list = parse_json(&run_kvist(project.path(), &["proposal", "list", "--all"]));
    assert_eq!(all_list["total_count"], 1);
    assert_eq!(all_list["items"][0]["status"], "delivered");

    // Mutating terminal proposal fails with Exit Code 5
    let withdraw_closed = run_kvist(
        project.path(),
        &["proposal", "withdraw", "RFC-0001", "--rationale", "nope"],
    );
    assert_eq!(withdraw_closed.status.code(), Some(5));
}

#[test]
fn cli_import_supersede_and_symlink_rejection() {
    let project = init_temp_project();

    // External markdown import leaves source untouched
    let external = project.path().join("external-idea.md");
    let body = "# First Architecture

Initial proposal narrative.
";
    fs::write(&external, body).expect("write external");

    let imp1 = run_kvist(
        project.path(),
        &[
            "proposal",
            "import",
            external.to_str().expect("path"),
            "--kind",
            "direction_change",
            "--target",
            "maerg",
        ],
    );
    assert!(imp1.status.success());
    let rfc1 = parse_json(&imp1);
    let rfc1_digest = rfc1["proposal"]["metadata"]["digest"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(fs::read_to_string(&external).unwrap(), body);

    // Accept RFC-0001
    assert!(
        run_kvist(project.path(), &["proposal", "submit", "RFC-0001"])
            .status
            .success()
    );
    assert!(
        run_kvist(
            project.path(),
            &[
                "proposal",
                "accept",
                "RFC-0001",
                "--revision",
                "1",
                "--digest",
                &rfc1_digest,
                "--rationale",
                "Accepted first architecture",
            ],
        )
        .status
        .success()
    );

    // Create RFC-0002 (draft) -> cannot supersede RFC-0001 yet
    let imp2 = run_kvist(
        project.path(),
        &[
            "proposal",
            "new",
            "Second Architecture",
            "--kind",
            "direction_change",
            "--target",
            "maerg",
        ],
    );
    assert!(imp2.status.success());
    let rfc2_digest = parse_json(&imp2)["proposal"]["metadata"]["digest"]
        .as_str()
        .unwrap()
        .to_owned();

    let bad_supersede = run_kvist(
        project.path(),
        &[
            "proposal",
            "supersede",
            "RFC-0001",
            "--by",
            "RFC-0002",
            "--rationale",
            "premature",
        ],
    );
    assert_eq!(bad_supersede.status.code(), Some(5));

    // Accept RFC-0002, then supersede RFC-0001
    assert!(
        run_kvist(project.path(), &["proposal", "submit", "RFC-0002"])
            .status
            .success()
    );
    assert!(
        run_kvist(
            project.path(),
            &[
                "proposal",
                "accept",
                "RFC-0002",
                "--revision",
                "1",
                "--digest",
                &rfc2_digest,
                "--rationale",
                "Accepted successor",
            ],
        )
        .status
        .success()
    );

    let superseded = run_kvist(
        project.path(),
        &[
            "proposal",
            "supersede",
            "RFC-0001",
            "--by",
            "RFC-0002",
            "--rationale",
            "Replaced by RFC-0002",
        ],
    );
    assert!(superseded.status.success());
    let superseded_json = parse_json(&superseded);
    assert_eq!(
        superseded_json["proposal"]["metadata"]["status"],
        "superseded"
    );
    assert_eq!(
        superseded_json["proposal"]["metadata"]["superseded_by"],
        "RFC-0002"
    );

    let rfc2_show = parse_json(&run_kvist(
        project.path(),
        &["proposal", "show", "RFC-0002"],
    ));
    assert_eq!(rfc2_show["proposal"]["metadata"]["supersedes"], "RFC-0001");

    // Symlink inside .kvist/proposals/ must fail closed with Exit Code 5
    let symlink_path = project.path().join(".kvist/proposals/RFC-0003");
    std::os::unix::fs::symlink(
        project.path().join(".kvist/proposals/RFC-0002"),
        &symlink_path,
    )
    .expect("create symlink");
    let list_with_symlink = run_kvist(project.path(), &["proposal", "list", "--all"]);
    assert_eq!(list_with_symlink.status.code(), Some(5));
}

#[test]
fn workspace_dogfood_proposals_load_cleanly_without_drift() {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let workspace_root = manifest_dir.parent().expect("workspace root");
    // This dogfood test asserts on the host checkout's committed proposal
    // store. Inside a detached shelf worktree (`.git` is a pointer file, not
    // a directory) the store may be incomplete relative to the host, so the
    // assertion is about the host checkout only. Skip there rather than
    // failing verification of unrelated work.
    if workspace_root.join(".git").is_file() {
        eprintln!("skipping workspace dogfood test inside a detached worktree");
        return;
    }
    let out = run_kvist(workspace_root, &["proposal", "list", "--all"]);
    assert!(
        out.status.success(),
        "workspace proposals failed to load: stdout={} stderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let parsed = parse_json(&out);
    let items = parsed["items"].as_array().expect("items array");
    assert!(
        items.len() >= 4,
        "expected at least RFC-0001..RFC-0004 in workspace"
    );
    for item in items {
        assert_eq!(
            item["drift_detected"], false,
            "workspace proposal {} has unexpected drift",
            item["proposal_id"]
        );
    }
}
