use std::collections::BTreeSet;
use std::io::Read;
use std::os::fd::AsRawFd;
use std::os::unix::fs::MetadataExt;

use super::*;

// Sanity bounds for one quality candidate. A candidate holds the
// union of every fixer root, so a project-wide fix stages *all*
// members' `src/` and `tests/` at once: Kvist's own tree is ~13 MiB
// across 579 files, and the old 1 MiB file / 8 MiB total / 4096
// entry bounds made `kvist verify --fix` fail closed on Kvist itself
// (staging errored, the fix was reported as a no-op, and the lint
// stage was reported red with the pre-fix diagnostics). These are
// only a sanity check against pathological staging (for example a
// `target/` tree ever reaching the candidate): keep them far above
// any whole workspace so a large project is never unmanageable
// because of one of these.
const FILE_LIMIT: u64 = 32 * 1024 * 1024;
const TOTAL_LIMIT: usize = 256 * 1024 * 1024;
const ENTRY_LIMIT: usize = 65_536;
const CANDIDATE: &str = galla::protocol::CARGO_QUALITY_CANDIDATE;
const GOFMT: &str = "gofmt";
const GOFMT_ROOT: &str = "/workspace/scratch/quality";
const GOFMT_ARGS: [&str; 2] = ["-w", GOFMT_ROOT];

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum QualityFix {
    Rustfmt,
    Clippy,
    Gofmt,
}

impl QualityFix {
    pub(crate) fn for_failed_check(command: &str) -> Option<Self> {
        match command.split_whitespace().nth(1)? {
            "fmt" if command == "cargo fmt --check" => Some(Self::Rustfmt),
            "clippy" if command.starts_with("cargo clippy ") => Some(Self::Clippy),
            _ => None,
        }
    }

    /// Whether this fixer can only ever produce mechanical edits
    /// (formatting and machine-applied lint suggestions). A
    /// mechanical fixer never changes behaviour, so its edits
    /// may be applied to any file of the owning component,
    /// including files outside the attempt's own write scope.
    pub(crate) fn is_mechanical(self) -> bool {
        matches!(self, Self::Rustfmt | Self::Clippy)
    }

    /// Whether every located diagnostic of a failed clippy stage
    /// is a machine-fixable lint: each `error:` diagnostic is
    /// followed by a `help:` suggestion before the next
    /// diagnostic, and no `error[E…]` compile diagnostic or
    /// `could not compile` appears anywhere in the output. Clippy
    /// prints the diagnostic as an `error:` header line, a
    /// `--> path:line:col` location line, and then the `help:`
    /// suggestion, so a diagnostic is counted by its location
    /// line. This is the gate that lets a pre-existing lint
    /// failure be repaired mechanically instead of blocking the
    /// attempt: clippy itself decides what is fixable, and the
    /// caller verifies the result by re-running the stage. A
    /// diagnostic without a following help is a lint clippy
    /// cannot auto-apply, so the failure is not mechanical.
    pub(crate) fn is_machine_fixable(command: &str, stdout: &str, stderr: &str) -> bool {
        if !command.starts_with("cargo clippy ") {
            return false;
        }
        let text = format!("{stdout}\n{stderr}");
        if text.lines().any(|line| {
            line.starts_with("error[E")
                || line.trim_start().starts_with("error[E")
                || line.contains("could not compile")
        }) {
            return false;
        }
        let mut saw_diagnostic = false;
        let mut awaiting_help = false;
        for line in text.lines() {
            if line.trim_start().starts_with("--> ") {
                if awaiting_help {
                    return false;
                }
                saw_diagnostic = true;
                awaiting_help = true;
            } else if line.trim_start().starts_with("help:")
                || line.trim_start().starts_with("= help:")
            {
                awaiting_help = false;
            }
        }
        saw_diagnostic && !awaiting_help
    }

    fn cargo(self, package: Option<&str>) -> Option<native_cargo::OfflineCommand> {
        match self {
            Self::Rustfmt => Some(native_cargo::OfflineCommand::FormatFix),
            // The clippy fixer is always package-scoped: it fixes the
            // owning component's package, never the whole projected
            // workspace. Without a resolved package name there is no
            // safe clippy fix, so the caller reports the fixer as
            // unavailable rather than falling back to `--workspace`.
            Self::Clippy => package.map(|package| native_cargo::OfflineCommand::LintFix {
                package: package.to_owned(),
            }),
            Self::Gofmt => None,
        }
    }

