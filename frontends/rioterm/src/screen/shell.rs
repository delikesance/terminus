//! `Screen` shell surface, split out of `screen/mod.rs`.

use super::Screen;
use crate::hosts;
use crate::ssh_secrets::{
    private_temp_dir, sweep_legacy_secret_dirs, sweep_stale_secrets, write_private_file,
    ASKPASS_DIR, ASKPASS_FILE_ENV, ASKPASS_FOR_ENV, ASKPASS_PORT_ENV, IDENTITY_DIR,
};
use rio_backend::config::Shell;

impl Screen<'_> {
    /// Resolve a row id into the shell its session should run.
    ///
    /// `None` shell means "the app's own shell", which is the local row and the
    /// only case the terminal already knows how to start. The optional env is
    /// for SSH password hosts (`SSH_ASKPASS`).
    #[allow(clippy::type_complexity)]
    pub(super) fn shell_for_row(
        &self,
        id: &str,
    ) -> Result<(Option<Shell>, Option<Vec<(String, String)>>), String> {
        self.shell_for_row_with(id, true)
    }

    /// Like [`Self::shell_for_row`] but for callers that append their own
    /// remote command or no command at all (image paste, tunnels): the args
    /// end with the destination.
    #[allow(clippy::type_complexity)]
    pub(super) fn plain_shell_for_row(
        &self,
        id: &str,
    ) -> Result<(Option<Shell>, Option<Vec<(String, String)>>), String> {
        self.shell_for_row_with(id, false)
    }

    #[allow(clippy::type_complexity)]
    fn shell_for_row_with(
        &self,
        id: &str,
        interactive: bool,
    ) -> Result<(Option<Shell>, Option<Vec<(String, String)>>), String> {
        if id == hosts::LOCAL_ID {
            return Ok((None, None));
        }

        if let Some(distro) = self.host_store.platform().distro_named(id) {
            // A distro is a Windows process: starting one goes through
            // `wsl.exe`, which needs WSL interop. Checking here rather than
            // letting the spawn fail is what lets the panel name the reason
            // — interop is missing for a reason worth reporting (a sandbox
            // that replaced `/init`, a WSL build without interop enabled).
            let exe = terminus_core::wsl::WindowsRoots::detect()
                .and_then(|roots| roots.wsl_exe())
                .ok_or_else(|| "No wsl.exe on the Windows drive".to_string())?;
            if let Err(err) = terminus_core::wsl::interop_ready(&exe) {
                // The panel has one line; the whole chain goes to the log.
                tracing::warn!("cannot open {}: {err}", distro.name);
                return Err(format!(
                    "{}: WSL interop is off — {}",
                    distro.display,
                    terminus_core::wsl::interop_short_hint()
                ));
            }

            return Ok((
                Some(Shell {
                    program: Some(exe.to_string_lossy().to_string()),
                    args: distro.launch_args(),
                }),
                None,
            ));
        }

        match self.host_store.hosts().iter().find(|host| host.id == id) {
            Some(host) => {
                let password = if host.auth_method == "password" {
                    match self.host_store.resolve_host_password(id)? {
                        Some(pw) => Some(pw),
                        None => {
                            return Err(crate::hosts::msg::NO_PASSWORD.into());
                        }
                    }
                } else {
                    None
                };
                let identity =
                    if host.auth_method == "password" || host.auth_method == "gssapi" {
                        None
                    } else {
                        match self.host_store.resolve_host_identity(id)? {
                            Some(pair) => Some(pair),
                            None => {
                                return Err(crate::hosts::msg::NO_SSH_KEY.into());
                            }
                        }
                    };
                let (mut shell, env) = ssh_shell(
                    host,
                    password.as_deref(),
                    identity.as_ref().map(|(pem, _)| pem.as_str()),
                    identity.as_ref().and_then(|(_, pass)| pass.as_deref()),
                )?;
                if interactive {
                    interactive_truecolor_login(&mut shell);
                }
                Ok((Some(shell), env))
            }
            None => Err(format!("No session is configured for {id}")),
        }
    }
}

/// Terminal type advertised to SSH remotes; see [`ssh_shell`].
pub(super) const REMOTE_TERM: &str = "xterm-256color";

