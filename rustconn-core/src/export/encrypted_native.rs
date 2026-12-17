//! Passphrase-encrypted `RustConn` native export (`.rcn` with passwords).
//!
//! A plain `.rcn` never holds a secret. When the user explicitly asks to
//! include passwords, the *whole* export is sealed instead: the native export
//! and the passwords go into one JSON payload, encrypted with AES-256-GCM under
//! a key derived from a passphrase the user types at export time (Argon2id).
//! The file on disk is a small JSON envelope that holds only the KDF settings,
//! the salt and the ciphertext, so nothing about the connections is readable
//! without the passphrase.
//!
//! The crypto primitives are the ones the portable credential file uses
//! ([`crate::secret::local_crypto`]); this module adds no new cryptography.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::hash::BuildHasher;
use std::io::Write;
use std::path::Path;

use secrecy::{ExposeSecret, SecretString};
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use zeroize::Zeroizing;

use super::ExportError;
use super::native::{NativeExport, NativeImportError};
use crate::models::Credentials;
use crate::secret::StoredCredentials;
use crate::secret::local_crypto::{
    PassphraseKdfParams, SETTINGS_SALT_LEN, derive_passphrase_key, open_with_key, seal_with_key,
};

/// Value of the envelope's `format` field.
pub const ENCRYPTED_EXPORT_FORMAT: &str = "rustconn-encrypted-export";

/// Current envelope version.
const ENVELOPE_VERSION: u32 = 1;

/// The only key-derivation function written so far.
const KDF_ARGON2ID: &str = "argon2id";

/// Additional authenticated data: binds the ciphertext to its role.
const AAD_EXPORT: &[u8] = b"rustconn-encrypted-export-v1";

/// Largest file this reader accepts (the payload is base64 inside JSON).
const MAX_FILE_BYTES: u64 = 256 * 1024 * 1024;

/// Errors reading an encrypted export.
#[derive(Debug, Clone, thiserror::Error)]
pub enum EncryptedExportError {
    /// The passphrase does not open the file (or the file was altered).
    #[error("Incorrect passphrase")]
    IncorrectPassphrase,
    /// The envelope or the decrypted payload is not in a known format.
    #[error("Not a valid encrypted export: {0}")]
    Malformed(String),
    /// The decrypted export could not be read.
    #[error(transparent)]
    Import(#[from] NativeImportError),
}

/// On-disk envelope. Holds no secret and nothing about the connections.
#[derive(Serialize, Deserialize)]
struct Envelope {
    format: String,
    version: u32,
    kdf: String,
    kdf_params: PassphraseKdfParams,
    kdf_salt: String,
    payload: String,
}

/// Plaintext sealed inside the envelope.
#[derive(Serialize, Deserialize)]
struct Payload {
    /// The native export, as a plain `.rcn` would hold it.
    export: serde_json::Value,
    /// Credentials keyed by connection UUID.
    #[serde(default)]
    credentials: BTreeMap<String, StoredCredentials>,
}

/// A decrypted export: the connections and the passwords that came with them.
pub struct DecryptedExport {
    /// The native export.
    pub export: NativeExport,
    /// Credentials keyed by the connection UUID they belong to.
    pub credentials: HashMap<Uuid, Credentials>,
}

/// An encrypted export read from disk, not yet decrypted.
pub struct EncryptedExportFile {
    envelope: Envelope,
}

impl EncryptedExportFile {
    /// Reads `path` and returns it when it is an encrypted export.
    ///
    /// Returns `Ok(None)` for any other file, including a plain `.rcn`, so the
    /// caller can fall back to its usual reader.
    ///
    /// # Errors
    /// Returns [`NativeImportError::FileRead`] if the file cannot be read.
    pub fn probe(path: &Path) -> Result<Option<Self>, NativeImportError> {
        let meta = fs::metadata(path)
            .map_err(|e| NativeImportError::FileRead(format!("{}: {e}", path.display())))?;
        if meta.len() > MAX_FILE_BYTES {
            return Ok(None);
        }
        let bytes = fs::read(path)
            .map_err(|e| NativeImportError::FileRead(format!("{}: {e}", path.display())))?;
        Ok(Self::from_bytes(&bytes))
    }

    /// Parses an encrypted export from bytes; `None` if it is not one.
    #[must_use]
    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        let envelope: Envelope = serde_json::from_slice(bytes).ok()?;
        (envelope.format == ENCRYPTED_EXPORT_FORMAT).then_some(Self { envelope })
    }

