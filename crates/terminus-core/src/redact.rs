//! `Debug` output of the types that hold secrets: whether a secret is set, never
//! its value.

use std::fmt;

use crate::models::{Host, Identity, SyncConfig as SyncRequest, SyncStatus};
use crate::ssh::SshAuth;
use crate::sync::SyncConfig;

/// Stands in for a secret.
struct Hidden;

impl fmt::Debug for Hidden {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[redacted]")
    }
}

fn hidden<T>(secret: &Option<T>) -> Option<Hidden> {
    secret.as_ref().map(|_| Hidden)
}

impl fmt::Debug for SshAuth {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Every field is named, so a new one cannot be forgotten here.
        let Self {
            username,
            password,
            identity_path,
            identity_passphrase,
            identity_pem,
            method,
        } = self;
        f.debug_struct("SshAuth")
            .field("username", username)
            .field("password", &hidden(password))
            .field("identity_path", identity_path)
            .field("identity_passphrase", &hidden(identity_passphrase))
            .field("identity_pem", &hidden(identity_pem))
            .field("method", method)
            .finish()
    }
}

impl fmt::Debug for Host {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Every field is named, so a new one cannot be forgotten here.
        let Self {
            id,
            name,
            hostname,
            port,
            username,
            auth_method,
            password,
            identity_id,
            group_id,
            tags,
            notes,
            os_id,
            sort_order,
            created_at,
            updated_at,
            deleted_at,
        } = self;
        f.debug_struct("Host")
            .field("id", id)
            .field("name", name)
            .field("hostname", hostname)
            .field("port", port)
            .field("username", username)
            .field("auth_method", auth_method)
            .field("password", &hidden(password))
            .field("identity_id", identity_id)
            .field("group_id", group_id)
            .field("tags", tags)
            .field("notes", notes)
            .field("os_id", os_id)
            .field("sort_order", sort_order)
            .field("created_at", created_at)
            .field("updated_at", updated_at)
            .field("deleted_at", deleted_at)
            .finish()
    }
}

impl fmt::Debug for Identity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Every field is named, so a new one cannot be forgotten here.
        let Self {
            id,
            name,
            kind,
            public_key,
            private_key,
            passphrase,
            created_at,
            updated_at,
            deleted_at,
        } = self;
        f.debug_struct("Identity")
            .field("id", id)
            .field("name", name)
            .field("kind", kind)
            .field("public_key", public_key)
            .field("private_key", &hidden(private_key))
            .field("passphrase", &hidden(passphrase))
            .field("created_at", created_at)
            .field("updated_at", updated_at)
            .field("deleted_at", deleted_at)
            .finish()
    }
}

impl fmt::Debug for SyncConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Every field is named, so a new one cannot be forgotten here.
        let Self {
            enabled,
            remote_url,
            device_id,
            interval_secs,
            sync_secrets,
            last_sync,
        } = self;
        f.debug_struct("SyncConfig")
            .field("enabled", enabled)
            .field("remote_url", &hidden(remote_url))
            .field("device_id", device_id)
            .field("interval_secs", interval_secs)
            .field("sync_secrets", sync_secrets)
            .field("last_sync", last_sync)
            .finish()
    }
}

impl fmt::Debug for SyncRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Every field is named, so a new one cannot be forgotten here.
        let Self {
            url: _,
            sync_secrets,
        } = self;
        f.debug_struct("SyncConfig")
            .field("url", &Hidden)
            .field("sync_secrets", sync_secrets)
            .finish()
    }
}

impl fmt::Debug for SyncStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Every field is named, so a new one cannot be forgotten here.
        let Self {
            configured,
            url,
            last_sync,
            last_error,
            state,
            sync_secrets,
            vault_configured,
            vault_unlocked,
        } = self;
        f.debug_struct("SyncStatus")
            .field("configured", configured)
            .field("url", &hidden(url))
            .field("last_sync", last_sync)
            .field("last_error", last_error)
            .field("state", state)
            .field("sync_secrets", sync_secrets)
            .field("vault_configured", vault_configured)
            .field("vault_unlocked", vault_unlocked)
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECRET: &str = "hunter2";

    #[test]
    fn debug_output_never_contains_a_secret() {
        let secret = || Some(SECRET.to_string());
        let url = format!("postgres://me:{SECRET}@db/terminus");
        let now = chrono::Utc::now();
        let auth = SshAuth {
            username: "admin".into(),
            password: secret(),
            identity_passphrase: secret(),
            identity_pem: secret(),
            ..SshAuth::default()
        };
        let host = Host {
            id: uuid::Uuid::nil(),
            name: "db".into(),
            hostname: "db.example".into(),
            port: 22,
            username: "admin".into(),
            auth_method: "password".into(),
            password: secret(),
            identity_id: None,
            group_id: None,
            tags: Vec::new(),
            notes: String::new(),
            os_id: None,
            sort_order: 0,
            created_at: now,
            updated_at: now,
            deleted_at: None,
        };
        let identity = Identity {
            id: uuid::Uuid::nil(),
            name: "deploy".into(),
            kind: "ed25519".into(),
            public_key: None,
            private_key: secret(),
            passphrase: secret(),
            created_at: now,
            updated_at: now,
            deleted_at: None,
        };
        let config = SyncConfig {
            remote_url: Some(url.clone()),
            ..SyncConfig::default()
        };
        let request = SyncRequest {
            url: url.clone(),
            sync_secrets: false,
        };
        let status = SyncStatus {
            configured: true,
            url: Some(url),
            last_sync: None,
            last_error: None,
            state: "idle".into(),
            sync_secrets: false,
            vault_configured: false,
            vault_unlocked: false,
        };
        for shown in [
            format!("{auth:?}"),
            format!("{host:?}"),
            format!("{identity:?}"),
            format!("{config:?}"),
            format!("{request:?}"),
            format!("{status:?}"),
        ] {
            assert!(!shown.contains(SECRET), "{shown}");
        }
        assert!(format!("{host:?}").contains("db.example"));
    }
}
