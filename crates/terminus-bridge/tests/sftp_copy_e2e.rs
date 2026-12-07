//! Server-to-server copy (`SftpSession::copy_to`) when one side fails.

#[allow(dead_code, unused_imports)]
mod sftp_e2e_support;

use std::time::Duration;

use sftp_e2e_support::mock_server::{try_spawn, MockSftpServer};
use terminus_core::ssh::{
    connect_sftp, HostKeyPolicy, KnownHosts, SftpConnection, SshAuth, SshConnectOptions,
};

async fn connect(server: &MockSftpServer) -> SftpConnection {
    connect_sftp(&SshConnectOptions {
        hostname: "127.0.0.1".into(),
        port: server.port,
        auth: SshAuth {
            username: "test".into(),
            password: Some("test".into()),
            ..SshAuth::default()
        },
        policy: HostKeyPolicy::AcceptAll,
        known_hosts: KnownHosts::default(),
        connect_timeout: Duration::from_secs(5),
        keepalive_interval: None,
    })
    .await
    .expect("connect")
}

fn leftovers(server: &MockSftpServer) -> Vec<String> {
    std::fs::read_dir(&server.root)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.contains(".terminus-"))
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_source_read_leaves_the_destination_untouched() {
    let server = try_spawn().expect("mock server");
    std::fs::write(server.root.join("precious.txt"), b"keep me").unwrap();
    let (from, to) = (connect(&server).await, connect(&server).await);

    let result = from
        .session()
        .copy_to("/missing.txt", to.session(), "/precious.txt", |_| {})
        .await;

    assert!(result.is_err());
    assert_eq!(
        std::fs::read(server.root.join("precious.txt")).unwrap(),
        b"keep me"
    );
    assert_eq!(leftovers(&server), Vec::<String>::new());
    server.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_destination_returns_instead_of_hanging() {
    let server = try_spawn().expect("mock server");
    std::fs::write(server.root.join("big.bin"), vec![7u8; 4 * 1024 * 1024]).unwrap();
    std::fs::write(server.root.join("plain-file"), b"x").unwrap();
    let (from, to) = (connect(&server).await, connect(&server).await);

    let result = tokio::time::timeout(
        Duration::from_secs(20),
        // A path below a regular file can never be created.
        from.session()
            .copy_to("/big.bin", to.session(), "/plain-file/big.bin", |_| {}),
    )
    .await
    .expect("copy_to hung");

    let err = result
        .expect_err("destination cannot be written")
        .to_string();
    assert!(!err.to_lowercase().contains("broken pipe"), "{err}");
    server.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_complete_copy_still_replaces_the_destination() {
    let server = try_spawn().expect("mock server");
    let payload = vec![3u8; 3 * 1024 * 1024];
    std::fs::write(server.root.join("src.bin"), &payload).unwrap();
    std::fs::write(server.root.join("dst.bin"), b"old").unwrap();
    let (from, to) = (connect(&server).await, connect(&server).await);

    let copied = from
        .session()
        .copy_to("/src.bin", to.session(), "/dst.bin", |_| {})
        .await
        .expect("copy");

    assert_eq!(copied, payload.len() as u64);
    assert_eq!(std::fs::read(server.root.join("dst.bin")).unwrap(), payload);
    server.shutdown();
}

/// A file in a directory we cannot add to is written in place, which truncates
/// it up front.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn an_unreadable_source_does_not_empty_an_in_place_destination() {
    use std::os::unix::fs::PermissionsExt;
    let server = try_spawn().expect("mock server");
    let locked = server.root.join("locked");
    std::fs::create_dir(&locked).unwrap();
    std::fs::write(locked.join("precious.txt"), b"keep me").unwrap();
    let mode = |m| std::fs::Permissions::from_mode(m);
    std::fs::set_permissions(&locked, mode(0o555)).unwrap();
    let (from, to) = (connect(&server).await, connect(&server).await);

    let result = from
        .session()
        .copy_to("/missing.txt", to.session(), "/locked/precious.txt", |_| {})
        .await;

    let kept = std::fs::read(locked.join("precious.txt")).unwrap();
    std::fs::set_permissions(&locked, mode(0o755)).unwrap();
    assert!(result.is_err());
    assert_eq!(kept, b"keep me");
    server.shutdown();
}