    pub(crate) fn command(self) -> String {
        // Display-only rendering: the executed clippy fix is pinned to the
        // owning package at run time, but journals and diagnostics only need
        // the unscoped fix shape. Render the package-less prefix so the
        // recorded command stays `cargo clippy --fix ...` instead of
        // collapsing to the gofmt fallback when no package is supplied.
        match self {
            Self::Clippy => format!(
                "cargo {}",
                galla::protocol::CARGO_CLIPPY_FIX_PREFIX.join(" ")
            ),
            _ => match self.cargo(None) {
                Some(command) => format!("cargo {}", command.arguments().join(" ")),
                None => format!("{GOFMT} {}", GOFMT_ARGS.join(" ")),
            },
        }
    }

    pub(crate) fn approval_digest() -> String {
        digest_label(
            [Self::Rustfmt, Self::Clippy, Self::Gofmt]
                .map(Self::command)
                .join("\n")
                .as_bytes(),
        )
    }

    pub(crate) fn gofmt_source_error(command: &str, stderr: &str) -> bool {
        command == Self::Gofmt.command()
            && stderr.lines().any(|line| {
                line.strip_prefix(GOFMT_ROOT)
                    .is_some_and(|path| path.starts_with('/') && path.contains(".go:"))
            })
    }
}

