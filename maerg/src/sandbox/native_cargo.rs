use super::*;

#[path = "native_cargo/aliases.rs"]
mod aliases;

pub(super) const REGISTRY: &str = "/workspace/cargo-registry";
pub(super) const GIT: &str = "/workspace/cargo-git";
pub(super) const HOME: &str = "/workspace/scratch/cargo-home";
pub(super) const VERIFY_ARGS: [&str; 3] = ["test", "--offline", "--locked"];
const METADATA_ARGS: [&str; 6] = [
    "metadata",
    "--offline",
    "--locked",
    "--format-version",
    "1",
    "--all-features",
];

#[derive(Clone, PartialEq, Debug)]
pub(super) enum OfflineCommand {
    FormatFix,
    /// Read-only `cargo fmt --check`: the `format` stage of
    /// `kvist verify`. It changes nothing; `--fix` runs `FormatFix`
    /// (and rechecks) when this stage is red.
    FormatCheck,
    WorkspaceFormatFix,
    WorkspaceFormatCheck,
    WorkspaceLint,
    WorkspaceLintFix,
    WorkspaceBuild,
    /// Compile-only check over all targets, run before clippy for
    /// contract tasks so suite compile errors surface as compile
    /// errors (repairable as such) rather than lint failures.
    CheckAllTargets,
    Lint,
    /// Unit-only clippy (`--lib --bins --workspace`), for non-contract
    /// task verification whose test gate is likewise unit-only.
    LintUnit,
    /// Unit-only clippy pinned to one owning package
    /// (`--lib --bins --package <name> -- -D warnings`), for
    /// non-contract task verification in a multi-member workspace.
    /// The argv is built from the approved prefix plus exactly one
    /// `--package <name>` pair followed by `-- -D warnings`, so a
    /// sibling member's lint failure cannot gate this component's
    /// tasks. `package` must name the owning component's package.
    LintUnitPackage {
        package: String,
    },
    /// Package-scoped `clippy --fix` for one owning component's
    /// package. The argv is built from the approved prefix plus
    /// exactly one `--package <name>` pair, so the fixer can never
    /// resolve a sibling component's `[[test]]` targets in the
    /// projected workspace.
    LintFix {
        package: String,
    },
    Build,
    Test,
    /// Unit tests only: the `#[cfg(test)]` modules inside `src/` of
    /// every member, in library and binary targets.
    TestUnit,
    /// Unit tests only for one owning package
    /// (`--lib --bins --package <name>`), for non-contract task
    /// verification in a multi-member workspace. The argv is built
    /// from the approved prefix plus exactly one `--package <name>`
    /// pair, so only the owning component's `#[cfg(test)]` modules
    /// run; a sibling member's red test defers that member's tasks
    /// instead of blocking this component's. `package` must name the
    /// owning component's package.
    TestUnitPackage {
        package: String,
    },
    /// Integration tests only, restricted to the named integration
    /// targets. `--test NAME` only *adds* targets to the selected
    /// set (and `--tests` is a kind filter, not a restriction), so
    /// this variant must name every integration target the stage is
    /// to run. `arguments` is the complete, ready-to-execute argv
    /// (prefix plus one `--test NAME` pair per target), built by
    /// `TestIntegration::new`, so no call site can drop the prefix
    /// or the targets by using the wrong accessor.
    TestIntegration {
        arguments: Vec<String>,
    },
    /// Unit and integration tests, in one Cargo invocation. The
    /// default `kvist verify` test stage.
    TestAll,
    ContractTest,
    PublicDoc,
    Metadata,
}

impl OfflineCommand {
    /// Pre-test stages for one verification lane. Non-contract tasks
    /// lint only unit targets (`--lib --bins`): their test gate is
    /// unit-only, so integration-target lint must not gate them —
    /// integration lint belongs to the whole-workspace lane and the
    /// deferred integration pass. Contract-test tasks lint
    /// `--all-targets`, because the suite they own is an integration
    /// target and must compile under the same gate.
    pub(super) fn pre_test_checks(contract_tests: bool) -> Vec<Self> {
        // Format first: it is the cheapest stage, and a formatting
        // failure must be fixed (not merely reported) before the
        // lint stage reads the same files. The caller auto-fixes a
        // red format stage and re-runs it before proceeding.
        if contract_tests {
            // Compile the suite first: a compile error in newly
            // authored test code is the most common contract-task
            // failure, and `cargo check --all-targets` reports it
            // directly instead of letting clippy fail first and
            // forcing a repair round against lint diagnostics.
            vec![
                Self::FormatCheck,
                Self::CheckAllTargets,
                Self::Lint,
                Self::Build,
            ]
        } else {
            vec![Self::FormatCheck, Self::LintUnit, Self::Build]
        }
    }

