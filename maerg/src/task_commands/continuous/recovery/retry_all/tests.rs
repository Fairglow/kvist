use super::*;
use crate::task_commands::continuous::tests::recovery_fixture;

#[test]
fn interrupted_bulk_retry_requires_exact_approval_and_never_duplicates_reset_evidence() {
    let (_project, context, _) = recovery_fixture();
    let load_secret = || Ok(b"bulk retry fixture".to_vec());
    let auth = load_secret().unwrap();
    let at = Timestamp::now().unwrap();
    let queue_path = queue_path(&context);
    let marker = context.component_dir.join(PENDING);
    let mut queue = read_queue(&context.component_dir).unwrap();
    queue.tasks = parse(include_str!("../../../../../TODOS.yaml"))
        .unwrap()
        .tasks;
    queue.tasks.truncate(2);
    for task in &mut queue.tasks {
        task.item = None;
        task.status = TaskStatus::InProgress;
        task.blocked_reason = None;
        task.timestamps.completed_at = None;
    }
    let before = serialize(&queue).unwrap();
    fs::write(&queue_path, &before).unwrap();
    let mut originals = Vec::new();
    for task in &queue.tasks {
        let path = attempt_path(&context.component_dir, &task.id).unwrap();
        let dummy_digest = digest(b"fixture");
        let mut prepared = PreparedAttempt {
            schema_version: ATTEMPT_SCHEMA_VERSION,
            attempt_id: "attempt-0001".into(),
            task_id: task.id.clone(),
            phase: "prepared".into(),
            pre_status: "pending".into(),
            private_projection: false,
            pre_queue_digest: dummy_digest.clone(),
            intended_post_queue_digest: digest(before.as_bytes()),
            policy_identity: dummy_digest.clone(),
            runner_identity: dummy_digest.clone(),
            approved_write_scope: vec![AttemptWriteScope {
                path: "src".into(),
                pre_digest: dummy_digest.clone(),
            }],
            timestamp: at.clone(),
            operation_lock_digest: dummy_digest,
            authentication_tag: String::new(),
        };
        prepared.authentication_tag = prepared_attempt_tag(&auth, &prepared).unwrap();
        let original = format!("{}\n", encode(&path, &prepared).unwrap());
        fs::write(&path, &original).unwrap();
        originals.push((path, original));
    }
    let command = "kvist recover . task --all";
    let initial = recover_batch(&context, command, None, load_secret).unwrap();
    assert!(initial.message.contains(&queue.tasks[0].id));
    assert!(initial.message.contains(&queue.tasks[1].id));
    assert!(!marker.exists());
    let approved = initial.approval.unwrap();
    let lock = TaskLock::for_retry_batch(&context, OPERATION, &at).unwrap();
    recover_batch(&context, command, Some((&approved, &lock)), load_secret).unwrap();
    lock.release().unwrap();
    assert!(!marker.exists());
    assert!(
        read_queue(&context.component_dir)
            .unwrap()
            .tasks
            .iter()
            .all(|task| { task.status == TaskStatus::Pending })
    );
    for (path, original) in &originals {
        let journal = fs::read_to_string(path).unwrap();
        let record: Value = serde_json::from_str(journal.strip_prefix(original).unwrap()).unwrap();
        assert_eq!(record["disposition"], "reset");
        fs::write(path, original).unwrap();
    }
    fs::write(&queue_path, &before).unwrap();

    let mut secret = None;
    let plan = Plan {
        component: component_identity(&context).unwrap(),
        queue_before: digest(before.as_bytes()),
        targets: queue
            .tasks
            .iter()
            .map(|task| prepare_target(&context, task, &mut secret, &load_secret).unwrap())
            .collect(),
    };
    let after = reset_queue(&context, queue.clone(), &plan, &at).unwrap();
    let mut pending = Pending {
        version: 1,
        plan,
        at: at.clone(),
        queue_after: digest(after.as_bytes()),
        tag: String::new(),
    };
    pending.tag = tag(&marker, &pending, &auth).unwrap();
    fs::write(&marker, encode(&marker, &pending).unwrap()).unwrap();

    // Model an interruption immediately after publishing the first journal.
    let (path, original) = &originals[0];
    let first = reset_text(path, original.clone(), &queue.tasks[0].id, "attempt-0001").unwrap();
    fs::write(path, &first).unwrap();
    assert!(TaskLock::for_context(&context, "normal-writer", &at).is_err());
    let resumed = recover_batch(&context, command, None, load_secret).unwrap();
    assert_eq!(resumed.approval.as_deref(), Some(approved.as_str()));
    assert!(resumed.message.contains("interrupted"));
    let lock = TaskLock::for_retry_batch(&context, OPERATION, &at).unwrap();
    assert!(
        recover_batch(
            &context,
            command,
            Some((&digest(b"wrong"), &lock)),
            load_secret
        )
        .is_err()
    );
    assert_eq!(fs::read_to_string(&queue_path).unwrap(), before);
    assert_eq!(fs::read_to_string(&originals[1].0).unwrap(), originals[1].1);
    fs::write(&originals[1].0, "external journal edit").unwrap();
    assert!(recover_batch(&context, command, Some((&approved, &lock)), load_secret).is_err());
    assert_eq!(fs::read_to_string(&queue_path).unwrap(), before);
    assert!(marker.exists());
    fs::write(&originals[1].0, &originals[1].1).unwrap();

    recover_batch(&context, command, Some((&approved, &lock)), load_secret).unwrap();
    lock.release().unwrap();
    assert!(!marker.exists());
    assert_eq!(fs::read_to_string(&queue_path).unwrap(), after);
    assert_eq!(fs::read_to_string(path).unwrap(), first);
    let (path, original) = &originals[1];
    let journal = fs::read_to_string(path).unwrap();
    let record: Value = serde_json::from_str(journal.strip_prefix(original).unwrap()).unwrap();
    assert_eq!(record["disposition"], "reset");
    let noop = recover_batch(&context, command, None, load_secret).unwrap();
    assert!(noop.approval.is_none());
}