pub(crate) enum FixAttempt {
    Unavailable(String),
    Ran(ExecutionResult, std::result::Result<Vec<FixEdit>, String>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FixEdit {
    pub(crate) relative_path: PathBuf,
    pub(crate) original_digest: Option<String>,
    pub(crate) contents: String,
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn run(
    fix: QualityFix,
    config: &SandboxConfig,
    project: &Path,
    admission: crate::vendor_command::ProtectedCargoAdmission<'_>,
    source: TaskSource<'_>,
    roots: &[&Path],
    options: ExecutionOptions,
    cancellation: &sav::CancellationToken,
    workspace: bool,
) -> Result<FixAttempt> {
    // Resolve the owning package once, before entering the sandbox:
    // the clippy fixer is pinned to it (see `cargo`), so a missing
    // name makes the fixer unavailable instead of widening the fix
    // to every projected member.
    let package = match (fix, workspace) {
        (QualityFix::Clippy, false) => {
            match cargo_context::package_name(config, source.component_dir)? {
                Some(package) => Some(package),
                None => {
                    return Ok(FixAttempt::Unavailable(
                        "no package name in the component manifest; clippy fix is package-scoped"
                            .to_owned(),
                    ));
                }
            }
        }
        _ => None,
    };
    let command = match (fix, workspace) {
        (QualityFix::Rustfmt, true) => Some(native_cargo::OfflineCommand::WorkspaceFormatFix),
        (QualityFix::Clippy, true) => Some(native_cargo::OfflineCommand::WorkspaceLintFix),
        _ => fix.cargo(package.as_deref()),
    };
    if let Some(command) = command {
        return with_offline_cargo_workspace(
            config,
            project,
            admission,
            source,
            Some(cancellation),
            workspace,
            |request, projection| {
                let Some(projection) = projection else {
                    return Ok(FixAttempt::Unavailable("no Cargo projection".into()));
                };
                let root = request.scratch_host_dir.join(CANDIDATE);
                let mut candidate = Candidate::new(&root);
                let mut projection = projection.clone();
                let mut writable = false;
                for grant in &mut projection.grants {
                    let relative = Path::new(&grant.destination)
                        .strip_prefix("/rust/project")
                        .map_err(|_| {
                            invalid_request_input(config, "unexpected Cargo projection")
                        })?;
                    if !roots.iter().any(|root| relative.starts_with(root)) {
                        continue;
                    }
                    let path = Path::new(&grant.source);
                    if let Err(error) = candidate.stage(path, relative, None) {
                        return Ok(unavailable(path, error));
                    }
                    let copy = canonical_source_str(
                        config,
                        &root.join(relative),
                        "resolve private quality candidate",
                    )?;
                    grant.identity = digest_label(copy.as_bytes());
                    grant.source = copy;
                    grant.access = "read-write";
                    grant.purpose = "authoring";
                    writable = true;
                }
                if !writable {
                    return Ok(FixAttempt::Unavailable(
                        "no task-owned files in the Cargo projection".into(),
                    ));
                }
                let result = execute_offline_cargo_request(
                    config,
                    request,
                    options,
                    command,
                    Some(&projection),
                    CargoParallelism::Normal,
                    Some(cancellation),
                )?;
                if let Some(reason) = super::cargo_storage_exhaustion(&result) {
                    return Err(super::storage_blocker(
                        config,
                        request.scratch_host_dir,
                        reason,
                    ));
                }
                Ok(candidate.finish(result, "rs"))
            },
        );
    }

    let scratch = tempfile::tempdir().map_err(|source| KvistError::Io {
        operation: "create private formatter scratch",
        path: project.to_owned(),
        source,
    })?;
    let root = scratch.path().join(CANDIDATE);
    let mut candidate = Candidate::new(&root);
    for relative in roots {
        let path = source.project_dir.join(relative);
        match fs::symlink_metadata(&path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            _ => {}
        }
        if let Err(error) = candidate.stage(&path, relative, Some("go")) {
            return Ok(unavailable(&path, error));
        }
    }
    if candidate.files.is_empty() {
        return Ok(FixAttempt::Unavailable("no task-owned Go files".into()));
    }
    let program = [
        "/usr/bin/gofmt",
        "/usr/local/go/bin/gofmt",
        "/usr/local/bin/gofmt",
    ]
    .into_iter()
    .find_map(|path| Path::new(path).canonicalize().ok());
    let Some(program) = program.as_deref().and_then(Path::to_str) else {
        return Ok(FixAttempt::Unavailable(
            "gofmt is not installed in a system Go location".into(),
        ));
    };
    let result = execute_with_cancellation(
        config,
        ExecutionRequest {
            project_root: project,
            vcs_selection: admission.vcs,
            component_dir: source.component_dir,
            phase: ExecutionPhase::Verification,
            program,
            arguments: &GOFMT_ARGS.map(str::to_owned),
            environment: BTreeMap::new(),
            read_only_mounts: &[],
            scratch_host_dir: Some(scratch.path()),
            backend: admission.backend,
            policy_identity: admission.policy_identity,
        },
        options,
        admission.runner,
        cancellation,
    )?;
    Ok(candidate.finish(result, "go"))
}

/// Substitute read-only staged copies of only the grants touched by an agent.
pub(super) fn repair_projection(
    config: &SandboxConfig,
    project: &Path,
    scratch: &Path,
    projection: &cargo_context::CargoContext,
    edits: &[FixEdit],
) -> Result<cargo_context::CargoContext> {
    let root = scratch.join(CANDIDATE);
    let mut candidate = Candidate::new(&root);
    let mut projection = projection.clone();
    let mut remaining: BTreeSet<_> = edits.iter().map(|edit| &edit.relative_path).collect();
    let failure = |reason| invalid_request_input(config, reason);
    for grant in &mut projection.grants {
        let relative = Path::new(&grant.destination)
            .strip_prefix("/rust/project")
            .map_err(|_| failure("unexpected Cargo projection"))?;
        if !remaining.iter().any(|path| path.starts_with(relative)) {
            continue;
        }
        candidate
            .stage(Path::new(&grant.source), relative, None)
            .map_err(|source| KvistError::Io {
                operation: "stage private repair candidate",
                path: PathBuf::from(&grant.source),
                source,
            })?;
        for edit in edits
            .iter()
            .filter(|edit| edit.relative_path.starts_with(relative))
        {
            candidate.apply(edit)?;
            remaining.remove(&edit.relative_path);
        }
        let copy = canonical_source_str(config, &root.join(relative), "resolve repair candidate")?;
        grant.identity = digest_label(copy.as_bytes());
        grant.source = copy;
    }
    for edit in edits
        .iter()
        .filter(|edit| remaining.contains(&edit.relative_path))
    {
        let path = project.join(&edit.relative_path);
        if edit.original_digest.is_some() {
            candidate
                .stage(&path, &edit.relative_path, None)
                .map_err(|source| KvistError::Io {
                    operation: "stage additional Cargo source input",
                    path: path.clone(),
                    source,
                })?;
        } else {
            let parent = path
                .parent()
                .ok_or_else(|| failure("repair path has no parent"))?;
            crate::file_io::open_directory_no_links(parent).map_err(|source| KvistError::Io {
                operation: "inspect source addition parent",
                path: parent.to_owned(),
                source,
            })?;
            match fs::symlink_metadata(&path) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => (),
                _ => return Err(preimage_changed(edit)),
            }
        }
        candidate.apply(edit)?;
        let source = canonical_source_str(
            config,
            &root.join(&edit.relative_path),
            "resolve repair overlay",
        )?;
        projection.grants.push(super::SandboxGrant {
            identity: digest_label(source.as_bytes()),
            source,
            destination: format!("/rust/project/{}", edit.relative_path.display()),
            access: "read-only",
            purpose: "context",
        });
    }
    Ok(projection)
}

fn preimage_changed(edit: &FixEdit) -> KvistError {
    KvistError::AgentEvidenceFailed {
        reason: format!("repair preimage changed: {}", edit.relative_path.display()),
    }
}

fn unavailable(path: &Path, error: io::Error) -> FixAttempt {
    FixAttempt::Unavailable(format!("cannot stage {}: {error}", path.display()))
}

pub(crate) fn stage_workspace(project: &Path, destination: &Path, edits: &[FixEdit]) -> Result<()> {
    let mut candidate = Candidate::new(destination);
    candidate
        .stage_with_filter(
            project,
            Path::new(""),
            None,
            crate::task_commands::cross_component::workspace_input,
        )
        .map_err(|source| KvistError::Io {
            operation: "stage private workspace verification inputs",
            path: project.to_owned(),
            source,
        })?;
    for edit in edits {
        candidate.apply(edit)?;
    }
    Ok(())
}

struct Candidate<'a> {
    root: &'a Path,
    files: BTreeMap<PathBuf, String>,
    entries: usize,
    bytes: usize,
}

impl<'a> Candidate<'a> {
    fn new(root: &'a Path) -> Self {
        Self {
            root,
            files: BTreeMap::new(),
            entries: 0,
            bytes: 0,
        }
    }

