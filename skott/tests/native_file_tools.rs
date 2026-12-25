//! Native helper behavior tests; these do not establish sandbox isolation.

use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;

use sav::{CancellationToken, ToolIntent};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use skott::config::SandboxLimits;
use skott::file_tools::{FileRequest, execute_file_request};
use skott::session::ToolExecutor;
use skott::{ExecContext, HostExecutor, SandboxExecutor, SandboxPaths, ToolPolicy, ToolRegistry};

/// Whether the current process is inside a Galla sandbox. Galla mounts a
/// read-only tmpfs at the reserved `/.galla-sandbox` marker path in every
/// sandboxed execution; its mere existence identifies the process as sandboxed.
/// The genuine real-sandbox tests below spawn a real Galla runner over Bubblewrap
/// to exercise the actual sandbox mutation/observation route; inside a sandbox
/// that spawn cannot run (Galla refuses nesting and the nested Bubblewrap
/// backend is unavailable), so those tests skip rather than fail for the wrong
/// reason. The skip is honest: it names the cause and does not fake a success.
fn running_in_galla_sandbox() -> bool {
    std::fs::symlink_metadata(galla::context::SANDBOX_MARKER).is_ok()
}
use tempfile::{Builder, TempDir};

const MAX_FILE_BYTES: usize = 1024 * 1024; // Retired source-size threshold, used only as fixture size.

fn fixture() -> TempDir {
    Builder::new()
        .prefix(".native-file-test-")
        .tempdir_in(".")
        .unwrap()
}

fn digest(bytes: &[u8]) -> String {
    format!("sha256:{}", hex::encode(Sha256::digest(bytes)))
}

fn request(root: &Path, tool: &str, args: Value) -> FileRequest {
    FileRequest::new(root.to_str().unwrap(), tool, args).unwrap()
}

fn run(root: &Path, tool: &str, args: Value) -> skott::Result<Value> {
    execute_file_request(&request(root, tool, args))
}

#[test]
fn host_mapping_preserves_exact_root_and_nested_paths_without_relaxing_validation() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    fs::create_dir(root.join("sub")).unwrap();
    fs::write(root.join("sub/text"), "needle").unwrap();
    for path in ["/workspace", "/workspace/sub"] {
        for (tool, arguments) in [
            ("list_dir", json!({"path":path})),
            ("find_files", json!({"path":path,"pattern":"text"})),
            ("search_files", json!({"path":path,"query":"needle"})),
        ] {
            let mapped = FileRequest::new("/workspace", tool, arguments)
                .unwrap()
                .host_mapped(&root)
                .unwrap();
            let result = execute_file_request(&mapped).unwrap();
            assert_eq!(result["total"], 1, "{tool}: {result}");
        }
    }
    for path in [
        "/workspace/",
        "/workspace/.",
        "/workspace/../escape",
        "/workspace//sub",
    ] {
        assert!(FileRequest::new("/workspace", "list_dir", json!({"path":path})).is_err());
    }
}