    /// Decrypts the export with `passphrase`.
    ///
    /// Slow on purpose (Argon2id): call it off the UI thread.
    ///
    /// # Errors
    /// Returns [`EncryptedExportError::IncorrectPassphrase`] when the passphrase
    /// does not authenticate the payload, and
    /// [`EncryptedExportError::Malformed`] for an unknown or damaged envelope.
    pub fn decrypt(
        &self,
        passphrase: &SecretString,
    ) -> Result<DecryptedExport, EncryptedExportError> {
        let env = &self.envelope;
        if env.version > ENVELOPE_VERSION {
            return Err(EncryptedExportError::Malformed(format!(
                "unsupported version {}",
                env.version
            )));
        }
        if env.kdf != KDF_ARGON2ID {
            return Err(EncryptedExportError::Malformed(format!(
                "unknown key derivation '{}'",
                env.kdf
            )));
        }
        check_kdf_cost(&env.kdf_params)?;
        let salt = data_encoding::BASE64
            .decode(env.kdf_salt.as_bytes())
            .map_err(|_| EncryptedExportError::Malformed("invalid salt".to_string()))?;
        let blob = data_encoding::BASE64
            .decode(env.payload.as_bytes())
            .map_err(|_| EncryptedExportError::Malformed("invalid payload".to_string()))?;
        let key = derive_passphrase_key(
            passphrase.expose_secret().as_bytes(),
            &salt,
            &env.kdf_params,
        )
        .map_err(EncryptedExportError::Malformed)?;
        let plaintext = open_with_key(&key, AAD_EXPORT, &blob)
            .map_err(|_| EncryptedExportError::IncorrectPassphrase)?;
        // The serde error is dropped on purpose: it would quote decrypted text,
        // which may contain a password.
        let payload: Payload = serde_json::from_slice(&plaintext).map_err(|_| {
            EncryptedExportError::Malformed("decrypted data is not in a known format".to_string())
        })?;
        let Payload {
            export,
            credentials,
        } = payload;
        let export = NativeExport::from_json(&export.to_string())?;
        let credentials = credentials
            .into_iter()
            .filter_map(|(id, stored)| {
                let id = Uuid::parse_str(&id).ok()?;
                Some((id, stored.into_credentials()))
            })
            .collect();
        Ok(DecryptedExport {
            export,
            credentials,
        })
    }
}

/// Refuses KDF costs no export written by `RustConn` would use, so a crafted
/// file cannot make the import spend minutes and gigabytes in Argon2.
fn check_kdf_cost(p: &PassphraseKdfParams) -> Result<(), EncryptedExportError> {
    const MAX_M_COST: u32 = 256 * 1024;
    const MAX_T_COST: u32 = 12;
    const MAX_P_COST: u32 = 16;
    if p.m_cost == 0 || p.t_cost == 0 || p.p_cost == 0 {
        return Err(EncryptedExportError::Malformed(
            "zero key-derivation cost".to_string(),
        ));
    }
    if p.m_cost > MAX_M_COST || p.t_cost > MAX_T_COST || p.p_cost > MAX_P_COST {
        return Err(EncryptedExportError::Malformed(
            "implausible key-derivation cost".to_string(),
        ));
    }
    Ok(())
}

/// Seals `export` and `credentials` under `passphrase` and returns the file
/// contents.
///
/// Slow on purpose (Argon2id): call it off the UI thread.
///
/// # Errors
/// Returns [`ExportError::Serialization`] if sealing fails. No secret value
/// appears in the error.
pub fn seal_encrypted_export<S: BuildHasher>(
    export: &NativeExport,
    credentials: &HashMap<Uuid, Credentials, S>,
    passphrase: &SecretString,
) -> Result<String, ExportError> {
    seal_with_params(
        export,
        credentials,
        passphrase,
        PassphraseKdfParams::default(),
    )
}

fn seal_with_params<S: BuildHasher>(
    export: &NativeExport,
    credentials: &HashMap<Uuid, Credentials, S>,
    passphrase: &SecretString,
    kdf_params: PassphraseKdfParams,
) -> Result<String, ExportError> {
    let payload = Payload {
        export: serde_json::to_value(export)
            .map_err(|e| ExportError::Serialization(e.to_string()))?,
        credentials: credentials
            .iter()
            .map(|(id, c)| (id.to_string(), StoredCredentials::from_credentials(c)))
            .collect(),
    };
    // Plaintext passwords live only in this wiped-on-drop buffer.
    let plaintext = Zeroizing::new(
        serde_json::to_vec(&payload)
            .map_err(|_| ExportError::Serialization("cannot serialize the export".to_string()))?,
    );
    drop(payload);

    let salt = random_salt().map_err(ExportError::Serialization)?;
    let key = derive_passphrase_key(passphrase.expose_secret().as_bytes(), &salt, &kdf_params)
        .map_err(ExportError::Serialization)?;
    let blob = seal_with_key(&key, AAD_EXPORT, &plaintext).map_err(ExportError::Serialization)?;

    let envelope = Envelope {
        format: ENCRYPTED_EXPORT_FORMAT.to_string(),
        version: ENVELOPE_VERSION,
        kdf: KDF_ARGON2ID.to_string(),
        kdf_params,
        kdf_salt: data_encoding::BASE64.encode(&salt),
        payload: data_encoding::BASE64.encode(&blob),
    };
    serde_json::to_string_pretty(&envelope).map_err(|e| ExportError::Serialization(e.to_string()))
}