    fn stage(&mut self, path: &Path, relative: &Path, extension: Option<&str>) -> io::Result<()> {
        self.stage_with_filter(path, relative, extension, |_| true)
    }

    fn stage_with_filter(
        &mut self,
        path: &Path,
        relative: &Path,
        extension: Option<&str>,
        include: impl Fn(&Path) -> bool,
    ) -> io::Result<()> {
        walk(
            path,
            relative,
            &mut self.entries,
            include,
            |path, relative, metadata| {
                let target = self.root.join(relative);
                if metadata.is_dir() {
                    return fs::create_dir_all(target);
                }
                if extension.is_some_and(|ext| !has_extension(path, ext)) {
                    return Ok(());
                }
                let bytes = read(path, &mut self.bytes)?;
                if let Some(parent) = target.parent() {
                    fs::create_dir_all(parent)?;
                }
                let mut staged = fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(target)?;
                staged.write_all(&bytes)?;
                staged.set_permissions(metadata.permissions())?;
                self.files.insert(relative.to_owned(), raw_digest(&bytes));
                Ok(())
            },
        )
    }

    fn apply(&self, edit: &FixEdit) -> Result<()> {
        if self.files.get(&edit.relative_path) != edit.original_digest.as_ref() {
            return Err(preimage_changed(edit));
        }
        let path = self.root.join(&edit.relative_path);
        let write = || -> io::Result<()> {
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::OpenOptions::new()
                .write(true)
                .create_new(edit.original_digest.is_none())
                .truncate(edit.original_digest.is_some())
                .open(&path)?
                .write_all(edit.contents.as_bytes())
        };
        write().map_err(|source| KvistError::Io {
            operation: "write private repair candidate",
            path,
            source,
        })
    }

    fn finish(self, result: ExecutionResult, extension: &str) -> FixAttempt {
        let edits = if result.output.status.success()
            && !result.cancelled
            && !result.timed_out
            && !result.output_limit_exceeded
            && !result.process_limit_exceeded()
        {
            self.edits(extension).map_err(|error| error.to_string())
        } else {
            Ok(Vec::new())
        };
        FixAttempt::Ran(result, edits)
    }

