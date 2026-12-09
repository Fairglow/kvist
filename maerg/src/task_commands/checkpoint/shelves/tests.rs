use std::os::unix::fs::{PermissionsExt, symlink};

use super::super::tests::Repo;
use super::*;
use crate::task_commands::{continuous, contract_gate};
use crate::task_queue::{
    ComponentState, Revalidation, RevalidationState, Task, TaskQueue, TaskStatus, TaskTimestamps,
    Timestamp,
};

const SECRET: &[u8] = b"detached shelf fixture";

#[test]
fn clean_dispatch_allows_only_unstaged_component_queue_edits() {
    let repo = Repo::new();
    for name in ["REQUIREMENTS.md", "CONTRACT.md", "DESIGN.md"] {
        repo.write(&format!("component/{name}"), "intent\n");
    }
    repo.write("component/tests/TODOS.yaml", "ordinary tracked fixture\n");
    repo.write(".gitignore", "/ignored-runtime/\n");
    repo.git(&["add", "."]);
    repo.git(&["commit", "-qm", "admission fixture"]);
    repo.write("component/TODOS.yaml", "updated queue\n");
    fs::create_dir(repo.directory.path().join("ignored-runtime")).unwrap();
    repo.write("ignored-runtime/receipt", "private runtime evidence\n");
    require_clean_checkout(&repo.context).unwrap();

    repo.git(&["add", "component/TODOS.yaml"]);
    let staged = require_clean_checkout(&repo.context)
        .unwrap_err()
        .to_string();
    assert!(
        staged.contains("\"component/TODOS.yaml\" (staged)"),
        "{staged}"
    );
    repo.git(&["restore", "--staged", "--", "component/TODOS.yaml"]);

    repo.git(&["update-index", "--assume-unchanged", "unrelated"]);
    repo.write("unrelated", "hidden peer modifications\n");
    repo.write("component/tests/TODOS.yaml", "not a component queue\n");
    let dirty = require_clean_checkout(&repo.context)
        .unwrap_err()
        .to_string();
    assert!(dirty.contains("\"unrelated\" (modified)"), "{dirty}");
    assert!(
        dirty.contains("\"component/tests/TODOS.yaml\" (modified)"),
        "{dirty}"
    );
}

fn lock(repo: &Repo) -> TaskLock {
    repo.write(".git/info/exclude", ".kvist/task-shelves/\n");
    TaskLock::for_context(&repo.context, "shelf-fixture", &Timestamp::now().unwrap()).unwrap()
}

fn store<'a>(repo: &'a Repo, lock: &'a TaskLock, id: &str) -> Store<'a> {
    Store::for_item(
        &repo.context,
        lock,
        SECRET,
        id,
        &digest(b"definition"),
        &digest(b"policy"),
    )
    .unwrap()
}

fn phase(id: &str, attempt: &str, kind: TaskKind) -> Phase {
    Phase {
        task_id: id.into(),
        kind,
        attempt: attempt.into(),
    }
}

#[test]
fn unusable_snapshot_location_does_not_prevent_a_private_checkout() {
    let repo = Repo::new();
    let lock = lock(&repo);
    fs::create_dir_all(repo.context.project_dir.join(".kvist")).unwrap();
    fs::write(repo.context.project_dir.join(STORAGE), b"not a directory").unwrap();
    let store = store(&repo, &lock, "delivery");
    assert!(
        store
            .slot
            .starts_with(repo.context.project_dir.join(".git"))
    );
    let projection = store
        .begin(phase("implement", "attempt-0001", TaskKind::Implementation))
        .unwrap();
    assert!(projection.component.join("src/main.rs").is_file());
    assert_eq!(
        fs::read(repo.context.project_dir.join(STORAGE)).unwrap(),
        b"not a directory"
    );
    lock.release().unwrap();
}

fn observe_attempt(repo: &Repo, phase: &Phase) {
    let path =
        crate::task_commands::attempt_path(&repo.context.component_dir, &phase.task_id).unwrap();
    crate::task_commands::append_json_attempt(
        &path,
        &serde_json::json!({
            "schema_version": 1,
            "task_id": phase.task_id,
            "attempt_id": phase.attempt,
            "phase": "agent-execution",
        }),
        "record shelf fixture attempt",
    )
    .unwrap();
}

fn prepare_landing(repo: &Repo, store: &Store<'_>) {
    let phase = phase("a-implement-code", "attempt-0001", TaskKind::Implementation);
    let projection = store.begin(phase.clone()).unwrap();
    let private = projection.source().project_dir;
    let main = "component/src/main.rs";
    let remove = "component/src/remove.rs";
    let add = "component/src/new.rs";
    fs::write(private.join(main), b"verified\n").unwrap();
    fs::set_permissions(private.join(main), fs::Permissions::from_mode(0o700)).unwrap();
    fs::remove_file(private.join(remove)).unwrap();
    fs::write(private.join(add), b"new\n").unwrap();
    fs::set_permissions(private.join(add), fs::Permissions::from_mode(0o600)).unwrap();
    let effects = BTreeMap::from([
        (
            main.to_owned(),
            Some(tree::image(private, main, MAX_SCOPE_FILE_BYTES).unwrap().0),
        ),
        (remove.to_owned(), None),
        (
            add.to_owned(),
            Some(tree::image(private, add, MAX_SCOPE_FILE_BYTES).unwrap().0),
        ),
    ]);
    observe_attempt(repo, &phase);
    store.park(&phase, &effects).unwrap();
    let before = fs::read(repo.context.component_dir.join("TODOS.yaml")).unwrap();
    let mut queue = crate::task_queue::parse(std::str::from_utf8(&before).unwrap()).unwrap();
    queue.tasks[0].status = TaskStatus::Completed;
    queue.tasks[0].timestamps.completed_at = Some(queue.tasks[0].timestamps.updated_at.clone());
    let after = crate::task_queue::serialize(&queue).unwrap();
    store
        .prepare_landing(landing::QueueUpdate {
            before: &before,
            live_after: after.as_bytes(),
        })
        .unwrap();
}

fn fixture_queue() -> TaskQueue {
    let at = Timestamp::now().unwrap();
    let task = |id: &str| Task {
        id: id.into(),
        item: None,
        title: format!("Implement {id}"),
        description: "An independent source edit".into(),
        context: "Fixture source".into(),
        purpose: "Exercise detached publication".into(),
        expected_outcome: "Task delta lands atomically".into(),
        kind: TaskKind::Implementation,
        status: TaskStatus::Pending,
        depends_on: Vec::new(),
        requirements: vec!["REQUIREMENTS.md#REQ-FIXTURE".into()],
        timestamps: TaskTimestamps {
            created_at: at.clone(),
            updated_at: at.clone(),
            completed_at: None,
            recovered: false,
        },
        regression_tests: Vec::new(),
        required_read_paths: Vec::new(),
        blocked_reason: None,
        recovery_state: None,
        acceptance_id: None,
        disposition: None,
    };
    TaskQueue {
        schema_version: 1,
        component: ComponentState {
            requirements_revision: digest(b"requirements"),
            contract_revision: digest(b"contract"),
            design_revision: digest(b"design"),
            parent_contract: None,
            revalidation: Revalidation {
                state: RevalidationState::Current,
                checked_at: at.clone(),
                stale_since: None,
                causes: Vec::new(),
            },
        },
        tasks: vec![task("a-implement-code"), task("b-implement-code")],
    }
}

fn landing_store<'a>(repo: &'a Repo, lock: &'a TaskLock, id: &str) -> Store<'a> {
    let queue = crate::task_commands::read_queue(&repo.context.component_dir).unwrap();
    Store::for_item(
        &repo.context,
        lock,
        SECRET,
        id,
        &crate::task_commands::continuous::definition_digest(&queue).unwrap(),
        &digest(b"policy"),
    )
    .unwrap()
}

fn landing_fixture() -> Repo {
    let repo = Repo::new();
    let mut queue = fixture_queue();
    repo.write(
        "component/TODOS.yaml",
        &crate::task_queue::serialize(&queue).unwrap(),
    );
    repo.write("component/src/remove.rs", "old\n");
    repo.write("component/src/other.rs", "original\n");
    repo.git(&["add", "."]);
    repo.git(&["commit", "-qm", "base"]);
    repo.write("unrelated", "older draft\n");
    repo.git(&["stash", "push"]);
    repo.write("component/src/other.rs", "staged edit\n");
    repo.git(&["add", "component/src/other.rs"]);
    repo.write("component/src/other.rs", "unstaged edit\n");
    repo.write("component/src/untracked.rs", "untracked edit\n");
    queue.tasks[1].status = TaskStatus::Blocked;
    queue.tasks[1].blocked_reason = Some("Parked with a local blocker".into());
    repo.write(
        "component/TODOS.yaml",
        &crate::task_queue::serialize(&queue).unwrap(),
    );
    repo
}

