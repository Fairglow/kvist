use super::*;

pub(super) fn config() -> SandboxConfig {
    SandboxConfig {
        runner: "/not-invoked".into(),
        backend: "/not-invoked".into(),
        environment_allowlist: Vec::new(),
        max_stack_bytes: None,
        acquisition: crate::config::AcquisitionConfig::default(),
    }
}

#[test]
fn local_sources_follow_declared_paths_not_workspace_membership() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    fs::write(
        root.join("Cargo.toml"),
        "[workspace]\nmembers=['consumer','api','helper','unrelated']\n\
         [workspace.dependencies]\nrenamed={package='api',path='api'}",
    )
    .unwrap();
    for (name, extra) in [
        ("consumer", "[dependencies]\nrenamed.workspace=true"),
        (
            "api",
            "[target.'cfg(unix)'.build-dependencies]\nhelper={path='../helper'}\n\
             [dev-dependencies]\nunrelated={path='../unrelated'}",
        ),
        ("helper", ""),
        ("unrelated", ""),
    ] {
        let package = root.join(name);
        fs::create_dir_all(package.join("src")).unwrap();
        fs::write(package.join("src/lib.rs"), "pub fn example() {}").unwrap();
        fs::write(package.join("DESIGN.md"), "private intent").unwrap();
        fs::write(
            package.join("Cargo.toml"),
            format!("[package]\nname='{name}'\nversion='0.1.0'\n{extra}\n"),
        )
        .unwrap();
    }

    let context = prepare(&config(), root, &root.join("consumer"), Instant::now()).unwrap();
    assert_eq!(
        context.local_sources,
        [
            "api/Cargo.toml",
            "api/src",
            "helper/Cargo.toml",
            "helper/src"
        ]
        .map(PathBuf::from)
        .into()
    );
}

#[test]
fn verification_projects_only_the_registered_external_suite_read_only() {
    let project = tempfile::tempdir().unwrap();
    let member = project.path().join("member");
    let peer = project.path().join("other");
    let suite = project.path().join("tests/member");
    let other = project.path().join("tests/other");
    let child = suite.join("child");
    for path in [
        &member.join("src"),
        &peer.join("src"),
        &suite,
        &other,
        &child,
    ] {
        fs::create_dir_all(path).unwrap();
    }
    fs::write(
        project.path().join("Cargo.toml"),
        "[workspace]\nmembers=['member','other']\ndefault-members=['other']",
    )
    .unwrap();
    fs::write(
        peer.join("Cargo.toml"),
        "[package]\nname='peer'\nversion='0.1.0'\n[[test]]\nname='kvist-contract'\npath='../tests/other/contract.rs'\n",
    )
    .unwrap();
    fs::write(peer.join("src/lib.rs"), "").unwrap();
    fs::write(
        member.join("Cargo.toml"),
        "[package]\nname='fixture'\nversion='0.1.0'\n[[test]]\nname='kvist-contract'\npath='../tests/member/contract.rs'\n",
    )
    .unwrap();
    fs::write(member.join("src/lib.rs"), "").unwrap();
    fs::write(suite.join("contract.rs"), "").unwrap();
    fs::write(other.join("contract.rs"), "").unwrap();
    fs::write(child.join("contract.rs"), "").unwrap();

    let verification =
        prepare_verification(&config(), project.path(), &member, Instant::now()).unwrap();
    let external: Vec<_> = verification
        .grants
        .iter()
        .filter(|grant| grant.destination.contains("/tests/"))
        .collect();
    // The registered external suite is mounted as its whole directory (one
    // read-only grant), so a descendant module the entry resolves as
    // `mod ...;` is mounted too and the suite builds in-sandbox.
    assert_eq!(external.len(), 1);
    assert!(
        external[0].destination.ends_with("/tests/member"),
        "the suite directory is the external grant: {:?}",
        external[0].destination
    );
    assert_eq!(external[0].access, "read-only");
    assert_eq!(verification.directory, "/rust/project/member");

    fs::remove_file(other.join("contract.rs")).unwrap();
    assert!(prepare_verification(&config(), project.path(), &member, Instant::now()).is_ok());
    assert!(prepare_verification(&config(), project.path(), &peer, Instant::now()).is_err());

    let authoring = prepare(&config(), project.path(), &member, Instant::now()).unwrap();
    assert!(
        authoring
            .grants
            .iter()
            .all(|grant| !grant.destination.contains("/tests/"))
    );
}

