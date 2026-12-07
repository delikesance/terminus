//! A server that stops answering must not hold an operation for ever.

use std::sync::Arc;
use std::time::Duration;

use russh::server::{Auth, Msg, Session};
use russh::{Channel, ChannelId};
use terminus_core::sftp::CancelToken;
use terminus_core::{
    connect_sftp, HostAuthMethod, HostKeyPolicy, KnownHosts, SshAuth, SshConnectOptions,
};

struct Silent {
    answer_auth: bool,
}

impl russh::server::Handler for Silent {
    type Error = russh::Error;

    async fn auth_password(&mut self, _: &str, _: &str) -> Result<Auth, Self::Error> {
        if !self.answer_auth {
            std::future::pending::<()>().await;
        }
        Ok(Auth::Accept)
    }

    async fn channel_open_session(
        &mut self,
        channel: Channel<Msg>,
        reply: russh::server::ChannelOpenHandle,
        _: &mut Session,
    ) -> Result<(), Self::Error> {
        // Dropping the channel would close it.
        std::mem::forget(channel);
        reply.accept().await;
        Ok(())
    }

    async fn subsystem_request(
        &mut self,
        id: ChannelId,
        _: &str,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        let _ = session.channel_success(id);
        // The SFTP version exchange: SSH_FXP_VERSION, protocol 3.
        let _ = session.data(id, vec![0, 0, 0, 5, 2, 0, 0, 0, 3]);
        Ok(())
    }

    /// Accepted, then never an exit status; `chatty` keeps writing meanwhile.
    async fn exec_request(
        &mut self,
        id: ChannelId,
        command: &[u8],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        let _ = session.channel_success(id);
        if command == b"chatty" {
            let handle = session.handle();
            tokio::spawn(async move {
                while handle.data(id, vec![b'.']).await.is_ok() {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            });
        }
        Ok(())
    }
}

async fn serve(answer_auth: bool) -> u16 {
    let key = russh::keys::PrivateKey::random(
        &mut rand_keygen::rng(),
        russh::keys::Algorithm::Ed25519,
    )
    .unwrap();
    let config = Arc::new(russh::server::Config {
        keys: vec![key],
        ..Default::default()
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let config = Arc::clone(&config);
            tokio::spawn(async move {
                let handler = Silent { answer_auth };
                if let Ok(running) =
                    russh::server::run_stream(config, stream, handler).await
                {
                    let _ = running.await;
                }
            });
        }
    });
    port
}

fn options(port: u16, dir: &std::path::Path) -> SshConnectOptions {
    SshConnectOptions {
        hostname: "127.0.0.1".into(),
        port,
        auth: SshAuth {
            username: "u".into(),
            password: Some("p".into()),
            method: Some(HostAuthMethod::Password),
            ..SshAuth::default()
        },
        policy: HostKeyPolicy::AcceptAll,
        known_hosts: KnownHosts::at(dir.join("known_hosts")),
        connect_timeout: Duration::from_secs(1),
        keepalive_interval: None,
    }
}

#[tokio::test]
async fn authentication_that_never_answers_times_out() {
    let dir = tempfile::tempdir().unwrap();
    let opts = options(serve(false).await, dir.path());
    let outcome = tokio::time::timeout(Duration::from_secs(8), connect_sftp(&opts)).await;
    let error = outcome.expect("still waiting").expect_err("cannot succeed");
    assert!(error.to_string().contains("timed out"), "{error}");
}

async fn cancelled_exec(command: &str) {
    let dir = tempfile::tempdir().unwrap();
    let opts = options(serve(true).await, dir.path());
    let mut conn = connect_sftp(&opts).await.unwrap();
    let token = CancelToken::new();
    conn.set_cancel_token(Arc::clone(&token));
    let epoch = token.job_queued();
    assert!(token.begin(epoch));
    let canceller = Arc::clone(&token);
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(300)).await;
        canceller.cancel();
    });
    let outcome = tokio::time::timeout(Duration::from_secs(5), conn.exec(command)).await;
    assert!(matches!(
        outcome.expect("still waiting"),
        Err(terminus_core::Error::Cancelled)
    ));
}

#[tokio::test]
async fn cancelling_ends_a_command_that_never_finishes() {
    cancelled_exec("silent").await;
}

#[tokio::test]
async fn cancelling_ends_a_command_that_keeps_writing() {
    cancelled_exec("chatty").await;
}
