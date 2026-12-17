use super::*;

#[test]
fn native_offline_requests_grant_only_data_and_match_locked_alias_protocol() {
    let root = tempfile::tempdir().unwrap();
    let toolchain = root.path().join("toolchain");
    fs::create_dir_all(toolchain.join("bin")).unwrap();
    fs::write(toolchain.join("bin/cargo"), b"fixture").unwrap();
    for directory in ["runtime", "scratch", "workspace", "registry", "git"] {
        fs::create_dir(root.path().join(directory)).unwrap();
    }
    let mut config = SandboxConfig {
        runner: "/usr/bin/true".into(),
        backend: "/usr/bin/bwrap".into(),
        environment_allowlist: Vec::new(),
        max_stack_bytes: None,
        acquisition: crate::config::AcquisitionConfig::default(),
    };
    let backend = BackendIdentity {
        kind: "bubblewrap".into(),
        path: "/usr/bin/bwrap".into(),
        digest: digest_label(b"backend"),
    };
    for (present, command, parallelism) in [false, true].into_iter().flat_map(|present| {
        [
            (OfflineCommand::Test, CargoParallelism::Normal),
            (OfflineCommand::Test, CargoParallelism::Serial),
            (OfflineCommand::PublicDoc, CargoParallelism::Normal),
            (OfflineCommand::Metadata, CargoParallelism::Normal),
        ]
        .map(|(command, parallelism)| (present, command, parallelism))
    }) {
        let encoded = Request {
            config: &config,
            runner_identity: &digest_label(b"runner"),
            backend: &backend,
            policy_identity: &digest_label(b"policy"),
            toolchain_identity: &digest_label(b"toolchain"),
            toolchain_root: &toolchain,
            cargo: &toolchain.join("bin/cargo"),
            runtime: &root.path().join("runtime"),
            scratch: &root.path().join("scratch"),
            workspace: &root.path().join("workspace"),
            registry: present.then(|| root.path().join("registry")).as_deref(),
            git: present.then(|| root.path().join("git")).as_deref(),
            phase: Phase::Verification {
                command,
                lockfile_identity: &digest_label(b"lock"),
                projection: None,
                parallelism,
            },
        }
        .encode(&ExecutionOptions {
            timeout: Some(Duration::from_secs(1800)),
            output_limit: Some(16 << 20),
            live_stdout: None,
        })
        .unwrap();
        let request = galla::validation::parse_and_validate(&encoded).unwrap();
        assert_eq!(&request.argv[1..], command.arguments());
        assert_eq!(request.resources.max_processes, 4096);
        assert_eq!(request.resources.max_file_bytes, None);
        assert_eq!(request.resources.max_cache_bytes, None);
        assert_eq!(request.resources.max_scratch_bytes, 64 << 30);
        assert_eq!(request.resources.wall_time_ms, 1_800_000);
        assert_eq!(request.resources.max_output_bytes, 16 << 20);
        for (name, value) in galla::protocol::SERIAL_CARGO_ENV {
            assert_eq!(
                request.environment.get(name).map(String::as_str),
                (parallelism == CargoParallelism::Serial).then_some(value)
            );
        }
        let cache = request.cache.unwrap();
        assert_eq!(cache.cargo_home, HOME);
        assert!(cache.writable.is_none() && cache.approved.is_none());
        assert!(cache.promotion.is_none() && cache.lockfile.is_none());
        assert!(request.grants.iter().all(|grant| {
            grant.access == galla::protocol::Access::ReadOnly
                || grant.destination == CARGO_SCRATCH_DEST
        }));
        assert!(!request.grants.iter().any(|grant| grant.destination == HOME));
        assert_eq!(request.grants.len(), if present { 6 } else { 4 });
        let workspace = request
            .grants
            .iter()
            .find(|grant| grant.destination == CARGO_WORKING_DIRECTORY)
            .unwrap();
        assert_eq!(workspace.identity, digest_label(b"lock"));
    }
    for (origin, source, expected) in [
        (
            "https://registry.example.com/index",
            "registry+https://registry.example.com/index",
            galla::protocol::NativeRegistryProtocol::Git,
        ),
        (
            "https://registry.example.com/index/",
            "sparse+https://registry.example.com/index/",
            galla::protocol::NativeRegistryProtocol::Sparse,
        ),
    ] {
        config.acquisition.additional_sources = vec![crate::config::PackageSource::CargoRegistry {
            name: "alt".into(),
            index_origin: origin.into(),
            download_origin: "https://downloads.example.com/".into(),
        }];
        fs::write(
            root.path().join("workspace/Cargo.lock"),
            format!("version=4\n[[package]]\nname='fixture'\nversion='1.0.0'\nsource='{source}'\n"),
        )
        .unwrap();
        let encoded = Request {
            config: &config,
            runner_identity: &digest_label(b"runner"),
            backend: &backend,
            policy_identity: &digest_label(b"policy"),
            toolchain_identity: &digest_label(b"toolchain"),
            toolchain_root: &toolchain,
            cargo: &toolchain.join("bin/cargo"),
            runtime: &root.path().join("runtime"),
            scratch: &root.path().join("scratch"),
            workspace: &root.path().join("workspace"),
            registry: None,
            git: None,
            phase: Phase::Verification {
                command: OfflineCommand::Metadata,
                lockfile_identity: &digest_label(b"lock"),
                projection: None,
                parallelism: CargoParallelism::Normal,
            },
        }
        .encode(&ExecutionOptions::default())
        .unwrap();
        let request = galla::validation::parse_and_validate(&encoded).unwrap();
        let aliases = request.cache.unwrap().native.unwrap().registries.unwrap();
        assert_eq!(aliases.len(), 1);
        assert_eq!(aliases[0].protocol, expected);
        assert_eq!(aliases[0].index_origin, origin);
    }
    fs::write(root.path().join("workspace/Cargo.lock"), "version=4\n[[package]]\nsource='registry+https://registry.example.com/index/'\n[[package]]\nsource='sparse+https://registry.example.com/index/'\n").unwrap();
    let error = aliases::selected(&config, &root.path().join("workspace")).unwrap_err();
    assert!(error.to_string().contains("both Git and sparse"), "{error}");
}

