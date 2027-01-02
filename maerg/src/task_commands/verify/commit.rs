use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{self, Read};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use sha2::{Digest, Sha256};

use crate::config::VcsSelection;
use crate::task_commands::{TaskContext, checkpoint, cross_component};
use crate::{KvistError, Result};

use super::CommitRecord;

const GIT_LIMIT: u64 = 32 << 20;
const BLOB_BATCH_LIMIT: u64 = 24 << 20;

pub(super) struct Start {
    context: TaskContext,
    head: String,
    branch: String,
    dirty: BTreeSet<Vec<u8>>,
}

impl Start {
    pub(super) fn capture(project: &Path, vcs: VcsSelection) -> Result<Self> {
        if vcs != VcsSelection::Git {
            return Err(fail("verify --commit requires Git"));
        }
        let context = TaskContext {
            project_dir: project.to_owned(),
            component_dir: project.to_owned(),
            component_path: ".".into(),
        };
        let (head, branch) = checkpoint::head_branch(&context)?;
        let status = checkpoint::git(
            &context,
            None,
            &[
                "status",
                "--porcelain=v1",
                "-z",
                "--no-renames",
                "--untracked-files=all",
                "--ignore-submodules=none",
            ],
            &[],
            GIT_LIMIT,
        )?;
        let dirty = status
            .split(|byte| *byte == 0)
            .filter(|entry| !entry.is_empty())
            .map(|entry| {
                entry
                    .get(3..)
                    .map(<[u8]>::to_vec)
                    .ok_or_else(|| fail("invalid Git status record"))
            })
            .collect::<Result<_>>()?;
        Ok(Self {
            context,
            head,
            branch,
            dirty,
        })
    }
}

pub(super) fn publish(
    project: &Path,
    start: Start,
    repairs: BTreeMap<String, String>,
    verify: impl FnOnce(&Path) -> Result<()>,
) -> Result<Option<CommitRecord>> {
    let Start {
        context,
        head,
        branch,
        dirty,
    } = start;
    let scratch = fs_result(
        project,
        "create private Git verification workspace",
        tempfile::tempdir(),
    )?;
    let index = scratch.path().join("index");
    let snapshot = scratch.path().join("project");
    checkpoint::git_text(&context, Some(&index), &["read-tree", &head])?;
    let original_tree = checkpoint::git_text(&context, Some(&index), &["write-tree"])?;
    let mut paths = Vec::new();
    let mut expected_modes = BTreeMap::new();
    for (path, digest) in &repairs {
        if !cross_component::normalized_path(path) || dirty.contains(path.as_bytes()) {
            return Err(fail(format!(
                "`{path}` was already dirty before verification; refusing to commit over it"
            )));
        }
        let old = checkpoint::git_text(
            &context,
            Some(&index),
            &["--literal-pathspecs", "ls-files", "--stage", "--", path],
        )?;
        let (old_mode, old_oid) = if old.is_empty() {
            (None, None)
        } else {
            let mut fields = old.split_whitespace();
            (fields.next(), fields.next())
        };
        let (contents, executable) = repair_postimage(project, path, digest)?;
        let mode = if executable { "100755" } else { "100644" };
        if old_mode.is_some_and(|old| mode != old) {
            return Err(fail(format!("mode changed on repaired file `{path}`")));
        }
        let oid = String::from_utf8(checkpoint::git(
            &context,
            None,
            &["hash-object", "-w", "--stdin"],
            &contents,
            4096,
        )?)
        .map_err(|_| fail("invalid Git blob identity"))?;
        let oid = oid.trim_end();
        if old_oid == Some(oid) {
            continue;
        }
        checkpoint::git_text(
            &context,
            Some(&index),
            &["update-index", "--add", "--cacheinfo", mode, oid, path],
        )?;
        expected_modes.insert(path, executable);
        paths.push(path.clone());
    }
    let tree = checkpoint::git_text(&context, Some(&index), &["write-tree"])?;
    if tree == original_tree {
        return Ok(None);
    }
    materialize(&context, &tree, &snapshot)?;
    require_matching_controls(project, &snapshot)?;
    verify(&snapshot)?;

    let subject = "fix: repair project verification failures".to_owned();
    let mut args = vec!["commit-tree", &tree, "-p", &head, "-m", &subject];
    if checkpoint::signing_policy(&context)? {
        args.push("-S");
    }
    let id = checkpoint::git_text(&context, None, &args)?;
    checkpoint::publish_verified_index(&context, &id, &head, &branch, &paths, || {
        for (path, executable) in expected_modes {
            if repair_postimage(project, path, &repairs[path])?.1 != executable {
                return Err(fail(format!(
                    "mode changed after checking repaired file `{path}`"
                )));
            }
        }
        Ok(())
    })?;
    Ok(Some(CommitRecord { subject, id, paths }))
}