#[test]
fn shelf_reservation_interruption_does_not_expose_an_incomplete_slot() {
    let repo = Repo::new();
    let lock = lock(&repo);
    let store = store(&repo, &lock, "delivery");
    let target = Target::attached(&repo.context).unwrap();
    let retained = parent_dir(&target.scope.directory)
        .unwrap()
        .join("reserve-interrupted");
    let first = store.reserve_with(|staged| {
        assert!(matches!(
            read_record(staged, SECRET).unwrap().state,
            State::Materializing
        ));
        assert!(!store.slot.exists());
        fs::rename(staged, &retained).unwrap();
        Err(fail(
            "fixture interruption before installing the staged slot",
        ))
    });
    assert!(first.is_err());
    assert!(!store.checkout().exists());
    assert!(store.discover().unwrap().is_none());
    store
        .begin(phase("implement", "attempt-0001", TaskKind::Implementation))
        .unwrap();
    assert!(retained.join(RECEIPT).is_file());
    assert!(matches!(
        store.read().unwrap().unwrap().state,
        State::Running { .. }
    ));
    lock.release().unwrap();
}

#[test]
fn approved_landing_recovery_finishes_an_exact_partial_installation() {
    // The fixture reproduces exact POSIX ACL metadata through the
    // `system.posix_acl_access` xattr. A filesystem or lane without POSIX ACL
    // support cannot build the fixture; following the portable-lane
    // convention, report the missing prerequisite instead of failing. The
    // probe must cover every ACL the fixture writes: the default owner/mask/
    // other set and the named-user entry, so a lane that supports a minimal
    // ACL but rejects named users still reports rather than panics.
    let probe = tempfile::tempdir().unwrap();
    // A minimal valid POSIX ACL: version, owner@, mask, other@ entries.
    let probe_acl = [
        2, 0, 0, 0, // Linux ACL version
        1, 0, 6, 0, 255, 255, 255, 255, // Owner
        4, 0, 0, 0, 255, 255, 255, 255, // Owning group (mask)
        32, 0, 0, 0, 255, 255, 255, 255, // Other
    ];
    // The fixture ACL shape: version, owner@, named user 12345, owning group,
    // mask and other@ entries, exactly as applied by `set_acl` below.
    let probe_fixture_acl = [
        2, 0, 0, 0, // Linux ACL version
        1, 0, 6, 0, 255, 255, 255, 255, // Owner
        2, 0, 4, 0, 57, 48, 0, 0, // Named user 12345
        4, 0, 0, 0, 255, 255, 255, 255, // Owning group
        16, 0, 4, 0, 255, 255, 255, 255, // Mask
        32, 0, 0, 0, 255, 255, 255, 255, // Other
    ];
    if rustix::fs::fsetxattr(
        File::open(probe.path()).unwrap(),
        "system.posix_acl_access",
        &probe_acl,
        rustix::fs::XattrFlags::empty(),
    )
    .is_err()
    {
        eprintln!("skip: this lane cannot set POSIX ACL xattrs");
        return;
    }
    if rustix::fs::fsetxattr(
        File::open(probe.path()).unwrap(),
        "system.posix_acl_access",
        &probe_fixture_acl,
        rustix::fs::XattrFlags::empty(),
    )
    .is_err()
    {
        eprintln!("skip: this lane cannot set POSIX ACL named-user entries");
        return;
    }
    let repo = landing_fixture();
    let lock = lock(&repo);
    let store = landing_store(&repo, &lock, "a");
    let root = &repo.context.project_dir;
    let main = root.join("component/src/main.rs");
    let queue = root.join("component/TODOS.yaml");
    let index = index_path(&repo.context).unwrap();
    let acl = |owner: u8, named_user: u8| {
        [
            2, 0, 0, 0, // Linux ACL version
            1, 0, owner, 0, 255, 255, 255, 255, // Owner
            2, 0, named_user, 0, 57, 48, 0, 0, // Named user 12345
            4, 0, 0, 0, 255, 255, 255, 255, // Owning group
            16, 0, 4, 0, 255, 255, 255, 255, // Mask
            32, 0, 0, 0, 255, 255, 255, 255, // Other
        ]
    };
    let set_acl = |path: &Path, acl: &[u8]| {
        rustix::fs::fsetxattr(
            File::open(path).unwrap(),
            "system.posix_acl_access",
            acl,
            rustix::fs::XattrFlags::empty(),
        )
        .unwrap();
    };
    set_acl(&main, &acl(6, 4));
    set_acl(&index, &acl(6, 4));
    let original = fs::metadata(&main).unwrap();
    assert_eq!(original.mode() & 0o777, 0o640);
    fs::set_permissions(&queue, fs::Permissions::from_mode(0o600)).unwrap();
    prepare_landing(&repo, &store);
    let record = store.read().unwrap().unwrap();
    let State::Landing { prepared, .. } = &record.state else {
        panic!("expected prepared landing");
    };
    let approved_pre = store.landing_proof(&record, false).unwrap();
    let stage = store.landing_stage(prepared).unwrap();
    fs::rename(stage.join("2"), root.join("component/src/new.rs")).unwrap();
    assert!(store.finish_landing().is_err());
    assert!(store.landing_proof(&record, true).is_err());
    assert!(store.recover_landing(&approved_pre, || Ok(())).is_err());
    let current = store.landing_proof(&record, false).unwrap();
    set_acl(&index, &acl(6, 0));
    assert_eq!(fs::metadata(&index).unwrap().mode() & 0o777, 0o640);
    let error = store.recover_landing(&current, || Ok(())).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("Git index access metadata changed"),
        "{error}"
    );
    assert_eq!(repo.git(&["rev-parse", "HEAD"]), record.binding.base);
    set_acl(&index, &acl(6, 4));
    set_acl(&main, &acl(6, 0));
    assert_eq!(fs::metadata(&main).unwrap().mode() & 0o777, 0o640);
    let error = store.recover_landing(&current, || Ok(())).unwrap_err();
    assert!(error.to_string().contains("fenced"), "{error}");
    assert_eq!(repo.git(&["rev-parse", "HEAD"]), record.binding.base);
    set_acl(&main, &acl(6, 4));
    let commit = store.recover_landing(&current, || Ok(())).unwrap();
    assert_eq!(repo.git(&["rev-parse", "HEAD"]), commit);
    assert_eq!(fs::read(&main).unwrap(), b"verified\n");
    let landed = fs::metadata(&main).unwrap();
    assert_eq!(
        (landed.uid(), landed.gid()),
        (original.uid(), original.gid())
    );
    assert_eq!(landed.mode() & 0o777, 0o740);
    let mut actual_acl = [0; 44];
    let length = rustix::fs::fgetxattr(
        File::open(&main).unwrap(),
        "system.posix_acl_access",
        &mut actual_acl[..],
    )
    .unwrap();
    assert_eq!(&actual_acl[..length], &acl(7, 4));
    let length = rustix::fs::fgetxattr(
        File::open(&index).unwrap(),
        "system.posix_acl_access",
        &mut actual_acl[..],
    )
    .unwrap();
    assert_eq!(&actual_acl[..length], &acl(6, 4));
    assert_eq!(fs::metadata(queue).unwrap().mode() & 0o777, 0o600);
    assert_eq!(
        fs::metadata(root.join("component/src/new.rs"))
            .unwrap()
            .mode()
            & 0o077,
        0
    );
    assert_eq!(
        fs::read(root.join("component/src/other.rs")).unwrap(),
        b"unstaged edit\n"
    );
    assert_eq!(
        repo.git(&["show", ":component/src/other.rs"]),
        "staged edit"
    );
    assert!(!root.join("component/src/remove.rs").exists());
    lock.release().unwrap();
}

