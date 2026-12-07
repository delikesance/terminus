//! Working files of transfers: private to this user, removed when done.

use std::path::{Path, PathBuf};

/// A directory for one operation, deleted with its content when dropped.
pub(super) struct Scratch {
    path: PathBuf,
}

impl Scratch {
    pub(super) fn new() -> Result<Self, String> {
        Self::in_base(&std::env::temp_dir())
    }

    fn in_base(base: &Path) -> Result<Self, String> {
        let path = private_root(base)?.join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir_all(&path)
            .map_err(|e| format!("Could not create {}: {e}", path.display()))?;
        Ok(Self { path })
    }

    pub(super) fn path(&self) -> &Path {
        &self.path
    }

    /// Leave the directory in place: its files outlive the operation.
    pub(super) fn keep(self) -> PathBuf {
        let path = self.path.clone();
        std::mem::forget(self);
        path
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

/// The per-user parent of every scratch directory. The temp dir is shared, so
/// an existing one is used only when it is a real directory we own: another
/// user could otherwise read the files or swap one before it is sent.
#[cfg(unix)]
fn private_root(base: &Path) -> Result<PathBuf, String> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
    let uid = unsafe { libc::getuid() };
    let root = base.join(format!("terminus-sftp-{uid}"));
    let failed = |e: std::io::Error| format!("Could not secure {}: {e}", root.display());
    match std::fs::DirBuilder::new().mode(0o700).create(&root) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(failed(e)),
    }
    let meta = std::fs::symlink_metadata(&root).map_err(failed)?;
    if !meta.file_type().is_dir() || meta.uid() != uid {
        return Err(format!(
            "Refusing to use {}: not a directory owned by this user",
            root.display()
        ));
    }
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700))
        .map_err(failed)?;
    Ok(root)
}

/// The temp dir is already per-user here.
#[cfg(not(unix))]
fn private_root(base: &Path) -> Result<PathBuf, String> {
    let root = base.join("terminus-sftp");
    std::fs::create_dir_all(&root)
        .map_err(|e| format!("Could not create {}: {e}", root.display()))?;
    Ok(root)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn base(name: &str) -> PathBuf {
        let base = std::env::temp_dir().join(format!(
            "terminus-scratch-test-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        base
    }

    fn mode(path: &Path) -> u32 {
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn working_files_are_private_and_removed() {
        let base = base("private");
        let scratch = Scratch::in_base(&base).unwrap();
        let (dir, root) = (scratch.path().to_path_buf(), scratch.path().parent());
        assert_eq!(mode(root.unwrap()), 0o700);
        std::fs::write(dir.join("archive"), "secret").unwrap();
        drop(scratch);
        assert!(!dir.exists());
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn a_root_that_is_not_our_own_directory_is_refused() {
        let base = base("planted");
        let uid = unsafe { libc::getuid() };
        std::fs::create_dir_all(base.join("elsewhere")).unwrap();
        for name in ["terminus-sftp".to_string(), format!("terminus-sftp-{uid}")] {
            std::os::unix::fs::symlink(base.join("elsewhere"), base.join(name)).unwrap();
        }
        assert!(Scratch::in_base(&base).is_err());
        std::fs::remove_dir_all(base).unwrap();
    }
}
