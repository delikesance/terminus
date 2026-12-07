//! The walker only lists regular files, so "absent" in a plan does not mean
//! nothing is there. Whatever the plan would replace unasked is checked first.

use super::*;

/// `action`, turned into a question when it would replace something local.
pub(super) fn guard_local(action: DiffAction, local_root: &Path) -> DiffAction {
    let replaces = match &action {
        DiffAction::DownloadFile { relative } => join_rel_path(local_root, relative)
            .symlink_metadata()
            .is_ok(),
        DiffAction::ZipSubtree { relative } => {
            let path = join_rel_path(local_root, relative);
            match path.symlink_metadata() {
                // Only an empty real folder has nothing to lose.
                Ok(meta) => !meta.is_dir() || !is_empty_dir(&path),
                Err(_) => false,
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
    let replaces = match &action {
        DiffAction::DownloadFile { relative } => to
            .exists(&join_rel_remote(dest_root, relative))
            .await
            .map_err(|e| e.to_string())?,
        DiffAction::ZipSubtree { relative } => {
            let path = join_rel_remote(dest_root, relative);
            to.exists(&path).await.map_err(|e| e.to_string())?
                && !to.list(&path).await.is_ok_and(|entries| entries.is_empty())
        }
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
}