#[test]
fn landing_rechecks_staged_permissions_immediately_before_moving_a_file() {
    let repo = landing_fixture();
    let lock = lock(&repo);
    let store = landing_store(&repo, &lock, "a");
    let path = "component/src/main.rs";
    let live = repo.context.project_dir.join(path);
    fs::set_permissions(&live, fs::Permissions::from_mode(0o600)).unwrap();
    prepare_landing(&repo, &store);
    let record = store.read().unwrap().unwrap();
    let State::Landing { prepared, .. } = &record.state else {
        panic!("expected prepared landing");
    };
    let staged = store.landing_stage(prepared).unwrap().join("1");
    let error = store
        .finish_landing_with(|| {
            io(fs::set_permissions(
                &staged,
                fs::Permissions::from_mode(0o755),
            ))
        })
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("staged image changed before landing"),
        "{error}"
    );
    assert_eq!(fs::metadata(&live).unwrap().mode() & 0o777, 0o600);
    assert_eq!(fs::read(live).unwrap(), b"before\n");
    assert_eq!(fs::read(staged).unwrap(), b"verified\n");
    assert_eq!(repo.git(&["rev-parse", "HEAD"]), record.binding.base);
    assert!(store.landing_proof(&record, false).is_err());
    lock.release().unwrap();
}

#[test]
fn interrupted_checkpoint_abandons_only_its_own_partial_moves() {
    let repo = landing_fixture();
    let lock = lock(&repo);
    let store = landing_store(&repo, &lock, "a");
    prepare_landing(&repo, &store);
    let record = store.read().unwrap().unwrap();
    let State::Landing { prepared, .. } = &record.state else {
        panic!("expected a prepared checkpoint");
    };
    let stage = store.landing_stage(prepared).unwrap();
    let root = &repo.context.project_dir;
    let added = root.join("component/src/new.rs");
    fs::rename(stage.join("2"), &added).unwrap();
    let queue = crate::task_commands::read_queue(&repo.context.component_dir).unwrap();
    let path = "component/src/main.rs";
    repo.write(path, "concurrent edit\n");

    assert!(!store.reconcile_landing(&record, false, &queue).unwrap());
    assert!(!added.exists());
    assert!(stage.join("2").exists());
    assert_eq!(fs::read(root.join(path)).unwrap(), b"concurrent edit\n");
    assert_eq!(repo.git(&["rev-parse", "HEAD"]), record.binding.base);
    assert_eq!(
        repo.git(&["show", ":component/src/other.rs"]),
        "staged edit"
    );
    lock.release().unwrap();
}

#[test]
fn defer_preflight_parks_only_a_proven_unchanged_projection() {
    let repo = landing_fixture();
    let lock = lock(&repo);
    let store = landing_store(&repo, &lock, "a");
    let queue = crate::task_commands::read_queue(&repo.context.component_dir).unwrap();
    let phase = phase("a-implement-code", "attempt-0001", TaskKind::Implementation);
    store.begin(phase.clone()).unwrap();

    store.defer_preflight(&phase, &queue).unwrap();
    let parked = store.read().unwrap().unwrap();
    assert!(matches!(parked.state, State::Parked { .. }));
    assert!(parked.saved.is_none());
    assert!(store.journal(&phase).unwrap().is_empty());

    repo.write("component/src/main.rs", "disjoint committed advance\n");
    repo.git(&["commit", "-qm", "advance", "--", "component/src/main.rs"]);
    let store = landing_store(&repo, &lock, "a");
    store
        .replay(&BTreeSet::new(), None, |_| Ok(Vec::new()))
        .unwrap();
    let projection = store.begin(phase.clone()).unwrap();
    let projected_file = projection.source().component_dir.join("src/main.rs");
    assert_eq!(
        fs::read_to_string(&projected_file).unwrap(),
        "disjoint committed advance\n"
    );
    fs::write(projected_file, "unconfirmed change\n").unwrap();

    assert!(store.defer_preflight(&phase, &queue).is_err());
    assert!(matches!(
        store.read().unwrap().unwrap().state,
        State::Running { .. }
    ));
    lock.release().unwrap();
}

#[test]
fn expired_unpublished_objects_fence_resume_and_landing_without_losing_evidence() {
    let repo = landing_fixture();
    let lock = lock(&repo);
    let store = landing_store(&repo, &lock, "a");
    prepare_landing(&repo, &store);
    let record = store.read().unwrap().unwrap();
    assert!(
        repo.git(&["for-each-ref", "refs/kvist/task-shelves/"])
            .is_empty()
    );
    repo.git(&["prune", "--expire=now"]);
    let missing = store.landing_proof(&record, false).unwrap_err();
    assert!(
        missing.to_string().contains("garbage-collected"),
        "{missing}"
    );
    let abort = store.landing_proof(&record, true).unwrap();
    store.abandon_landing(&record, &abort).unwrap();
    let missing = store
        .begin(phase(
            "a-implement-code",
            "attempt-0002",
            TaskKind::Implementation,
        ))
        .err()
        .unwrap();
    assert!(
        missing.to_string().contains("garbage-collected"),
        "{missing}"
    );
    let parked = store.read().unwrap().unwrap();
    assert!(matches!(parked.state, State::Parked { .. }));
    store.saved_lineage(&parked).unwrap();
    assert_eq!(
        fs::read(store.checkout().join("component/src/main.rs")).unwrap(),
        b"verified\n"
    );
    assert_eq!(repo.git(&["rev-parse", "HEAD"]), record.binding.base);
    lock.release().unwrap();
}

#[test]
fn incomplete_or_stale_detached_finalization_can_be_rescheduled() {
    let repo = Repo::new();
    repo.write("kvist.toml", "schema_version = 1\ncomponent_root = \".\"\n");
    let config = crate::config::load(&repo.context.project_dir).unwrap();
    let mut queue = fixture_queue();
    for (task, item) in queue.tasks.iter_mut().zip(["a", "b"]) {
        task.item = Some(item.to_owned());
        task.status = TaskStatus::Completed;
        task.timestamps.completed_at = Some(task.timestamps.updated_at.clone());
    }
    let path = "component/TODOS.yaml";
    let text = crate::task_queue::serialize(&queue).unwrap();
    repo.write(
        path,
        &crate::task_queue::serialize(&fixture_queue()).unwrap(),
    );
    repo.git(&["add", "--", path]);
    repo.git(&["commit", "-qm", "record pending queue"]);
    repo.write(path, &text);
    assert!(!automatic::final_state_current(&repo.context).unwrap());
    crate::task_commands::continuous::record_final_state(&repo.context, &queue, &config).unwrap();
    assert!(automatic::final_state_current(&repo.context).unwrap());
    assert!(automatic::unpublished_completion(&repo.context, &queue, Some("a")).unwrap());
    repo.git(&["add", "--", path]);
    repo.git(&["commit", "-qm", "checkpoint completed tasks"]);
    assert!(!automatic::unpublished_completion(&repo.context, &queue, None).unwrap());
    let index = repo
        .context
        .component_dir
        .join(crate::task_commands::continuous::REVIEW_PATH)
        .join("component.md");
    fs::remove_file(index).unwrap();
    assert!(!automatic::final_state_current(&repo.context).unwrap());
    crate::task_commands::continuous::record_final_state(&repo.context, &queue, &config).unwrap();
    repo.write(path, &format!("{text}\n"));
    assert!(!automatic::final_state_current(&repo.context).unwrap());
}

#[test]
fn abandoned_landing_keeps_the_stage_and_can_be_prepared_again() {
    let repo = landing_fixture();
    let lock = lock(&repo);
    let store = landing_store(&repo, &lock, "a");
    prepare_landing(&repo, &store);
    let record = store.read().unwrap().unwrap();
    let State::Landing { prepared, .. } = &record.state else {
        panic!("expected prepared landing");
    };
    let stage = store.landing_stage(prepared).unwrap();
    let proof = store.landing_proof(&record, true).unwrap();
    store.abandon_landing(&record, &proof).unwrap();
    assert!(stage.exists());
    let before = fs::read(repo.context.component_dir.join("TODOS.yaml")).unwrap();
    let mut queue = crate::task_queue::parse(std::str::from_utf8(&before).unwrap()).unwrap();
    queue.tasks[0].status = TaskStatus::Completed;
    queue.tasks[0].timestamps.completed_at = Some(queue.tasks[0].timestamps.updated_at.clone());
    let after = crate::task_queue::serialize(&queue).unwrap();
    store
        .prepare_landing(landing::QueueUpdate {
            before: &before,
            live_after: after.as_bytes(),
        })
        .unwrap();
    store.finish_landing().unwrap();
    assert!(stage.exists());
    lock.release().unwrap();
}

