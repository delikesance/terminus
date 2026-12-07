//! The remote helper script, run with a real `sh` against planted paths.

use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::Path;
use std::process::Command;

use super::walk_remote::prepare_helper_script;

const NAME: &str = "terminus-walk-0123456789abcdef";

/// `Ok((reusable, dir))` as the script reports them, `Err` when it refuses.
fn run(tmp: &Path) -> Result<(bool, std::path::PathBuf), String> {
    let out = Command::new("sh")
        .arg("-c")
        .arg(prepare_helper_script(&tmp.to_string_lossy(), NAME))
        .output()
        .unwrap();
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).into_owned());
    }
    let line = String::from_utf8(out.stdout).unwrap();
    let (have, dir) = line.trim_end().split_once(' ').unwrap();
    Ok((have == "1", dir.into()))
}

fn mode(path: &Path) -> u32 {
    std::fs::metadata(path).unwrap().permissions().mode() & 0o777
}

fn scratch(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir()
        .join(format!("terminus walk test {name} {}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn helper_lives_in_a_private_directory_of_its_own() {
    let tmp = scratch("fresh");
    let (reusable, dir) = run(&tmp).unwrap();
    assert!(!reusable);
    assert_ne!(dir, tmp);
    assert!(dir.starts_with(&tmp));
    assert_eq!(mode(&dir), 0o700);
}

#[test]
fn a_file_planted_in_the_shared_tmp_is_never_reused() {
    let tmp = scratch("planted");
    let planted = tmp.join(NAME);
    std::fs::write(&planted, "#!/bin/sh\n").unwrap();
    std::fs::set_permissions(&planted, std::fs::Permissions::from_mode(0o755)).unwrap();
    let (reusable, dir) = run(&tmp).unwrap();
    assert!(!reusable);
    assert_ne!(dir.join(NAME), planted);
}

#[test]
fn a_symlinked_helper_directory_is_refused() {
    let tmp = scratch("symlink");
    let (_, dir) = run(&tmp).unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    let elsewhere = scratch("elsewhere");
    symlink(&elsewhere, &dir).unwrap();
    assert!(run(&tmp).unwrap_err().contains("unsafe"));
}

#[test]
fn only_a_finished_regular_executable_is_reused() {
    let tmp = scratch("reuse");
    let (_, dir) = run(&tmp).unwrap();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o777)).unwrap();
    let helper = dir.join(NAME);
    std::fs::write(&helper, "x").unwrap();
    assert!(!run(&tmp).unwrap().0, "not executable yet");
    assert_eq!(mode(&dir), 0o700, "a loose directory is tightened");
    std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(run(&tmp).unwrap().0);
    std::fs::remove_file(&helper).unwrap();
    symlink("/bin/true", &helper).unwrap();
    assert!(!run(&tmp).unwrap().0, "a symlink is not our helper");
}