#[test]
fn native_sandbox_discovers_exact_workspace_root_in_an_ordinary_project() {
    if running_in_galla_sandbox() {
        eprintln!(
            "skip native_sandbox_discovers_exact_workspace_root_in_an_ordinary_project: \
             already inside a Galla sandbox; the genuine real-sandbox spawn cannot run \
             (Galla refuses nesting and the nested Bubblewrap backend is unavailable)"
        );
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    fs::write(root.join("note.txt"), "needle").unwrap();
    let executor = SandboxExecutor::new(
        ToolRegistry::new(ToolPolicy::minimum()).with_file_helper(
            Path::new(env!("CARGO_BIN_EXE_skott-toerne"))
                .canonicalize()
                .unwrap(),
        ),
        SandboxPaths {
            runner: std::env::var_os("KVIST_GALLA")
                .map(std::path::PathBuf::from)
                .unwrap_or_else(SandboxPaths::default_runner),
            backend: SandboxPaths::default_backend(),
            limits: SandboxLimits::default(),
        },
        root,
    );
    for (name, arguments) in [
        ("list_dir", json!({"path":"/workspace"})),
        ("find_files", json!({"path":"/workspace","pattern":".txt"})),
        (
            "search_files",
            json!({"path":"/workspace","query":"needle"}),
        ),
    ] {
        let out = executor
            .execute(
                &ToolIntent {
                    id: name.into(),
                    provider_id: None,
                    name: name.into(),
                    arguments,
                },
                &CancellationToken::new(),
            )
            .unwrap();
        assert_eq!(out.status, Some(0), "{name}: {}", out.error_text(4096));
        let result: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(result["total"], 1, "{name}: {result}");
        match name {
            "list_dir" => assert_eq!(result["entries"][0]["name"], "note.txt"),
            "find_files" => assert_eq!(result["files"][0], "/workspace/note.txt"),
            _ => assert_eq!(result["matches"][0]["path"], "/workspace/note.txt"),
        }
    }
}

#[test]
fn live_large_files_use_the_actual_sandbox_mutation_and_observation_route() {
    if running_in_galla_sandbox() {
        eprintln!(
            "skip live_large_files_use_the_actual_sandbox_mutation_and_observation_route: \
             already inside a Galla sandbox; the genuine real-sandbox spawn cannot run \
             (Galla refuses nesting and the nested Bubblewrap backend is unavailable)"
        );
        return;
    }
    let dir = fixture();
    let root = dir.path().canonicalize().unwrap();
    fs::write(
        root.join("text"),
        format!("{}needle\r\nlast", "x\n".repeat(1_048_580)),
    )
    .unwrap();
    fs::set_permissions(root.join("text"), fs::Permissions::from_mode(0o640)).unwrap();
    let executor = SandboxExecutor::new(
        ToolRegistry::new(ToolPolicy::minimum()).with_file_helper(
            Path::new(env!("CARGO_BIN_EXE_skott-toerne"))
                .canonicalize()
                .unwrap(),
        ),
        SandboxPaths {
            runner: std::env::var_os("KVIST_GALLA")
                .map(std::path::PathBuf::from)
                .unwrap_or_else(SandboxPaths::default_runner),
            backend: SandboxPaths::default_backend(),
            limits: SandboxLimits::default(),
        },
        root.clone(),
    );
    for (name, arguments, change) in [
        (
            "read_file",
            json!({"path":"/workspace/text","offset":2097160}),
            false,
        ),
        (
            "edit_file",
            json!({"path":"/workspace/text","old_text":"needle","new_text":"changed"}),
            true,
        ),
        (
            "apply_patch",
            json!({"path":"/workspace/text","patch":"@@ -1048581 +1048581 @@\n-changed\r\n+patched\r\n"}),
            true,
        ),
        (
            "append_file",
            json!({"path":"/workspace/text","content":" tail"}),
            true,
        ),
        (
            "append_file",
            json!({"path":"/workspace/text","content":""}),
            false,
        ),
    ] {
        let intent = ToolIntent {
            id: format!("{name}-{change}"),
            provider_id: None,
            name: name.into(),
            arguments,
        };
        let out = executor
            .execute(&intent, &CancellationToken::new())
            .unwrap();
        assert!(!out.failed(), "{name}: {}", out.error_text(4096));
        assert_eq!(
            executor.progress(&intent, &out).unwrap(),
            if change {
                sav::loop_detection::ProgressEvidence::StateChanged
            } else {
                sav::loop_detection::ProgressEvidence::None
            }
        );
    }
    assert!(
        fs::read_to_string(root.join("text"))
            .unwrap()
            .ends_with("patched\r\nlast tail")
    );
    assert_eq!(
        fs::metadata(root.join("text"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o640
    );
    assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
}

#[test]
fn live_sparse_read_hashes_a_large_source_under_a_bounded_address_space() {
    let dir = fixture();
    let root = dir.path().canonicalize().unwrap();
    let source = root.join("sparse");
    let length = 128 * 1024 * 1024;
    fs::File::create(&source).unwrap().set_len(length).unwrap();
    let payload = root.join("request.json");
    fs::write(
        &payload,
        request(
            &root,
            "read_file",
            json!({"path":source,"offset":length,"limit":1,"include_sha256":true}),
        )
        .to_bytes()
        .unwrap(),
    )
    .unwrap();
    let out = std::process::Command::new("/usr/bin/bash")
        .args(["-c", "ulimit -v 65536; exec \"$1\" \"$2\"", "bounded-read"])
        .arg(env!("CARGO_BIN_EXE_skott-toerne"))
        .arg(payload)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let result: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(result["total_bytes"], length);
    assert_eq!(result["content"], "");
    let mut hash = Sha256::new();
    for _ in 0..length / 8192 {
        hash.update([0; 8192]);
    }
    assert_eq!(
        result["sha256"],
        format!("sha256:{}", hex::encode(hash.finalize()))
    );
}

#[test]
fn sparse_terabyte_head_and_tail_pages_return_promptly_without_full_file_preflight() {
    use std::io::{Seek, SeekFrom, Write};
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    let dir = fixture();
    let root = dir.path().canonicalize().unwrap();
    let source = root.join("sparse");
    let length = (1_u64 << 40) + 4096;
    let mut file = fs::File::create(&source).unwrap();
    file.set_len(length).unwrap();
    file.write_all(b"head").unwrap();
    file.seek(SeekFrom::Start(length - 4)).unwrap();
    file.write_all(b"tail").unwrap();
    let payload = root.join("request.json");
    for (offset, content) in [(0, "head"), (length - 4, "tail"), (length - 3, "ail")] {
        fs::write(
            &payload,
            request(
                &root,
                "read_file",
                json!({
                    "path":source,"offset":offset,"limit":4
                }),
            )
            .to_bytes()
            .unwrap(),
        )
        .unwrap();
        let started = Instant::now();
        let mut child = Command::new(env!("CARGO_BIN_EXE_skott-toerne"))
            .arg(&payload)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut deadline_exceeded = false;
        while child.try_wait().unwrap().is_none() {
            if started.elapsed() >= Duration::from_secs(3) {
                deadline_exceeded = true;
                child.kill().unwrap();
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let out = child.wait_with_output().unwrap();
        assert!(
            !deadline_exceeded,
            "a four-byte page scanned the terabyte source before returning"
        );
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let page: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(page["content"], content);
        assert_eq!(page["offset"], offset);
        assert_eq!(page["total_bytes"], length);
        assert!(page["sha256"].is_null());
        assert_eq!(page["page_sha256"], digest(content.as_bytes()));
    }
}

#[test]
fn ordinary_read_validates_only_requested_page_but_explicit_digest_guards_the_complete_file() {
    let dir = fixture();
    let root = dir.path().canonicalize().unwrap();
    let path = root.join("text");
    let bytes = b"head\xfftail";
    fs::write(&path, bytes).unwrap();
    let head = run(&root, "read_file", json!({"path":path,"limit":4})).unwrap();
    assert_eq!(head["content"], "head");
    assert!(head["sha256"].is_null());
    assert_eq!(head["page_sha256"], digest(b"head"));
    let guarded = run(
        &root,
        "read_file",
        json!({
            "path":path,"offset":5,"limit":4,"expected_sha256":digest(bytes)
        }),
    )
    .unwrap();
    assert_eq!(guarded["content"], "tail");
    assert_eq!(guarded["sha256"], digest(bytes));
    assert!(
        run(
            &root,
            "read_file",
            json!({"path":path,"offset":4,"limit":1})
        )
        .is_err()
    );
}

#[test]
fn paginated_read_is_byte_bounded_and_hashes_complete_file() {
    let dir = fixture();
    let root = dir.path().canonicalize().unwrap();
    let path = root.join("text");
    fs::write(&path, "aé\r\nlast").unwrap();
    let first = run(
        &root,
        "read_file",
        json!({"path":path,"limit":3,"include_sha256":true}),
    )
    .unwrap();
    assert_eq!(first["content"], "aé");
    assert_eq!(first["sha256"], digest("aé\r\nlast".as_bytes()));
    assert_eq!(first["next_offset"], 3);
    assert_eq!(first["total_bytes"], 9);
    let rest = run(&root, "read_file", json!({"path":path,"offset":3})).unwrap();
    assert_eq!(rest["content"], "\r\nlast");
    assert!(rest["next_offset"].is_null());
    let moved = run(&root, "read_file", json!({"path":path,"offset":2})).unwrap();
    assert_eq!(moved["offset"], 3);
    assert_eq!(moved["offset_adjustment"], "utf8_boundary");
}

#[test]
fn large_reads_are_allowed_while_request_text_stays_bounded() {
    let dir = fixture();
    let root = dir.path().canonicalize().unwrap();
    let path = root.join("oversized");
    fs::write(&path, vec![b'x'; MAX_FILE_BYTES + 1]).unwrap();
    assert_eq!(
        run(&root, "read_file", json!({"path":path})).unwrap()["total_bytes"],
        MAX_FILE_BYTES + 1
    );
    assert!(
        FileRequest::new(
            root.to_str().unwrap(),
            "write_file",
            json!({"path":root.join("out"),"content":"x".repeat(256 * 1024)})
        )
        .is_err()
    );
}

#[test]
fn edits_preserve_unrelated_bytes_crlf_missing_newline_and_mode() {
    let dir = fixture();
    let root = dir.path().canonicalize().unwrap();
    let path = root.join("text");
    let original = b"first\r\nold\r\nlast";
    fs::write(&path, original).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
    let out = run(
        &root,
        "edit_file",
        json!({
            "path":path,"old_text":"old","new_text":"new","expected_sha256":digest(original)
        }),
    )
    .unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"first\r\nnew\r\nlast");
    assert_eq!(out["sha256"], digest(b"first\r\nnew\r\nlast"));
    assert_eq!(
        fs::metadata(path).unwrap().permissions().mode() & 0o777,
        0o640
    );
    assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
}

#[test]
fn stale_zero_multiple_and_overlapping_matches_never_mutate() {
    let dir = fixture();
    let root = dir.path().canonicalize().unwrap();
    let path = root.join("text");
    for (text, old, expected) in [
        ("abc", "z", digest(b"abc")),
        ("abc abc", "abc", digest(b"abc abc")),
        ("aaa", "aa", digest(b"aaa")),
        ("abc", "abc", digest(b"stale")),
    ] {
        fs::write(&path, text).unwrap();
        assert!(
            run(
                &root,
                "edit_file",
                json!({
                    "path":path,"old_text":old,"new_text":"changed","expected_sha256":expected
                })
            )
            .is_err()
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), text);
    }
    assert!(
        FileRequest::new(
            root.to_str().unwrap(),
            "edit_file",
            json!({
                "path":path,"old_text":"","new_text":"x","expected_sha256":digest(b"abc")
            })
        )
        .is_err()
    );
}

#[test]
fn mutations_reject_traversal_sibling_prefix_and_symlink_parents_or_targets() {
    let dir = fixture();
    let root = dir.path().canonicalize().unwrap();
    fs::create_dir(root.join("real")).unwrap();
    fs::write(root.join("real/text"), "original").unwrap();
    symlink(root.join("real"), root.join("link")).unwrap();
    symlink(root.join("real/text"), root.join("file-link")).unwrap();
    for path in [
        format!("{}/../escape", root.display()),
        format!("{}-evil/escape", root.display()),
        format!("{}/./escape", root.display()),
        format!("{}/link/text", root.display()),
        format!("{}/file-link", root.display()),
    ] {
        assert!(
            FileRequest::new(
                root.to_str().unwrap(),
                "write_file",
                json!({"path":path,"content":"replacement"})
            )
            .and_then(|req| execute_file_request(&req))
            .is_err()
        );
    }
    assert_eq!(
        fs::read_to_string(root.join("real/text")).unwrap(),
        "original"
    );
}

#[test]
fn deterministic_list_find_and_literal_search_are_paginated_and_scoped() {
    let dir = fixture();
    let root = dir.path().canonicalize().unwrap();
    fs::create_dir(root.join("sub")).unwrap();
    fs::write(root.join("sub/z.txt"), "a.b\nplain\n").unwrap();
    fs::write(root.join("sub/a.txt"), "a.b\n").unwrap();
    fs::write(root.join("outside.txt"), "a.b\n").unwrap();
    symlink(root.join("outside.txt"), root.join("sub/link")).unwrap();
    let scope = root.join("sub");
    let listing = run(&root, "list_dir", json!({"path":scope,"limit":1})).unwrap();
    assert_eq!(listing["entries"][0]["name"], "a.txt");
    assert_eq!(listing["next_offset"], 1);
    let files = run(
        &root,
        "find_files",
        json!({"path":scope,"pattern":".txt","offset":1,"limit":1}),
    )
    .unwrap();
    assert_eq!(files["files"], json!([scope.join("z.txt")]));
    assert!(files["next_offset"].is_null());
    let matches = run(
        &root,
        "search_files",
        json!({"path":scope,"query":"a.b","limit":1}),
    )
    .unwrap();
    assert_eq!(
        matches["matches"][0]["path"],
        scope.join("a.txt").to_str().unwrap()
    );
    assert_eq!(matches["matches"][0]["line"], 1);
    assert_eq!(matches["total"], 2);
    assert_eq!(matches["next_offset"], 1);
    assert_eq!(matches["skipped_symlinks"], 1);
    assert_eq!(matches["complete"], false);
    let multiline = run(
        &root,
        "search_files",
        json!({"path":scope,"query":"a.b\nplain"}),
    )
    .unwrap();
    assert_eq!(multiline["total"], 1);
    assert_eq!(
        multiline["matches"][0]["path"],
        scope.join("z.txt").to_str().unwrap()
    );
    assert_eq!(multiline["matches"][0]["line"], 1);
}

#[test]
fn unknown_arguments_types_bounds_and_noncanonical_paths_fail_before_effects() {
    let dir = fixture();
    let root = dir.path().canonicalize().unwrap();
    for (tool, args) in [
        ("read_file", json!({"path":root,"extra":true})),
        ("read_file", json!({"path":root,"limit":16385})),
        ("read_file", json!({"path":root,"offset":-1})),
        ("list_dir", json!({"path":root,"limit":257})),
        ("search_files", json!({"path":root,"query":""})),
        (
            "find_files",
            json!({"path":root,"pattern":"x","command":"rm"}),
        ),
        (
            "write_file",
            json!({"path":format!("{}//file", root.display()),"content":"x"}),
        ),
        ("write_file", json!({"path":"bad\0path","content":"x"})),
        (
            "write_file",
            json!({"path":root.join("text"),"content":"x","expected_sha256":null}),
        ),
    ] {
        assert!(
            FileRequest::new(root.to_str().unwrap(), tool, args).is_err(),
            "{tool}"
        );
    }
}

#[test]
fn render_is_effect_free_even_with_hostile_ids_and_workspace_staging_links() {
    let dir = fixture();
    let outside = fixture();
    let root = dir.path().canonicalize().unwrap();
    symlink(
        outside.path().canonicalize().unwrap(),
        root.join(".agent-writes"),
    )
    .unwrap();
    let registry = ToolRegistry::new(ToolPolicy::minimum());
    let intent = ToolIntent {
        id: "../../escaped".to_owned(),
        provider_id: None,
        name: "write_file".to_owned(),
        arguments: json!({"path":"/workspace/file","content":"safe"}),
    };
    let rendered = registry
        .render(&intent, &ExecContext::new(&root, &intent.id))
        .unwrap();
    assert!(rendered.file_request.is_some());
    assert_eq!(rendered.argv, ["/context/1", "/context/0"]);
    assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 0);
    assert!(!root.join("file").exists());
}

#[test]
fn executor_rejects_invalid_sandbox_without_writes_and_cancels_before_staging() {
    let dir = fixture();
    let root = dir.path().canonicalize().unwrap();
    let helper = Path::new(env!("CARGO_BIN_EXE_skott-toerne"));
    let executor = SandboxExecutor::new(
        ToolRegistry::new(ToolPolicy::minimum()).with_file_helper(helper),
        SandboxPaths {
            runner: root.join("missing-runner"),
            backend: root.join("missing-backend"),
            limits: SandboxLimits::default(),
        },
        root.clone(),
    );
    let intent = ToolIntent {
        id: "/hostile".to_owned(),
        provider_id: None,
        name: "write_file".to_owned(),
        arguments: json!({"path":"/workspace/file","content":"safe"}),
    };
    assert!(
        executor
            .execute(&intent, &CancellationToken::new())
            .is_err()
    );
    assert_eq!(fs::read_dir(&root).unwrap().count(), 0);
    let token = CancellationToken::new();
    token.cancel();
    assert!(
        executor
            .execute(&intent, &token)
            .unwrap_err()
            .to_string()
            .contains("cancel")
    );
}

#[test]
fn helper_binary_rejects_unknown_fields_and_oversized_payloads() {
    let dir = fixture();
    let root = dir.path().canonicalize().unwrap();
    let payload = root.join("payload.json");
    fs::write(&payload, r#"{"write_root":"/workspace","operation":{"tool":"read_file","arguments":{"path":"/workspace/a","extra":true}}}"#).unwrap();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_skott-toerne"))
        .arg(&payload)
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    assert!(!output.stderr.is_empty());
    fs::write(&payload, vec![b' '; 256 * 1024 + 1]).unwrap();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_skott-toerne"))
        .arg(&payload)
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
}

#[test]
fn traversal_depth_oversized_scan_and_long_lines_are_bounded_explicitly() {
    let dir = fixture();
    let root = dir.path().canonicalize().unwrap();
    let mut deep = root.join("deep");
    fs::create_dir(&deep).unwrap();
    for _ in 0..65 {
        deep = deep.join("d");
        fs::create_dir(&deep).unwrap();
    }
    let error = run(
        &root,
        "find_files",
        json!({"path":root.join("deep"),"pattern":""}),
    )
    .unwrap_err();
    assert!(error.to_string().contains("depth bound"));
    fs::create_dir(root.join("scan")).unwrap();
    fs::write(root.join("scan/large"), vec![b'x'; MAX_FILE_BYTES + 1]).unwrap();
    let skipped = run(
        &root,
        "search_files",
        json!({"path":root.join("scan"),"query":"x"}),
    )
    .unwrap();
    assert_eq!(skipped["skipped_oversized"], 0);
    assert_eq!(skipped["scanned_bytes"], MAX_FILE_BYTES + 1);
    assert_eq!(skipped["total"], 1);
    assert_eq!(skipped["complete"], true);
    assert_eq!(
        run(&root, "read_file", json!({"path":root.join("scan/large")})).unwrap()["total_bytes"],
        MAX_FILE_BYTES + 1
    );
    fs::write(
        root.join("scan/large"),
        format!("{}needle", "x".repeat(10_000)),
    )
    .unwrap();
    let out = run(
        &root,
        "search_files",
        json!({"path":root.join("scan"),"query":"needle"}),
    )
    .unwrap();
    assert_eq!(out["matches"][0]["content"].as_str().unwrap().len(), 2048);
    assert_eq!(out["matches"][0]["truncated"], true);
}

#[test]
fn whole_file_write_is_atomic_mode_preserving_and_optionally_preimage_bound() {
    let dir = fixture();
    let root = dir.path().canonicalize().unwrap();
    let path = root.join("text");
    run(&root, "write_file", json!({"path":path,"content":"first"})).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o751)).unwrap();
    run(
        &root,
        "write_file",
        json!({"path":path,"content":"second","expected_sha256":digest(b"first")}),
    )
    .unwrap();
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o751
    );
    assert!(
        run(
            &root,
            "write_file",
            json!({"path":path,"content":"stale","expected_sha256":digest(b"first")})
        )
        .is_err()
    );
    assert_eq!(fs::read(&path).unwrap(), b"second");
    assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
}