    /// Pre-test stages for a non-contract task whose unit gate is
    /// pinned to the owning package. Identical to
    /// `pre_test_checks(false)` except the unit-only clippy stage is
    /// package-scoped, matching the package-scoped unit test stage
    /// that follows it. Contract tasks keep the workspace-wide
    /// stages: their suite is an integration target and must compile
    /// and lint under the whole-workspace gate.
    pub(super) fn pre_test_checks_for_package(package: &str) -> Vec<Self> {
        // Format first, as in `pre_test_checks`: a red format stage
        // is auto-fixed and re-run before lint reads the same files.
        vec![
            Self::FormatCheck,
            Self::LintUnitPackage {
                package: package.to_owned(),
            },
            Self::Build,
        ]
    }

    /// Integration tests only, for exactly `targets` — one `--test
    /// NAME` pair each, after the approved `test --offline --locked
    /// --workspace` prefix. Naming the targets is what makes this
    /// integration-only: Cargo's `--tests` is a kind filter, not a
    /// restriction, and `--test NAME` only adds targets, so an
    /// un-named invocation would run the unit tests as well.
    pub(super) fn test_integration(targets: Vec<String>) -> Self {
        let mut arguments: Vec<String> = galla::protocol::CARGO_TEST_INTEGRATION_PREFIX
            .iter()
            .map(|arg| (*arg).to_owned())
            .collect();
        arguments.extend(
            targets
                .into_iter()
                .flat_map(|target| ["--test".to_string(), target]),
        );
        Self::TestIntegration { arguments }
    }

    /// The complete argv for this command. Every variant carries
    /// its full argument list: the integration-only variant because
    /// it must name every integration target the stage is to run
    /// (see `TestIntegration::new`), the rest because their argv is
    /// a fixed, approved shape.
    pub(super) fn arguments(self) -> Vec<String> {
        match self {
            Self::TestIntegration { arguments } => arguments,
            Self::FormatFix => galla::protocol::CARGO_FMT_FIX_ARGS
                .iter()
                .map(|arg| (*arg).to_owned())
                .collect(),
            Self::FormatCheck => vec!["fmt".to_owned(), "--check".to_owned()],
            Self::WorkspaceFormatFix => galla::protocol::CARGO_WORKSPACE_FMT_FIX_ARGS
                .map(str::to_owned)
                .to_vec(),
            Self::WorkspaceFormatCheck => galla::protocol::CARGO_WORKSPACE_FMT_CHECK_ARGS
                .map(str::to_owned)
                .to_vec(),
            Self::WorkspaceLint => galla::protocol::CARGO_WORKSPACE_CLIPPY_ARGS
                .map(str::to_owned)
                .to_vec(),
            Self::WorkspaceLintFix => galla::protocol::CARGO_WORKSPACE_CLIPPY_FIX_ARGS
                .map(str::to_owned)
                .to_vec(),
            Self::WorkspaceBuild => galla::protocol::CARGO_WORKSPACE_BUILD_ARGS
                .map(str::to_owned)
                .to_vec(),
            Self::CheckAllTargets => galla::protocol::CARGO_CHECK_ALL_TARGETS_ARGS
                .iter()
                .map(|arg| (*arg).to_owned())
                .collect(),
            Self::Lint => vec![
                "clippy",
                "--offline",
                "--locked",
                "--all-targets",
                "--",
                "-D",
                "warnings",
            ]
            .into_iter()
            .map(str::to_owned)
            .collect(),
            Self::LintUnit => galla::protocol::CARGO_CLIPPY_UNIT_ARGS
                .iter()
                .map(|arg| (*arg).to_owned())
                .collect(),
            Self::LintUnitPackage { package } => {
                let mut arguments: Vec<String> = galla::protocol::CARGO_CLIPPY_UNIT_PACKAGE_PREFIX
                    .iter()
                    .map(|arg| (*arg).to_owned())
                    .collect();
                arguments.push("--package".to_owned());
                arguments.push(package.clone());
                arguments.extend(["--".to_owned(), "-D".to_owned(), "warnings".to_owned()]);
                arguments
            }
            Self::LintFix { package } => {
                let mut arguments: Vec<String> = galla::protocol::CARGO_CLIPPY_FIX_PREFIX
                    .iter()
                    .map(|arg| (*arg).to_owned())
                    .collect();
                arguments.push("--package".to_owned());
                arguments.push(package.clone());
                arguments
            }
            Self::Build => ["build", "--offline", "--locked"]
                .into_iter()
                .map(str::to_owned)
                .collect(),
            Self::Test => VERIFY_ARGS.into_iter().map(str::to_owned).collect(),
            Self::TestUnit => galla::protocol::CARGO_UNIT_TEST_ARGS
                .iter()
                .map(|arg| (*arg).to_owned())
                .collect(),
            Self::TestUnitPackage { package } => {
                let mut arguments: Vec<String> = galla::protocol::CARGO_UNIT_TEST_PACKAGE_PREFIX
                    .iter()
                    .map(|arg| (*arg).to_owned())
                    .collect();
                arguments.push("--package".to_owned());
                arguments.push(package.clone());
                arguments
            }
            Self::TestAll => galla::protocol::CARGO_ALL_TEST_ARGS
                .iter()
                .map(|arg| (*arg).to_owned())
                .collect(),
            Self::ContractTest => galla::protocol::CARGO_CONTRACT_TEST_ARGS
                .iter()
                .map(|arg| (*arg).to_owned())
                .collect(),
            Self::PublicDoc => galla::protocol::CARGO_PUBLIC_DOC_ARGS
                .iter()
                .map(|arg| (*arg).to_owned())
                .collect(),
            Self::Metadata => METADATA_ARGS.into_iter().map(str::to_owned).collect(),
        }
    }
}