/// Build the local PTY program for an SSH host tab (**accepted MVP path**).
///
/// **Architecture decision (Option A, see `milestone.md`):** interactive shells
/// spawn the system `ssh` binary in a local PTY. They do **not** use
/// [`terminus_bridge::ssh_transport::SshTransport`] / `SessionSpec::Ssh`. SFTP
/// keeps its dedicated russh worker. Unifying on russh is tracked as roadmap
/// item **1.4-debt**.
///
/// The port is always passed, default included: the row shows a port and the
/// command uses the same one, so a host that is *not* on 22 cannot silently
/// connect somewhere else. A bare `ssh` is resolved on `PATH` by the spawn,
/// exactly like the shell itself.
///
/// When `password` is set, OpenSSH is pointed at a small askpass helper so
/// the sealed vault secret is used instead of an interactive prompt.
///
/// When `identity_pem` is set, the PEM is written to a temp IdentityFile and
/// passed with `-i` (IdentitiesOnly) so managed keys actually authenticate.
///
/// Every temp secret is deleted by ssh itself once authenticated
/// (`LocalCommand`); see [`crate::ssh_secrets`] for the other exit paths.
///
/// When the host's auth method is `gssapi`, OpenSSH is forced onto
/// `gssapi-with-mic` (Kerberos ticket cache) with pubkey/password disabled.
#[allow(clippy::type_complexity)]
pub(super) fn ssh_shell(
    host: &hosts::HostRow,
    password: Option<&str>,
    identity_pem: Option<&str>,
    identity_passphrase: Option<&str>,
) -> Result<(Shell, Option<Vec<(String, String)>>), String> {
    let destination = if host.username.is_empty() {
        host.hostname.clone()
    } else {
        format!("{}@{}", host.username, host.hostname)
    };

    let mut args = vec!["-p".to_string(), host.port.to_string()];
    push_o_options(&mut args, KEEPALIVE_SSH_OPTIONS);
    // `ssh` forwards our `$TERM` in its pty request. The local one is
    // usually `xterm-rio`, which remote hosts have no terminfo for: readline
    // then can't move the cursor and history recall piles lines on top of
    // each other. Advertise the entry every remote ships instead.
    //
    // `COLORTERM` is how a remote program learns this terminal does
    // truecolor. `ssh` only sends it when asked (the server must also list it
    // in `AcceptEnv`); without it, programs such as chalk/rich fall back to the
    // 256-color palette and the same UI looks flat compared with a local tab.
    push_o_options(&mut args, COLORTERM_SSH_OPTIONS);
    let mut env = vec![
        ("TERM".to_string(), REMOTE_TERM.to_string()),
        ("COLORTERM".to_string(), "truecolor".to_string()),
    ];
    let mut secrets: Vec<std::path::PathBuf> = Vec::new();

    if let Some(password) = password {
        let (askpass, secret_file) = write_ssh_askpass(password)?;
        args.extend([
            "-o".into(),
            "PreferredAuthentications=password,keyboard-interactive".into(),
            "-o".into(),
            "PubkeyAuthentication=no".into(),
            "-o".into(),
            "NumberOfPasswordPrompts=1".into(),
            "-o".into(),
            "StrictHostKeyChecking=accept-new".into(),
        ]);
        env.extend([
            ("SSH_ASKPASS".into(), askpass.to_string_lossy().into_owned()),
            ("SSH_ASKPASS_REQUIRE".into(), "force".into()),
            (ASKPASS_FOR_ENV.into(), destination.clone()),
            (ASKPASS_PORT_ENV.into(), host.port.to_string()),
            (
                ASKPASS_FILE_ENV.into(),
                secret_file.to_string_lossy().into_owned(),
            ),
            // Some OpenSSH builds still gate askpass on DISPLAY.
            ("DISPLAY".into(), "terminus:0".into()),
        ]);
        secrets.push(secret_file);
    } else if host.auth_method.eq_ignore_ascii_case("gssapi") {
        push_o_options(&mut args, GSSAPI_SSH_OPTIONS);
    } else if let Some(pem) = identity_pem {
        let key_file = write_ssh_identity_file(pem)?;
        args.extend([
            "-i".into(),
            key_file.to_string_lossy().into_owned(),
            "-o".into(),
            "IdentitiesOnly=yes".into(),
            "-o".into(),
            "PreferredAuthentications=publickey".into(),
            "-o".into(),
            "StrictHostKeyChecking=accept-new".into(),
        ]);
        if let Some(passphrase) = identity_passphrase.filter(|p| !p.is_empty()) {
            let (askpass, secret_file) = write_ssh_askpass(passphrase)?;
            env.extend([
                ("SSH_ASKPASS".into(), askpass.to_string_lossy().into_owned()),
                ("SSH_ASKPASS_REQUIRE".into(), "force".into()),
                (ASKPASS_FOR_ENV.into(), destination.clone()),
                (ASKPASS_PORT_ENV.into(), host.port.to_string()),
                (
                    ASKPASS_FILE_ENV.into(),
                    secret_file.to_string_lossy().into_owned(),
                ),
                ("DISPLAY".into(), "terminus:0".into()),
            ]);
            secrets.push(secret_file);
        }
        secrets.push(key_file);
    }

    // The secrets are only needed until ssh has authenticated: have ssh
    // delete them right then. Closing the tab / tunnel (`SecretFiles`), quit
    // and the TTL sweep cover the paths where this never runs.
    let secret_refs: Vec<&std::path::Path> =
        secrets.iter().map(|p| p.as_path()).collect();
    if let Some(cmd) = crate::ssh_secrets::local_command_removing(&secret_refs) {
        args.extend([
            "-o".into(),
            "PermitLocalCommand=yes".into(),
            "-o".into(),
            format!("LocalCommand={cmd}"),
        ]);
    }

    args.extend(["--".into(), destination]);

    Ok((
        Shell {
            program: Some("ssh".to_string()),
            args,
        },
        Some(env),
    ))
}