#[test]
fn host_unconfined_registry_renders_host_absolute_mutation_paths_without_denial() {
    // The explicit host opt-out must not reject any path at the registry
    // stage: host-absolute paths render under a vacuous write root and the
    // helper revalidates bounds. Canonical-path denials (. / .. / empty /
    // NUL / trailing slash) still apply, so the rejection is shape, not scope.
    struct NoLanguages;
    impl skott::ToolchainProbe for NoLanguages {
        fn is_available(&self, _: skott::ToolProfile) -> bool {
            false
        }
    }
    let registry = ToolRegistry::resolve(
        ToolPolicy::minimum(),
        &Default::default(),
        &NoLanguages,
        None,
    )
    .unwrap()
    .with_host_unconfined();
    assert!(registry.is_host_unconfined());
    for path in ["/opt/proj/kvist/AGENTS.md", "/tmp/anything.txt"] {
        let intent = ToolIntent {
            id: "host-1".to_owned(),
            provider_id: None,
            name: "write_file".to_owned(),
            arguments: json!({"path":path,"content":"x"}),
        };
        let rendered = registry
            .render(
                &intent,
                &ExecContext::new(std::path::Path::new("/opt/proj/kvist"), "host-1"),
            )
            .expect("host-unconfined render admits host-absolute paths");
        assert!(rendered.file_request.is_some());
    }
    for path in ["/opt/../etc/passwd", "/opt/proj/kvist//text", "/opt/"] {
        let intent = ToolIntent {
            id: "host-2".to_owned(),
            provider_id: None,
            name: "write_file".to_owned(),
            arguments: json!({"path":path,"content":"x"}),
        };
        let error = registry
            .render(
                &intent,
                &ExecContext::new(std::path::Path::new("/opt/proj/kvist"), "host-2"),
            )
            .unwrap_err();
        assert!(matches!(error, skott::Error::ToolPolicy { .. }), "{error}");
    }
    // Sandbox resolution never marks the registry host-unconfined; its
    // mutation containment inside the configured write root stays enforced.
    let sandbox_registry = ToolRegistry::resolve(
        ToolPolicy::minimum(),
        &Default::default(),
        &NoLanguages,
        None,
    )
    .unwrap();
    assert!(!sandbox_registry.is_host_unconfined());
    let intent = ToolIntent {
        id: "sb-1".to_owned(),
        provider_id: None,
        name: "write_file".to_owned(),
        arguments: json!({"path":"/etc/passwd","content":"x"}),
    };
    let error = sandbox_registry
        .render(
            &intent,
            &ExecContext::new(std::path::Path::new("/opt/proj/kvist"), "sb-1"),
        )
        .unwrap_err();
    assert!(matches!(error, skott::Error::ToolPolicy { .. }), "{error}");
}

#[test]
fn host_unconfined_executor_writes_host_absolute_paths_directly_under_host_authority() {
    // The end-to-end distinction: a host-unconfined registry renders
    // host-absolute paths and the executor runs the helper on them directly,
    // under real host authority, without sandbox-namespace remapping.
    let dir = fixture();
    let root = dir.path().canonicalize().unwrap();
    let host_root = root.to_str().unwrap().to_owned();
    struct NoLanguages;
    impl skott::ToolchainProbe for NoLanguages {
        fn is_available(&self, _: skott::ToolProfile) -> bool {
            false
        }
    }
    let registry = ToolRegistry::resolve(
        ToolPolicy::minimum(),
        &Default::default(),
        &NoLanguages,
        None,
    )
    .unwrap()
    .with_file_helper(env!("CARGO_BIN_EXE_skott-toerne"))
    .with_host_unconfined();
    let executor = HostExecutor::new(registry, root.clone());
    let intent = ToolIntent {
        id: "host-write".to_owned(),
        provider_id: None,
        name: "write_file".to_owned(),
        arguments: json!({"path":format!("{host_root}/host-absolute.txt"),"content":"host authority"}),
    };
    let out = executor
        .execute(&intent, &CancellationToken::new())
        .unwrap();
    assert_eq!(out.status, Some(0), "{}", out.error_text(4096));
    assert_eq!(
        fs::read(root.join("host-absolute.txt")).unwrap(),
        b"host authority"
    );
}