fn repair_postimage(project: &Path, path: &str, expected: &str) -> Result<(Vec<u8>, bool)> {
    let read = || -> io::Result<_> {
        let file = cross_component::open_project_file(project, Path::new(path))?;
        let executable = file.metadata()?.permissions().mode() & 0o100 != 0;
        let mut contents = Vec::new();
        file.take(BLOB_BATCH_LIMIT + 1).read_to_end(&mut contents)?;
        Ok((contents, executable))
    };
    let (contents, executable) = fs_result(&project.join(path), "read repair postimage", read())?;
    if contents.len() as u64 > BLOB_BATCH_LIMIT
        || hex::encode(Sha256::digest(&contents)) != expected
    {
        return Err(fail(format!(
            "repaired path `{path}` changed before commit"
        )));
    }
    Ok((contents, executable))
}

fn require_matching_controls(live: &Path, snapshot: &Path) -> Result<()> {
    for name in ["kvist.toml", "rust-toolchain", "rust-toolchain.toml"] {
        let read = |project: &Path| {
            let path = project.join(name);
            match cross_component::open_project_file(project, Path::new(name)) {
                Ok(file) => {
                    let mut bytes = Vec::new();
                    fs_result(
                        &path,
                        "read verification control",
                        file.take(1 << 20).read_to_end(&mut bytes),
                    )?;
                    if bytes.len() == 1 << 20 {
                        return Err(fail(format!(
                            "verification control `{name}` exceeds its comparison bound"
                        )));
                    }
                    Ok(Some(bytes))
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
                Err(error) => fs_result(&path, "open verification control", Err(error)),
            }
        };
        if read(live)? != read(snapshot)? {
            return Err(fail(format!(
                "`{name}` differs between approved live inputs and the commit tree"
            )));
        }
    }
    Ok(())
}

fn materialize(context: &TaskContext, tree: &str, snapshot: &Path) -> Result<()> {
    let listing = checkpoint::git(
        context,
        None,
        &["ls-tree", "-rzl", "--full-tree", tree],
        &[],
        GIT_LIMIT,
    )?;
    let listing =
        std::str::from_utf8(&listing).map_err(|_| fail("commit tree paths must be UTF-8"))?;
    fs_result(
        snapshot,
        "create exact tree snapshot",
        fs::create_dir(snapshot),
    )?;
    let mut batch = Vec::new();
    let mut bytes = 0;
    for entry in listing.split_terminator('\0') {
        let (meta, path) = entry
            .split_once('\t')
            .ok_or_else(|| fail("malformed commit tree entry"))?;
        let fields: Vec<_> = meta.split_whitespace().collect();
        let [mode @ ("100644" | "100755"), "blob", oid, size] = fields.as_slice() else {
            return Err(fail(format!(
                "exact-tree verification requires regular Git files; unsupported entry `{path}`"
            )));
        };
        let size: u64 = size.parse().map_err(|_| fail("malformed Git blob size"))?;
        if !cross_component::normalized_path(path) || size > BLOB_BATCH_LIMIT {
            return Err(fail(format!(
                "commit tree path or blob exceeds snapshot limits: `{path}`"
            )));
        }
        if bytes + size > BLOB_BATCH_LIMIT || batch.len() >= 1024 {
            write_batch(context, snapshot, &batch)?;
            batch.clear();
            bytes = 0;
        }
        bytes += size;
        batch.push((*oid, path, *mode == "100755"));
    }
    write_batch(context, snapshot, &batch)
}

fn write_batch(context: &TaskContext, snapshot: &Path, batch: &[(&str, &str, bool)]) -> Result<()> {
    let ids = batch.iter().map(|(oid, _, _)| *oid).collect();
    let blobs = checkpoint::read_blob_batch(context, ids, BLOB_BATCH_LIMIT, BLOB_BATCH_LIMIT)?;
    for (oid, path, executable) in batch {
        let contents = blobs
            .get(oid)
            .ok_or_else(|| fail("Git omitted a commit tree blob"))?;
        let path = snapshot.join(path);
        let parent = path
            .parent()
            .ok_or_else(|| fail("commit tree entry has no parent"))?;
        fs_result(
            parent,
            "create exact tree directory",
            fs::create_dir_all(parent),
        )?;
        fs_result(&path, "write exact Git blob", fs::write(&path, contents))?;
        let mode = if *executable { 0o755 } else { 0o644 };
        fs_result(
            &path,
            "set exact Git file mode",
            fs::set_permissions(&path, fs::Permissions::from_mode(mode)),
        )?;
    }
    Ok(())
}

fn fail(reason: impl Into<String>) -> KvistError {
    KvistError::VcsCommitFailed {
        reason: reason.into(),
    }
}

fn fs_result<T>(path: &Path, operation: &'static str, result: io::Result<T>) -> Result<T> {
    result.map_err(|source| KvistError::Io {
        path: path.to_owned(),
        operation,
        source,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_commit_check_excludes_unstaged_inputs_and_preserves_the_index() {
        let fixture = tempfile::tempdir().unwrap();
        let project = fixture.path();
        let git = |args: &[&str]| {
            let output = std::process::Command::new("git")
                .args(args)
                .current_dir(project)
                .output()
                .unwrap();
            assert!(output.status.success(), "{args:?}: {output:?}");
            String::from_utf8(output.stdout).unwrap()
        };
        git(&["init", "-q"]);
        git(&["config", "user.name", "Fixture"]);
        git(&["config", "user.email", "fixture@example.invalid"]);
        git(&["config", "commit.gpgsign", "false"]);
        for (name, contents) in [
            ("main.py", "broken\n"),
            ("fixture.txt", "committed control\n"),
            (".gitattributes", "fixture.txt export-ignore\n"),
        ] {
            fs::write(project.join(name), contents).unwrap();
        }
        git(&["add", "."]);
        git(&["commit", "-qm", "baseline"]);
        let head = git(&["rev-parse", "HEAD"]);
        fs::write(project.join("fixture.txt"), "unrelated staged control\n").unwrap();
        git(&["add", "fixture.txt"]);
        fs::write(project.join("untracked.txt"), "not in the tree\n").unwrap();
        let start = Start::capture(project, VcsSelection::Git).unwrap();
        let fixed = "import new_module\n";
        let new_module = "answer = 42\n";
        fs::write(project.join("main.py"), fixed).unwrap();
        fs::write(project.join("new_module.py"), new_module).unwrap();
        let repairs = [("main.py", fixed), ("new_module.py", new_module)]
            .into_iter()
            .map(|(path, contents)| (path.to_owned(), hex::encode(Sha256::digest(contents))))
            .collect::<BTreeMap<_, _>>();

        let inspect = |snapshot: &Path| {
            assert_eq!(fs::read_to_string(snapshot.join("main.py")).unwrap(), fixed);
            assert_eq!(
                fs::read_to_string(snapshot.join("new_module.py")).unwrap(),
                new_module
            );
            assert_eq!(
                fs::read_to_string(snapshot.join("fixture.txt")).unwrap(),
                "committed control\n"
            );
            assert!(!snapshot.join("untracked.txt").exists());
        };
        let error = publish(project, start, repairs.clone(), |snapshot| {
            inspect(snapshot);
            Err(fail("test only passed with the staged fixture"))
        })
        .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("test only passed with the staged fixture")
        );
        assert_eq!(git(&["rev-parse", "HEAD"]), head);
        fs::write(project.join("main.py"), "broken\n").unwrap();
        fs::remove_file(project.join("new_module.py")).unwrap();
        let start = Start::capture(project, VcsSelection::Git).unwrap();
        fs::write(project.join("main.py"), fixed).unwrap();
        fs::write(project.join("new_module.py"), new_module).unwrap();
        let record = publish(project, start, repairs, |snapshot| {
            inspect(snapshot);
            Ok(())
        })
        .unwrap()
        .unwrap();
        assert_eq!(git(&["rev-parse", "HEAD"]).trim(), record.id);
        assert_eq!(git(&["show", "HEAD:new_module.py"]), new_module);
        assert_eq!(git(&["diff", "--cached", "--name-only"]), "fixture.txt\n");
        assert_eq!(git(&["show", ":fixture.txt"]), "unrelated staged control\n");
    }
}