#[test]
fn workspace_integration_targets_mirror_cargo_tests_selection() {
    // The integration-only `kvist verify --tests integration` stage
    // names every integration target explicitly, because Cargo's
    // `--tests` is a kind filter, not a restriction. The
    // enumeration must therefore mirror `--tests` exactly: explicit
    // `[[test]]` names (except `test = false` and
    // `required-features` targets), plus auto-discovered `tests/*.rs`
    // and `tests/<dir>/main.rs` unless `autotests = false`, over
    // every package in the projection including a root package.
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    let member = root.join("member");
    let other = root.join("other");
    fs::create_dir_all(member.join("src")).unwrap();
    fs::create_dir_all(member.join("tests/nested")).unwrap();
    fs::create_dir_all(other.join("src")).unwrap();
    fs::create_dir_all(other.join("tests")).unwrap();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(
        root.join("Cargo.toml"),
        "[package]\nname='root'\nversion='0.1.0'\n[workspace]\nmembers=['member','other']\ndefault-members=[]\n",
    )
    .unwrap();
    fs::write(
        member.join("Cargo.toml"),
        "[package]\nname='fixture'\nversion='0.1.0'\n[[test]]\nname='explicit'\npath='tests/explicit.rs'\n[[test]]\nname='disabled'\npath='tests/disabled.rs'\ntest = false\n[[test]]\nname='needsfeat'\npath='tests/feat.rs'\nrequired-features=['feat']\n[features]\nfeat=[]\n",
    )
    .unwrap();
    fs::write(
        other.join("Cargo.toml"),
        "[package]\nname='peer'\nversion='0.1.0'\nautotests = false\n[[test]]\nname='only-explicit'\npath='tests/only.rs'\n",
    )
    .unwrap();
    for path in [
        "member/src/lib.rs",
        "member/tests/explicit.rs",
        "member/tests/disabled.rs",
        "member/tests/feat.rs",
        "member/tests/auto.rs",
        "member/tests/.hidden.rs",
        "member/tests/nested/main.rs",
        "member/tests/nested/inner.rs",
        "other/src/lib.rs",
        "other/tests/only.rs",
        "other/tests/auto-ignored.rs",
        "src/lib.rs",
    ] {
        fs::write(root.join(path), "").unwrap();
    }
    let workspace = prepare_workspace_verification(&config(), root, Instant::now()).unwrap();
    assert_eq!(
        workspace.integration_targets,
        vec!["auto", "explicit", "nested", "only-explicit"],
        "explicit, auto-discovered, and root-package targets only; `test = false`, \
         `required-features`, hidden, nested plain files, and autotests-off files excluded"
    );
}

