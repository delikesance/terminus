//! Uploads through a real, private `sshd` bound to 127.0.0.1. Skipped when
//! no `sshd` or `ssh-keygen` binary is available (CI without OpenSSH).

use super::{upload_file, RemoteOs, SshUpload};
use std::fs;
use std::io::Cursor;
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const PAYLOAD_LEN: usize = 1_100_000;

struct Sshd {
    child: Child,
    dir: PathBuf,
    remote_file: PathBuf,
    port: u16,
    user: String,
}

impl Drop for Sshd {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = fs::remove_file(&self.remote_file);
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn find_binary(name: &str) -> Option<PathBuf> {
    let system = Path::new("/usr/sbin").join(name);
    if system.is_file() {
        return Some(system);
    }
    std::env::var_os("PATH")?
        .to_string_lossy()
        .split(':')
        .map(|dir| Path::new(dir).join(name))
        .find(|candidate| candidate.is_file())
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .and_then(|listener| listener.local_addr())
        .map(|addr| addr.port())
        .expect("bind a free port")
}

fn keygen(ssh_keygen: &Path, key: &Path) {
    let status = Command::new(ssh_keygen)
        .args(["-q", "-t", "ed25519", "-N", "", "-f"])
        .arg(key)
        .status()
        .expect("run ssh-keygen");
    assert!(status.success(), "ssh-keygen failed for {}", key.display());
}

/// Run an `sshd` for the files in `dir` on `port`. `None` when it could not
/// bind: something connecting to the port would not tell, as another test's
/// server may be the one answering.
fn spawn_sshd(sshd: &Path, dir: &Path, port: u16) -> Option<Child> {
    let config = dir.join(format!("sshd_config.{port}"));
    fs::write(
        &config,
        format!(
            "Port {port}\nListenAddress 127.0.0.1\nHostKey {}\nPidFile {}\n\
             AuthorizedKeysFile {}\nPubkeyAuthentication yes\nPasswordAuthentication no\n\
             KbdInteractiveAuthentication no\nUsePAM no\nStrictModes no\n",
            dir.join("host_key").display(),
            dir.join("sshd.pid").display(),
            dir.join("authorized_keys").display(),
        ),
    )
    .expect("write sshd_config");
    let log_path = dir.join(format!("sshd.{port}.log"));
    let log = fs::File::create(&log_path).expect("create sshd log");
    let mut child = Command::new(sshd)
        .args(["-D", "-e", "-f"])
        .arg(&config)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(log)
        .spawn()
        .expect("spawn sshd");
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let said = fs::read_to_string(&log_path).unwrap_or_default();
        if said.contains("Server listening on") {
            return Some(child);
        }
        if child.try_wait().expect("poll sshd").is_some() {
            return None;
        }
        assert!(Instant::now() < deadline, "sshd did not start: {said}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn start_sshd(sshd: &Path, ssh_keygen: &Path, tag: &str, name: &str) -> Sshd {
    let dir =
        std::env::temp_dir().join(format!("terminus-sshd-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create test dir");
    let host_key = dir.join("host_key");
    let client_key = dir.join("client_key");
    keygen(ssh_keygen, &host_key);
    keygen(ssh_keygen, &client_key);
    fs::copy(dir.join("client_key.pub"), dir.join("authorized_keys"))
        .expect("authorize key");
    let (child, port) = (0..5)
        .find_map(|_| {
            let port = free_port();
            spawn_sshd(sshd, &dir, port).map(|child| (child, port))
        })
        .expect("sshd could not bind a port");
    Sshd {
        child,
        dir,
        remote_file: std::env::temp_dir().join(name),
        port,
        user: std::env::var("USER").unwrap_or_else(|_| "root".to_string()),
    }
}

impl Sshd {
    fn upload(&self, key: &Path) -> SshUpload {
        SshUpload {
            program: "ssh".to_string(),
            tab_args: vec![
                "-p".into(),
                self.port.to_string(),
                "-i".into(),
                key.display().to_string(),
                "-o".into(),
                "IdentitiesOnly=yes".into(),
                "-o".into(),
                "StrictHostKeyChecking=no".into(),
                "-o".into(),
                "UserKnownHostsFile=/dev/null".into(),
                format!("{}@127.0.0.1", self.user),
            ],
            env: vec![],
            os: RemoteOs::Posix,
            dir: None,
        }
    }
}

#[test]
fn upload_file_streams_bytes_through_a_real_sshd() {
    let (Some(sshd), Some(ssh_keygen)) = (find_binary("sshd"), find_binary("ssh-keygen"))
    else {
        eprintln!("skipping: sshd or ssh-keygen not found");
        return;
    };
    let name = format!("terminus-drop-e2e-{}.txt", std::process::id());
    let server = start_sshd(&sshd, &ssh_keygen, "upload", &name);
    let client_key = server.dir.join("client_key");
    let payload: Vec<u8> = (0..PAYLOAD_LEN).map(|i| (i % 251) as u8).collect();

    let path = upload_file(
        &server.upload(&client_key),
        &name,
        Cursor::new(payload.clone()),
    )
    .expect("upload through sshd");

    assert_eq!(path, format!("/tmp/{name}"));
    assert_eq!(fs::read(&path).expect("read remote file"), payload);
    let mode = fs::metadata(&path)
        .expect("stat remote file")
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
}

#[test]
fn upload_into_a_configured_nested_dir_creates_it_privately() {
    let (Some(sshd), Some(ssh_keygen)) = (find_binary("sshd"), find_binary("ssh-keygen"))
    else {
        eprintln!("skipping: sshd or ssh-keygen not found");
        return;
    };
    let name = format!("terminus-drop-dir-{}.txt", std::process::id());
    let server = start_sshd(&sshd, &ssh_keygen, "customdir", &name);
    let client_key = server.dir.join("client_key");
    let custom_dir = server.dir.join("nested").join("drop box");
    let mut upload = server.upload(&client_key);
    upload.dir = Some(custom_dir.display().to_string());
    let payload = b"custom dir payload".to_vec();

    let path = upload_file(&upload, &name, Cursor::new(payload.clone()))
        .expect("upload into the configured dir");

    assert_eq!(path, format!("{}/{name}", custom_dir.display()));
    assert_eq!(fs::read(&path).expect("read remote file"), payload);
    let mode = fs::metadata(&path)
        .expect("stat remote file")
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
}

#[test]
fn upload_into_a_home_relative_dir_with_a_space_returns_the_absolute_path() {
    let (Some(sshd), Some(ssh_keygen)) = (find_binary("sshd"), find_binary("ssh-keygen"))
    else {
        eprintln!("skipping: sshd or ssh-keygen not found");
        return;
    };
    let name = format!("terminus-drop-home-{}.txt", std::process::id());
    let server = start_sshd(&sshd, &ssh_keygen, "homedir", &name);
    let client_key = server.dir.join("client_key");
    let home = PathBuf::from(std::env::var_os("HOME").expect("HOME is set"));
    let rel_dir = format!("terminus-sshd-drop-{}", std::process::id());
    let _cleanup = RemoveOnDrop(home.join(&rel_dir));
    let mut upload = server.upload(&client_key);
    upload.dir = Some(format!("~/{rel_dir}/my drop"));
    let payload = b"home dir payload".to_vec();

    let path = upload_file(&upload, &name, Cursor::new(payload.clone()))
        .expect("upload into the home-relative dir");

    let expected = home.join(&rel_dir).join("my drop").join(&name);
    assert_eq!(path, expected.display().to_string());
    assert_eq!(fs::read(&path).expect("read remote file"), payload);
}

struct RemoveOnDrop(PathBuf);

impl Drop for RemoveOnDrop {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn upload_with_a_wrong_key_reports_ssh_stderr() {
    let (Some(sshd), Some(ssh_keygen)) = (find_binary("sshd"), find_binary("ssh-keygen"))
    else {
        eprintln!("skipping: sshd or ssh-keygen not found");
        return;
    };
    let name = format!("terminus-drop-wrongkey-{}.txt", std::process::id());
    let server = start_sshd(&sshd, &ssh_keygen, "wrongkey", &name);
    let wrong_key = server.dir.join("wrong_key");
    keygen(&ssh_keygen, &wrong_key);

    let err = upload_file(
        &server.upload(&wrong_key),
        &name,
        Cursor::new(b"x".to_vec()),
    )
    .expect_err("a key the server does not accept must fail");

    assert!(err.contains("Permission denied"), "stderr was: {err}");
    assert!(!err.contains("Broken pipe"), "stderr was: {err}");
}

/// Another test may take the port first: its server answers there, so only our
/// own `sshd` saying it listens counts.
#[test]
fn a_port_someone_else_holds_is_not_taken_for_our_sshd() {
    let (Some(sshd), Some(ssh_keygen)) = (find_binary("sshd"), find_binary("ssh-keygen"))
    else {
        eprintln!("skipping: sshd or ssh-keygen not found");
        return;
    };
    let holder = TcpListener::bind("127.0.0.1:0").expect("hold a port");
    let port = holder.local_addr().expect("held port").port();
    let name = format!("terminus-drop-taken-{}.txt", std::process::id());
    let server = start_sshd(&sshd, &ssh_keygen, "taken", &name);
    assert!(
        spawn_sshd(&sshd, &server.dir, port).is_none(),
        "claimed a port that is taken"
    );
}
