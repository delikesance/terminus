//! Reading `known_hosts` files the way OpenSSH matches them.

use std::io::ErrorKind;
use std::path::Path;

/// One key line that applies to the name looked up.
pub(super) struct Matched {
    /// `@revoked`, `@cert-authority`, or `None` for a plain trust entry.
    pub marker: Option<String>,
    pub algorithm: String,
    pub key: String,
}

/// Lines of `path` that apply to `name` (`host` or `[host]:port`). A missing
/// file has none; any other read failure is an error, because treating it as
/// empty would make every host look new.
pub(super) fn matching(path: &Path, name: &str) -> std::io::Result<Vec<Matched>> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(err),
    };
    // OpenSSH stores and hashes names in lowercase.
    let name = name.to_ascii_lowercase();
    // A stray byte (a comment in another encoding) spoils its line only.
    let contents = String::from_utf8_lossy(&bytes);
    Ok(contents
        .lines()
        .filter_map(|line| parse(line.trim(), &name))
        .collect())
}

fn parse(line: &str, name: &str) -> Option<Matched> {
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    let mut fields = line.split_whitespace();
    let mut hosts = fields.next()?;
    let marker = hosts.starts_with('@').then(|| hosts.to_string());
    if marker.is_some() {
        hosts = fields.next()?;
    }
    let (algorithm, key) = (fields.next()?, fields.next()?);
    let applies = if hosts.starts_with("|1|") {
        hashed_host_matches(hosts, name)
    } else {
        patterns_match(hosts, name)
    };
    applies.then(|| Matched {
        marker,
        algorithm: algorithm.to_string(),
        key: key.to_string(),
    })
}

/// Comma-separated patterns with `*`, `?` and `!` negation: some pattern must
/// match and no negated one may.
fn patterns_match(patterns: &str, name: &str) -> bool {
    let mut matched = false;
    for pattern in patterns.split(',').map(str::trim) {
        let (negated, pattern) = match pattern.strip_prefix('!') {
            Some(rest) => (true, rest),
            None => (false, pattern),
        };
        if glob(pattern.to_ascii_lowercase().as_bytes(), name.as_bytes()) {
            if negated {
                return false;
            }
            matched = true;
        }
    }
    matched
}

fn glob(pattern: &[u8], name: &[u8]) -> bool {
    let (mut p, mut n) = (0, 0);
    // Where to resume after the last `*`.
    let mut star: Option<(usize, usize)> = None;
    while n < name.len() {
        if pattern.get(p) == Some(&b'*') {
            star = Some((p, n));
            p += 1;
        } else if pattern.get(p).is_some_and(|&c| c == b'?' || c == name[n]) {
            p += 1;
            n += 1;
        } else if let Some((at, from)) = star {
            star = Some((at, from + 1));
            p = at + 1;
            n = from + 1;
        } else {
            return false;
        }
    }
    pattern[p..].iter().all(|&c| c == b'*')
}

/// `|1|<salt>|<hash>` entry (OpenSSH `HashKnownHosts`): the hash is
/// HMAC-SHA1 of the entry name keyed with the salt, both base64.
fn hashed_host_matches(field: &str, name: &str) -> bool {
    use base64::Engine as _;
    use hmac::{Hmac, Mac};
    let mut parts = field.trim_start_matches("|1|").splitn(2, '|');
    let (Some(salt), Some(hash)) = (parts.next(), parts.next()) else {
        return false;
    };
    let b64 = base64::engine::general_purpose::STANDARD;
    let (Ok(salt), Ok(hash)) = (b64.decode(salt), b64.decode(hash)) else {
        return false;
    };
    let Ok(mut mac) = Hmac::<sha1::Sha1>::new_from_slice(&salt) else {
        return false;
    };
    mac.update(name.as_bytes());
    mac.verify_slice(&hash).is_ok()
}