#[test]
fn explicit_host_executor_uses_same_helper_without_workspace_staging() {
    let dir = fixture();
    let root = dir.path().canonicalize().unwrap();
    let executor = HostExecutor::new(
        ToolRegistry::new(ToolPolicy::minimum())
            .with_file_helper(env!("CARGO_BIN_EXE_skott-toerne")),
        root.clone(),
    );
    let intent = ToolIntent {
        id: "../evil".to_owned(),
        provider_id: None,
        name: "write_file".to_owned(),
        arguments: json!({"path":"/workspace/text","content":"hello"}),
    };
    let out = executor
        .execute(&intent, &CancellationToken::new())
        .unwrap();
    assert_eq!(out.status, Some(0), "{}", out.error_text(4096));
    assert_eq!(fs::read(root.join("text")).unwrap(), b"hello");
    assert_eq!(fs::read_dir(root).unwrap().count(), 1);
}

#[test]
fn phase3_host_progress_observes_all_native_mutations_and_rejects_noops() {
    use sav::loop_detection::ProgressEvidence::{None, StateChanged};

    let dir = fixture();
    let root = dir.path().canonicalize().unwrap();
    let executor = HostExecutor::new(
        ToolRegistry::new(ToolPolicy::minimum())
            .with_file_helper(env!("CARGO_BIN_EXE_skott-toerne")),
        root.clone(),
    );
    let calls = [
        (
            "write_file",
            json!({"path":"/workspace/text","content":""}),
            StateChanged,
        ),
        (
            "write_file",
            json!({"path":"/workspace/text","content":""}),
            None,
        ),
        (
            "write_file",
            json!({"path":"/workspace/text","content":"one\n"}),
            StateChanged,
        ),
        (
            "edit_file",
            json!({"path":"/workspace/text","old_text":"one","new_text":"one",
            "expected_sha256":digest(b"one\n")}),
            None,
        ),
        (
            "edit_file",
            json!({"path":"/workspace/text","old_text":"one","new_text":"two",
            "expected_sha256":digest(b"one\n")}),
            StateChanged,
        ),
        (
            "append_file",
            json!({"path":"/workspace/text","content":"",
            "expected_sha256":digest(b"two\n")}),
            None,
        ),
        (
            "append_file",
            json!({"path":"/workspace/text","content":"three\n",
            "expected_sha256":digest(b"two\n")}),
            StateChanged,
        ),
        (
            "apply_patch",
            json!({"path":"/workspace/text","patch":"@@ -1 +1 @@\n-two\n+four\n",
            "expected_sha256":digest(b"two\nthree\n")}),
            StateChanged,
        ),
        (
            "read_file",
            json!({"path":"/workspace/text","offset":0}),
            None,
        ),
        (
            "shell",
            json!({"command":"printf 'mutation succeeded'"}),
            None,
        ),
    ];
    for (index, (name, arguments, expected)) in calls.into_iter().enumerate() {
        let intent = ToolIntent {
            id: format!("native-{index}"),
            provider_id: Option::None,
            name: name.into(),
            arguments,
        };
        let out = executor
            .execute(&intent, &CancellationToken::new())
            .unwrap();
        assert!(!out.failed(), "{name}: {}", out.error_text(4096));
        assert_eq!(
            executor.progress(&intent, &out).unwrap(),
            expected,
            "{name}"
        );
        assert_eq!(
            executor.progress(&intent, &out).unwrap(),
            None,
            "consumed {name}"
        );
    }
    assert_eq!(fs::read(root.join("text")).unwrap(), b"four\nthree\n");
    assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
}

#[test]
fn phase3_failed_native_edit_has_no_progress_and_preserves_error_and_bytes() {
    let dir = fixture();
    let root = dir.path().canonicalize().unwrap();
    fs::write(root.join("text"), "original").unwrap();
    let executor = HostExecutor::new(
        ToolRegistry::new(ToolPolicy::minimum())
            .with_file_helper(env!("CARGO_BIN_EXE_skott-toerne")),
        root.clone(),
    );
    let intent = ToolIntent {
        id: "stale-edit".into(),
        provider_id: None,
        name: "edit_file".into(),
        arguments: json!({"path":"/workspace/text","old_text":"original","new_text":"changed",
            "expected_sha256":digest(b"stale")}),
    };
    let out = executor
        .execute(&intent, &CancellationToken::new())
        .unwrap();
    assert!(out.failed());
    assert!(out.error_text(4096).contains("stale"));
    assert_eq!(
        executor.progress(&intent, &out).unwrap(),
        sav::loop_detection::ProgressEvidence::None,
    );
    assert_eq!(fs::read(root.join("text")).unwrap(), b"original");
}

#[test]
fn followup_ambiguous_public_host_executions_report_no_progress_without_certifying_the_wrong_write()
{
    let dir = fixture();
    let root = dir.path().canonicalize().unwrap();
    let executor = HostExecutor::new(
        ToolRegistry::new(ToolPolicy::minimum())
            .with_file_helper(env!("CARGO_BIN_EXE_skott-toerne")),
        root.clone(),
    );
    let intent = ToolIntent {
        id: "same-id".into(),
        provider_id: None,
        name: "write_file".into(),
        arguments: json!({"path":"/workspace/text","content":"same"}),
    };
    let first = executor
        .execute(&intent, &CancellationToken::new())
        .unwrap();
    let second = executor
        .execute(&intent, &CancellationToken::new())
        .unwrap();
    assert!(!first.failed());
    assert!(!second.failed());
    assert_eq!(first.stdout, second.stdout);
    assert_eq!(first.stderr, second.stderr);
    assert_eq!(first.status, second.status);
    for out in [&second, &first] {
        assert_eq!(
            executor.progress(&intent, out).unwrap(),
            sav::loop_detection::ProgressEvidence::None
        );
    }
    assert_eq!(fs::read(root.join("text")).unwrap(), b"same");
}

#[test]
fn helper_must_be_regular_nonlink_and_outside_write_scope() {
    let dir = fixture();
    let root = dir.path().canonicalize().unwrap();
    fs::write(root.join("helper"), b"fake").unwrap();
    symlink(env!("CARGO_BIN_EXE_skott-toerne"), root.join("link")).unwrap();
    let intent = ToolIntent {
        id: "test".to_owned(),
        provider_id: None,
        name: "read_file".to_owned(),
        arguments: json!({"path":"/workspace/file"}),
    };
    for helper in [
        root.join("helper"),
        root.join("link"),
        root.clone(),
        root.join("missing"),
    ] {
        let executor = SandboxExecutor::new(
            ToolRegistry::new(ToolPolicy::minimum()).with_file_helper(helper),
            SandboxPaths {
                runner: root.join("missing-runner"),
                backend: root.join("missing-backend"),
                limits: SandboxLimits::default(),
            },
            root.clone(),
        );
        assert!(
            executor
                .execute(&intent, &CancellationToken::new())
                .is_err()
        );
    }
    assert_eq!(fs::read_dir(root).unwrap().count(), 2);
}

#[test]
fn sandbox_build_failure_drops_private_payload_and_rejects_unsupported_read_roots() {
    use skott::sandbox::{BuildRequest, build_request, default_resources};
    let scope = fixture();
    let infrastructure = fixture();
    fs::create_dir(scope.path().join("workspace")).unwrap();
    let root = scope.path().join("workspace").canonicalize().unwrap();
    let infra = infrastructure.path().canonicalize().unwrap();
    // Parent-owned installations are outside the authoring scope.
    let runner = infra.join("runner");
    let backend = infra.join("backend");
    fs::write(&runner, b"fixture runner").unwrap();
    fs::write(&backend, b"fixture backend").unwrap();
    let sandbox = SandboxPaths {
        runner,
        backend,
        limits: SandboxLimits::default(),
    };
    let policy = ToolPolicy::minimum();
    let argv = vec!["/usr/bin/true".to_owned()];
    for read_root in [infra.clone(), infra.join("missing")] {
        let roots = [read_root];
        assert!(
            build_request(
                &sandbox,
                &BuildRequest {
                    argv: &argv,
                    working_directory: &root,
                    read_roots: &roots,
                    environment: Default::default(),
                    policy: &policy,
                    resources: default_resources(),
                    user_home: None,
                }
            )
            .is_err()
        );
    }
    let context = infra.join("context");
    fs::write(&context, b"readonly").unwrap();
    let roots = [context.clone()];
    let request = build_request(
        &sandbox,
        &BuildRequest {
            argv: &argv,
            working_directory: &root,
            read_roots: &roots,
            environment: Default::default(),
            policy: &policy,
            resources: default_resources(),
            user_home: None,
        },
    )
    .unwrap();
    let grant = request
        .grants
        .iter()
        .find(|g| g.destination == "/context/0")
        .unwrap();
    assert_eq!(grant.identity, digest(b"readonly"));
    // A workspace escaping symlink makes construction fail after private
    // staging. RAII must clean the payload even along this error path.
    symlink(&infra, root.join(".agent-writes")).unwrap();
    let executor = SandboxExecutor::new(
        ToolRegistry::new(policy).with_file_helper(env!("CARGO_BIN_EXE_skott-toerne")),
        sandbox,
        root.clone(),
    );
    let intent = ToolIntent {
        id: "../../escaped".to_owned(),
        provider_id: None,
        name: "write_file".to_owned(),
        arguments: json!({"path":"/workspace/file","content":"safe"}),
    };
    assert!(
        executor
            .execute(&intent, &CancellationToken::new())
            .is_err()
    );
    assert!(!root.join("file").exists());
    assert_eq!(fs::read_dir(root).unwrap().count(), 1);
    assert_eq!(fs::read_dir(scope.path()).unwrap().count(), 1);
}