/// OpenSSH `-o` values that make a dead link end the session.
///
/// After a sleep or a server restart nothing ever arrives on the socket,
/// and without keepalives ssh waits on it forever: the tab just freezes.
/// Probing every 15s and giving up after 3 misses makes ssh exit with 255
/// within about 45s, which the tab turns into "Connection lost" with a
/// Reconnect button (`Screen::note_child_exit`).
pub(super) const KEEPALIVE_SSH_OPTIONS: &[&str] =
    &["ServerAliveInterval=15", "ServerAliveCountMax=3"];

/// Make an interactive SSH tab start the remote login shell with
/// `COLORTERM=truecolor`.
///
/// `SendEnv` only works when the server lists `COLORTERM` in `AcceptEnv`,
/// which Debian/Ubuntu do not. Setting it in the remote command works on any
/// server: `exec env COLORTERM=truecolor $SHELL -l` replaces the command
/// shell with the user's login shell, as sshd would have started it. The
/// words carry no quotes or `;` because on Windows the args reach `ssh.exe`
/// joined by plain spaces; `ssh` joins them again for the remote shell, and
/// `exec`/`env` parse the same in bash, zsh, fish and csh.
///
/// Call it only for the interactive tab: image paste and tunnels append
/// their own command after the destination. A command also needs `-t`, and
/// sshd skips the MOTD and "Last login" line for command sessions.
pub(super) fn interactive_truecolor_login(shell: &mut Shell) {
    let Some(end_of_options) = shell.args.iter().position(|a| a == "--") else {
        return;
    };
    shell.args.insert(end_of_options, "-t".into());
    shell
        .args
        .extend(["exec", "env", "COLORTERM=truecolor", "$SHELL", "-l"].map(String::from));
}

/// OpenSSH `-o` value that asks ssh to send `COLORTERM` to the remote.
pub(super) const COLORTERM_SSH_OPTIONS: &[&str] = &["SendEnv=COLORTERM"];

/// OpenSSH `-o` values that force Kerberos `gssapi-with-mic` for a session.
pub(super) const GSSAPI_SSH_OPTIONS: &[&str] = &[
    "GSSAPIAuthentication=yes",
    "PreferredAuthentications=gssapi-with-mic",
    "PubkeyAuthentication=no",
    "PasswordAuthentication=no",
    "StrictHostKeyChecking=accept-new",
];

pub(super) fn push_o_options(args: &mut Vec<String>, options: &[&str]) {
    for opt in options {
        args.push("-o".into());
        args.push((*opt).into());
    }
}

/// Write a managed OpenSSH private key to a temp IdentityFile (mode 0600,
/// in a per-user 0700 directory).
pub(super) fn write_ssh_identity_file(pem: &str) -> Result<std::path::PathBuf, String> {
    sweep_legacy_secret_dirs();
    let dir = private_temp_dir(IDENTITY_DIR)?;
    sweep_stale_secrets(&dir, &["pem"]);
    let path = dir.join(format!("{}.pem", uuid::Uuid::new_v4()));
    let mut body = pem.as_bytes().to_vec();
    if !pem.ends_with('\n') {
        body.push(b'\n');
    }
    write_private_file(&path, &body)?;
    crate::ssh_secrets::track(path.clone());
    Ok(path)
}

/// Write a one-shot askpass helper + secret file into a per-user private
/// directory (secret `0600`, directory `0700`).
pub(super) fn write_ssh_askpass(
    password: &str,
) -> Result<(std::path::PathBuf, std::path::PathBuf), String> {
    sweep_legacy_secret_dirs();
    let dir = private_temp_dir(ASKPASS_DIR)?;
    sweep_stale_secrets(&dir, &["secret"]);

    let secret_file = dir.join(format!("{}.secret", uuid::Uuid::new_v4()));
    let mut body = password.as_bytes().to_vec();
    body.push(b'\n');
    write_private_file(&secret_file, &body)?;
    crate::ssh_secrets::track(secret_file.clone());

    #[cfg(windows)]
    let (name, script) = (
        "askpass.cmd",
        "@echo off\r\nif not defined TERMINUS_SSH_ASKPASS_FILE exit /b 1\r\ntype \"%TERMINUS_SSH_ASKPASS_FILE%\"\r\n",
    );
    #[cfg(not(windows))]
    let (name, script) = ("askpass.sh", include_str!("askpass.sh"));
    // Always rewrite the helper: the directory is private, and the content
    // must be ours even if an older build left a different one behind.
    let askpass = dir.join(name);
    let tmp = dir.join(format!("{name}.{}", uuid::Uuid::new_v4()));
    write_private_file(&tmp, script.as_bytes())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o700))
            .map_err(|e| format!("Could not chmod askpass helper: {e}"))?;
    }
    std::fs::rename(&tmp, &askpass)
        .map_err(|e| format!("Could not install askpass helper: {e}"))?;

    Ok((askpass, secret_file))
}
