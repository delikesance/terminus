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

static REMEMBERED: AtomicBool = AtomicBool::new(false);

/// One place a passphrase can be kept.
trait Keystore {
    fn get(&self) -> Option<String>;
    fn set(&self, passphrase: &str) -> Result<(), String>;
    fn delete(&self);
}

/// `stores` in order of preference, persistent first.
struct Remember {
    stores: Vec<Box<dyn Keystore>>,
    legacy: PathBuf,
}

impl Remember {
    fn remember(&self, passphrase: &str) -> Result<(), String> {
        let mut outcome = Err("no credential store".to_string());
        let mut kept_in = None;
        for (index, store) in self.stores.iter().enumerate() {
            outcome = store.set(passphrase);
            match &outcome {
                Ok(()) => {
                    kept_in = Some(index);
                    break;
                }
                Err(err) => tracing::warn!("credential store refused: {err}"),
            }
        }
        // Drop older copies, which could otherwise be read first.
        for (index, store) in self.stores.iter().enumerate() {
            if Some(index) != kept_in {
                store.delete();
            }
        }
        let _ = fs::remove_file(&self.legacy);
        outcome
    }

    fn load(&self) -> Option<String> {
        if let Some(passphrase) = self.stores.first().and_then(|s| s.get()) {
            let _ = fs::remove_file(&self.legacy);
            return Some(passphrase);
        }
        if let Ok(raw) = fs::read_to_string(&self.legacy) {
            let passphrase = raw.trim_end_matches(['\r', '\n']).to_string();
            if !passphrase.is_empty() {
                if let Err(err) = self.remember(&passphrase) {
                    tracing::warn!("passphrase will be asked again: {err}");
                }
                return Some(passphrase);
            }
        }
        self.stores.iter().skip(1).find_map(|s| s.get())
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

impl Keystore for keyring::Entry {
    fn get(&self) -> Option<String> {
        self.get_password().ok().filter(|p| !p.is_empty())
    }

    fn set(&self, passphrase: &str) -> Result<(), String> {
        self.set_password(passphrase).map_err(|e| e.to_string())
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

/// Store the vault passphrase for automatic unlock on later launches.
pub fn remember_passphrase(passphrase: &str) -> Result<(), String> {
    let outcome = system().remember(passphrase);
    REMEMBERED.store(outcome.is_ok(), Ordering::Relaxed);
    outcome
}

/// Load a previously remembered passphrase, if any.
pub fn load_remembered_passphrase() -> Option<String> {
    let passphrase = system().load();
    REMEMBERED.store(passphrase.is_some(), Ordering::Relaxed);
    passphrase
}

/// Whether a passphrase is currently stored, as last seen by the calls here.
pub fn has_remembered_passphrase() -> bool {
    REMEMBERED.load(Ordering::Relaxed)
}

/// Forget a stored passphrase (checkbox unchecked, or bad unlock).
pub fn forget_passphrase() {
    REMEMBERED.store(false, Ordering::Relaxed);
    system().forget();
}

/// [`forget_passphrase`] for the UI thread.
pub fn forget_passphrase_in_background() {
    REMEMBERED.store(false, Ordering::Relaxed);
    std::thread::spawn(forget_passphrase);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    #[derive(Clone, Default)]
    struct Fake {
        value: Rc<RefCell<Option<String>>>,
        broken: bool,
    }

    impl Keystore for Fake {
        fn get(&self) -> Option<String> {
            self.value.borrow().clone().filter(|_| !self.broken)
        }
        fn set(&self, passphrase: &str) -> Result<(), String> {
            if self.broken {
                return Err("unavailable".into());
            }
            *self.value.borrow_mut() = Some(passphrase.into());
            Ok(())
        }
        fn delete(&self) {
            self.value.borrow_mut().take();
        }
    }

    fn broken() -> Fake {
        Fake {
            broken: true,
            ..Fake::default()
        }
    }

    fn legacy(name: &str) -> PathBuf {
        let path = std::env::temp_dir()
            .join(format!("terminus-remember-{name}-{}", std::process::id()));
        let _ = fs::remove_file(&path);
        path
    }

    fn remember_in(stores: &[&Fake], legacy: PathBuf) -> Remember {
        let stores = stores
            .iter()
            .map(|s| Box::new((*s).clone()) as Box<dyn Keystore>)
            .collect();
        Remember { stores, legacy }
    }

    #[test]
    fn remembering_writes_no_file() {
        let keyring = Fake::default();
        let remember = remember_in(&[&keyring], legacy("nofile"));
        remember.remember("secret").unwrap();
        assert!(!remember.legacy.exists());
        assert_eq!(remember.load().as_deref(), Some("secret"));
    }

    #[test]
    fn a_legacy_file_moves_into_the_keyring() {
        let (keyring, session) = (Fake::default(), Fake::default());
        // What an upgrade finds: the file, and a copy that dies at reboot.
        session.set("secret").unwrap();
        let remember = remember_in(&[&keyring, &session], legacy("migrate"));
        fs::write(&remember.legacy, "secret\n").unwrap();
        assert_eq!(remember.load().as_deref(), Some("secret"));
        assert_eq!(keyring.get().as_deref(), Some("secret"));
        assert!(!remember.legacy.exists());
    }

    #[test]
    fn without_a_persistent_keyring_the_file_is_still_removed() {
        let (keyring, session) = (broken(), Fake::default());
        let remember = remember_in(&[&keyring, &session], legacy("session"));
        fs::write(&remember.legacy, "secret").unwrap();
        assert_eq!(remember.load().as_deref(), Some("secret"));
        assert_eq!(session.get().as_deref(), Some("secret"));
        assert!(!remember.legacy.exists());
    }

    #[test]
    fn with_no_store_at_all_remembering_fails_and_writes_nothing() {
        let keyring = broken();
        let remember = remember_in(&[&keyring], legacy("nostore"));
        assert!(remember.remember("secret").is_err());
        assert!(!remember.legacy.exists());
    }

    #[test]
    fn forgetting_clears_every_store_and_the_file() {
        let (keyring, session) = (Fake::default(), Fake::default());
        keyring.set("a").unwrap();
        session.set("b").unwrap();
        let remember = remember_in(&[&keyring, &session], legacy("forget"));
        fs::write(&remember.legacy, "c").unwrap();
        remember.forget();
        assert_eq!((keyring.get(), session.get()), (None, None));
        assert!(!remember.legacy.exists());
        assert_eq!(remember.load(), None);
    }
}
