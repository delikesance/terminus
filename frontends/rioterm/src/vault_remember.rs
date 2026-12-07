//! Persist the vault passphrase ("remember me").
//!
//! Only OS credential stores hold it: Windows Credential Manager, macOS
//! Keychain, or the Secret Service on Linux, with the kernel keyring (lost at
//! reboot) when there is none. It is never written to a file; the plaintext
//! `vault.remember` of earlier versions is moved into a store and deleted.
//!
//! Store calls can block (D-Bus, an unlock prompt), so they belong on the host
//! worker; the UI asks [`has_remembered_passphrase`], which only reads a flag.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

static REMEMBERED: AtomicBool = AtomicBool::new(false);

/// Why a store did not answer. A locked store may well hold the passphrase.
#[derive(Debug, Clone, Copy, PartialEq)]
enum StoreError {
    Locked,
    Unavailable,
}

/// One place a passphrase can be kept.
trait Keystore {
    fn get(&self) -> Result<Option<String>, StoreError>;
    fn set(&self, passphrase: &str) -> Result<(), StoreError>;
    fn delete(&self);
}

struct Loaded {
    passphrase: Option<String>,
    /// True when a locked store may hold it, so it must not look forgotten.
    may_be_stored: bool,
}

impl Loaded {
    fn found(passphrase: String) -> Self {
        Self {
            passphrase: Some(passphrase),
            may_be_stored: true,
        }
    }
}

/// `stores` in order of preference, persistent first.
struct Remember {
    stores: Vec<Box<dyn Keystore>>,
    legacy: PathBuf,
}

impl Remember {
    fn remember(&self, passphrase: &str) -> Result<(), String> {
        let mut outcome = Err(StoreError::Unavailable);
        let mut kept_in = None;
        let mut locked = false;
        for (index, store) in self.stores.iter().enumerate() {
            outcome = store.set(passphrase);
            match &outcome {
                Ok(()) => {
                    kept_in = Some(index);
                    break;
                }
                Err(err) => {
                    locked |= *err == StoreError::Locked;
                    tracing::warn!("credential store refused: {err:?}");
                }
            }
        }
        // Drop copies that rank below the new one. Those above refused the
        // write: their entry is the lasting one, leave it.
        if let Some(index) = kept_in {
            self.stores.iter().skip(index + 1).for_each(|s| s.delete());
        }
        // A locked store will take it later: keep an old file until then.
        if !locked {
            let _ = fs::remove_file(&self.legacy);
        }
        outcome.map_err(|e| format!("credential store: {e:?}"))
    }

    fn load(&self) -> Loaded {
        let first = self.stores.first().map(|s| s.get());
        let locked = first == Some(Err(StoreError::Locked));
        if let Some(Ok(Some(passphrase))) = first {
            let _ = fs::remove_file(&self.legacy);
            return Loaded::found(passphrase);
        }
        let from_file = fs::read_to_string(&self.legacy)
            .ok()
            .map(|raw| raw.trim_end_matches(['\r', '\n']).to_string())
            .filter(|p| !p.is_empty());
        if let Some(passphrase) = from_file {
            if !locked {
                if let Err(err) = self.remember(&passphrase) {
                    tracing::warn!("passphrase will be asked again: {err}");
                }
            }
            return Loaded::found(passphrase);
        }
        let passphrase = self
            .stores
            .iter()
            .skip(1)
            .find_map(|s| s.get().ok().flatten());
        Loaded {
            may_be_stored: locked || passphrase.is_some(),
            passphrase,
        }
    }

    fn forget(&self) {
        for store in &self.stores {
            store.delete();
        }
        let _ = fs::remove_file(&self.legacy);
    }
}

#[cfg(not(test))]
const SERVICE: &str = "terminus.vault";
#[cfg(not(test))]
const USER: &str = "passphrase";

/// keyring reports a locked collection or a dismissed prompt this way.
fn store_error(err: keyring::Error) -> StoreError {
    match err {
        keyring::Error::NoStorageAccess(_) => StoreError::Locked,
        _ => StoreError::Unavailable,
    }
}