    fn edits(&self, extension: &str) -> io::Result<Vec<FixEdit>> {
        let mut seen = BTreeSet::new();
        let mut edits = Vec::new();
        let mut bytes = 0;
        walk(
            self.root,
            Path::new(""),
            &mut 0,
            |_| true,
            |path, relative, metadata| {
                if metadata.is_dir() {
                    return Ok(());
                }
                let Some(original) = self.files.get(relative) else {
                    return Err(io::Error::other("fixer created an unexpected file"));
                };
                if metadata.nlink() != 1 {
                    return Err(io::Error::other("fixer produced a hard-linked file"));
                }
                seen.insert(relative.to_owned());
                let next = read(path, &mut bytes)?;
                if raw_digest(&next) != *original {
                    if !has_extension(relative, extension) {
                        return Err(io::Error::other("fixer modified a non-source input"));
                    }
                    let contents = String::from_utf8(next).map_err(io::Error::other)?;
                    edits.push(FixEdit {
                        relative_path: relative.to_owned(),
                        original_digest: Some(original.clone()),
                        contents,
                    });
                }
                Ok(())
            },
        )?;
        if seen.len() != self.files.len() {
            return Err(io::Error::other("fixer removed one or more inputs"));
        }
        edits.sort_by(|left, right| left.relative_path.cmp(&right.relative_path));
        Ok(edits)
    }
}

fn has_extension(path: &Path, extension: &str) -> bool {
    path.extension().is_some_and(|value| value == extension)
}

fn raw_digest(bytes: &[u8]) -> String {
    use sha2::Digest;
    hex::encode(sha2::Sha256::digest(bytes))
}

fn read(path: &Path, total: &mut usize) -> io::Result<Vec<u8>> {
    use nix::{fcntl::openat, sys::stat::Mode};
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("missing candidate parent"))?;
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::other("missing candidate filename"))?;
    let parent = crate::file_io::open_directory_no_links(parent)?;
    let file = File::from(openat(
        &parent,
        name,
        OFlag::O_RDONLY | OFlag::O_CLOEXEC | OFlag::O_NOFOLLOW | OFlag::O_NONBLOCK,
        Mode::empty(),
    )?);
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.nlink() != 1 {
        return Err(io::Error::other(
            "quality candidate inputs must be regular files",
        ));
    }
    let mut bytes = Vec::new();
    file.take(FILE_LIMIT + 1).read_to_end(&mut bytes)?;
    *total += bytes.len();
    if bytes.len() as u64 > FILE_LIMIT || *total > TOTAL_LIMIT {
        return Err(io::Error::other(
            "quality candidate exceeds its source byte limit",
        ));
    }
    Ok(bytes)
}

