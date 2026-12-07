//! Where an archive uploaded for extraction waits on the server.

use super::*;

/// A new directory under `tmp` that only its owner can enter, printed on
/// stdout.
fn private_dir_script(tmp: &str) -> String {
    let template = sh_quote(&join_tmp(tmp, "terminus-sftp-in.XXXXXXXX"));
    format!("umask 077 && mktemp -d {template}")
}

/// An archive on the server, and the directory made for it.
pub(super) struct Staged {
    pub(super) file: String,
    dir: Option<String>,
}

impl Staged {
    pub(super) async fn discard(&self, conn: &SftpConnection) {
        let _ = conn.remove(&self.file).await;
        if let Some(dir) = &self.dir {
            let _ = conn.remove(dir).await;
        }
    }
}

/// Upload `local` to the server's temp dir for extraction.
pub(super) async fn upload_staged(
    conn: &SftpConnection,
    local: &Path,
    env: &RemoteEnv,
    kind: ArchiveKind,
    events: &Sender<SftpEvent>,
    wake: &Option<Arc<dyn Fn() + Send + Sync>>,
) -> Result<Staged, String> {
    // On Windows the temp dir is already per-user.
    let dir = match env.family {
        RemoteFamily::Windows => None,
        RemoteFamily::Unix => {
            let script = private_dir_script(&env.tmp);
            let (code, stdout, stderr) =
                conn.exec(&script).await.map_err(|e| e.to_string())?;
            let dir = String::from_utf8_lossy(&stdout).trim().to_string();
            if code != 0 || dir.is_empty() {
                return Err(format!(
                    "cannot make a private directory on the server: {}",
                    String::from_utf8_lossy(&stderr)
                ));
            }
            Some(dir)
        }
    };
    let name = format!(
        "terminus-sftp-in-{}.{}",
        uuid::Uuid::new_v4(),
        archive_ext(kind)
    );
    let file = join_tmp(dir.as_deref().unwrap_or(&env.tmp), &name);
    let staged = Staged { file, dir };
    if let Err(err) = transfer_upload(conn, local, &staged.file, events, wake).await {
        staged.discard(conn).await;
        return Err(err);
    }
    Ok(staged)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// SFTP creates files with the server's default mode, readable by others:
    /// the directory is what keeps the archive private.
    #[test]
    fn uploads_wait_in_a_directory_only_the_owner_can_enter() {
        let tmp = Scratch::new().unwrap();
        let script = private_dir_script(&tmp.path().to_string_lossy());
        let out = std::process::Command::new("sh")
            .args(["-c", &format!("umask 022\n{script}")])
            .output()
            .unwrap();
        assert!(out.status.success());
        let dir = String::from_utf8(out.stdout).unwrap();
        let dir = std::path::Path::new(dir.trim());
        assert_eq!(dir.parent(), Some(tmp.path()));
        let mode = std::fs::metadata(dir).unwrap().permissions().mode();
        assert_eq!(mode & 0o077, 0, "mode {mode:o}");
    }
}