#[test]
fn mandatory_ordered_rust_verification_runs_format_lint_build_before_test() {
    // REQ-TASK-RUN-FEEDBACK-AND-QUALITY: Rust test and implementation tasks
    // MUST pass a formatter check, strict linter, build, and test in that
    // order before recording completion. A failure at any pre-test stage
    // prevents the test stage from running.
    assert_eq!(
        OfflineCommand::PRE_TEST_CHECKS,
        [
            OfflineCommand::Format,
            OfflineCommand::Lint,
            OfflineCommand::Build,
        ]
    );
    assert_eq!(OfflineCommand::Format.arguments(), &["fmt", "--check"]);
    assert_eq!(
        OfflineCommand::Lint.arguments(),
        &[
            "clippy",
            "--offline",
            "--locked",
            "--all-targets",
            "--",
            "-D",
            "warnings"
        ]
    );
    assert_eq!(
        OfflineCommand::Build.arguments(),
        &["build", "--offline", "--locked"]
    );
    assert_eq!(
        OfflineCommand::Test.arguments(),
        &["test", "--offline", "--locked"]
    );
}

#[test]
fn native_repair_requires_writes_to_match_private_scratch() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    let toolchain = root.join("toolchain");
    let runtime = root.join("runtime");
    let scratch = root.join("scratch");
    let candidate = scratch.join("quality/src");
    let cargo = toolchain.join("bin/cargo");
    for directory in [
        toolchain.join("bin"),
        runtime.clone(),
        candidate.clone(),
        root.join("src"),
    ] {
        fs::create_dir_all(directory).unwrap();
    }
    fs::write(&cargo, "").unwrap();
    fs::write(root.join("src/lib.rs"), "").unwrap();
    fs::write(
        root.join("Cargo.toml"),
        "[package]\nname='fixture'\nversion='0.1.0'\nedition='2024'\n",
    )
    .unwrap();
    let config = SandboxConfig {
        runner: "/usr/bin/true".into(),
        backend: "/usr/bin/bwrap".into(),
        environment_allowlist: vec![],
        max_stack_bytes: None,
        acquisition: Default::default(),
    };
    let backend = BackendIdentity {
        kind: "bubblewrap".into(),
        path: "/usr/bin/bwrap".into(),
        digest: digest_label(b"backend"),
    };
    let mut projection =
        cargo_context::prepare_verification(&config, root, root, Instant::now()).unwrap();
    let source_grant = projection
        .grants
        .iter()
        .position(|grant| grant.destination == "/rust/project/src")
        .unwrap();
    let check = |projection: &cargo_context::CargoContext, command| {
        let encoded = Request {
            config: &config,
            runner_identity: &digest_label(b"runner"),
            backend: &backend,
            policy_identity: &digest_label(b"policy"),
            toolchain_identity: &digest_label(b"toolchain"),
            toolchain_root: &toolchain,
            cargo: &cargo,
            runtime: &runtime,
            scratch: &scratch,
            workspace: root,
            registry: None,
            git: None,
            phase: Phase::Verification {
                command,
                lockfile_identity: &digest_label(b"lock"),
                projection: Some(projection),
                parallelism: CargoParallelism::Normal,
            },
        }
        .encode(&ExecutionOptions::default())
        .unwrap();
        galla::validation::parse_and_validate(&encoded)
    };
    assert!(check(&projection, OfflineCommand::FormatFix).is_err());
    let mut writable = projection.clone();
    writable.grants[source_grant].access = "read-write";
    writable.grants[source_grant].purpose = "authoring";
    assert!(check(&writable, OfflineCommand::LintFix).is_err());
    writable.grants[source_grant].source = candidate.to_str().unwrap().into();
    for command in [OfflineCommand::FormatFix, OfflineCommand::LintFix] {
        assert!(check(&writable, command).is_ok());
    }
    assert!(check(&writable, OfflineCommand::Lint).is_err());
    assert!(check(&writable, OfflineCommand::Test).is_err());
    projection.grants[source_grant].source = candidate.to_str().unwrap().into();
    assert!(check(&projection, OfflineCommand::FormatFix).is_err());
}
