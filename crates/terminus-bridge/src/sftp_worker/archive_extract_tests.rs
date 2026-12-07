//! A server decides what is inside the archives we download.

use std::io::Write;
use std::path::{Path, PathBuf};

use super::*;

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir()
        .join(format!("terminus-extract-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("dest")).unwrap();
    dir
}

/// A tar.gz with raw member names, which `tar::Builder` would otherwise refuse.
fn tar_gz(path: &Path, members: &[(&str, tar::EntryType)]) {
    let file = std::fs::File::create(path).unwrap();
    let gz = flate2::write::GzEncoder::new(file, flate2::Compression::default());
    let mut builder = tar::Builder::new(gz);
    for (name, kind) in members {
        let mut header = tar::Header::new_gnu();
        header.as_old_mut().name[..name.len()].copy_from_slice(name.as_bytes());
        header.set_entry_type(*kind);
        header.set_mode(if kind.is_dir() { 0o755 } else { 0o644 });
        let body: &[u8] = if kind.is_file() { b"x" } else { b"" };
        header.set_size(body.len() as u64);
        if kind.is_symlink() {
            header.set_link_name("/tmp").unwrap();
        }
        header.set_cksum();
        builder.append(&header, body).unwrap();
    }
    builder.into_inner().unwrap().finish().unwrap();
}

fn zip_of(path: &Path, members: &[&str]) {
    let mut zip = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
    for name in members {
        zip.start_file(*name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(b"x").unwrap();
    }
    zip.finish().unwrap();
}

fn assert_refused(dir: &Path, archive: &Path, kind: ArchiveKind, what: &str) {
    let dest = dir.join("dest");
    let result = extract_local_archive(archive, &dest, "proj", kind);
    assert!(result.is_err(), "{what} was extracted");
    assert_eq!(
        std::fs::read_dir(&dest).unwrap().count(),
        0,
        "{what}: nothing may be written"
    );
}

#[test]
fn a_tar_member_outside_the_folder_is_refused() {
    let dir = scratch("tar");
    let archive = dir.join("a.tar.gz");
    let file = tar::EntryType::Regular;
    for bad in [".bashrc", "other/x", "proj/../.bashrc"] {
        tar_gz(&archive, &[("proj/ok", file), (bad, file)]);
        assert_refused(&dir, &archive, ArchiveKind::TarGz, bad);
    }
    tar_gz(&archive, &[("proj/link", tar::EntryType::Symlink)]);
    assert_refused(&dir, &archive, ArchiveKind::TarGz, "a symlink");
}

#[test]
fn a_zip_member_outside_the_folder_is_refused() {
    let dir = scratch("zip");
    let archive = dir.join("a.zip");
    for bad in [".bashrc", "other/x", "proj/../.bashrc"] {
        zip_of(&archive, &["proj/ok", bad]);
        assert_refused(&dir, &archive, ArchiveKind::Zip, bad);
    }
}

#[test]
fn a_well_formed_archive_is_unpacked_over_existing_files() {
    let dir = scratch("good");
    let dest = dir.join("dest");
    std::fs::create_dir_all(dest.join("proj")).unwrap();
    std::fs::write(dest.join("proj/a"), "old").unwrap();
    let tgz = dir.join("a.tar.gz");
    tar_gz(
        &tgz,
        &[
            ("proj/", tar::EntryType::Directory),
            ("proj/a", tar::EntryType::Regular),
            ("proj/sub/b", tar::EntryType::Regular),
        ],
    );
    extract_local_archive(&tgz, &dest, "proj", ArchiveKind::TarGz).unwrap();
    assert_eq!(std::fs::read_to_string(dest.join("proj/a")).unwrap(), "x");
    assert_eq!(
        std::fs::read_to_string(dest.join("proj/sub/b")).unwrap(),
        "x"
    );
    let zip = dir.join("a.zip");
    zip_of(&zip, &["proj/c"]);
    extract_local_archive(&zip, &dest, "proj", ArchiveKind::Zip).unwrap();
    assert_eq!(std::fs::read_to_string(dest.join("proj/c")).unwrap(), "x");
}

/// `\` is part of a file name on Unix: `proj\x` would land beside the folder.
#[cfg(unix)]
#[test]
fn a_backslash_does_not_count_as_a_separator_on_unix() {
    let dir = scratch("backslash");
    let archive = dir.join("a.zip");
    zip_of(&archive, &["proj/ok", "proj\\.bashrc"]);
    assert_refused(&dir, &archive, ArchiveKind::Zip, "proj\\.bashrc");
    zip_of(&archive, &["proj/a\\b"]);
    let dest = dir.join("dest");
    extract_local_archive(&archive, &dest, "proj", ArchiveKind::Zip).unwrap();
    assert!(dest.join("proj/a\\b").is_file());
}

#[cfg(unix)]
#[test]
fn the_server_cannot_make_extracted_files_world_writable() {
    use std::os::unix::fs::PermissionsExt;
    let dir = scratch("mode");
    let archive = dir.join("a.tar.gz");
    let file = std::fs::File::create(&archive).unwrap();
    let gz = flate2::write::GzEncoder::new(file, flate2::Compression::default());
    let mut builder = tar::Builder::new(gz);
    let mut header = tar::Header::new_gnu();
    header.set_mode(0o777);
    header.set_size(1);
    builder
        .append_data(&mut header, "proj/run.sh", &b"x"[..])
        .unwrap();
    builder.into_inner().unwrap().finish().unwrap();
    let dest = dir.join("dest");
    extract_local_archive(&archive, &dest, "proj", ArchiveKind::TarGz).unwrap();
    let mode = std::fs::metadata(dest.join("proj/run.sh"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o002, 0, "{mode:o}");
    assert_ne!(mode & 0o100, 0, "the executable bit survives");
}
