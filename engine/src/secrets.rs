//! Encrypted-at-rest credential store for the engine's own data directory.
//!
//! A random 256-bit key lives in `<data_dir>/secrets.key` (0600); the entries
//! live XChaCha20Poly1305-encrypted in `<data_dir>/secrets.enc` (0600, atomic
//! rename on every write). Nothing is exposed through the RPC surface: the
//! engine only hands values to `mailx-core`.

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{Key, XChaCha20Poly1305, XNonce};
use mailx_core::secrets::{SecretStore, SecretStoreError, SecretValue};
use zeroize::Zeroizing;

const KEY_FILE_NAME: &str = "secrets.key";
const VAULT_FILE_NAME: &str = "secrets.enc";
const NONCE_LEN: usize = 24;

pub struct FileSecretStore {
    key: Zeroizing<[u8; 32]>,
    vault_path: PathBuf,
    lock: Mutex<()>,
}

impl FileSecretStore {
    pub fn open(data_dir: &Path) -> Result<Self, SecretStoreError> {
        fs::create_dir_all(data_dir).map_err(|_| SecretStoreError::Unavailable)?;
        let key = load_or_create_key(&data_dir.join(KEY_FILE_NAME))?;
        let store = Self {
            key: Zeroizing::new(key),
            vault_path: data_dir.join(VAULT_FILE_NAME),
            lock: Mutex::new(()),
        };
        // Fail closed on an unreadable/corrupted vault instead of later
        // pretending every credential is simply absent.
        store.entries_locked()?;
        Ok(store)
    }

    fn cipher(&self) -> XChaCha20Poly1305 {
        XChaCha20Poly1305::new(Key::from_slice(&*self.key))
    }

    fn entries_locked(&self) -> Result<BTreeMap<String, String>, SecretStoreError> {
        match fs::read(&self.vault_path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(BTreeMap::new()),
            Err(_) => Err(SecretStoreError::Unavailable),
            Ok(raw) => {
                if raw.len() < NONCE_LEN + 16 {
                    return Err(SecretStoreError::Failed);
                }
                let (nonce, ciphertext) = raw.split_at(NONCE_LEN);
                let plaintext = self
                    .cipher()
                    .decrypt(
                        XNonce::from_slice(nonce),
                        Payload {
                            msg: ciphertext,
                            aad: b"mailx-engine-secrets-v1",
                        },
                    )
                    .map_err(|_| SecretStoreError::Failed)?;
                serde_json::from_slice(&plaintext).map_err(|_| SecretStoreError::Failed)
            }
        }
    }

    fn write_locked(&self, entries: &BTreeMap<String, String>) -> Result<(), SecretStoreError> {
        let plaintext =
            Zeroizing::new(serde_json::to_vec(entries).map_err(|_| SecretStoreError::Failed)?);
        let mut nonce = [0_u8; NONCE_LEN];
        getrandom::fill(&mut nonce).map_err(|_| SecretStoreError::Failed)?;
        let ciphertext = self
            .cipher()
            .encrypt(
                XNonce::from_slice(&nonce),
                Payload {
                    msg: plaintext.as_slice(),
                    aad: b"mailx-engine-secrets-v1",
                },
            )
            .map_err(|_| SecretStoreError::Failed)?;
        let mut raw = Vec::with_capacity(NONCE_LEN + ciphertext.len());
        raw.extend_from_slice(&nonce);
        raw.extend_from_slice(&ciphertext);
        write_private_atomic(&self.vault_path, &raw).map_err(|_| SecretStoreError::Unavailable)
    }
}

impl SecretStore for FileSecretStore {
    fn get(&self, key: &str) -> Result<Option<SecretValue>, SecretStoreError> {
        let _guard = self.lock.lock().map_err(|_| SecretStoreError::Failed)?;
        Ok(self
            .entries_locked()?
            .get(key)
            .map(|value| SecretValue::new(value.clone())))
    }

    fn set(&self, key: &str, value: &SecretValue) -> Result<(), SecretStoreError> {
        let _guard = self.lock.lock().map_err(|_| SecretStoreError::Failed)?;
        let mut entries = self.entries_locked()?;
        entries.insert(key.to_owned(), value.expose_secret().to_owned());
        self.write_locked(&entries)
    }

    fn delete(&self, key: &str) -> Result<(), SecretStoreError> {
        let _guard = self.lock.lock().map_err(|_| SecretStoreError::Failed)?;
        let mut entries = self.entries_locked()?;
        if entries.remove(key).is_some() {
            self.write_locked(&entries)?;
        }
        Ok(())
    }
}

fn load_or_create_key(path: &Path) -> Result<[u8; 32], SecretStoreError> {
    match fs::read_to_string(path) {
        Ok(text) => {
            let bytes = hex::decode(text.trim()).map_err(|_| SecretStoreError::Failed)?;
            let array: [u8; 32] = bytes
                .as_slice()
                .try_into()
                .map_err(|_| SecretStoreError::Failed)?;
            Ok(array)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let mut key = [0_u8; 32];
            getrandom::fill(&mut key).map_err(|_| SecretStoreError::Failed)?;
            let mut options = fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt as _;
                options.mode(0o600);
            }
            match options.open(path) {
                Ok(mut file) => {
                    file.write_all(hex::encode(key).as_bytes())
                        .map_err(|_| SecretStoreError::Unavailable)?;
                    file.sync_all().map_err(|_| SecretStoreError::Unavailable)?;
                    Ok(key)
                }
                // Another open won the race; read its key.
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                    let text =
                        fs::read_to_string(path).map_err(|_| SecretStoreError::Unavailable)?;
                    let bytes = hex::decode(text.trim()).map_err(|_| SecretStoreError::Failed)?;
                    bytes
                        .as_slice()
                        .try_into()
                        .map_err(|_| SecretStoreError::Failed)
                }
                Err(_) => Err(SecretStoreError::Unavailable),
            }
        }
        Err(_) => Err(SecretStoreError::Unavailable),
    }
}

fn write_private_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let tmp = path.with_extension(format!("tmp-{}", uuid::Uuid::new_v4().simple()));
    let result = (|| {
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        let mut file = options.open(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_roundtrip_encrypt_delete() {
        let dir = tempfile::tempdir().unwrap();
        let store = FileSecretStore::open(dir.path()).unwrap();
        assert!(store.get("imap/password").unwrap().is_none());
        store
            .set("imap/password", &SecretValue::new("s3cret".into()))
            .unwrap();
        assert_eq!(
            store.get("imap/password").unwrap().unwrap().expose_secret(),
            "s3cret"
        );
        let raw = fs::read(dir.path().join(VAULT_FILE_NAME)).unwrap();
        assert!(!raw.windows(6).any(|w| w == b"s3cret"));
        // A fresh handle reads the same persisted credentials.
        let reopened = FileSecretStore::open(dir.path()).unwrap();
        assert_eq!(
            reopened
                .get("imap/password")
                .unwrap()
                .unwrap()
                .expose_secret(),
            "s3cret"
        );
        reopened.delete("imap/password").unwrap();
        assert!(reopened.get("imap/password").unwrap().is_none());
    }

    #[cfg(unix)]
    #[test]
    fn key_and_vault_are_private() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let store = FileSecretStore::open(dir.path()).unwrap();
        store.set("k", &SecretValue::new("v".into())).unwrap();
        for name in [KEY_FILE_NAME, VAULT_FILE_NAME] {
            let mode = fs::metadata(dir.path().join(name))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600, "{name}");
        }
    }
}
