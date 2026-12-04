//! Tokens, kept only in the OS credential store (the Credential Manager on
//! Windows). The configuration holds [`SecretRef`]s pointing to them.

use crate::config::SecretRef;

/// Service name under which every lazy-opus entry is stored.
const SERVICE: &str = "lazy-opus";

/// A token typed by the user, on its way to the credential store. Its
/// `Debug` never shows the value.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(pub String);

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(***)")
    }
}

#[derive(Debug, thiserror::Error)]
#[error("gestionnaire d'identification, entrée « {name} » : {message}")]
pub struct SecretError {
    pub name: String,
    pub message: String,
}

pub trait SecretStore {
    fn get(&self, secret: &SecretRef) -> Result<Option<String>, SecretError>;
    fn set(&self, secret: &SecretRef, value: &str) -> Result<(), SecretError>;
    /// Deleting an entry that does not exist is not an error.
    fn delete(&self, secret: &SecretRef) -> Result<(), SecretError>;
}

/// The OS credential store.
pub struct KeyringStore;

impl KeyringStore {
    fn entry(secret: &SecretRef) -> Result<keyring::Entry, SecretError> {
        keyring::Entry::new(SERVICE, &secret.0).map_err(|e| error(secret, e))
    }
}

fn error(secret: &SecretRef, e: keyring::Error) -> SecretError {
    SecretError {
        name: secret.0.clone(),
        message: e.to_string(),
    }
}

impl SecretStore for KeyringStore {
    fn get(&self, secret: &SecretRef) -> Result<Option<String>, SecretError> {
        match Self::entry(secret)?.get_password() {
            Ok(value) => Ok(Some(value)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(error(secret, e)),
        }
    }

    fn set(&self, secret: &SecretRef, value: &str) -> Result<(), SecretError> {
        Self::entry(secret)?
            .set_password(value)
            .map_err(|e| error(secret, e))
    }

    fn delete(&self, secret: &SecretRef) -> Result<(), SecretError> {
        match Self::entry(secret)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(error(secret, e)),
        }
    }
}

/// In-memory store for tests.
#[cfg(test)]
#[derive(Default)]
pub struct MemoryStore {
    pub entries: std::cell::RefCell<std::collections::BTreeMap<String, String>>,
    /// Names whose operations fail, to test error handling.
    pub failing: std::cell::RefCell<std::collections::BTreeSet<String>>,
}

#[cfg(test)]
impl MemoryStore {
    fn check(&self, secret: &SecretRef) -> Result<(), SecretError> {
        if self.failing.borrow().contains(&secret.0) {
            return Err(SecretError {
                name: secret.0.clone(),
                message: "accès refusé".into(),
            });
        }
        Ok(())
    }
}

#[cfg(test)]
impl SecretStore for MemoryStore {
    fn get(&self, secret: &SecretRef) -> Result<Option<String>, SecretError> {
        self.check(secret)?;
        Ok(self.entries.borrow().get(&secret.0).cloned())
    }

    fn set(&self, secret: &SecretRef, value: &str) -> Result<(), SecretError> {
        self.check(secret)?;
        self.entries
            .borrow_mut()
            .insert(secret.0.clone(), value.into());
        Ok(())
    }

    fn delete(&self, secret: &SecretRef) -> Result<(), SecretError> {
        self.check(secret)?;
        self.entries.borrow_mut().remove(&secret.0);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Uses the real credential store: run with `cargo test -- --ignored`.
    #[test]
    #[ignore = "writes to the OS credential store"]
    fn keyring_round_trip() {
        let secret = SecretRef("lazy-opus-test:round-trip".into());
        let store = KeyringStore;
        store.set(&secret, "s3cr3t").unwrap();
        assert_eq!(store.get(&secret).unwrap().as_deref(), Some("s3cr3t"));
        store.delete(&secret).unwrap();
        assert_eq!(store.get(&secret).unwrap(), None);
        store.delete(&secret).unwrap();
    }

    #[test]
    fn memory_store_behaves_like_the_keyring() {
        let secret = SecretRef("a".into());
        let store = MemoryStore::default();
        assert_eq!(store.get(&secret).unwrap(), None);
        store.set(&secret, "v").unwrap();
        assert_eq!(store.get(&secret).unwrap().as_deref(), Some("v"));
        store.delete(&secret).unwrap();
        store.delete(&secret).unwrap();
        assert_eq!(store.get(&secret).unwrap(), None);
    }
}