pub(super) enum Phase<'a> {
    Verification {
        command: OfflineCommand,
        lockfile_identity: &'a str,
        projection: Option<&'a super::cargo_context::CargoContext>,
        parallelism: CargoParallelism,
    },
}

pub(super) struct Request<'a> {
    pub config: &'a SandboxConfig,
    pub runner_identity: &'a str,
    pub backend: &'a BackendIdentity,
    pub policy_identity: &'a str,
    pub toolchain_identity: &'a str,
    pub toolchain_root: &'a Path,
    pub cargo: &'a Path,
    pub runtime: &'a Path,
    pub scratch: &'a Path,
    pub workspace: &'a Path,
    pub registry: Option<&'a Path>,
    pub git: Option<&'a Path>,
    pub phase: Phase<'a>,
}

pub(super) fn data(config: &SandboxConfig, home: &Path, child: &str) -> Result<Option<PathBuf>> {
    let path = home.join(child);
    match fs::symlink_metadata(&path) {
        Ok(_) => {
            if !rust_environment::inspect(config, &path)?.is_dir() {
                return Err(KvistError::SandboxUnavailable {
                    runner: config.runner.clone(),
                    reason: format!(
                        "native Cargo data `{}` must be a non-link directory",
                        path.display()
                    ),
                });
            }
            Ok(Some(path))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(sandbox_path_error(
            config,
            "inspect native Cargo data",
            &path,
            error,
        )),
    }
}

impl Request<'_> {
    pub(super) fn encode(self, options: &ExecutionOptions) -> Result<Vec<u8>> {
        let source =
            |path: &Path, context: &'static str| canonical_source_str(self.config, path, context);
        let toolchain = source(self.toolchain_root, "resolve native Cargo toolchain")?;
        let cargo = source(self.cargo, "resolve native Cargo executable")?;
        let relative = Path::new(&cargo)
            .strip_prefix(&toolchain)
            .map_err(|error| KvistError::SandboxUnavailable {
                runner: self.config.runner.clone(),
                reason: format!("Cargo `{cargo}` is not beneath `{toolchain}`: {error}"),
            })?;
        let cargo = format!("{CARGO_TOOLCHAIN_DEST}/{}", relative.display());
        let workspace = source(self.workspace, "resolve native Cargo workspace")?;
        let scratch = source(self.scratch, "resolve private Cargo scratch")?;
        let runtime = source(self.runtime, "resolve private Cargo runtime")?;
        let destination = CARGO_WORKING_DIRECTORY;
        let scratch_identity = digest_label(scratch.as_bytes());
        let workspace_identity = match &self.phase {
            Phase::Verification {
                lockfile_identity, ..
            } => (*lockfile_identity).to_owned(),
        };
        let mut grants = vec![
            SandboxGrant {
                source: toolchain,
                destination: CARGO_TOOLCHAIN_DEST.into(),
                access: "read-only",
                purpose: "toolchain",
                identity: self.toolchain_identity.into(),
            },
            SandboxGrant {
                source: runtime.clone(),
                destination: CARGO_RUNTIME_BIN_DEST.into(),
                access: "read-only",
                purpose: "runtime",
                identity: digest_label(runtime.as_bytes()),
            },
            SandboxGrant {
                source: scratch,
                destination: CARGO_SCRATCH_DEST.into(),
                access: "read-write",
                purpose: "scratch",
                identity: scratch_identity.clone(),
            },
        ];
        let projection = match &self.phase {
            Phase::Verification { projection, .. } => *projection,
        };
        let working_directory = if let Some(projection) = projection {
            grants.extend(projection.grants.iter().cloned());
            projection.directory.as_str()
        } else {
            grants.push(SandboxGrant {
                source: workspace,
                destination: destination.into(),
                access: "read-only",
                purpose: "verification",
                identity: workspace_identity.clone(),
            });
            destination
        };
        let mut endpoint = |path: Option<&Path>, destination: &str, purpose| {
            path.map(|path| -> Result<SandboxCacheEndpoint> {
                let source = source(path, "resolve native Cargo data endpoint")?;
                let identity = digest_label(source.as_bytes());
                grants.push(SandboxGrant {
                    source,
                    destination: destination.into(),
                    access: "read-only",
                    purpose,
                    identity: identity.clone(),
                });
                Ok(SandboxCacheEndpoint {
                    destination: destination.into(),
                    identity,
                })
            })
            .transpose()
        };
        let registry = endpoint(self.registry, REGISTRY, "registry")?;
        let git = endpoint(self.git, GIT, "dependency-cache")?;
        let mut environment = BTreeMap::from([
            ("HOME".into(), format!("{CARGO_SCRATCH_DEST}/home")),
            ("PATH".into(), CARGO_RUNTIME_BIN_DEST.into()),
            ("CARGO_HOME".into(), HOME.into()),
            (
                "CARGO_TARGET_DIR".into(),
                format!("{CARGO_SCRATCH_DEST}/target"),
            ),
        ]);
        let Phase::Verification {
            command,
            parallelism,
            ..
        } = self.phase;
        let phase = ExecutionPhase::Verification;
        let network = SandboxNetwork {
            mode: "deny",
            allowed_sources: Vec::new(),
        };
        let lockfile: Option<SandboxLockfileWorkspace> = None;
        environment.insert("CARGO_NET_OFFLINE".into(), "true".into());
        if parallelism == CargoParallelism::Serial {
            environment.extend(
                galla::protocol::SERIAL_CARGO_ENV
                    .map(|(name, value)| (name.to_owned(), value.to_owned())),
            );
        }
        let mut arguments = vec![cargo.clone()];
        arguments.extend(
            command
                .arguments()
                .iter()
                .map(|argument| (*argument).to_owned()),
        );
        // The command and mount-plan identities must match the runner's
        // canonical recomputation exactly, so derive them with the shared
        // helpers rather than a locally invented JSON encoding.
        let command_identity = galla::protocol::command_identity(&arguments);
        let wire_grants = grants.iter().map(wire_grant).collect::<Result<Vec<_>>>()?;
        let mount_plan_identity = galla::protocol::mount_plan_identity(&wire_grants);
        let request = SandboxRequest {
            protocol: REQUEST_PROTOCOL,
            protocol_version: PROTOCOL_VERSION,
            phase: phase.wire(),
            argv: &arguments,
            working_directory,
            environment: &environment,
            network,
            resources: SandboxResources {
                wall_time_ms: match options.timeout {
                    Some(timeout) => bounded_millis(self.config, timeout)?,
                    None => DEFAULT_WALL_TIME_MS,
                },
                max_output_bytes: match options.output_limit {
                    Some(limit) => bounded_output_bytes(self.config, limit)?,
                    None => DEFAULT_MAX_OUTPUT_BYTES,
                },
                max_processes: DEFAULT_MAX_PROCESSES,
                max_files: DEFAULT_MAX_FILES,
                // RLIMIT_FSIZE would also cap sparse fixtures and Cargo outputs.
                max_file_bytes: None,
                max_stack_bytes: self
                    .config
                    .max_stack_bytes
                    .or(Some(DEFAULT_MAX_STACK_BYTES)),
                max_scratch_bytes: galla::protocol::MAX_SCRATCH_BYTES,
                max_cache_bytes: None,
            },
            identities: SandboxIdentities {
                runner: self.runner_identity.into(),
                backend: SandboxBackend {
                    kind: self.backend.kind.clone(),
                    path: self.backend.path.clone(),
                    digest: self.backend.digest.clone(),
                },
                policy: self.policy_identity.into(),
                toolchain: self.toolchain_identity.into(),
                command: command_identity,
                mount_plan: mount_plan_identity,
            },
            grants: &grants,
            toolchain: SandboxToolchain::Cargo {
                identity: self.toolchain_identity.into(),
                root: CARGO_TOOLCHAIN_DEST.into(),
                cargo,
            },
            cache: Some(SandboxCache {
                cargo_home: HOME.into(),
                registry: REGISTRY.into(),
                git: GIT.into(),
                native: Some(SandboxNativeCache {
                    registry,
                    git,
                    registries: aliases::selected(self.config, self.workspace)?,
                }),
                writable: None,
                approved: None,
                lockfile,
                promotion: None,
            }),
            scratch: Some(SandboxScratch {
                destination: CARGO_SCRATCH_DEST,
                identity: scratch_identity,
            }),
        };
        serde_json::to_vec(&request).map_err(|error| KvistError::SandboxUnavailable {
            runner: self.config.runner.clone(),
            reason: format!("cannot encode native Cargo request: {error}"),
        })
    }
}

#[cfg(test)]
#[path = "native_cargo/tests.rs"]
mod tests;
