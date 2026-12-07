//! The helper answers `ssh`, and a `ProxyJump` child inherits it.

use std::path::{Path, PathBuf};
use std::process::Command;

/// A directory holding the secret and a stand-in `ssh -G` that maps the name
/// `alias` to `10.0.0.7`.
fn setup(name: &str) -> PathBuf {
    let dir = std::env::temp_dir()
        .join(format!("terminus-askpass-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("secret"), "hunter2\n").unwrap();
    std::fs::write(
        dir.join("ssh"),
        "#!/bin/sh\nfor last; do :; done\n\
         case $last in *alias) echo 'hostname 10.0.0.7';; \
         *keyed) echo 'hostname 10.0.0.8'; echo 'hostkeyalias stable-name';; esac\n",
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::Permissions::from_mode(0o700);
    std::fs::set_permissions(dir.join("ssh"), mode).unwrap();
    dir
}

/// What the helper gives `ssh` for `prompt`, for a tab opened on `target`.
fn answer(dir: &Path, target: &str, prompt: &str) -> Option<String> {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/screen/askpass.sh");
    let path = format!("{}:{}", dir.display(), std::env::var("PATH").unwrap());
    let out = Command::new("sh")
        .arg(script)
        .arg(prompt)
        .env("PATH", path)
        .env("TERMINUS_SSH_ASKPASS_FILE", dir.join("secret"))
        .env("TERMINUS_SSH_ASKPASS_FOR", target)
        .env("TERMINUS_SSH_ASKPASS_PORT", "22")
        .output()
        .unwrap();
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim_end().to_string())
}

#[test]
fn another_host_gets_nothing() {
    let dir = setup("other");
    for prompt in [
        "root@jump.example's password: ",
        "(root@jump.example) Password: ",
        "(other@db.example) Password: ",
    ] {
        assert_eq!(answer(&dir, "admin@db.example", prompt), None, "{prompt}");
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_destination_is_answered_however_ssh_names_it() {
    let dir = setup("dest");
    for (target, prompt) in [
        ("admin@DB.example", "admin@db.example's password: "),
        ("admin@db.example", "(admin@db.example) Password: "),
        ("db.example", "me@db.example's password: "),
        ("admin@alias", "admin@10.0.0.7's password: "),
        ("admin@keyed", "admin@10.0.0.8's password: "),
        ("admin@keyed", "admin@stable-name's password: "),
        ("me@corp@db.example", "me@corp@db.example's password: "),
        ("admin@db.example", "Enter passphrase for key '/tmp/key': "),
        ("admin@db.example", "Password: "),
    ] {
        let said = answer(&dir, target, prompt);
        assert_eq!(said.as_deref(), Some("hunter2"), "{target}: {prompt}");
    }
    let _ = std::fs::remove_dir_all(dir);
}