#[test]
fn corrupt_snapshot_is_discarded_without_losing_attempt_history_or_published_phases() {
    let mut repo = Repo::new();
    repo.context.component_dir.push(".");
    let mut queue = fixture_queue();
    for (name, text) in [
        ("ROOT_CONTRACT.md", "root"),
        ("component/REQUIREMENTS.md", "requirements"),
        ("component/CONTRACT.md", "contract"),
        ("component/DESIGN.md", "design"),
        (
            "kvist.toml",
            "schema_version = 1\ncomponent_root = \".\"\n[vcs]\nkind = \"git\"\n[task_run]\ndetached_shelves = true\n",
        ),
    ] {
        repo.write(name, text);
    }
    let queue_path = "component/TODOS.yaml";
    let mut prior = queue.tasks[0].clone();
    prior.id = "a-write-tests".into();
    prior.kind = TaskKind::Test;
    prior.status = TaskStatus::Completed;
    prior.timestamps.completed_at = Some(prior.timestamps.updated_at.clone());
    queue.tasks[0].depends_on.push(prior.id.clone());
    queue.tasks.insert(0, prior.clone());
    let implementation = 1;
    repo.write(queue_path, &crate::task_queue::serialize(&queue).unwrap());
    repo.git(&["add", "."]);
    repo.git(&["commit", "-qm", "approved baseline"]);
    let lock = lock(&repo);
    let store = landing_store(&repo, &lock, "a");
    let active = phase("a-implement-code", "attempt-0001", TaskKind::Implementation);
    let projection = store.begin(active.clone()).unwrap();
    fs::write(projection.component.join("src/main.rs"), "private draft\n").unwrap();
    let path =
        crate::task_commands::attempt_path(&repo.context.component_dir, &active.task_id).unwrap();
    let mut prepared = crate::task_commands::PreparedAttempt {
        schema_version: crate::task_commands::ATTEMPT_SCHEMA_VERSION,
        attempt_id: active.attempt.clone(),
        task_id: active.task_id.clone(),
        phase: "prepared".into(),
        pre_status: "pending".into(),
        pre_queue_digest: digest(b"pre queue"),
        intended_post_queue_digest: digest(b"intended queue"),
        policy_identity: store.binding.policy.clone(),
        runner_identity: digest(b"runner"),
        approved_write_scope: crate::task_commands::approved_write_scope(
            projection.source(),
            active.kind,
        )
        .unwrap(),
        timestamp: queue.tasks[implementation].timestamps.created_at.clone(),
        operation_lock_digest: lock.contents_digest(),
        private_projection: true,
        authentication_tag: String::new(),
    };
    prepared.authentication_tag =
        crate::task_commands::prepared_attempt_tag(SECRET, &prepared).unwrap();
    crate::task_commands::append_json_attempt(
        &path,
        &prepared,
        "record prepared shelf fixture attempt",
    )
    .unwrap();
    observe_attempt(&repo, &active);
    let done = &mut queue.tasks[implementation];
    done.status = TaskStatus::Completed;
    done.timestamps.completed_at = Some(done.timestamps.updated_at.clone());
    let done = crate::task_queue::serialize(&queue).unwrap();
    repo.write(queue_path, &done);
    store
        .park_applied(
            &active,
            &BTreeMap::from([(
                "component/src/main.rs".into(),
                digest(b"private draft\n")[7..].to_owned(),
            )]),
            Some(&queue.tasks[implementation]),
        )
        .unwrap();
    let record = store.read().unwrap().unwrap();
    assert_eq!(
        schedule::replay_attempts(&store, &record, vec![&prior, &queue.tasks[implementation]])
            .unwrap(),
        vec![(&queue.tasks[implementation], active.attempt.as_str())]
    );
    fs::write(store.slot.join(RECEIPT), "truncated").unwrap();
    let before = store.journal(&active).unwrap();
    let phases = vec![prior.id.clone(), active.task_id.clone()];
    let (record, changed) = automatic::active(&store, &phases, true, &queue).unwrap();
    assert!(record.is_none() && changed);
    assert!(store.discover().unwrap().is_none());
    let reset = crate::task_commands::read_queue(&repo.context.component_dir).unwrap();
    assert_eq!(reset.tasks[0], prior);
    assert_eq!(reset.tasks[implementation].status, TaskStatus::Pending);
    assert_eq!(reset.tasks[2], queue.tasks[2]);
    let evidence = store.journal(&active).unwrap();
    assert!(evidence.starts_with(&before) && evidence.contains(automatic::DISCARDED));
    let fresh = store
        .with_fresh_generation()
        .unwrap()
        .begin(phase(
            "a-implement-code",
            "attempt-0002",
            TaskKind::Implementation,
        ))
        .unwrap();
    assert_ne!(
        fs::read(fresh.component.join("src/main.rs")).unwrap(),
        b"private draft\n"
    );
    lock.release().unwrap();
}

#[test]
fn landing_commits_only_owned_delta_and_recognizes_exact_installed_state() {
    let repo = landing_fixture();
    let lock = lock(&repo);
    let a = landing_store(&repo, &lock, "a");
    let stash = repo.git(&["rev-parse", "refs/stash"]);
    let staged = repo.git(&["rev-parse", ":component/src/other.rs"]);
    let index = repo.context.project_dir.join(".git/index");
    let index_before = fs::read(&index).unwrap();
    let b = landing_store(&repo, &lock, "b");
    let phase_b = phase("b-implement-code", "attempt-0001", TaskKind::Implementation);
    let projection = b.begin(phase_b.clone()).unwrap();
    let private = projection.source().project_dir;
    let parked_path = "component/src/parked.rs";
    fs::write(private.join(parked_path), b"parked\n").unwrap();
    fs::set_permissions(private.join(parked_path), fs::Permissions::from_mode(0o600)).unwrap();
    observe_attempt(&repo, &phase_b);
    b.park(
        &phase_b,
        &BTreeMap::from([(
            parked_path.to_owned(),
            Some(tree::image(private, parked_path, 1024).unwrap().0),
        )]),
    )
    .unwrap();
    prepare_landing(&repo, &a);
    assert!(a.retire_published().is_err());
    let prepared = a.read().unwrap().unwrap();
    let pin = prepared.saved.as_ref().unwrap();
    let commit = a.finish_landing().unwrap();
    assert_eq!(
        repo.git(&["diff-tree", "--no-commit-id", "--name-only", "-r", "HEAD"]),
        "component/TODOS.yaml\ncomponent/src/main.rs\ncomponent/src/new.rs\ncomponent/src/remove.rs",
    );
    let committed =
        crate::task_queue::parse(&repo.git(&["show", "HEAD:component/TODOS.yaml"])).unwrap();
    let live = crate::task_commands::read_queue(&repo.context.component_dir).unwrap();
    assert_eq!(committed.tasks[0], live.tasks[0]);
    assert_eq!(committed.tasks[0].status, TaskStatus::Completed);
    assert_eq!(committed.tasks[1].status, TaskStatus::Pending);
    assert_eq!(live.tasks[1].status, TaskStatus::Blocked);
    let advanced = landing_store(&repo, &lock, "b");
    let replay = advanced.plan_replay(&BTreeSet::new(), None).unwrap();
    assert!(replay.inventory.contains_key(parked_path));
    assert!(replay.inventory.contains_key("component/src/new.rs"));
    assert!(!private.join("component/src/new.rs").exists());
    assert!(!repo.context.project_dir.join(parked_path).exists());
    assert_eq!(
        repo.git(&["diff", "--cached", "--name-only"]),
        "component/src/other.rs"
    );
    assert_eq!(repo.git(&["rev-parse", ":component/src/other.rs"]), staged);
    assert_eq!(repo.git(&["rev-parse", "refs/stash"]), stash);
    assert_eq!(repo.git(&["cat-file", "-t", &pin.tree]), "tree");
    assert_eq!(
        fs::read(repo.directory.path().join("component/src/other.rs")).unwrap(),
        b"unstaged edit\n"
    );
    assert!(
        repo.directory
            .path()
            .join("component/src/untracked.rs")
            .is_file()
    );
    assert!(
        !repo
            .directory
            .path()
            .join("component/src/remove.rs")
            .exists()
    );
    assert_eq!(
        tree::image(repo.directory.path(), "component/src/main.rs", 1024)
            .unwrap()
            .0
            .mode,
        0o100755
    );

    // Simulate process loss after the ref advances, before index installation.
    let published = a.read().unwrap().unwrap();
    a.write(&prepared, &published).unwrap();
    let index_after = fs::read(&index).unwrap();
    fs::write(&index, index_before).unwrap();
    let current = landing_store(&repo, &lock, "a");
    assert!(current.finish_landing().is_err());
    let queue = crate::task_commands::read_queue(&repo.context.component_dir).unwrap();
    assert!(current.reconcile_landing(&prepared, false, &queue).unwrap());
    assert_eq!(fs::read(&index).unwrap(), index_after);
    assert_eq!(repo.git(&["rev-parse", "HEAD"]), commit);

    // Process loss after the index rename only needs receipt reconciliation.
    let published = a.read().unwrap().unwrap();
    a.write(&prepared, &published).unwrap();
    assert_eq!(current.finish_landing().unwrap(), commit);
    let published = landing_store(&repo, &lock, "a");
    published.require_publication(&commit, &commit).unwrap();
    assert!(
        published
            .require_publication(&commit, &prepared.binding.base)
            .is_err(),
        "a prior target cannot release the published delivery"
    );
    let checkout = published.projected_at(&prepared.binding.base).project_dir;
    let operator_file = checkout.join("component/src/operator.rs");
    fs::write(&operator_file, b"private operator edit\n").unwrap();
    assert!(published.retire_published().is_err());
    assert_eq!(
        fs::read(&operator_file).unwrap(),
        b"private operator edit\n"
    );
    fs::remove_file(operator_file).unwrap();
    repo.git(&["prune", "--expire=now"]);
    assert!(published.saved_tree(&prepared).is_err());
    published.retire_published().unwrap();
    published.retire_published().unwrap();
    assert!(!checkout.exists());
    assert!(private.is_dir());
    assert_eq!(repo.git(&["cat-file", "-t", &commit]), "commit");
    assert!(
        repo.git(&["for-each-ref", "refs/kvist/task-shelves/"])
            .is_empty()
    );
    lock.release().unwrap();
}

