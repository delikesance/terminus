//! A server error is neither "no such file" nor a reason to truncate.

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

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_stat_is_not_an_absent_file() {
    let server = try_spawn().expect("mock server");
    let conn = connect(&server).await;

    assert!(!conn.exists("/nothing-here").await.unwrap());
    assert!(conn.exists("/stat-fails").await.is_err());
    server.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_write_with_no_room_for_a_temp_file_keeps_the_target() {
    let server = try_spawn().expect("mock server");
    std::fs::write(server.root.join("full-disk.txt"), b"keep me").unwrap();
    let conn = connect(&server).await;

    let result = conn.session().write("/full-disk.txt", b"new").await;

    assert!(result.is_err());
    assert_eq!(
        std::fs::read(server.root.join("full-disk.txt")).unwrap(),
        b"keep me"
    );
    server.shutdown();
}