#[test]
fn workspace_verification_projects_every_registered_external_suite() {
    // Regression test for `kvist verify --fix` failing with
    // "can't find integration-test `kvist-contract` at path
    // `/rust/project/maerg/../tests/maerg/contract.rs`" even though the
    // file exists on the host: the workspace projection is rooted at the
    // project, so the old `root == &component` gate mounted no member's
    // external suite. Every member's suite must be mounted, read-only,
    // and a missing entry must fail closed (as single-component
    // verification already does).
    let project = tempfile::tempdir().unwrap();
    let member = project.path().join("member");
    let peer = project.path().join("other");
    let suite = project.path().join("tests/member");
    let other = project.path().join("tests/other");
    let child = suite.join("child");
    for path in [
        &member.join("src"),
        &peer.join("src"),
        &suite,
        &other,
        &child,
    ] {
        fs::create_dir_all(path).unwrap();
    }
    fs::write(
        project.path().join("Cargo.toml"),
        "[workspace]\nmembers=['member','other']\ndefault-members=['other']",
    )
    .unwrap();
    fs::write(
        peer.join("Cargo.toml"),
        "[package]\nname='peer'\nversion='0.1.0'\n[[test]]\nname='kvist-contract'\npath='../tests/other/contract.rs'\n",
    )
    .unwrap();
    fs::write(peer.join("src/lib.rs"), "").unwrap();
    fs::write(
        member.join("Cargo.toml"),
        "[package]\nname='fixture'\nversion='0.1.0'\n[[test]]\nname='kvist-contract'\npath='../tests/member/contract.rs'\n",
    )
    .unwrap();
    fs::write(member.join("src/lib.rs"), "").unwrap();
    fs::write(suite.join("contract.rs"), "").unwrap();
    fs::write(other.join("contract.rs"), "").unwrap();
    fs::write(child.join("contract.rs"), "").unwrap();

    fs::write(member.join("build.rs"), "fn main() {}").unwrap();
    let workspace =
        prepare_workspace_verification(&config(), project.path(), Instant::now()).unwrap();
    for root in [
        "member/src",
        "member/build.rs",
        "other/src",
        "tests/member",
        "tests/other",
    ] {
        assert!(workspace.repair_scope.roots.contains(Path::new(root)));
    }
    assert!(!workspace.repair_scope.roots.contains(Path::new("tests")));
    let external: Vec<_> = workspace
        .grants
        .iter()
        .filter(|grant| grant.destination.contains("/tests/"))
        .collect();
    assert_eq!(external.len(), 2, "both members' suites must be mounted");
    let destinations: Vec<_> = external
        .iter()
        .map(|grant| grant.destination.as_str())
        .collect();
    assert!(
        destinations.contains(&"/rust/project/tests/member"),
        "the member suite directory is a workspace grant: {destinations:?}"
    );
    assert!(
        destinations.contains(&"/rust/project/tests/other"),
        "the peer suite directory is a workspace grant: {destinations:?}"
    );
    assert!(external.iter().all(|grant| grant.access == "read-only"));
    assert_eq!(workspace.directory, "/rust/project");

    fs::remove_file(other.join("contract.rs")).unwrap();
    assert!(prepare_workspace_verification(&config(), project.path(), Instant::now()).is_err());
}

#[test]
fn verification_refuses_workspace_default_targets_outside_the_component() {
    let project = tempfile::tempdir().unwrap();
    let manifest = project.path().join("Cargo.toml");
    let verify = || prepare_verification(&config(), project.path(), project.path(), Instant::now());
    fs::write(&manifest, "[workspace]\nmembers=['other']").unwrap();
    let Err(virtual_workspace) = verify() else {
        panic!("a virtual workspace must not verify default members");
    };
    assert!(virtual_workspace.to_string().contains("virtual workspace"));

    let package = "[package]\nname='fixture'\nversion='0.1.0'";
    fs::write(
        &manifest,
        format!("{package}\n[workspace]\ndefault-members=['other']"),
    )
    .unwrap();
    let Err(other_default) = verify() else {
        panic!("verification must not select a peer package");
    };
    assert!(other_default.to_string().contains("workspace defaults"));
    fs::write(
        &manifest,
        format!("{package}\n[workspace]\ndefault-members=['.']"),
    )
    .unwrap();
    assert!(verify().is_ok());
}

#[test]
fn acquisition_snapshot_preserves_metadata_but_not_source_or_host_configuration() {
    let project = tempfile::tempdir().unwrap();
    let destination = tempfile::tempdir().unwrap();
    fs::create_dir(project.path().join("src")).unwrap();
    fs::create_dir(project.path().join(".cargo")).unwrap();
    let manifest = "[package]\nname='fixture'\nversion='0.1.0'\nedition='2024'\n";
    fs::write(project.path().join("Cargo.toml"), manifest).unwrap();
    fs::write(project.path().join("Cargo.lock"), "version=4\n").unwrap();
    fs::write(project.path().join("src/lib.rs"), "PRIVATE_SOURCE_CONTENT").unwrap();
    fs::write(
        project.path().join(".cargo/config.toml"),
        "[alias]\nbuild='dangerous'\n",
    )
    .unwrap();
    fs::write(project.path().join("REQUIREMENTS.md"), "PRIVATE_INTENT").unwrap();
    let mut config = config();
    config
        .acquisition
        .additional_sources
        .push(crate::config::PackageSource::CargoRegistry {
            name: "approved".into(),
            index_origin: "https://registry.example.invalid/index/".into(),
            download_origin: "https://registry.example.invalid/crates/".into(),
        });
    let identity =
        stage_native_admission_workspace(&config, project.path(), destination.path()).unwrap();
    assert_eq!(identity, crate::vendoring::lockfile_digest(b"version=4\n"));
    assert_eq!(
        fs::read_to_string(destination.path().join("Cargo.toml")).unwrap(),
        manifest
    );
    assert!(
        fs::read(destination.path().join("src/lib.rs"))
            .unwrap()
            .is_empty()
    );
    assert!(!destination.path().join("REQUIREMENTS.md").exists());
    assert!(!destination.path().join(".cargo").exists());
    assert_eq!(
        fs::read_to_string(project.path().join("src/lib.rs")).unwrap(),
        "PRIVATE_SOURCE_CONTENT"
    );
}

