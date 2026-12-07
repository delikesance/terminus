//! Replacing a folder: the new content is fetched beside it first, so a failed
//! or cancelled fetch leaves the old one where it was.

use std::future::Future;

use super::*;

/// Replace local `dest` with the folder `fetch` creates, under the same name,
/// inside the staging directory it is given.
pub(super) async fn replace_local_dir<F, Fut>(dest: &Path, fetch: F) -> Result<(), String>
where
    F: FnOnce(PathBuf) -> Fut,
    Fut: Future<Output = Result<(), String>>,
{
    let (Some(parent), Some(name)) = (dest.parent(), dest.file_name()) else {
        return Err(format!("cannot replace {}", dest.display()));
    };
    let id = uuid::Uuid::new_v4().simple().to_string();
    let staging = parent.join(format!(".terminus-new-{id}"));
    let old = parent.join(format!(".terminus-old-{id}"));
    let io = |e: std::io::Error| e.to_string();
    tokio::fs::create_dir_all(&staging).await.map_err(io)?;
    let result = async {
        fetch(staging.clone()).await?;
        let new = staging.join(name);
        if !tokio::fs::symlink_metadata(&new)
            .await
            .is_ok_and(|m| m.is_dir())
        {
            return Err("fetched folder is missing".to_string());
        }
        let existed = tokio::fs::symlink_metadata(dest).await.is_ok();
        if existed {
            tokio::fs::rename(dest, &old).await.map_err(io)?;
        }
        if let Err(err) = tokio::fs::rename(&new, dest).await {
            if existed && tokio::fs::rename(&old, dest).await.is_err() {
                return Err(kept_aside(&err, &old.display()));
            }
            return Err(err.to_string());
        }
        if existed {
            remove_any(&old).await;
        }
        Ok(())
    }
    .await;
    remove_any(&staging).await;
    result
}

/// The error when even moving the old folder back failed: say where it is.
fn kept_aside(err: &dyn std::fmt::Display, old: &dyn std::fmt::Display) -> String {
    format!("{err}; the previous folder is kept as {old}")
}

/// Remove a folder tree, a file or a link (never what a link points to).
async fn remove_any(path: &Path) {
    if tokio::fs::remove_file(path).await.is_err() {
        let _ = tokio::fs::remove_dir_all(path).await;
    }
}

/// The same for a folder on another server. `fetch` gets the staging directory.
pub(super) async fn replace_remote_dir<F, Fut>(
    to: &SftpConnection,
    parent: &str,
    name: &str,
    fetch: F,
) -> Result<(), String>
where
    F: FnOnce(String) -> Fut,
    Fut: Future<Output = Result<(), String>>,
{
    let id = uuid::Uuid::new_v4().simple().to_string();
    let dest = join_rel_remote(parent, name);
    let staging = join_rel_remote(parent, &format!(".terminus-new-{id}"));
    let old = join_rel_remote(parent, &format!(".terminus-old-{id}"));
    let sftp = |e: terminus_core::Error| e.to_string();
    to.mkdir(&staging).await.map_err(sftp)?;
    let result = async {
        fetch(staging.clone()).await?;
        let new = join_rel_remote(&staging, name);
        if !to.exists(&new).await.map_err(sftp)? {
            return Err("fetched folder is missing".to_string());
        }
        // A failing rename means there is something we did not move aside, and
        // renaming onto it then fails too: nothing is lost either way.
        let moved = to.rename(&dest, &old).await.is_ok();
        if let Err(err) = to.rename(&new, &dest).await {
            if moved && to.rename(&old, &dest).await.is_err() {
                return Err(kept_aside(&err, &old));
            }
            return Err(err.to_string());
        }
        if moved {
            let _ = to.remove_recursive(&old).await;
        }
        Ok(())
    }
    .await;
    let _ = to.remove_recursive(&staging).await;
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dest(name: &str) -> PathBuf {
        let root = std::env::temp_dir()
            .join(format!("terminus-swap-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("proj")).unwrap();
        std::fs::write(root.join("proj/old"), "old").unwrap();
        root.join("proj")
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[tokio::test]
    async fn a_failed_fetch_keeps_the_original_folder() {
        let dest = dest("failed");
        let result = replace_local_dir(&dest, |staging| async move {
            std::fs::create_dir_all(staging.join("proj")).unwrap();
            Err("connection lost".to_string())
        })
        .await;
        assert_eq!(result, Err("connection lost".to_string()));
        assert_eq!(names(&dest), ["old"]);
        assert_eq!(names(dest.parent().unwrap()), ["proj"], "no staging left");
    }

    #[tokio::test]
    async fn a_fetch_that_produces_nothing_keeps_the_original_folder() {
        let dest = dest("nothing");
        let result = replace_local_dir(&dest, |_| async { Ok(()) }).await;
        assert!(result.is_err());
        assert_eq!(names(&dest), ["old"]);
    }

    #[tokio::test]
    async fn a_successful_fetch_replaces_the_folder() {
        let dest = dest("ok");
        replace_local_dir(&dest, |staging| async move {
            std::fs::create_dir_all(staging.join("proj")).unwrap();
            std::fs::write(staging.join("proj/new"), "new").unwrap();
            Ok(())
        })
        .await
        .unwrap();
        assert_eq!(names(&dest), ["new"]);
        assert_eq!(names(dest.parent().unwrap()), ["proj"]);
    }

    #[tokio::test]
    async fn a_file_never_replaces_a_folder() {
        let dest = dest("file");
        let result = replace_local_dir(&dest, |staging| async move {
            std::fs::write(staging.join("proj"), "not a folder").unwrap();
            Ok(())
        })
        .await;
        assert!(result.is_err());
        assert_eq!(names(&dest), ["old"]);
    }
}
