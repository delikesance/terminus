use super::*;
use std::cell::RefCell;
use std::rc::Rc;

#[derive(Clone, Default)]
struct Fake {
    value: Rc<RefCell<Option<String>>>,
    broken: Option<StoreError>,
}

impl Keystore for Fake {
    fn get(&self) -> Result<Option<String>, StoreError> {
        match self.broken {
            Some(error) => Err(error),
            None => Ok(self.value.borrow().clone()),
        }
    }
    fn set(&self, passphrase: &str) -> Result<(), StoreError> {
        if let Some(error) = self.broken {
            return Err(error);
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
        broken: Some(StoreError::Unavailable),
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
    assert_eq!(remember.load().passphrase.as_deref(), Some("secret"));
}

#[test]
fn a_legacy_file_moves_into_the_keyring() {
    let (keyring, session) = (Fake::default(), Fake::default());
    // What an upgrade finds: the file, and a copy that dies at reboot.
    session.set("secret").unwrap();
    let remember = remember_in(&[&keyring, &session], legacy("migrate"));
    fs::write(&remember.legacy, "secret\n").unwrap();
    assert_eq!(remember.load().passphrase.as_deref(), Some("secret"));
    assert_eq!(keyring.get().unwrap().as_deref(), Some("secret"));
    assert!(!remember.legacy.exists());
}

#[test]
fn without_a_persistent_keyring_the_file_is_still_removed() {
    let (keyring, session) = (broken(), Fake::default());
    let remember = remember_in(&[&keyring, &session], legacy("session"));
    fs::write(&remember.legacy, "secret").unwrap();
    assert_eq!(remember.load().passphrase.as_deref(), Some("secret"));
    assert_eq!(session.get().unwrap().as_deref(), Some("secret"));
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
    assert_eq!((keyring.get(), session.get()), (Ok(None), Ok(None)));
    assert!(!remember.legacy.exists());
    assert_eq!(remember.load().passphrase, None);
}

/// Holds "old" but will neither be read nor written until unlocked.
fn locked() -> Fake {
    let store = Fake {
        broken: Some(StoreError::Locked),
        ..Fake::default()
    };
    *store.value.borrow_mut() = Some("old".into());
    store
}

#[test]
fn a_locked_keyring_keeps_the_file_for_next_time() {
    let (keyring, session) = (locked(), Fake::default());
    let remember = remember_in(&[&keyring, &session], legacy("locked"));
    fs::write(&remember.legacy, "secret").unwrap();
    assert_eq!(remember.load().passphrase.as_deref(), Some("secret"));
    assert!(remember.legacy.exists());
    let _ = fs::remove_file(&remember.legacy);
}

#[test]
fn a_refused_write_does_not_delete_the_lasting_entry() {
    let (keyring, session) = (locked(), Fake::default());
    let remember = remember_in(&[&keyring, &session], legacy("refused"));
    remember.remember("new").unwrap();
    assert_eq!(keyring.value.borrow().as_deref(), Some("old"));
}

#[test]
fn a_store_that_never_answers_is_given_up_on() {
    let wait = Duration::from_millis(20);
    assert_eq!(bounded(wait, || 1), Some(1));
    let slow = || std::thread::sleep(Duration::from_secs(2));
    assert_eq!(bounded(wait, slow), None);
}
