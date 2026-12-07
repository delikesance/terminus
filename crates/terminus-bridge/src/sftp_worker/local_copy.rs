//! Local destinations: whether one is there, and copying over it.

use std::io::ErrorKind;
use std::path::Path;

/// Whether something is at `path`, a dangling link included. A path that
/// cannot be checked is an error, not an absence.
pub(super) fn local_exists(path: &Path) -> Result<bool, String> {
    match std::fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        Err(e) => Err(format!("Could not check {}: {e}", path.display())),
    }
}

/// Copy `from` over `to` through a temp file next to it, so that a failed copy
/// leaves `to` as it was. A link is written through, and so is a file in a
/// directory that takes no new ones.
pub(super) async fn copy_file(from: &Path, to: &Path) -> std::io::Result<u64> {
    let found = tokio::fs::symlink_metadata(to).await;
    if found.is_ok_and(|meta| !meta.is_file()) {
        return tokio::fs::copy(from, to).await;
    }
    let temp = to.with_file_name(format!(".terminus-{}.part", uuid::Uuid::new_v4()));
    // Only a refused creation falls back: a copy that fails later (a mount
    // refusing chmod, say) must not go on to write onto `to`.
    match tokio::fs::File::create_new(&temp).await {
        Ok(_) => {}
        Err(e) if e.kind() == ErrorKind::PermissionDenied => {
            return tokio::fs::copy(from, to).await;
        }
        Err(e) => return Err(e),
    }
    let copied = match tokio::fs::copy(from, &temp).await {
        Ok(copied) => tokio::fs::rename(&temp, to).await.map(|()| copied),
        Err(e) => Err(e),
    };
    if copied.is_err() {
        let _ = tokio::fs::remove_file(&temp).await;
    }
    copied
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::sftp_worker::Scratch;
    use std::os::unix::fs::PermissionsExt;

    #[tokio::test]
    async fn the_old_file_is_replaced_never_rewritten() {
        let dir = Scratch::new().unwrap();
        let [from, to, witness] = ["from", "to", "witness"].map(|n| dir.path().join(n));
        std::fs::write(&from, "new").unwrap();
        std::fs::write(&to, "old").unwrap();
        std::fs::hard_link(&to, &witness).unwrap();

        assert_eq!(copy_file(&from, &to).await.unwrap(), 3);

        assert_eq!(std::fs::read_to_string(&to).unwrap(), "new");
        assert_eq!(std::fs::read_to_string(&witness).unwrap(), "old");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 3);
    }

    #[tokio::test]
    async fn a_linked_destination_stays_a_link() {
        let dir = Scratch::new().unwrap();
        let [from, real, link] = ["from", "real", "link"].map(|n| dir.path().join(n));
        std::fs::write(&from, "new").unwrap();
        std::fs::write(&real, "old").unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();

        copy_file(&from, &link).await.unwrap();

        assert!(std::fs::symlink_metadata(&link).unwrap().is_symlink());
        assert_eq!(std::fs::read_to_string(&real).unwrap(), "new");
    }

    #[tokio::test]
    async fn a_folder_taking_no_new_file_is_written_in_place() {
        let dir = Scratch::new().unwrap();
        let from = dir.path().join("from");
        let closed = dir.path().join("closed");
        std::fs::write(&from, "new").unwrap();
        std::fs::create_dir(&closed).unwrap();
        std::fs::write(closed.join("to"), "old").unwrap();
        let mode =
            |m| std::fs::set_permissions(&closed, std::fs::Permissions::from_mode(m));
        mode(0o500).unwrap();

        let copied = copy_file(&from, &closed.join("to")).await;

        mode(0o700).unwrap();
        assert_eq!(copied.unwrap(), 3);
        assert_eq!(std::fs::read_to_string(closed.join("to")).unwrap(), "new");
    }

    #[test]
    fn a_path_that_cannot_be_checked_is_not_absent() {
        let dir = Scratch::new().unwrap();
        let locked = dir.path().join("locked");
        std::fs::create_dir(&locked).unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000))
            .unwrap();

        let answer = local_exists(&locked.join("file"));

        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o700))
            .unwrap();
        assert!(answer.is_err(), "{answer:?}");
        assert_eq!(local_exists(&dir.path().join("nothing")), Ok(false));
    }
}