#[test]
fn private_payload_and_helper_are_readonly_hashed_context_files_and_cleaned_after_failure() {
    let container = fixture();
    let infrastructure = fixture();
    fs::create_dir(container.path().join("workspace")).unwrap();
    let root = container.path().join("workspace").canonicalize().unwrap();
    let infra = infrastructure.path().canonicalize().unwrap();
    let runner = infra.join("runner");
    let backend = infra.join("backend");
    // Request echo is only an executor construction fixture, not isolation.
    fs::write(&runner, "#!/usr/bin/bash\ncat\nexit 7\n").unwrap();
    fs::set_permissions(&runner, fs::Permissions::from_mode(0o700)).unwrap();
    fs::write(&backend, b"backend").unwrap();
    let helper = Path::new(env!("CARGO_BIN_EXE_skott-toerne"));
    let executor = SandboxExecutor::new(
        ToolRegistry::new(ToolPolicy::minimum()).with_file_helper(helper),
        SandboxPaths {
            runner,
            backend,
            limits: SandboxLimits::default(),
        },
        root.clone(),
    );
    let intent = ToolIntent {
        id: "/../../evil".to_owned(),
        provider_id: None,
        name: "write_file".to_owned(),
        arguments: json!({"path":"/workspace/file","content":"safe"}),
    };
    let out = executor
        .execute(&intent, &CancellationToken::new())
        .unwrap();
    assert_eq!(out.status, Some(7));
    let request: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(request["argv"], json!(["/context/1", "/context/0"]));
    let grants = request["grants"].as_array().unwrap();
    let payload = grants
        .iter()
        .find(|g| g["destination"] == "/context/0")
        .unwrap();
    let binary = grants
        .iter()
        .find(|g| g["destination"] == "/context/1")
        .unwrap();
    assert_eq!(payload["access"], "read-only");
    assert_eq!(binary["access"], "read-only");
    assert_eq!(binary["identity"], digest(&fs::read(helper).unwrap()));
    let source = Path::new(payload["source"].as_str().unwrap());
    assert!(!source.starts_with(&root));
    assert!(
        !source.exists(),
        "RAII payload must disappear after failed effects"
    );
    assert_eq!(fs::read_dir(container.path()).unwrap().count(), 1);
    assert_eq!(fs::read_dir(root).unwrap().count(), 0);
}

#[test]
fn failed_spawn_also_removes_private_payload() {
    let container = fixture();
    let infrastructure = fixture();
    fs::create_dir(container.path().join("workspace")).unwrap();
    let root = container.path().join("workspace").canonicalize().unwrap();
    let infra = infrastructure.path().canonicalize().unwrap();
    fs::write(infra.join("runner"), b"not executable").unwrap();
    fs::write(infra.join("backend"), b"backend").unwrap();
    let executor = SandboxExecutor::new(
        ToolRegistry::new(ToolPolicy::minimum())
            .with_file_helper(env!("CARGO_BIN_EXE_skott-toerne")),
        SandboxPaths {
            runner: infra.join("runner"),
            backend: infra.join("backend"),
            limits: SandboxLimits::default(),
        },
        root.clone(),
    );
    let intent = ToolIntent {
        id: "hostile/id".to_owned(),
        provider_id: None,
        name: "write_file".to_owned(),
        arguments: json!({"path":"/workspace/file","content":"safe"}),
    };
    assert!(
        executor
            .execute(&intent, &CancellationToken::new())
            .is_err()
    );
    assert_eq!(fs::read_dir(container.path()).unwrap().count(), 1);
    assert_eq!(fs::read_dir(root).unwrap().count(), 0);
}

#[test]
fn binary_and_special_entries_are_skipped_without_blocking_inspection() {
    use nix::sys::stat::Mode;
    use nix::unistd::mkfifo;
    let dir = fixture();
    let root = dir.path().canonicalize().unwrap();
    fs::write(root.join("binary"), [0xff, 0xfe]).unwrap();
    fs::write(root.join("nul"), b"text\0needle").unwrap();
    fs::write(root.join("text"), "needle").unwrap();
    let result = run(&root, "search_files", json!({"path":root,"query":"needle"})).unwrap();
    assert_eq!(result["skipped_binary"], 2);
    assert_eq!(result["total"], 1);
    assert_eq!(result["complete"], false);
    mkfifo(&root.join("pipe"), Mode::from_bits_truncate(0o600)).unwrap();
    let _socket = std::os::unix::net::UnixListener::bind(root.join("control.sock")).unwrap();
    let result = run(&root, "search_files", json!({"path":root,"query":"needle"})).unwrap();
    assert_eq!(result["total"], 1);
    assert_eq!(result["skipped_special"], 2);
    assert_eq!(result["skipped_binary"], 2);
    assert_eq!(result["complete"], false);
    let found = run(&root, "find_files", json!({"path":root,"pattern":"text"})).unwrap();
    assert_eq!(found["files"], json!([root.join("text")]));
    assert_eq!(found["skipped_special"], 2);
    assert_eq!(found["complete"], false);
    assert!(run(&root, "read_file", json!({"path":root.join("pipe")})).is_err());
    for name in ["pipe", "control.sock"] {
        assert!(
            run(
                &root,
                "search_files",
                json!({"path":root.join(name),"query":"needle"})
            )
            .unwrap_err()
            .to_string()
            .contains("regular file or directory")
        );
    }
}

#[test]
fn native_search_generated_sources_are_excluded_and_counted_by_default() {
    let dir = fixture();
    let root = dir.path().canonicalize().unwrap();
    fs::create_dir(root.join("src")).unwrap();
    fs::write(root.join("src/main.rs"), "needle\n").unwrap();
    for generated in [
        ".git",
        "target",
        "node_modules",
        "vendor",
        "vendored",
        ".skott",
    ] {
        fs::create_dir(root.join(generated)).unwrap();
        fs::write(
            root.join(generated).join("large"),
            vec![0; MAX_FILE_BYTES + 1],
        )
        .unwrap();
        fs::write(root.join(generated).join("source.rs"), "needle\n").unwrap();
    }
    fs::create_dir(root.join("src/target")).unwrap();
    fs::write(root.join("src/target/nested.rs"), "needle\n").unwrap();
    let found = run(&root, "search_files", json!({"path":root,"query":"needle"})).unwrap();
    assert_eq!(found["total"], 1);
    assert_eq!(found["matches"][0]["path"], json!(root.join("src/main.rs")));
    assert_eq!(found["skipped_generated"], 7);
    assert_eq!(found["skipped_oversized"], 0);
    assert_eq!(found["visited_entries"], 9);
    assert_eq!(found["scanned_bytes"], 7);
    assert_eq!(found["complete"], false);
    let files = run(&root, "find_files", json!({"path":root,"pattern":".rs"})).unwrap();
    assert_eq!(files["files"], json!([root.join("src/main.rs")]));
    assert_eq!(files["skipped_generated"], 7);
    assert_eq!(files["complete"], false);
    let included = run(
        &root,
        "search_files",
        json!({"path":root,"query":"needle","include_generated":true}),
    )
    .unwrap();
    assert_eq!(included["total"], 8);
    assert_eq!(included["skipped_generated"], 0);
    assert_eq!(included["skipped_oversized"], 0);
    assert_eq!(included["skipped_binary"], 6);
    assert_eq!(included["visited_entries"], 22);
    assert_eq!(included["scanned_bytes"], 56 + 6 * 8192);
    assert_eq!(included["complete"], false);
}

#[test]
fn native_search_generated_opt_in_and_explicit_scope_remain_available() {
    let dir = fixture();
    let root = dir.path().canonicalize().unwrap();
    let target = root.join("target");
    fs::create_dir(&target).unwrap();
    fs::write(target.join("source.rs"), "needle\n").unwrap();
    for tool in ["search_files", "find_files"] {
        let key = if tool == "search_files" {
            "query"
        } else {
            "pattern"
        };
        let value = if tool == "search_files" {
            "needle"
        } else {
            ".rs"
        };
        let mut args = json!({"path":root,"include_generated":true});
        args[key] = json!(value);
        let included = run(&root, tool, args).unwrap();
        assert_eq!(included["total"], 1);
        assert_eq!(included["skipped_generated"], 0);
        assert_eq!(included["complete"], true);
        let mut direct = json!({"path":target});
        direct[key] = json!(value);
        let explicit = run(&root, tool, direct).unwrap();
        assert_eq!(explicit["total"], 1);
        assert_eq!(explicit["skipped_generated"], 0);
        assert_eq!(explicit["complete"], true);
    }
    let file = run(
        &root,
        "search_files",
        json!({"path":target.join("source.rs"),"query":"needle"}),
    )
    .unwrap();
    assert_eq!(file["total"], 1);
    assert_eq!(file["scope"], "file");
    assert_eq!(file["visited_entries"], 1);
    assert_eq!(file["complete"], true);
}