#[test]
fn acquisition_snapshot_rejects_links_and_missing_lockfiles() {
    for linked in [false, true] {
        let project = tempfile::tempdir().unwrap();
        let destination = tempfile::tempdir().unwrap();
        fs::create_dir(project.path().join("src")).unwrap();
        fs::write(
            project.path().join("Cargo.toml"),
            "[package]\nname='fixture'\nversion='0.1.0'\n",
        )
        .unwrap();
        if linked {
            fs::write(project.path().join("Cargo.lock"), "version=4\n").unwrap();
            std::os::unix::fs::symlink("/etc/passwd", project.path().join("src/lib.rs")).unwrap();
        } else {
            fs::write(project.path().join("src/lib.rs"), "").unwrap();
        }
        assert!(
            stage_native_admission_workspace(&config(), project.path(), destination.path())
                .is_err()
        );
    }
}

#[test]
fn clean_subtrees_collapse_before_mount_bounds_and_provider_aliases_fail() {
    let project = tempfile::tempdir().unwrap();
    fs::create_dir(project.path().join("src")).unwrap();
    fs::write(
        project.path().join("Cargo.toml"),
        "[package]\nname='fixture'\nversion='0.1.0'\n",
    )
    .unwrap();
    for index in 0..257 {
        fs::write(project.path().join(format!("src/file{index}.rs")), "").unwrap();
    }
    let context = prepare(&config(), project.path(), project.path(), Instant::now()).unwrap();
    assert_eq!(context.grants.len(), 2);
    fs::create_dir(project.path().join("src/provider")).unwrap();
    fs::write(
        project.path().join("src/provider/Cargo.toml"),
        "[package]\nname='provider'\nversion='0.1.0'\n",
    )
    .unwrap();
    fs::write(project.path().join("Cargo.toml"), "[package]\nname='fixture'\nversion='0.1.0'\n[dependencies]\nprovider={path='src/provider'}\n").unwrap();
    assert!(
        prepare(&config(), project.path(), project.path(), Instant::now())
            .err()
            .unwrap()
            .to_string()
            .contains("overlap writable")
    );
}

#[test]
fn declared_sources_cannot_escape_use_links_or_hidden_roots() {
    let config = SandboxConfig {
        runner: "/not-invoked".into(),
        backend: "/not-invoked".into(),
        environment_allowlist: Vec::new(),
        max_stack_bytes: None,
        acquisition: crate::config::AcquisitionConfig::default(),
    };
    let parent = tempfile::tempdir().unwrap();
    let project = parent.path().join("project");
    fs::create_dir(&project).unwrap();
    fs::create_dir(project.join("regular")).unwrap();
    fs::create_dir(project.join(".private")).unwrap();
    symlink(project.join("regular"), project.join("linked")).unwrap();
    let outside = parent.path().join("outside");
    fs::create_dir(&outside).unwrap();
    assert!(local_root(&config, &project, &project, "../outside").is_err());
    assert!(local_root(&config, &project, &project, "linked").is_err());
    assert!(local_root(&config, &project, &project, ".private").is_err());
    assert!(members(&config, &project, &project, "**", Instant::now()).is_err());
    assert!(members(&config, &project, &project, "regular?", Instant::now()).is_err());
    assert!(members(&config, &project, &project, "*", Instant::now()).is_err());
}