impl Keystore for keyring::Entry {
    fn get(&self) -> Result<Option<String>, StoreError> {
        match self.get_password() {
            Ok(passphrase) => Ok(Some(passphrase).filter(|p| !p.is_empty())),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(err) => Err(store_error(err)),
        }
    }

    fn set(&self, passphrase: &str) -> Result<(), StoreError> {
        self.set_password(passphrase).map_err(store_error)
    }

    fn delete(&self) {
        let _ = self.delete_credential();
    }
}

#[cfg(all(target_os = "linux", not(test)))]
fn system_stores() -> Vec<Box<dyn Keystore>> {
    use keyring::credential::Credential;
    use keyring::keyutils::KeyutilsCredential;
    use keyring::secret_service::SsCredential;

    let mut stores: Vec<Box<dyn Keystore>> = Vec::new();
    let mut add = |credential: keyring::Result<Box<Credential>>| match credential {
        Ok(c) => stores.push(Box::new(keyring::Entry::new_with_credential(c))),
        Err(err) => tracing::warn!("credential store unavailable: {err}"),
    };
    add(SsCredential::new_with_target(None, SERVICE, USER)
        .map(|c| Box::new(c) as Box<Credential>));
    add(KeyutilsCredential::new_with_target(None, SERVICE, USER)
        .map(|c| Box::new(c) as Box<Credential>));
    stores
}

#[cfg(all(not(target_os = "linux"), not(test)))]
fn system_stores() -> Vec<Box<dyn Keystore>> {
    match keyring::Entry::new(SERVICE, USER) {
        Ok(entry) => vec![Box::new(entry)],
        Err(err) => {
            tracing::warn!("credential store unavailable: {err}");
            Vec::new()
        }
    }
}

#[cfg(not(test))]
fn system() -> Remember {
    Remember {
        stores: system_stores(),
        legacy: crate::hosts::data_dir().join("vault.remember"),
    }
}

/// Tests spawn the real host worker: it must not reach the developer's keyring
/// or data directory.
#[cfg(test)]
fn system() -> Remember {
    Remember {
        stores: Vec::new(),
        legacy: std::env::temp_dir().join("terminus-no-remember/vault.remember"),
    }
}

/// How long an unlock prompt may hold up the host worker.
const PATIENCE: Duration = Duration::from_secs(20);

/// Run a store call that may wait on a prompt nobody sees.
fn bounded<T: Send + 'static>(
    patience: Duration,
    work: impl FnOnce() -> T + Send + 'static,
) -> Option<T> {
    let (done, result) = std::sync::mpsc::channel();
    std::thread::spawn(move || done.send(work()));
    result.recv_timeout(patience).ok()
}

/// Store the vault passphrase for automatic unlock on later launches.
pub fn remember_passphrase(passphrase: &str) -> Result<(), String> {
    let passphrase = passphrase.to_string();
    let outcome = bounded(PATIENCE, move || system().remember(&passphrase));
    // No answer yet: it may still be stored once the prompt is answered.
    let stored = outcome.as_ref().is_none_or(Result::is_ok);
    REMEMBERED.store(stored, Ordering::Relaxed);
    outcome.unwrap_or_else(|| Err("the keyring did not answer".into()))
}

/// Load a previously remembered passphrase, if any.
pub fn load_remembered_passphrase() -> Option<String> {
    let loaded = bounded(PATIENCE, || system().load());
    let may_be_stored = loaded.as_ref().is_none_or(|l| l.may_be_stored);
    REMEMBERED.store(may_be_stored, Ordering::Relaxed);
    loaded?.passphrase
}

/// Whether a passphrase may be stored, as last seen by the calls here.
pub fn has_remembered_passphrase() -> bool {
    REMEMBERED.load(Ordering::Relaxed)
}

/// Show it as forgotten at once, while the worker deletes it.
pub fn mark_forgotten() {
    REMEMBERED.store(false, Ordering::Relaxed);
}

/// Forget a stored passphrase (checkbox unchecked, or bad unlock).
pub fn forget_passphrase() {
    mark_forgotten();
    if bounded(PATIENCE, || system().forget()).is_none() {
        tracing::warn!("the keyring did not answer: passphrase not yet forgotten");
    }
}

#[cfg(test)]
#[path = "vault_remember_tests.rs"]
mod tests;