#[test]
fn interrupted_retirement_archives_only_the_verified_registration() {
    let repo = landing_fixture();
    let lock = lock(&repo);
    let store = landing_store(&repo, &lock, "a");
    prepare_landing(&repo, &store);
    let peer = landing_store(&repo, &lock, "b");
    let peer_phase = phase("b-implement-code", "attempt-0001", TaskKind::Implementation);
    let peer_projection = peer.begin(peer_phase).unwrap();
    let commit = store.finish_landing().unwrap();
    let record = store.read().unwrap().unwrap();
    let State::Published { registration, .. } = &record.state else {
        panic!("expected published landing");
    };
    let checkout = store.checkout();
    let retained = store.slot.join("interrupted-checkout");
    fs::rename(&checkout, &retained).unwrap();
    let marker = registration.admin.join("locked");
    let original = fs::read(&marker).unwrap();
    fs::write(&marker, "operator lock\n").unwrap();
    assert!(store.retire_published().is_err());
    assert_eq!(fs::read(&marker).unwrap(), b"operator lock\n");
    fs::write(&marker, original).unwrap();

    store.retire_published().unwrap();
    store.retire_published().unwrap();
    assert!(!checkout.exists());
    assert!(!registration.admin.exists());
    let archive = format!(
        "kvist-retired-worktree-{}",
        hash_key(&record.binding).unwrap()
    );
    assert!(
        parent_dir(parent_dir(&registration.admin).unwrap())
            .unwrap()
            .join(archive)
            .join("gitdir")
            .is_file()
    );
    assert_eq!(
        fs::read(retained.join("component/src/main.rs")).unwrap(),
        b"verified\n"
    );
    assert!(peer_projection.source().project_dir.exists());
    assert_eq!(repo.git(&["rev-parse", "HEAD"]), commit);
    assert!(
        repo.git(&["for-each-ref", "refs/kvist/task-shelves/"])
            .is_empty()
    );
    lock.release().unwrap();
}

#[test]
fn landing_rechecks_policy_before_moving_paths() {
    let repo = landing_fixture();
    let lock = lock(&repo);
    let store = landing_store(&repo, &lock, "a");
    prepare_landing(&repo, &store);
    let saved = store.read().unwrap().unwrap();
    let before = store.landing_proof(&saved, false).unwrap();
    let checked = std::cell::Cell::new(false);
    let error = store
        .publish_landing(|| reject(checked.replace(true), "approval changed during publication"))
        .unwrap_err();
    assert!(error.to_string().contains("approval changed"));
    assert_eq!(store.landing_proof(&saved, false).unwrap(), before);
    assert_eq!(store.read().unwrap().unwrap(), saved);
    lock.release().unwrap();
}

#[test]
fn landing_never_retries_a_mixed_state_or_overwrites_a_concurrent_edit() {
    let repo = landing_fixture();
    let lock = lock(&repo);
    let a = landing_store(&repo, &lock, "a");
    let head = head_branch(&repo.context).unwrap();
    let index = fs::read(repo.directory.path().join(".git/index")).unwrap();
    prepare_landing(&repo, &a);
    let path = "component/src/main.rs";
    let error = a
        .finish_landing_with(|| {
            repo.write(path, "concurrent edit\n");
            Ok(())
        })
        .unwrap_err()
        .to_string();
    assert!(error.contains("changed before landing"), "{error}");
    assert_eq!(
        fs::read(repo.directory.path().join(path)).unwrap(),
        b"concurrent edit\n"
    );
    assert_eq!(fs::read(a.checkout().join(path)).unwrap(), b"verified\n");
    assert_eq!(head_branch(&repo.context).unwrap(), head);
    assert_eq!(
        fs::read(repo.directory.path().join(".git/index")).unwrap(),
        index
    );

    repo.write(path, "before\n");
    let error = a.finish_landing().unwrap_err().to_string();
    assert!(error.contains("fenced"), "{error}");
    assert_eq!(head_branch(&repo.context).unwrap(), head);
    assert!(
        a.begin(phase(
            "a-implement",
            "attempt-0002",
            TaskKind::Implementation
        ))
        .is_err()
    );
    lock.release().unwrap();
}

