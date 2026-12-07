//! The walker only lists regular files, so "absent" in a plan does not mean
//! nothing is there. Whatever the plan would replace unasked is checked first.

use super::*;

/// `action`, turned into a question when it would replace something local.
pub(super) fn guard_local(action: DiffAction, local_root: &Path) -> DiffAction {
    let replaces = match &action {
        // What cannot be checked counts as there: asking costs little.
        DiffAction::DownloadFile { relative } => {
            local_exists(&join_rel_path(local_root, relative)).unwrap_or(true)
        }
        DiffAction::ZipSubtree { relative } => {
            let path = join_rel_path(local_root, relative);
            match path.symlink_metadata() {
                // Only an empty real folder has nothing to lose.
                Ok(meta) => !meta.is_dir() || !is_empty_dir(&path),
                Err(e) => e.kind() != std::io::ErrorKind::NotFound,
            }
        }
        _ => false,
    };
    ask_if(action, replaces)
}

/// The same guard for a destination on another server.
pub(super) async fn guard_remote(
    action: DiffAction,
    to: &SftpConnection,
    dest_root: &str,
) -> Result<DiffAction, String> {
    // Anything there is asked about: listing a folder to see whether it is
    // empty would follow a symlink and let the extract replace the link.
    let replaces = match &action {
        DiffAction::DownloadFile { relative } | DiffAction::ZipSubtree { relative } => to
            .exists(&join_rel_remote(dest_root, relative))
            .await
            .map_err(|e| e.to_string())?,
        _ => false,
    };
    Ok(ask_if(action, replaces))
}

fn is_empty_dir(path: &Path) -> bool {
    std::fs::read_dir(path).is_ok_and(|mut entries| entries.next().is_none())
}

fn ask_if(action: DiffAction, replaces: bool) -> DiffAction {
    match action {
        DiffAction::DownloadFile { relative } if replaces => {
            DiffAction::AskFile { relative }
        }
        DiffAction::ZipSubtree { relative } if replaces => {
            DiffAction::AskDir { relative }
        }
        other => other,
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn root(name: &str) -> PathBuf {
        let dir = std::env::temp_dir()
            .join(format!("terminus-presence-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn zip(rel: &str) -> DiffAction {
        DiffAction::ZipSubtree {
            relative: rel.into(),
        }
    }

    fn download(rel: &str) -> DiffAction {
        DiffAction::DownloadFile {
            relative: rel.into(),
        }
    }

    #[test]
    fn a_folder_holding_something_unlisted_is_asked_about() {
        let root = root("dir");
        std::fs::create_dir_all(root.join("links")).unwrap();
        std::os::unix::fs::symlink("/etc/hostname", root.join("links/l")).unwrap();
        std::fs::create_dir_all(root.join("nested/empty")).unwrap();
        for rel in ["links", "nested"] {
            assert_eq!(
                guard_local(zip(rel), &root),
                DiffAction::AskDir {
                    relative: rel.into()
                }
            );
        }
    }

    #[test]
    fn a_symlink_where_a_file_would_land_is_asked_about() {
        let root = root("file");
        std::os::unix::fs::symlink("/nowhere", root.join("l")).unwrap();
        assert_eq!(
            guard_local(download("l"), &root),
            DiffAction::AskFile {
                relative: "l".into()
            }
        );
    }

    #[test]
    fn what_is_really_absent_or_empty_is_fetched_without_asking() {
        let root = root("absent");
        std::fs::create_dir_all(root.join("empty")).unwrap();
        for action in [zip("missing"), zip("empty"), download("missing")] {
            assert_eq!(guard_local(action.clone(), &root), action);
        }
    }

    #[test]
    fn what_cannot_be_checked_is_asked_about() {
        use std::os::unix::fs::PermissionsExt;
        let root = root("locked");
        let locked = root.join("locked");
        std::fs::create_dir(&locked).unwrap();
        let mode =
            |m| std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(m));
        mode(0o000).unwrap();

        let file = guard_local(download("locked/f"), &root);
        let folder = guard_local(zip("locked/d"), &root);

        mode(0o700).unwrap();
        std::fs::remove_dir_all(&root).unwrap();
        assert!(matches!(file, DiffAction::AskFile { .. }), "{file:?}");
        assert!(matches!(folder, DiffAction::AskDir { .. }), "{folder:?}");
    }
}
