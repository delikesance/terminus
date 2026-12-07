//! Feeding a local file to the `ssh` that writes it on the host.

use std::io::{self, Read, Write};
use std::process::Child;

/// Send `input` to `child`'s stdin. Part of the file must not pass for all of
/// it (the host's `cat` would see a plain end of file), so a read error stops
/// `ssh` and is reported.
pub(super) fn send_file(input: impl Read, child: &mut Child) -> Result<(), String> {
    let Some(mut stdin) = child.stdin.take() else {
        return Ok(());
    };
    feed(input, &mut stdin).map_err(|err| {
        // Killed while `stdin` is still open: closing it first would pass a
        // normal end of file on to the host.
        let _ = child.kill();
        let _ = child.wait();
        format!("could not read the file: {err}")
    })
}

/// Copy `input` into `stdin`. Only a failure to read is returned: a failed
/// write means `ssh` already exited, and its stderr says why.
fn feed(input: impl Read, mut stdin: impl Write) -> io::Result<()> {
    let mut input = Watched {
        inner: input,
        failed: None,
    };
    let _ = io::copy(&mut input, &mut stdin);
    input.failed.map_or(Ok(()), Err)
}

/// `inner`, which must give `len` bytes: a file cut short while it is sent ends
/// like a complete one.
pub(super) fn whole<R: Read>(inner: R, len: u64) -> impl Read {
    Whole {
        inner,
        missing: len,
    }
}

struct Whole<R> {
    inner: R,
    missing: u64,
}

impl<R: Read> Read for Whole<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        if n == 0 && !buf.is_empty() && self.missing > 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "the file got shorter while it was sent",
            ));
        }
        self.missing = self.missing.saturating_sub(n as u64);
        Ok(n)
    }
}

/// Remembers a read error: `io::copy` does not say which side failed.
struct Watched<R> {
    inner: R,
    failed: Option<io::Error>,
}

impl<R: Read> Read for Watched<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.inner.read(buf).map_err(|err| {
            let kind = err.kind();
            if kind != io::ErrorKind::Interrupted {
                self.failed = Some(err);
            }
            kind.into()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screen::remote_upload::{upload_file, RemoteOs, SshUpload};

    struct Unreadable;

    impl Read for Unreadable {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(io::Error::other("disk gone"))
        }
    }

    /// `echo` stands for an `ssh` whose remote `cat` saw an early end of file
    /// and exited successfully.
    #[cfg(unix)]
    #[test]
    fn a_file_that_cannot_be_read_is_not_an_upload() {
        let ssh = SshUpload {
            program: "echo".into(),
            tab_args: Vec::new(),
            env: Vec::new(),
            os: RemoteOs::Posix,
            dir: None,
        };
        let err = upload_file(&ssh, "f", Unreadable).unwrap_err();
        assert!(err.contains("disk gone"), "{err}");
    }

    #[test]
    fn a_file_that_shrank_is_an_error() {
        let mut sent = Vec::new();
        assert!(whole(&b"half"[..], 8).read_to_end(&mut sent).is_err());
        sent.clear();
        whole(&b"whole"[..], 5).read_to_end(&mut sent).unwrap();
        whole(&b"grown since"[..], 5)
            .read_to_end(&mut sent)
            .unwrap();
        assert_eq!(sent, b"wholegrown since");
    }

    #[test]
    fn a_closed_pipe_is_left_to_ssh_to_explain() {
        struct Closed;
        impl Write for Closed {
            fn write(&mut self, _: &[u8]) -> io::Result<usize> {
                Err(io::ErrorKind::BrokenPipe.into())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        assert!(feed(&b"data"[..], Closed).is_ok());
    }
}