#[test]
fn shelf_preserves_raw_content_effects_staging_and_other_task_baselines() {
    for format in ["sha1", "sha256"] {
        let repo = Repo::with_format(format);
        repo.write(".gitignore", ".kvist/\nignored\n");
        repo.write(".gitattributes", "component/src/main.rs filter=local\n");
        repo.write("component/src/remove.rs", "remove me\n");
        repo.git(&["add", "."]);
        repo.git(&["commit", "-qm", "base"]);
        let hook = repo.directory.path().join(".git/hooks/post-checkout");
        fs::write(&hook, "#!/bin/sh\nexit 1\n").unwrap();
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o700)).unwrap();

        repo.write("unrelated", "old saved draft\n");
        repo.git(&["stash", "push"]);
        let stash = repo.git(&["rev-parse", "refs/stash"]);
        repo.write("unrelated", "staged edit\n");
        repo.git(&["add", "unrelated"]);
        repo.write("unrelated", "working edit\n");
        repo.write("component/src/main.rs", "host-only edit\n");
        repo.write("ignored", "do not copy\n");
        repo.git(&["config", "filter.local.clean", "false"]);
        repo.git(&["config", "filter.local.smudge", "false"]);
        repo.git(&["config", "filter.local.required", "true"]);
        let index = fs::read(repo.directory.path().join(".git/index")).unwrap();
        let head = head_branch(&repo.context).unwrap();
        let lock = lock(&repo);
        let a = store(&repo, &lock, "delivery-a");
        let b = store(&repo, &lock, "delivery-b");
        let first = phase("a-implement", "attempt-0001", TaskKind::Implementation);
        let projection = a.begin(first.clone()).unwrap();
        let private = projection.source().project_dir;
        let main = "component/src/main.rs";
        let remove = "component/src/remove.rs";
        let added = "component/src/new.rs";
        assert_eq!(fs::read(private.join(main)).unwrap(), b"before\n");
        assert!(!private.join("ignored").exists());
        fs::write(private.join(main), b"private unfinished code\n").unwrap();
        fs::set_permissions(private.join(main), fs::Permissions::from_mode(0o700)).unwrap();
        fs::remove_file(private.join(remove)).unwrap();
        fs::write(private.join(added), b"private addition\n").unwrap();
        fs::set_permissions(private.join(added), fs::Permissions::from_mode(0o600)).unwrap();
        let effects = BTreeMap::from([
            (
                main.to_owned(),
                Some(tree::image(private, main, MAX_SCOPE_FILE_BYTES).unwrap().0),
            ),
            (remove.to_owned(), None),
            (
                added.to_owned(),
                Some(tree::image(private, added, MAX_SCOPE_FILE_BYTES).unwrap().0),
            ),
        ]);
        observe_attempt(&repo, &first);
        a.park(&first, &effects).unwrap();
        let pin = a.read().unwrap().unwrap().saved.unwrap().tree;
        assert_eq!(repo.git(&["cat-file", "-t", &pin]), "tree");
        assert!(
            repo.git(&["for-each-ref", "refs/kvist/task-shelves/"])
                .is_empty()
        );

        let other = b
            .begin(phase(
                "b-implement",
                "attempt-0001",
                TaskKind::Implementation,
            ))
            .unwrap();
        assert_eq!(
            fs::read(other.source().project_dir.join(main)).unwrap(),
            b"before\n"
        );
        assert!(other.source().project_dir.join(remove).exists());
        assert!(!other.source().project_dir.join(added).exists());

        let same_attempt = a.begin(first).err().unwrap().to_string();
        assert!(same_attempt.contains("distinct attempt"), "{same_attempt}");
        let resumed = a
            .begin(phase(
                "a-implement",
                "attempt-0002",
                TaskKind::Implementation,
            ))
            .unwrap();
        assert_eq!(resumed.source().project_dir, private);
        assert_eq!(
            fs::read(private.join(main)).unwrap(),
            b"private unfinished code\n"
        );
        assert_eq!(
            tree::image(private, main, MAX_SCOPE_FILE_BYTES)
                .unwrap()
                .0
                .mode,
            0o100755
        );
        assert!(!private.join(remove).exists());
        assert_eq!(repo.git(&["cat-file", "-t", &pin]), "tree");
        assert_eq!(
            fs::read(repo.directory.path().join(".git/index")).unwrap(),
            index
        );
        assert_eq!(head_branch(&repo.context).unwrap(), head);
        assert_eq!(repo.git(&["rev-parse", "refs/stash"]), stash);
        assert_eq!(
            fs::read(repo.directory.path().join(main)).unwrap(),
            b"host-only edit\n"
        );
        assert_eq!(
            fs::read(repo.directory.path().join("unrelated")).unwrap(),
            b"working edit\n"
        );
        lock.release().unwrap();
    }
}

#[test]
fn interrupted_or_tampered_shelves_do_not_authorize_replay() {
    let repo = Repo::new();
    let lock = lock(&repo);
    let empty = store(&repo, &lock, "empty-slot");
    empty.reserve().unwrap();
    let first = phase("a-implement", "attempt-0001", TaskKind::Implementation);
    assert!(
        empty
            .begin(first.clone())
            .err()
            .unwrap()
            .to_string()
            .contains("fenced")
    );
    let a = store(&repo, &lock, "delivery-a");
    let projection = a.begin(first.clone()).unwrap();
    let private = projection.source().project_dir;
    let main = "component/src/main.rs";
    fs::write(private.join(main), b"unknown contents\n").unwrap();
    assert!(
        a.park(&first, &BTreeMap::new())
            .unwrap_err()
            .to_string()
            .contains("requires versioned evidence")
    );
    observe_attempt(&repo, &first);
    assert!(
        a.park(&first, &BTreeMap::new())
            .unwrap_err()
            .to_string()
            .contains("exact reconciled effects")
    );
    assert!(
        a.begin(phase(
            "a-implement",
            "attempt-0002",
            TaskKind::Implementation
        ))
        .err()
        .unwrap()
        .to_string()
        .contains("fenced")
    );
    assert_eq!(fs::read(private.join(main)).unwrap(), b"unknown contents\n");
    assert!(a.read().unwrap().unwrap().saved.is_none());

    let b = store(&repo, &lock, "delivery-b");
    let second = phase("b-implement", "attempt-0001", TaskKind::Implementation);
    let projected_b = b.begin(second.clone()).unwrap();
    observe_attempt(&repo, &second);
    b.park(&second, &BTreeMap::new()).unwrap();
    let next = phase("b-implement", "attempt-0002", TaskKind::Implementation);
    let stale = Store::for_item(
        &repo.context,
        &lock,
        SECRET,
        "delivery-b",
        &digest(b"definition"),
        &digest(b"changed policy"),
    )
    .unwrap();
    assert!(
        stale
            .begin(next.clone())
            .err()
            .unwrap()
            .to_string()
            .contains("needs reconciliation")
    );
    fs::write(
        projected_b.source().project_dir.join(main),
        b"tampered working copy\n",
    )
    .unwrap();
    assert!(
        b.begin(next.clone())
            .err()
            .unwrap()
            .to_string()
            .contains("authenticated tree")
    );
    let pin = b.read().unwrap().unwrap().saved.unwrap().tree;
    assert_eq!(repo.git(&["cat-file", "-t", &pin]), "tree");
    let journal = existing_attempt_path(&repo.context.component_dir, &second.task_id);
    fs::write(journal, "").unwrap();
    assert!(
        b.begin(next.clone())
            .err()
            .unwrap()
            .to_string()
            .contains("recorded lineage")
    );
    let receipt_path = b.slot.join(RECEIPT);
    let receipt = fs::read_to_string(&receipt_path)
        .unwrap()
        .replace("delivery-b", "delivery-a");
    fs::write(&receipt_path, receipt).unwrap();
    assert!(
        b.begin(next)
            .err()
            .unwrap()
            .to_string()
            .contains("does not authenticate")
    );
    assert_eq!(repo.git(&["cat-file", "-t", &pin]), "tree");
    lock.release().unwrap();
}

#[test]
fn even_named_effects_cannot_shelf_ignored_linked_or_out_of_scope_paths() {
    let repo = Repo::new();
    repo.write(".gitignore", "ignored\n");
    repo.git(&["add", ".gitignore"]);
    repo.git(&["commit", "-qm", "ignore rules"]);
    let lock = lock(&repo);
    for (item, path) in [
        ("ignored-effect", "component/src/ignored"),
        ("linked-effect", "component/src/link"),
        ("foreign-effect", "unrelated"),
    ] {
        let active = phase(item, "attempt-0001", TaskKind::Implementation);
        let store = store(&repo, &lock, item);
        let projection = store.begin(active.clone()).unwrap();
        let root = projection.source().project_dir;
        let effect = match item {
            "linked-effect" => {
                let state = tree::image(root, "unrelated", MAX_SCOPE_FILE_BYTES)
                    .unwrap()
                    .0;
                symlink(repo.directory.path().join("unrelated"), root.join(path)).unwrap();
                state
            }
            _ => {
                fs::write(root.join(path), b"effect\n").unwrap();
                fs::set_permissions(root.join(path), fs::Permissions::from_mode(0o600)).unwrap();
                tree::image(root, path, MAX_SCOPE_FILE_BYTES).unwrap().0
            }
        };
        observe_attempt(&repo, &active);
        let problem = store
            .park(&active, &BTreeMap::from([(path.to_owned(), Some(effect))]))
            .unwrap_err()
            .to_string();
        assert!(
            problem.contains(match item {
                "ignored-effect" => "ignored material",
                "linked-effect" => "without following links",
                _ => "unapproved",
            }),
            "{problem}",
        );
        assert!(store.read().unwrap().unwrap().saved.is_none());
    }
    lock.release().unwrap();
}