fn walk(
    path: &Path,
    relative: &Path,
    entries: &mut usize,
    include: impl Fn(&Path) -> bool,
    mut visit: impl FnMut(&Path, &Path, &fs::Metadata) -> io::Result<()>,
) -> io::Result<()> {
    let mut pending = vec![(path.to_owned(), relative.to_owned())];
    while let Some((path, relative)) = pending.pop() {
        *entries += 1;
        if *entries > ENTRY_LIMIT || relative.components().count() > 64 {
            return Err(io::Error::other("quality candidate exceeds its path limit"));
        }
        let metadata = fs::symlink_metadata(&path)?;
        if (!metadata.is_dir() && !metadata.is_file()) || path.canonicalize()? != path {
            return Err(io::Error::other(
                "quality candidate contains a linked or special path",
            ));
        }
        visit(&path, &relative, &metadata)?;
        if metadata.is_dir() {
            let directory = crate::file_io::open_directory_no_links(&path)?;
            for entry in fs::read_dir(format!("/proc/self/fd/{}", directory.as_raw_fd()))? {
                if pending.len() + *entries >= ENTRY_LIMIT {
                    return Err(io::Error::other("quality candidate exceeds its path limit"));
                }
                let entry = entry?;
                let child = relative.join(entry.file_name());
                if include(&child) {
                    pending.push((path.join(entry.file_name()), child));
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn candidate_accepts_only_changes_to_existing_language_files() {
        let project = tempfile::tempdir().unwrap();
        let root = project.path().join("original");
        let scratch = tempfile::tempdir().unwrap();
        fs::create_dir(&root).unwrap();
        fs::write(root.join("lib.rs"), "pub fn f( ) {}\n").unwrap();
        fs::write(root.join("fixture.txt"), "keep\n").unwrap();
        let mut candidate = Candidate::new(scratch.path());
        candidate.stage(&root, Path::new("src"), None).unwrap();
        let path = candidate.root.join("src");
        fs::write(path.join("lib.rs"), "pub fn f() {}\n").unwrap();
        let edits = candidate.edits("rs").unwrap();
        assert_eq!(edits.len(), 1);
        assert_eq!(edits[0].relative_path, Path::new("src/lib.rs"));
        assert_eq!(
            edits[0].original_digest,
            Some(raw_digest(b"pub fn f( ) {}\n"))
        );
        assert_eq!(edits[0].contents, "pub fn f() {}\n");
        assert_eq!(
            fs::read_to_string(root.join("lib.rs")).unwrap(),
            "pub fn f( ) {}\n"
        );

        let other = path.join("fixture.txt");
        fs::write(&other, "changed").unwrap();
        assert!(
            candidate
                .edits("rs")
                .is_err_and(|error| error.to_string().contains("non-source"))
        );
        fs::remove_file(other).unwrap();
        assert!(
            candidate
                .edits("rs")
                .is_err_and(|error| error.to_string().contains("removed"))
        );
        fs::write(path.join("added.rs"), "").unwrap();
        assert!(
            candidate
                .edits("rs")
                .is_err_and(|error| error.to_string().contains("unexpected"))
        );
    }

    #[test]
    fn candidate_stages_a_workspace_larger_than_the_old_caps() {
        // Regression for `kvist verify --fix` on Kvist itself: the union
        // of every member's `src/` and `tests/` (~13 MiB, 579 files)
        // exceeded the old 1 MiB file / 8 MiB total caps, so staging
        // errored and the fix silently did nothing. A single candidate
        // holding several multi-MiB files must stage and diff.
        let project = tempfile::tempdir().unwrap();
        let root = project.path().join("original");
        fs::create_dir_all(&root).unwrap();
        let mut original = Vec::new();
        for index in 0..5 {
            let content = format!("// member {index}\n").repeat(600_000);
            assert!(
                content.len() > 1024 * 1024,
                "fixture file must exceed the old file cap"
            );
            fs::write(root.join(format!("lib{index}.rs")), &content).unwrap();
            original.push(content);
        }
        let total: usize = original.iter().map(String::len).sum();
        assert!(
            total > 8 * 1024 * 1024,
            "fixture must exceed the old total cap"
        );
        let scratch = tempfile::tempdir().unwrap();
        let mut candidate = Candidate::new(scratch.path());
        candidate.stage(&root, Path::new("src"), None).unwrap();
        let fixed = candidate.root.join("src/lib0.rs");
        fs::write(&fixed, format!("{}// fixed\n", original[0])).unwrap();
        let edits = candidate.edits("rs").unwrap();
        assert_eq!(edits.len(), 1);
        assert_eq!(edits[0].relative_path, Path::new("src/lib0.rs"));
        assert_eq!(
            edits[0].original_digest,
            Some(raw_digest(original[0].as_bytes()))
        );
        assert_eq!(edits[0].contents, format!("{}// fixed\n", original[0]));
    }

    #[test]
    fn machine_fixable_requires_help_on_every_diagnostic() {
        let command = "cargo clippy --offline --locked --all-targets -- -D warnings";
        // The overnight failure: two `let mut` lints, each with a
        // `help: remove this mut` suggestion.
        let lint = "error: variable does not need to be mutable\n   --> maerg/src/agent/review/evidence/inspection.rs:168:17\n    |\n168 |         let mut read = |evidence: &mut ReviewEvidence, path: String| {\n    |             ----^^^^\n    |\n    = help: remove this `mut`\n";
        assert!(QualityFix::is_machine_fixable(command, "", lint));
        // A compile error is never machine-fixable.
        let compile = "error[E0425]: cannot find value `roots` in this scope\n   --> maerg/src/logging.rs:347:33\nerror: could not compile `kvist-maerg` (lib) due to 1 previous error\n";
        assert!(!QualityFix::is_machine_fixable(command, "", compile));
        // A diagnostic without a following help is not fixable.
        let bare = "error: this function has too many arguments\n   --> maerg/src/lib.rs:10:1\n";
        assert!(!QualityFix::is_machine_fixable(command, "", bare));
        // Non-clippy stages are never machine-fixable.
        assert!(!QualityFix::is_machine_fixable(
            "cargo test --offline --locked",
            "",
            lint
        ));
        // No diagnostics at all is not a machine-fixable failure.
        assert!(!QualityFix::is_machine_fixable(command, "", ""));
    }

    #[test]
    fn mechanical_fixers_are_only_fmt_and_clippy() {
        assert!(QualityFix::Clippy.is_mechanical());
        assert!(QualityFix::Rustfmt.is_mechanical());
        assert!(!QualityFix::Gofmt.is_mechanical());
    }
}
