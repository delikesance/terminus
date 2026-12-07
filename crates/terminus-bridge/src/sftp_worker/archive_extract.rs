//! Unpacking a downloaded archive into a local folder.
//!
//! The server built the archive, so every member is checked before anything is
//! written: it must sit under the folder that was asked for.

use std::path::Component;

use super::*;

pub(super) fn extract_local_archive(
    archive: &Path,
    dest_cwd: &Path,
    root: &str,
    kind: ArchiveKind,
) -> Result<(), String> {
    match kind {
        ArchiveKind::Zip => {
            check_zip(archive, root)?;
            unzip_local(archive, dest_cwd)
        }
        ArchiveKind::TarGz => {
            check_tar(archive, root)?;
            std::fs::create_dir_all(dest_cwd).map_err(|e| e.to_string())?;
            // Same reader as the check, so both see the same members.
            open_tar(archive)?
                .unpack(dest_cwd)
                .map_err(|e| format!("local tar extract: {e}"))
        }
    }
}

type TarGz = tar::Archive<flate2::read::GzDecoder<std::fs::File>>;

fn open_tar(archive: &Path) -> Result<TarGz, String> {
    let file = std::fs::File::open(archive).map_err(|e| e.to_string())?;
    Ok(tar::Archive::new(flate2::read::GzDecoder::new(file)))
}

fn is_under(member: &Path, root: &str) -> bool {
    let mut parts = member.components();
    matches!(parts.next(), Some(Component::Normal(first)) if first == root)
        && parts.all(|part| matches!(part, Component::Normal(_)))
}

fn outside(member: &str) -> String {
    format!("archive refused: unexpected member {member:?}")
}

fn check_tar(archive: &Path, root: &str) -> Result<(), String> {
    let mut tar = open_tar(archive)?;
    for entry in tar.entries().map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let path = entry.path().map_err(|e| e.to_string())?;
        let kind = entry.header().entry_type();
        // The server packs with `tar -h`: a genuine archive has no symlinks.
        let linked_outside = kind.is_hard_link()
            && !matches!(entry.link_name(), Ok(Some(target)) if is_under(&target, root));
        if !is_under(&path, root) || kind.is_symlink() || linked_outside {
            return Err(outside(&path.to_string_lossy()));
        }
    }
    Ok(())
}

fn check_zip(archive: &Path, root: &str) -> Result<(), String> {
    let file = std::fs::File::open(archive).map_err(|e| e.to_string())?;
    let zip = zip::ZipArchive::new(file).map_err(|e| e.to_string())?;
    for name in zip.file_names() {
        // Windows PowerShell separates with `\`.
        let mut parts = name.trim_end_matches(['/', '\\']).split(['/', '\\']);
        if parts.next() != Some(root) || parts.any(|p| matches!(p, "" | "." | "..")) {
            return Err(outside(name));
        }
    }
    Ok(())
}
