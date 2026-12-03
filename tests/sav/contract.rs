//! Public Sav contract cases are added by independent test tasks.

#![cfg(target_os = "linux")]

use sav::observation::{ControlReply, ControlRequest, ControlServer, send_control};
use std::{
    env, fs,
    os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt},
    process::Command,
    sync::mpsc,
    time::Duration,
};

#[test]
fn local_control_endpoint_is_private_and_outside_checkout() {
    const CHILD: &str = "KVIST_SAV_CONTROL_CONTRACT_CHILD";
    if env::var_os(CHILD).is_none() {
        let checkout = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
        let caller_tmp = checkout.path().join("caller-tmp");
        fs::create_dir(&caller_tmp).unwrap();
        let output = Command::new(env::current_exe().unwrap())
            .args([
                "--exact",
                "local_control_endpoint_is_private_and_outside_checkout",
                "--nocapture",
            ])
            .current_dir(checkout.path())
            .env("TMPDIR", caller_tmp)
            .env(CHILD, "1")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "control contract child failed:\n{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }

    let checkout = env::current_dir().unwrap().canonicalize().unwrap();
    let caller_tmp = fs::canonicalize(env::var_os("TMPDIR").unwrap()).unwrap();
    assert!(caller_tmp.starts_with(&checkout));

    let (delivered, handler_requests) = mpsc::channel();
    let server = ControlServer::bind(move |request: ControlRequest| {
        delivered.send(request.id).unwrap();
        ControlReply::queued(request.id)
    })
    .unwrap();
    let path = server.path().to_owned();
    let socket = fs::symlink_metadata(&path).unwrap();
    assert!(socket.file_type().is_socket());
    let endpoint = path.canonicalize().unwrap();
    assert!(
        path.is_absolute() && !path.starts_with(&checkout) && !endpoint.starts_with(&checkout),
        "endpoint: {path:?} resolves to {endpoint:?}"
    );
    let runtime = fs::metadata(endpoint.parent().unwrap()).unwrap();
    assert_eq!(runtime.uid(), fs::metadata(&caller_tmp).unwrap().uid());
    assert_eq!(runtime.permissions().mode() & 0o077, 0);

    let request = ControlRequest::guide(42, "fixture guidance");
    let reply = send_control(&path, &request, Duration::from_secs(2)).unwrap();
    assert_eq!(reply.id, 42);
    assert_eq!(reply.status, ControlReply::queued(42).status);
    assert_eq!(
        handler_requests
            .recv_timeout(Duration::from_secs(2))
            .unwrap(),
        42
    );

    drop(server);
    assert_eq!(
        fs::symlink_metadata(path).unwrap_err().kind(),
        std::io::ErrorKind::NotFound
    );
}