#[test]
fn native_search_literal_file_filter_is_bounded_closed_and_reports_exclusions() {
    let dir = fixture();
    let root = dir.path().canonicalize().unwrap();
    fs::create_dir(root.join("src")).unwrap();
    fs::write(root.join("src/a.rs"), "needle\n").unwrap();
    fs::write(root.join("src/not.rs.txt"), vec![b'x'; MAX_FILE_BYTES + 1]).unwrap();
    fs::write(root.join("other.rs"), "needle\n").unwrap();
    let found = run(
        &root,
        "search_files",
        json!({"path":root,"query":"needle","file_pattern":"src/a.rs"}),
    )
    .unwrap();
    assert_eq!(found["total"], 1);
    assert_eq!(found["excluded_files"], 2);
    assert_eq!(found["skipped_oversized"], 0);
    assert_eq!(found["scanned_bytes"], 7);
    assert_eq!(found["scope"], "directory");
    assert_eq!(found["complete"], false);
    let empty = run(
        &root,
        "search_files",
        json!({"path":root,"query":"needle","file_pattern":""}),
    )
    .unwrap();
    assert_eq!(empty["total"], 2);
    assert_eq!(empty["excluded_files"], 0);
    assert_eq!(empty["skipped_oversized"], 0);
    assert_eq!(empty["scanned_bytes"], MAX_FILE_BYTES + 15);
    let direct = run(
        &root,
        "search_files",
        json!({"path":root.join("other.rs"),"query":"needle","file_pattern":"other"}),
    )
    .unwrap();
    assert_eq!(direct["total"], 1);
    let mismatch = run(
        &root,
        "search_files",
        json!({"path":root.join("other.rs"),"query":"needle","file_pattern":"src/"}),
    )
    .unwrap();
    assert_eq!(mismatch["total"], 0);
    assert_eq!(mismatch["excluded_files"], 1);
    assert_eq!(mismatch["complete"], false);
    for extra in [
        json!({"file_pattern":null}),
        json!({"file_pattern":true}),
        json!({"file_pattern":"x".repeat(2049)}),
        json!({"file_pattern":"x\0"}),
        json!({"include_generated":null}),
        json!({"include_generated":"true"}),
        json!({"exclude":[]}),
    ] {
        let mut args = json!({"path":root,"query":"needle"});
        args.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        assert!(FileRequest::new(root.to_str().unwrap(), "search_files", args).is_err());
    }
    assert!(
        FileRequest::new(
            root.to_str().unwrap(),
            "find_files",
            json!({"path":root,"pattern":"","include_generated":null})
        )
        .is_err()
    );
    nix::unistd::mkfifo(
        &root.join("unsupported"),
        nix::sys::stat::Mode::from_bits_truncate(0o600),
    )
    .unwrap();
    for tool in ["search_files", "find_files"] {
        let args = if tool == "search_files" {
            json!({"path":root,"query":"needle","file_pattern":"absent"})
        } else {
            json!({"path":root,"pattern":"absent"})
        };
        let result = run(&root, tool, args).unwrap();
        assert_eq!(result["total"], 0);
        assert_eq!(result["skipped_special"], 1);
        assert_eq!(result["complete"], false);
    }
}

#[test]
fn native_search_regular_file_scope_preserves_literal_matching_and_link_denials() {
    let dir = fixture();
    let root = dir.path().canonicalize().unwrap();
    let path = root.join("source.rs");
    fs::write(&path, "a.b a.b\r\nplain\nlast a.b").unwrap();
    let first = run(
        &root,
        "search_files",
        json!({"path":path,"query":"a.b","limit":1}),
    )
    .unwrap();
    assert_eq!(first["total"], 2);
    assert_eq!(first["matches"][0]["line"], 1);
    assert_eq!(first["matches"][0]["match_byte_offset"], 0);
    assert_eq!(first["matches"][0]["content"], "a.b a.b\r");
    assert_eq!(first["next_offset"], 1);
    assert_eq!(first["complete"], true);
    let second = run(
        &root,
        "search_files",
        json!({"path":path,"query":"a.b","offset":1}),
    )
    .unwrap();
    assert_eq!(second["matches"][0]["line"], 3);
    assert!(second["next_offset"].is_null());
    assert!(run(&root, "find_files", json!({"path":path,"pattern":""})).is_err());
    symlink(&path, root.join("file-link")).unwrap();
    fs::create_dir(root.join("real")).unwrap();
    fs::write(root.join("real/source.rs"), "a.b").unwrap();
    symlink(root.join("real"), root.join("parent-link")).unwrap();
    for linked in [root.join("file-link"), root.join("parent-link/source.rs")] {
        assert!(run(&root, "search_files", json!({"path":linked,"query":"a.b"})).is_err());
    }
}

#[test]
fn native_search_not_a_directory_diagnostics_do_not_claim_symlink_parents() {
    let dir = fixture();
    let root = dir.path().canonicalize().unwrap();
    fs::write(root.join("file"), "text").unwrap();
    symlink(root.join("file"), root.join("link")).unwrap();
    for tool in ["list_dir", "find_files", "search_files"] {
        let mut args = json!({"path":root.join("file/child")});
        if tool == "find_files" {
            args["pattern"] = json!("");
        } else if tool == "search_files" {
            args["query"] = json!("text");
        }
        let error = run(&root, tool, args.clone()).unwrap_err().to_string();
        assert!(error.contains("not a directory"), "{error}");
        assert!(!error.contains("symlink"), "{error}");
        args["path"] = json!(root.join("link/child"));
        let linked = run(&root, tool, args).unwrap_err().to_string();
        assert!(linked.contains("symlink"), "{linked}");
    }
}

#[test]
fn native_search_skips_preserve_deterministic_pages_and_terminal_bounds() {
    let dir = fixture();
    let root = dir.path().canonicalize().unwrap();
    for name in ["z.rs", "a.rs", "m.rs"] {
        fs::write(root.join(name), "needle\n").unwrap();
    }

    fs::write(root.join("oversized"), vec![b'x'; MAX_FILE_BYTES + 1]).unwrap();
    fs::write(root.join("binary"), [0xff]).unwrap();
    symlink(root.join("a.rs"), root.join("linked")).unwrap();
    for (offset, name) in ["a.rs", "m.rs", "z.rs"].into_iter().enumerate() {
        let args = json!({"path":root,"query":"needle","offset":offset,"limit":1});
        let page = run(&root, "search_files", args.clone()).unwrap();
        assert_eq!(page, run(&root, "search_files", args).unwrap());
        assert_eq!(page["matches"][0]["path"], json!(root.join(name)));
        assert_eq!(page["total"], 3);
        assert_eq!(page["skipped_oversized"], 0);
        assert_eq!(page["skipped_binary"], 1);
        assert_eq!(page["skipped_symlinks"], 1);
        assert_eq!(page["scanned_bytes"], MAX_FILE_BYTES + 23);
        assert_eq!(page["complete"], false);
        assert!(serde_json::to_vec(&page).unwrap().len() < 7000);
        assert_eq!(
            page["next_offset"],
            if offset < 2 {
                json!(offset + 1)
            } else {
                Value::Null
            }
        );
    }
    let terminal = run(
        &root,
        "search_files",
        json!({"path":root,"query":"needle","offset":3}),
    )
    .unwrap();
    assert_eq!(terminal["matches"], json!([]));
    assert!(terminal["next_offset"].is_null());
    assert!(
        run(
            &root,
            "search_files",
            json!({"path":root,"query":"needle","offset":4})
        )
        .unwrap_err()
        .to_string()
        .contains("offset exceeds")
    );
}

#[test]
fn native_search_exclusions_are_directory_names_not_arbitrary_path_substrings() {
    let dir = fixture();
    let root = dir.path().canonicalize().unwrap();
    for name in [
        "target-source",
        "my_vendor",
        "vendored-lib",
        "node_modules-src",
    ] {
        fs::create_dir(root.join(name)).unwrap();
        fs::write(root.join(name).join("code"), "needle").unwrap();
    }
    fs::write(root.join(".git"), "needle").unwrap();
    let found = run(&root, "search_files", json!({"path":root,"query":"needle"})).unwrap();
    assert_eq!(found["total"], 5);
    assert_eq!(found["skipped_generated"], 0);
    assert_eq!(found["complete"], true);
}

#[test]
fn native_search_sparse_files_are_streamed_until_binary_detection_without_size_skips() {
    let dir = fixture();
    let root = dir.path().canonicalize().unwrap();
    let huge = root.join("huge");
    fs::File::create(&huge)
        .unwrap()
        .set_len(1024 * 1024 * 1024)
        .unwrap();
    fs::write(root.join("source"), "needle").unwrap();
    let page = run(&root, "search_files", json!({"path":root,"query":"needle"})).unwrap();
    assert_eq!(page["total"], 1);
    assert_eq!(page["skipped_oversized"], 0);
    assert_eq!(page["skipped_binary"], 1);
    assert_eq!(page["scanned_bytes"], 8198);
    assert_eq!(page["complete"], false);
    let direct = run(&root, "search_files", json!({"path":huge,"query":"needle"})).unwrap();
    assert_eq!(direct["total"], 0);
    assert_eq!(direct["skipped_oversized"], 0);
    assert_eq!(direct["skipped_binary"], 1);
    assert_eq!(direct["scanned_bytes"], 8192);
    assert_eq!(direct["complete"], false);
    assert_eq!(
        run(&root, "read_file", json!({"path":huge,"offset":1073741824})).unwrap()["total_bytes"],
        1073741824
    );
}