#[test]
fn a_preexisting_pin_does_not_authorize_interrupted_parking_to_resume() {
    let repo = Repo::new();
    let lock = lock(&repo);
    let store = store(&repo, &lock, "delivery");
    let active = phase("implement", "attempt-0001", TaskKind::Implementation);
    let projection = store.begin(active.clone()).unwrap();
    observe_attempt(&repo, &active);
    let tree = repo.git(&["rev-parse", "HEAD^{tree}"]);
    let reference = format!(
        "refs/kvist/task-shelves/{}/{}/{tree}",
        store.scope, store.key
    );
    repo.git(&["update-ref", &reference, &tree]);
    let next = phase("implement", "attempt-0002", TaskKind::Implementation);
    assert!(
        store
            .begin(next)
            .err()
            .unwrap()
            .to_string()
            .contains("fenced")
    );
    assert!(projection.source().project_dir.is_dir());
    assert_eq!(repo.git(&["rev-parse", &reference]), tree);

    crate::task_commands::append_json_attempt(
        &existing_attempt_path(&repo.context.component_dir, &active.task_id),
        &serde_json::json!({
            "schema_version": 1,
            "task_id": active.task_id,
            "attempt_id": active.attempt,
            "phase": "attempt-cancelled",
        }),
        "record cancelled shelf fixture attempt",
    )
    .unwrap();
    assert!(
        store
            .park(&active, &BTreeMap::new())
            .unwrap_err()
            .to_string()
            .contains("cancelled attempts")
    );
    assert_eq!(repo.git(&["rev-parse", &reference]), tree);
    assert!(store.read().unwrap().unwrap().saved.is_none());
    fs::rename(&store.slot, store.slot.with_extension("retained")).unwrap();
    let replacement = store
        .with_fresh_generation()
        .unwrap()
        .begin(phase("implement", "attempt-0002", TaskKind::Implementation))
        .unwrap();
    assert_ne!(replacement.project, projection.project);
    assert_eq!(repo.git(&["rev-parse", &reference]), tree);
    lock.release().unwrap();
}

#[test]
fn replay_preview_combines_disjoint_committed_inputs_without_consuming_the_shelf() {
    let repo = Repo::new();
    repo.write("component/src/remove.rs", "old input\n");
    repo.git(&["add", "component/src/remove.rs"]);
    repo.git(&["commit", "-qm", "record removable file"]);
    let lock = lock(&repo);
    let first = store(&repo, &lock, "delivery");
    let active = phase("implementation", "attempt-0001", TaskKind::Implementation);
    let projection = first.begin(active.clone()).unwrap();
    let private = projection.source().project_dir;
    let added = "component/src/files/private.rs";
    let removed = "component/src/remove.rs";
    fs::create_dir(private.join("component/src/files")).unwrap();
    fs::set_permissions(
        private.join("component/src/files"),
        fs::Permissions::from_mode(0o700),
    )
    .unwrap();
    fs::write(private.join(added), "shelved file\n").unwrap();
    fs::set_permissions(private.join(added), fs::Permissions::from_mode(0o700)).unwrap();
    fs::remove_file(private.join(removed)).unwrap();
    observe_attempt(&repo, &active);
    first
        .park(
            &active,
            &BTreeMap::from([
                (
                    added.to_owned(),
                    Some(tree::image(private, added, MAX_SCOPE_FILE_BYTES).unwrap().0),
                ),
                (removed.to_owned(), None),
            ]),
        )
        .unwrap();
    let receipt = first.read().unwrap().unwrap();
    let pin = first.saved_tree(&receipt).unwrap();
    let independent = "component/src/another.rs";
    repo.write(independent, "independent committed file\n");
    repo.git(&["add", independent]);
    repo.git(&["commit", "-qm", "publish independent work"]);
    let (head, branch) = head_branch(&repo.context).unwrap();
    let advanced = store(&repo, &lock, "delivery");
    let plan = advanced.plan_replay(&BTreeSet::new(), None).unwrap();
    assert_eq!(plan.old_base, receipt.binding.base);
    assert_eq!(plan.parked_tree, pin);
    assert_eq!((plan.new_base, plan.target), (head, branch));
    assert_eq!(plan.inventory[added].mode, 0o100755);
    assert!(!plan.inventory.contains_key(removed));
    assert!(plan.inventory.contains_key(independent));
    assert!(!private.join(independent).exists());
    assert!(!repo.directory.path().join(added).exists());
    assert_eq!(advanced.read().unwrap().unwrap(), receipt);
    assert!(
        advanced
            .plan_replay(&BTreeSet::from([independent.to_owned()]), None)
            .unwrap_err()
            .to_string()
            .contains("controlled input")
    );

    repo.write("component/src/files", "colliding ancestor\n");
    repo.git(&["add", "component/src/files"]);
    repo.git(&["commit", "-qm", "publish an overlapping path"]);
    let overlapping = store(&repo, &lock, "delivery");
    assert!(
        overlapping
            .plan_replay(&BTreeSet::new(), None)
            .unwrap_err()
            .to_string()
            .contains("overlaps a shelved path")
    );
    assert_eq!(repo.git(&["cat-file", "-t", &pin]), "tree");
    assert_eq!(fs::read(private.join(added)).unwrap(), b"shelved file\n");
    lock.release().unwrap();
}

#[test]
fn selected_fixture_replay_replaces_only_the_held_suite() {
    let repo = Repo::new();
    let fixture = "tests/component/contract.rs";
    let source = "component/src/main.rs";
    fs::create_dir_all(repo.directory.path().join("tests/component")).unwrap();
    repo.write(fixture, "original fixture\n");
    repo.git(&["add", fixture]);
    repo.git(&["commit", "-qm", "baseline contract suite"]);
    let lock = lock(&repo);
    let first = store(&repo, &lock, "delivery");
    let implementation = phase("implement", "attempt-0001", TaskKind::Implementation);
    let projection = first.begin(implementation.clone()).unwrap();
    let effects = |file: &str| {
        BTreeMap::from([(
            file.to_owned(),
            Some(
                tree::image(&projection.project, file, MAX_SCOPE_FILE_BYTES)
                    .unwrap()
                    .0,
            ),
        )])
    };
    fs::write(
        projection.project.join(source),
        "completed private source\n",
    )
    .unwrap();
    observe_attempt(&repo, &implementation);
    first.park(&implementation, &effects(source)).unwrap();

    let test = phase("contract", "attempt-0001", TaskKind::ContractTest);
    first.begin(test.clone()).unwrap();
    fs::write(
        projection.project.join(fixture),
        "broken private assertion\n",
    )
    .unwrap();
    let journal =
        crate::task_commands::attempt_path(&repo.context.component_dir, &test.task_id).unwrap();
    crate::task_commands::append_json_attempt(
        &journal,
        &serde_json::json!({
            "schema_version": 1, "task_id": test.task_id, "attempt_id": test.attempt,
            "phase": contract_gate::HELD,
        }),
        "retain fixture failure",
    )
    .unwrap();
    first.park(&test, &effects(fixture)).unwrap();
    let retained = fs::read(&journal).unwrap();

    repo.write(fixture, "committed corrected assertion\n");
    repo.git(&["add", fixture]);
    repo.git(&["commit", "-qm", "correct contract fixture"]);
    let advanced = store(&repo, &lock, "delivery");
    assert!(advanced.plan_replay(&BTreeSet::new(), None).is_err());
    advanced
        .replay(&BTreeSet::new(), Some(&test.task_id), |candidate| {
            assert_eq!(
                fs::read(candidate.project_dir.join(source)).unwrap(),
                b"completed private source\n"
            );
            assert_eq!(
                crate::task_commands::contract_suite_digest(candidate).unwrap(),
                replay::publishing_contract_suite(&repo.context).unwrap()
            );
            Ok(Vec::new())
        })
        .unwrap();
    assert_eq!(
        fs::read(projection.project.join(fixture)).unwrap(),
        b"broken private assertion\n"
    );
    assert_eq!(fs::read(&journal).unwrap(), retained);
    lock.release().unwrap();
}

#[test]
fn policy_drift_does_not_authorize_replay() {
    let repo = Repo::new();
    let lock = lock(&repo);
    let old = store(&repo, &lock, "delivery");
    let phase = phase("implementation", "attempt-0001", TaskKind::Implementation);
    let projection = old.begin(phase.clone()).unwrap();
    let path = "component/src/main.rs";
    fs::write(projection.project.join(path), "preserved effects\n").unwrap();
    observe_attempt(&repo, &phase);
    old.park(
        &phase,
        &BTreeMap::from([(
            path.to_owned(),
            Some(
                tree::image(&projection.project, path, MAX_SCOPE_FILE_BYTES)
                    .unwrap()
                    .0,
            ),
        )]),
    )
    .unwrap();
    let mut current = old.clone();
    current.binding.policy = digest(b"new policy");
    assert!(current.plan_replay(&BTreeSet::new(), None).is_err());
    assert!(
        current
            .replay(&BTreeSet::new(), None, |_| panic!(
                "must not verify an incompatible candidate"
            ))
            .is_err()
    );
    lock.release().unwrap();
}