/// A fresh random salt, generated as a whole value: there is no fixed buffer
/// that a reader (or a static analyser) could take for a constant salt.
fn random_salt() -> Result<[u8; SETTINGS_SALT_LEN], String> {
    use ring::rand::{SystemRandom, generate};
    generate::<[u8; SETTINGS_SALT_LEN]>(&SystemRandom::new())
        .map(ring::rand::Random::expose)
        .map_err(|_| "Failed to generate random bytes".to_string())
}

/// Writes an encrypted export to `path`, readable only by the owner on Unix.
///
/// # Errors
/// Returns an error if sealing or writing fails.
pub fn write_encrypted_export<S: BuildHasher>(
    path: &Path,
    export: &NativeExport,
    credentials: &HashMap<Uuid, Credentials, S>,
    passphrase: &SecretString,
) -> Result<(), ExportError> {
    let contents = seal_encrypted_export(export, credentials, passphrase)?;
    write_private(path, contents.as_bytes())
}

fn write_private(path: &Path, bytes: &[u8]) -> Result<(), ExportError> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path).map_err(|e| {
        ExportError::WriteError(format!("Failed to create {}: {e}", path.display()))
    })?;
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{Connection, ProtocolConfig, SshConfig};

    fn fast() -> PassphraseKdfParams {
        PassphraseKdfParams {
            m_cost: 8,
            t_cost: 1,
            p_cost: 1,
        }
    }

    fn sample() -> (NativeExport, HashMap<Uuid, Credentials>) {
        let conn = Connection::new(
            "db".to_string(),
            "db.example.test".to_string(),
            22,
            ProtocolConfig::Ssh(SshConfig::default()),
        );
        let mut creds = HashMap::new();
        creds.insert(
            conn.id,
            Credentials {
                username: Some("alice".to_string()),
                password: Some(SecretString::from("s3cret".to_string())),
                domain: None,
            },
        );
        let mut export = NativeExport::new();
        export.connections.push(conn);
        (export, creds)
    }

    #[test]
    fn round_trip_restores_connections_and_passwords() {
        let (export, creds) = sample();
        let pass = SecretString::from("correct horse".to_string());
        let sealed = seal_with_params(&export, &creds, &pass, fast()).unwrap();
        assert!(!sealed.contains("db.example.test"));
        assert!(!sealed.contains("s3cret"));

        let file = EncryptedExportFile::from_bytes(sealed.as_bytes()).unwrap();
        let out = file.decrypt(&pass).unwrap();
        assert_eq!(out.export.connections.len(), 1);
        let id = out.export.connections[0].id;
        let c = &out.credentials[&id];
        assert_eq!(c.username.as_deref(), Some("alice"));
        assert_eq!(c.expose_password(), Some("s3cret"));
    }

    #[test]
    fn a_wrong_passphrase_is_reported_as_such() {
        let (export, creds) = sample();
        let sealed = seal_with_params(
            &export,
            &creds,
            &SecretString::from("right".to_string()),
            fast(),
        )
        .unwrap();
        let file = EncryptedExportFile::from_bytes(sealed.as_bytes()).unwrap();
        assert!(matches!(
            file.decrypt(&SecretString::from("wrong".to_string())),
            Err(EncryptedExportError::IncorrectPassphrase)
        ));
    }

    #[test]
    fn a_plain_rcn_is_not_taken_for_an_encrypted_one() {
        let (export, _) = sample();
        let plain = export.to_json().unwrap();
        assert!(EncryptedExportFile::from_bytes(plain.as_bytes()).is_none());
    }

    #[test]
    fn an_implausible_kdf_cost_is_refused_before_deriving() {
        let (export, creds) = sample();
        let pass = SecretString::from("p".to_string());
        let sealed = seal_with_params(&export, &creds, &pass, fast()).unwrap();
        let mut env: Envelope = serde_json::from_str(&sealed).unwrap();
        env.kdf_params.m_cost = u32::MAX;
        let file = EncryptedExportFile { envelope: env };
        assert!(matches!(
            file.decrypt(&pass),
            Err(EncryptedExportError::Malformed(_))
        ));
    }
}
