#[cfg(target_os = "macos")]
pub mod macos;

/// Escape shell-sensitive characters in a string by prefixing each
/// with a backslash. Suitable for inserting paths into a live
/// terminal buffer, e.g. on file drag and drop.
#[inline]
pub fn shell_escape(s: &str) -> String {
    // A backslash does not help against these: a newline would still be Enter.
    if s.chars().any(|c| c.is_control() && c != '\t') {
        return ansi_c_quote(s);
    }
    let mut escaped = String::with_capacity(s.len());
    for c in s.chars() {
        if matches!(
            c,
            '\\' | ' '
                | '('
                | ')'
                | '['
                | ']'
                | '{'
                | '}'
                | '<'
                | '>'
                | '"'
                | '\''
                | '`'
                | '!'
                | '#'
                | '$'
                | '&'
                | ';'
                | '|'
                | '*'
                | '?'
                | '\t'
        ) {
            escaped.push('\\');
        }
        escaped.push(c);
    }
    escaped
}

/// Spawn a fire-and-forget helper (`open`, `xdg-open`) and wait for it off the
/// calling thread, so that it does not stay a zombie. Returns its pid.
#[cfg(not(windows))]
pub fn spawn_reaped(command: &mut std::process::Command) -> std::io::Result<u32> {
    let mut child = command.spawn()?;
    let pid = child.id();
    std::thread::Builder::new()
        .name("terminus-reaper".into())
        .spawn(move || {
            let _ = child.wait();
        })?;
    Ok(pid)
}

/// `$'...'` quoting (bash, zsh, ksh), with control characters spelled out.
fn ansi_c_quote(s: &str) -> String {
    let mut quoted = String::from("$'");
    for c in s.chars() {
        match c {
            // Quotes and backslashes too: a shell without `$'...'` must find
            // nothing that closes the string. `!` is history expansion.
            c if c.is_control() || matches!(c, '\\' | '\'' | '!') => {
                let mut utf8 = [0; 4];
                for byte in c.encode_utf8(&mut utf8).bytes() {
                    quoted.push_str(&format!("\\x{byte:02x}"));
                }
            }
            c => quoted.push(c),
        }
    }
    quoted.push('\'');
    quoted
}

#[cfg(test)]
mod tests {
    use super::shell_escape;

    #[test]
    fn plain_path_is_unchanged() {
        assert_eq!(shell_escape("/usr/local/bin/rio"), "/usr/local/bin/rio");
    }

    #[test]
    fn spaces_and_parens_are_escaped() {
        assert_eq!(
            shell_escape("/Users/me/My File (1).txt"),
            "/Users/me/My\\ File\\ \\(1\\).txt"
        );
    }

    #[test]
    fn shell_metacharacters_are_escaped() {
        assert_eq!(
            shell_escape("a$b`c\"d'e;f&g|h*i?j!k#l"),
            "a\\$b\\`c\\\"d\\'e\\;f\\&g\\|h\\*i\\?j\\!k\\#l"
        );
    }

    #[test]
    fn backslash_is_escaped_without_double_escaping() {
        assert_eq!(shell_escape("a\\ b"), "a\\\\\\ b");
    }

    #[test]
    fn brackets_braces_and_redirects_are_escaped() {
        assert_eq!(
            shell_escape("x[1]{2}<3>4\t5"),
            "x\\[1\\]\\{2\\}\\<3\\>4\\\t5"
        );
    }

    #[test]
    fn unicode_passes_through() {
        assert_eq!(shell_escape("/tmp/café 図.png"), "/tmp/café\\ 図.png");
    }

    /// A newline typed into a shell is Enter: it must not be sent raw.
    #[cfg(unix)]
    #[test]
    fn control_characters_are_never_sent_raw() {
        let name = "/tmp/a b\nrm -rf x\r'q' \\ \u{1b}[31m \u{9b} é\t$HOME";
        let escaped = shell_escape(name);
        assert!(!escaped.chars().any(char::is_control), "{escaped:?}");
        let out = std::process::Command::new("bash")
            .args(["-c", &format!("printf %s {escaped}")])
            .output()
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout), name);
    }

    /// A shell without `$'...'` reads an ordinary quoted string: nothing in the
    /// name may close it, and interactive shells must see no `!`.
    #[cfg(unix)]
    #[test]
    fn nothing_in_a_name_can_close_the_quotes() {
        let name = "x\u{7f}'; touch pwned; ' !! \\";
        let escaped = shell_escape(name);
        let inside = &escaped[2..escaped.len() - 1];
        assert!(!inside.contains(['\'', '!']), "{escaped}");
        let run = |shell: &str| {
            let out = std::process::Command::new(shell)
                .args(["-c", &format!("printf %s {escaped}")])
                .output()
                .unwrap();
            (
                out.status.success(),
                String::from_utf8_lossy(&out.stdout).into_owned(),
            )
        };
        assert_eq!(run("bash"), (true, name.to_string()));
        assert!(run("sh").0, "{escaped}");
    }

    /// A zombie still answers `kill(pid, 0)`: only a waited-on child does not.
    #[cfg(unix)]
    #[test]
    fn a_launched_opener_is_waited_on() {
        let pid = super::spawn_reaped(&mut std::process::Command::new("true")).unwrap();
        let end = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while unsafe { libc::kill(pid as i32, 0) } == 0 {
            assert!(std::time::Instant::now() < end, "{pid} is still a zombie");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }
}