#[test]
fn scan_bytes_entry_count_and_encoded_pages_preserve_explicit_bounds() {
    let dir = fixture();
    let root = dir.path().canonicalize().unwrap();
    let scan = root.join("scan");
    fs::create_dir(&scan).unwrap();
    let bytes = vec![b'x'; MAX_FILE_BYTES];
    for index in 0..17 {
        fs::write(scan.join(index.to_string()), &bytes).unwrap();
    }

    let partial = run(&root, "search_files", json!({"path":scan,"query":"absent"})).unwrap();
    assert_eq!(partial["scan_limit_reached"], true);
    assert_eq!(partial["complete"], false);
    assert_eq!(partial["scanned_bytes"], 16 * MAX_FILE_BYTES);
    assert_eq!(partial["total"], 0);
    assert!(partial["next_offset"].is_null());
    let guidance = partial["next_step"].as_str().unwrap();
    assert!(guidance.contains("16 MiB") && guidance.contains("file_pattern"));
    let count = root.join("count");
    fs::create_dir(&count).unwrap();
    for index in 0..8193 {
        fs::write(count.join(index.to_string()), b"").unwrap();
    }
    assert!(
        run(&root, "list_dir", json!({"path":count}))
            .unwrap_err()
            .to_string()
            .contains("entry count")
    );
    let mut long = root.join("long");
    fs::create_dir(&long).unwrap();
    for _ in 0..10 {
        long = long.join("d".repeat(200));
        fs::create_dir(&long).unwrap();
    }
    for index in 0..100 {
        fs::write(long.join(index.to_string()), b"").unwrap();
    }
    let page = run(&root, "find_files", json!({"path":long,"pattern":""})).unwrap();
    assert!(serde_json::to_vec(&page).unwrap().len() <= 7000);
    assert!(page["files"].as_array().unwrap().len() < 100);
    assert!(page["next_offset"].as_u64().is_some());
    assert_eq!(
        run(
            &root,
            "find_files",
            json!({"path":long,"pattern":"","limit":1})
        )
        .unwrap()["files"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn partial_search_retains_pages_and_narrowed_sandbox_search_recovers() {
    if running_in_galla_sandbox() {
        eprintln!(
            "skip partial_search_retains_pages_and_narrowed_sandbox_search_recovers: \
             already inside a Galla sandbox; the narrowed sandbox search cannot run \
             (Galla refuses nesting and the nested Bubblewrap backend is unavailable)"
        );
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let mut bytes = vec![b'x'; MAX_FILE_BYTES];
    bytes[..7].copy_from_slice(b"needle\n");
    for index in 0..16 {
        fs::write(root.join(format!("bulk{index}.txt")), &bytes).unwrap();
    }
    let exact = run(&root, "search_files", json!({"path":root,"query":"needle"})).unwrap();
    assert_eq!(exact["total"], 16);
    assert_eq!(exact["scanned_bytes"], 16 * MAX_FILE_BYTES);
    assert_eq!(exact["scan_limit_reached"], false);
    assert_eq!(exact["complete"], true);
    assert!(exact["next_step"].is_null());

    fs::create_dir(root.join("src")).unwrap();
    fs::write(root.join("src/answer.rs"), "needle\n").unwrap();
    let _socket = std::os::unix::net::UnixListener::bind(root.join("control.sock")).unwrap();
    for offset in [0, 2, 4, 6] {
        let page = run(
            &root,
            "search_files",
            json!({"path":root,"query":"needle","offset":offset,"limit":2}),
        )
        .unwrap();
        assert_eq!(page["total"], 16);
        assert_eq!(page["matches"].as_array().unwrap().len(), 2);
        assert_eq!(page["scan_limit_reached"], true);
        assert_eq!(page["scanned_bytes"], 16 * MAX_FILE_BYTES);
        assert_eq!(page["skipped_special"], 1);
        assert_eq!(page["complete"], false);
        assert!(serde_json::to_vec(&page).unwrap().len() < 7000);
        assert_eq!(page["next_offset"], json!(offset + 2));
        // Matches are sorted by path, so bulk10..bulk15 sort before bulk2.
        let sorted: Vec<String> = (0..16).map(|i| format!("bulk{i}.txt")).collect();
        let mut sorted = sorted;
        sorted.sort();
        assert_eq!(
            page["matches"][0]["path"],
            json!(root.join(&sorted[offset]))
        );
    }
    let filtered = run(
        &root,
        "search_files",
        json!({"path":root,"query":"needle","file_pattern":".rs"}),
    )
    .unwrap();
    assert_eq!(filtered["total"], 1);
    assert_eq!(filtered["scanned_bytes"], 7);
    assert_eq!(filtered["excluded_files"], 16);
    assert_eq!(filtered["scan_limit_reached"], false);
    assert_eq!(
        filtered["matches"][0]["path"],
        json!(root.join("src/answer.rs"))
    );

    fs::write(root.join("bulk15.txt"), &bytes[..MAX_FILE_BYTES - 3]).unwrap();
    let remainder = run(&root, "search_files", json!({"path":root,"query":"needle"})).unwrap();
    assert_eq!(remainder["total"], 16);
    assert_eq!(remainder["scanned_bytes"], 16 * MAX_FILE_BYTES - 3);
    assert_eq!(remainder["scan_limit_reached"], true);

    let executor = SandboxExecutor::new(
        ToolRegistry::new(ToolPolicy::minimum()).with_file_helper(
            Path::new(env!("CARGO_BIN_EXE_skott-toerne"))
                .canonicalize()
                .unwrap(),
        ),
        SandboxPaths {
            runner: std::env::var_os("KVIST_GALLA")
                .map(std::path::PathBuf::from)
                .unwrap_or_else(SandboxPaths::default_runner),
            backend: SandboxPaths::default_backend(),
            limits: SandboxLimits::default(),
        },
        root,
    );
    for (name, arguments, total, limited) in [
        (
            "find_files",
            json!({"path":"/workspace","pattern":".rs"}),
            1,
            false,
        ),
        (
            "search_files",
            json!({"path":"/workspace","query":"needle"}),
            16,
            true,
        ),
        (
            "search_files",
            json!({"path":"/workspace/src","query":"needle"}),
            1,
            false,
        ),
    ] {
        let outcome = executor
            .execute(
                &ToolIntent {
                    id: format!("{name}-{limited}"),
                    provider_id: None,
                    name: name.into(),
                    arguments,
                },
                &CancellationToken::new(),
            )
            .unwrap();
        assert!(!outcome.failed(), "{}", outcome.error_text(4096));
        let result: Value = serde_json::from_slice(&outcome.stdout).unwrap();
        assert_eq!(result["total"], total);
        if name == "search_files" {
            assert_eq!(result["scan_limit_reached"], limited);
            if !limited {
                assert_eq!(result["complete"], true);
                assert_eq!(result["matches"][0]["path"], "/workspace/src/answer.rs");
            }
        } else {
            assert_eq!(result["skipped_special"], 1);
        }
    }
}

#[test]
fn tool_outcome_requires_observed_clean_exit_to_succeed() {
    use skott::ToolOutcome;
    let clean = ToolOutcome {
        exited: true,
        status: Some(0),
        stdout: Vec::new(),
        stderr: Vec::new(),
        timed_out: false,
        output_limit_exceeded: false,
        cancelled: false,
    };
    assert!(!clean.failed());
    for outcome in [
        ToolOutcome {
            exited: false,
            ..clean.clone()
        },
        ToolOutcome {
            status: None,
            ..clean.clone()
        },
        ToolOutcome {
            status: Some(1),
            ..clean.clone()
        },
        ToolOutcome {
            timed_out: true,
            ..clean.clone()
        },
        ToolOutcome {
            output_limit_exceeded: true,
            ..clean.clone()
        },
        ToolOutcome {
            cancelled: true,
            ..clean.clone()
        },
        ToolOutcome::rejected(),
    ] {
        assert!(outcome.failed(), "{outcome:?}");
    }
}

#[test]
fn read_schema_explains_adaptive_complete_json_pages() {
    let definition = ToolRegistry::new(ToolPolicy::minimum())
        .tool_definitions()
        .into_iter()
        .find(|tool| tool.name == "read_file")
        .unwrap();
    assert_eq!(
        definition.parameters["properties"]["limit"]["default"],
        4096
    );
    assert_eq!(
        definition.parameters["properties"]["limit"]["maximum"],
        16384
    );
    assert!(definition.description.contains("7000"));
    assert!(definition.description.contains("next_offset"));
}

#[test]
fn escaped_control_and_cjk_read_pages_are_complete_json_with_lossless_progress() {
    let dir = fixture();
    let root = dir.path().canonicalize().unwrap();
    let path = root.join("text");
    for text in ["\u{0001}".repeat(10_000), "漢字界".repeat(2000)] {
        fs::write(&path, &text).unwrap();
        let mut offset = 0;
        let mut collected = String::new();
        loop {
            let output = run(
                &root,
                "read_file",
                json!({"path":path,"offset":offset,"limit":16384,"include_sha256":true}),
            )
            .unwrap();
            let encoded = serde_json::to_vec(&output).unwrap();
            assert!(encoded.len() <= 7000);
            let decoded: Value = serde_json::from_slice(&encoded).unwrap();
            assert_eq!(decoded["sha256"], digest(text.as_bytes()));
            assert_eq!(decoded["offset"], offset);
            assert_eq!(decoded["total_bytes"], text.len());
            let content = decoded["content"].as_str().unwrap();
            collected.push_str(content);
            match decoded["next_offset"].as_u64() {
                Some(next) => {
                    assert!(next as usize > offset);
                    assert_eq!(next as usize, offset + content.len());
                    assert!(text.is_char_boundary(next as usize));
                    offset = next as usize;
                }
                None => break,
            }
        }
        assert_eq!(collected, text);
        let payload = root.join("request.json");
        fs::write(
            &payload,
            request(
                &root,
                "read_file",
                json!({"path":path,"limit":16384,"include_sha256":true}),
            )
            .to_bytes()
            .unwrap(),
        )
        .unwrap();
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_skott-toerne"))
            .arg(payload)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(out.stdout.len() <= 7000);
        let decoded: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(decoded["sha256"], digest(text.as_bytes()));
        assert!(decoded["next_offset"].as_u64().is_some());
    }
}

#[test]
fn oversized_mutation_metadata_is_rejected_before_file_effects() {
    let dir = fixture();
    let root = dir.path().canonicalize().unwrap();
    let mut parent = root.clone();
    for _ in 0..12 {
        parent = parent.join("\u{0001}".repeat(100));
        fs::create_dir(&parent).unwrap();
    }
    let target = parent.join("text");
    let error = run(&root, "write_file", json!({"path":target,"content":"safe"})).unwrap_err();
    assert!(error.to_string().contains("encoded output bound"));
    assert!(!target.exists());
    assert_eq!(fs::read_dir(parent).unwrap().count(), 0);
}

#[test]
fn long_escaped_list_find_and_search_pages_preserve_all_sorted_entries() {
    let dir = fixture();
    let root = dir.path().canonicalize().unwrap();
    for index in 0..100 {
        let name = format!("{index:03}-{}", "\u{0001}".repeat(100));
        fs::write(root.join(name), "\u{0001}".repeat(700)).unwrap();
    }
    for (tool, extra, field) in [
        ("list_dir", json!({}), "entries"),
        ("find_files", json!({"pattern":""}), "files"),
        ("search_files", json!({"query":"\u{0001}"}), "matches"),
    ] {
        let mut offset = 0;
        let mut collected = Vec::new();
        loop {
            let mut args = extra.clone();
            args["path"] = json!(root);
            args["offset"] = json!(offset);
            args["limit"] = json!(256);
            let output = run(&root, tool, args).unwrap();
            let encoded = serde_json::to_vec(&output).unwrap();
            assert!(encoded.len() <= 7000);
            let decoded: Value = serde_json::from_slice(&encoded).unwrap();
            assert_eq!(decoded["offset"], offset);
            assert_eq!(decoded["total"], 100);
            let items = decoded[field].as_array().unwrap();
            assert!(!items.is_empty());
            collected.extend(items.iter().cloned());
            match decoded["next_offset"].as_u64() {
                Some(next) => {
                    assert_eq!(next as usize, offset + items.len());
                    offset = next as usize;
                }
                None => break,
            }
        }
        assert_eq!(collected.len(), 100);
        for (index, item) in collected.iter().enumerate() {
            let path = match tool {
                "list_dir" => item["name"].as_str().unwrap(),
                "find_files" => item.as_str().unwrap(),
                _ => item["path"].as_str().unwrap(),
            };
            assert!(
                Path::new(path)
                    .file_name()
                    .unwrap()
                    .to_str()
                    .unwrap()
                    .starts_with(&format!("{index:03}-"))
            );
        }
    }
}

#[test]
fn single_search_entry_too_large_for_complete_json_returns_bounded_error() {
    let dir = fixture();
    let root = dir.path().canonicalize().unwrap();
    let mut scope = root.clone();
    for _ in 0..10 {
        scope = scope.join("d".repeat(200));
        fs::create_dir(&scope).unwrap();
    }
    fs::write(scope.join("text"), "\u{0001}".repeat(1024)).unwrap();
    let error = run(
        &root,
        "search_files",
        json!({"path":scope,"query":"\u{0001}","limit":1}),
    )
    .unwrap_err();
    assert!(error.to_string().contains("single entry"));
    assert!(error.to_string().len() < 300);
}

#[test]
fn private_payload_directory_and_file_have_explicit_private_modes() {
    let container = fixture();
    let infrastructure = fixture();
    fs::create_dir(container.path().join("workspace")).unwrap();
    let root = container.path().join("workspace").canonicalize().unwrap();
    let helper = infrastructure.path().canonicalize().unwrap().join("helper");
    // Trusted construction fixture, not an isolation test or actual helper.
    fs::write(&helper, "#!/usr/bin/bash\nprintf '{\"file\":\"%s\",\"directory\":\"%s\"}\\n' \"$(stat -c %a -- \"$1\")\" \"$(stat -c %a -- \"$(dirname -- \"$1\")\")\"\n").unwrap();
    fs::set_permissions(&helper, fs::Permissions::from_mode(0o700)).unwrap();
    let executor = HostExecutor::new(
        ToolRegistry::new(ToolPolicy::minimum()).with_file_helper(helper),
        root,
    );
    let intent = ToolIntent {
        id: "../hostile".to_owned(),
        provider_id: None,
        name: "read_file".to_owned(),
        arguments: json!({"path":"/workspace/text"}),
    };
    let out = executor
        .execute(&intent, &CancellationToken::new())
        .unwrap();
    assert_eq!(out.status, Some(0), "{}", out.error_text(4096));
    let modes: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(modes["file"], "600");
    assert_eq!(modes["directory"], "700");
    assert_eq!(fs::read_dir(container.path()).unwrap().count(), 1);
}

#[test]
fn registry_scope_and_canonical_denials_are_policy_errors_not_argument_errors() {
    let dir = fixture();
    let registry = ToolRegistry::new(ToolPolicy::minimum());
    for tool in ["write_file", "edit_file", "read_file"] {
        for path in [
            "/workspace/../escape",
            "/workspace/./text",
            "/workspace//text",
        ] {
            let args = if tool == "write_file" {
                json!({"path":path,"content":"x"})
            } else if tool == "edit_file" {
                json!({"path":path,"old_text":"x","new_text":"y","expected_sha256":digest(b"x")})
            } else {
                json!({"path":path})
            };
            let intent = ToolIntent {
                id: "test".to_owned(),
                provider_id: None,
                name: tool.to_owned(),
                arguments: args,
            };
            let error = registry
                .render(&intent, &ExecContext::new(dir.path(), "test"))
                .unwrap_err();
            assert!(matches!(error, skott::Error::ToolPolicy { .. }));
            assert_eq!(error.exit_code(), 3);
        }
    }
    for tool in ["write_file", "edit_file"] {
        for path in ["/outside/text", "/workspace-evil/text"] {
            let args = if tool == "write_file" {
                json!({"path":path,"content":"x"})
            } else {
                json!({"path":path,"old_text":"x","new_text":"y","expected_sha256":digest(b"x")})
            };
            let intent = ToolIntent {
                id: "test".to_owned(),
                provider_id: None,
                name: tool.to_owned(),
                arguments: args,
            };
            let error = registry
                .render(&intent, &ExecContext::new(dir.path(), "test"))
                .unwrap_err();
            assert!(matches!(error, skott::Error::ToolPolicy { .. }));
            assert_eq!(error.exit_code(), 3);
        }
    }
    for arguments in [
        json!({"path":false,"content":"x"}),
        json!({"path":"/outside/text","content":"x","extra":true}),
        json!({"path":"/workspace/../text","content":null}),
    ] {
        let intent = ToolIntent {
            id: "test".to_owned(),
            provider_id: None,
            name: "write_file".to_owned(),
            arguments,
        };
        assert!(matches!(
            registry.render(&intent, &ExecContext::new(dir.path(), "test")),
            Err(skott::Error::ToolRender { .. })
        ));
    }
}

#[test]
fn bare_registry_defers_helper_location_but_production_resolution_supplies_it() {
    struct NoLanguages;
    impl skott::ToolchainProbe for NoLanguages {
        fn is_available(&self, _: skott::ToolProfile) -> bool {
            false
        }
    }
    let dir = fixture();
    let intent = ToolIntent {
        id: "test".to_owned(),
        provider_id: None,
        name: "read_file".to_owned(),
        arguments: json!({"path":"/workspace/text"}),
    };
    let bare = ToolRegistry::new(ToolPolicy::minimum());
    let rendered = bare
        .render(&intent, &ExecContext::new(dir.path(), "test"))
        .unwrap();
    assert!(rendered.file_helper.is_none());
    assert!(rendered.file_request.is_some());
    let resolved = ToolRegistry::resolve(
        ToolPolicy::minimum(),
        &Default::default(),
        &NoLanguages,
        None,
    )
    .unwrap();
    let rendered = resolved
        .render(&intent, &ExecContext::new(dir.path(), "test"))
        .unwrap();
    assert_eq!(
        rendered.file_helper.unwrap(),
        std::env::current_exe()
            .unwrap()
            .parent()
            .unwrap()
            .join("skott-toerne")
    );
    assert_eq!(
        bare.tool_definitions()
            .into_iter()
            .map(|tool| tool.name)
            .collect::<Vec<_>>(),
        [
            "shell",
            "read_file",
            "write_file",
            "list_dir",
            "find_files",
            "search_files",
            "edit_file",
            "append_file",
            "apply_patch"
        ]
    );
}