#[test]
fn disjoint_replay_requires_fresh_verification_and_retains_original() {
    for failure in [None, Some("interrupted"), Some("permissions")] {
        let repo = Repo::new();
        let lock = lock(&repo);
        let first = store(&repo, &lock, "delivery");
        let phase = phase("implementation", "attempt-0001", TaskKind::Implementation);
        let projection = first.begin(phase.clone()).unwrap();
        let old = projection.source().project_dir;
        let owned = "component/src/main.rs";
        fs::write(old.join(owned), "parked edit\n").unwrap();
        observe_attempt(&repo, &phase);
        first
            .park(
                &phase,
                &BTreeMap::from([(
                    owned.to_owned(),
                    Some(tree::image(old, owned, MAX_SCOPE_FILE_BYTES).unwrap().0),
                )]),
            )
            .unwrap();
        let original = first.read().unwrap().unwrap();
        let pin = first.saved_tree(&original).unwrap();
        if failure == Some("permissions") {
            let path = old.join(owned);
            fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
            let refused = first.begin(Phase {
                attempt: "attempt-0002".into(),
                ..phase.clone()
            });
            assert!(matches!(
                refused,
                Err(KvistError::DetachedShelfNeedsReconciliation { .. })
            ));
            assert_eq!(first.read().unwrap().unwrap(), original);
            fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
        }
        let independent = "component/src/another.rs";
        repo.write(independent, "independent input\n");
        repo.git(&["add", independent]);
        repo.git(&["commit", "-qm", "publish independent work"]);
        let advanced = store(&repo, &lock, "delivery");
        let canonical_mode = fs::metadata(repo.directory.path().join(owned))
            .unwrap()
            .permissions()
            .mode();
        let report_dir = repo.context.component_dir.join(continuous::REVIEW_PATH);
        fs::create_dir_all(&report_dir).unwrap();
        let review_task = "source-review";
        let review_attempt = "attempt-0001";
        let artifact = continuous::review_artifact_key(
            review_task,
            review_attempt,
            Some(&advanced.binding.base),
        );
        let report = report_dir.join(format!("{artifact}.json"));
        let result = advanced.replay(&BTreeSet::new(), None, |projection| {
            assert_ne!(projection.project_dir, old);
            assert_eq!(
                fs::read(projection.project_dir.join(owned)).unwrap(),
                b"parked edit\n"
            );
            assert_eq!(
                fs::read(projection.project_dir.join(independent)).unwrap(),
                b"independent input\n"
            );
            if failure == Some("interrupted") {
                Err(KvistError::TaskRunCancelled {
                    task_id: "delivery".into(),
                    reason: "interrupted fixture verification".into(),
                })
            } else {
                if failure == Some("permissions") {
                    // This leaves the Git executable bit unchanged.
                    fs::set_permissions(
                        projection.project_dir.join(owned),
                        fs::Permissions::from_mode(0o640),
                    )
                    .unwrap();
                }
                fs::write(&report, "{}").unwrap();
                Ok(vec![ReplayVerification {
                    task_id: review_task.into(),
                    attempt_id: review_attempt.into(),
                    command: "fixture check".into(),
                    source_scopes: serde_json::Value::Null,
                    named_contract_log: None,
                    review_digest: Some(digest(b"{}")),
                    review_target: None,
                }])
            }
        });
        assert_eq!(result.is_ok(), failure.is_none());
        if let Some(failure) = failure {
            let error = result.unwrap_err();
            if failure == "permissions" {
                assert!(error.to_string().contains("projection permissions"));
            } else {
                assert!(matches!(error, KvistError::TaskRunCancelled { .. }));
            }
            assert_eq!(advanced.read().unwrap().unwrap(), original);
            assert!(
                advanced
                    .plan_replay(&BTreeSet::new(), None)
                    .unwrap_err()
                    .to_string()
                    .contains("unused replay candidate")
            );
        } else {
            fs::write(&report, "{\"changed\":true}").unwrap();
            let error = advanced
                .begin(Phase {
                    attempt: "attempt-0002".into(),
                    ..phase.clone()
                })
                .err()
                .unwrap();
            assert!(error.to_string().contains("replayed review report"));
            assert!(matches!(
                advanced.read().unwrap().unwrap().state,
                State::Parked { .. }
            ));
            fs::write(&report, "{}").unwrap();
        }
        let next = advanced.begin(Phase {
            attempt: "attempt-0002".into(),
            ..phase
        });
        assert_eq!(next.is_ok(), failure.is_none());
        assert_eq!(repo.git(&["cat-file", "-t", &pin]), "tree");
        assert!(
            repo.git(&["for-each-ref", "refs/kvist/task-shelves/"])
                .is_empty()
        );
        assert_eq!(fs::read(old.join(owned)).unwrap(), b"parked edit\n");
        assert_eq!(
            fs::metadata(old.join(owned)).unwrap().permissions().mode() & 0o7777,
            0o600
        );
        assert!(!old.join(independent).exists());
        assert_eq!(
            fs::read(repo.directory.path().join(owned)).unwrap(),
            b"before\n"
        );
        assert_eq!(
            fs::metadata(repo.directory.path().join(owned))
                .unwrap()
                .permissions()
                .mode(),
            canonical_mode
        );
        lock.release().unwrap();
    }
}

#[test]
fn parking_requires_the_confirmed_postimage_not_a_dirty_inventory() {
    let repo = Repo::new();
    let changed = "component/src/main.rs";
    fs::set_permissions(
        repo.context.project_dir.join(changed),
        fs::Permissions::from_mode(0o700),
    )
    .unwrap();
    repo.git(&["commit", "-qm", "executable fixture", "--", changed]);
    let lock = lock(&repo);
    let active = phase("implementation", "attempt-0001", TaskKind::Implementation);
    let store = store(&repo, &lock, "delivery");
    let projected = store.begin(active.clone()).unwrap();
    let root = projected.source().project_dir;
    let proof = BTreeMap::from([(changed.to_owned(), digest(b"tool output")[7..].to_owned())]);
    observe_attempt(&repo, &active);
    fs::write(root.join(changed), b"unconfirmed").unwrap();
    assert!(
        store
            .park_applied(&active, &proof, None)
            .unwrap_err()
            .to_string()
            .contains("confirmed write")
    );
    fs::write(root.join(changed), b"tool output").unwrap();
    fs::set_permissions(root.join(changed), fs::Permissions::from_mode(0o600)).unwrap();
    assert!(store.park_applied(&active, &proof, None).is_err());
    fs::set_permissions(root.join(changed), fs::Permissions::from_mode(0o700)).unwrap();
    fs::write(root.join("component/src/other.rs"), b"unowned").unwrap();
    assert!(store.park_applied(&active, &proof, None).is_err());
    fs::remove_file(root.join("component/src/other.rs")).unwrap();
    store.park_applied(&active, &proof, None).unwrap();
    assert!(matches!(
        store.read().unwrap().unwrap().state,
        State::Parked { .. }
    ));
    lock.release().unwrap();
}

#[test]
fn shelf_dependencies_require_the_whole_item_in_the_target_queue() {
    let mut committed = fixture_queue();
    let a = committed.tasks[0].id.clone();
    let mut serial = committed.tasks[0].clone();
    serial.id = "a-later-phase".into();
    serial.depends_on = vec![a.clone()];
    committed.tasks.insert(1, serial);
    committed.tasks[2].depends_on = vec![a];
    let mut live = committed.clone();
    for task in &mut live.tasks[..2] {
        task.status = TaskStatus::Completed;
        task.timestamps.completed_at = Some(task.timestamps.updated_at.clone());
    }
    let dependent = &live.tasks[2];
    assert!(crate::task_commands::task_is_ready(dependent, &live.tasks));
    assert!(!dispatch::released_dependencies("b", dependent, &live, &committed).unwrap());
    committed.tasks[0] = live.tasks[0].clone();
    assert!(!dispatch::released_dependencies("b", dependent, &live, &committed).unwrap());
    committed.tasks[1] = live.tasks[1].clone();
    assert!(dispatch::released_dependencies("b", dependent, &live, &committed).unwrap());
}
