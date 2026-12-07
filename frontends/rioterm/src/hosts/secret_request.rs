//! A host secret asked of the store worker, collected without waiting.

use super::*;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};

type Identity = Option<(String, Option<String>)>;

enum Reply {
    Password(Receiver<Result<Option<String>, String>>),
    Identity(Receiver<Result<Identity, String>>),
}

/// One outstanding read of a host's password or managed key.
pub struct SecretRequest {
    reply: Reply,
    deadline: Instant,
}

/// How long the worker has to answer.
pub const SECRET_TIMEOUT: Duration = Duration::from_secs(5);

const UNAVAILABLE: &str = "Host store is unavailable";

impl SecretRequest {
    fn new(reply: Reply) -> Self {
        Self {
            reply,
            deadline: Instant::now() + SECRET_TIMEOUT,
        }
    }

    /// `None` while the answer is still on its way.
    pub fn poll(&self) -> Option<Result<SftpAuth, String>> {
        let answer = match &self.reply {
            Reply::Password(reply) => reply.try_recv().map(|r| r.and_then(password_auth)),
            Reply::Identity(reply) => reply.try_recv().map(|r| r.and_then(identity_auth)),
        };
        self.settle(answer)
    }

    fn settle(
        &self,
        answer: Result<Result<SftpAuth, String>, TryRecvError>,
    ) -> Option<Result<SftpAuth, String>> {
        match answer {
            Ok(result) => Some(result),
            Err(TryRecvError::Disconnected) => Some(Err(UNAVAILABLE.into())),
            Err(TryRecvError::Empty) if Instant::now() < self.deadline => None,
            Err(TryRecvError::Empty) => Some(Err(match self.reply {
                Reply::Password(_) => "Timed out reading the stored password",
                Reply::Identity(_) => "Timed out reading the stored SSH key",
            }
            .into())),
        }
    }

    /// For a caller that is not the UI thread.
    pub fn wait(&self) -> Result<SftpAuth, String> {
        loop {
            if let Some(result) = self.poll() {
                return result;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

fn password_auth(password: Option<String>) -> Result<SftpAuth, String> {
    sftp_auth_for("password", || Ok(password), || Ok(None))
}

fn identity_auth(identity: Identity) -> Result<SftpAuth, String> {
    sftp_auth_for("key", || Ok(None), || Ok(identity))
}

impl HostRepository {
    /// Ask for the secret `host` authenticates with, without waiting; `None`
    /// when it needs none (`gssapi`).
    pub fn request_secret(&self, host: &HostRow) -> Option<SecretRequest> {
        let id = host.id.clone();
        let (command, reply) = match host.auth_method.as_str() {
            "gssapi" => return None,
            "password" => {
                let (tx, rx) = channel();
                (
                    Command::ResolveHostPassword { id, reply: tx },
                    Reply::Password(rx),
                )
            }
            _ => {
                let (tx, rx) = channel();
                (
                    Command::ResolveHostIdentity { id, reply: tx },
                    Reply::Identity(rx),
                )
            }
        };
        // A failed send drops the reply's sender: `poll` reports it.
        let _ = self.commands.send(command);
        Some(SecretRequest::new(reply))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;

    fn password_request() -> (
        std::sync::mpsc::Sender<Result<Option<String>, String>>,
        SecretRequest,
    ) {
        let (tx, rx) = channel();
        (tx, SecretRequest::new(Reply::Password(rx)))
    }

    #[test]
    fn polling_an_unanswered_request_returns_at_once() {
        let (_worker, request) = password_request();
        let started = Instant::now();
        assert!(request.poll().is_none());
        assert!(started.elapsed() < Duration::from_millis(50));
    }

    #[test]
    fn an_answer_is_reported_as_the_host_auth() {
        let (worker, request) = password_request();
        worker.send(Ok(Some("pw".into()))).unwrap();
        assert_eq!(request.poll(), Some(Ok((Some("pw".into()), None))));
    }

    #[test]
    fn a_missing_secret_and_a_gone_worker_are_errors() {
        let (worker, request) = password_request();
        worker.send(Ok(None)).unwrap();
        assert_eq!(request.poll(), Some(Err(msg::NO_PASSWORD.into())));
        drop(worker);
        assert_eq!(request.poll(), Some(Err(UNAVAILABLE.into())));
    }

    #[test]
    fn a_silent_worker_times_out() {
        let (_worker, mut request) = password_request();
        request.deadline = Instant::now();
        let error = request.poll().unwrap().unwrap_err();
        assert!(error.starts_with("Timed out"), "{error}");
    }
}
