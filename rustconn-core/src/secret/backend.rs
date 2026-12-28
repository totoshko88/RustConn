//! Secret backend trait definition
//!
//! This module defines the `SecretBackend` trait that all secret storage
//! implementations must implement.

use async_trait::async_trait;

use crate::error::SecretResult;
use crate::models::Credentials;

/// Fine-grained availability state of a secret backend.
///
/// Distinguishes a missing client (binary/library absent) from a present
/// client whose backing service does not respond, so the UI can surface an
/// accurate, actionable signal instead of a single boolean.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BackendAvailability {
    /// The backend is present and its service answers.
    Available,
    /// The client (binary or library) needed to reach the backend is absent.
    ClientMissing,
    /// The client is present but the backing service does not respond.
    ServiceUnavailable,
}

/// Identity of the connection whose credentials are being looked up.
///
/// Issue #353: a root-search backend should be able to match a vault entry
/// titled by the connection's human-readable **name** or **host**, not only by
/// the opaque `rustconn/{name}` lookup key or the connection UUID. This struct
/// carries those extra aliases alongside the primary `key` so a root-search
/// backend can widen its whole-vault fallback to them.
///
/// A scoped (non root-search) backend ignores `name`/`host` entirely: the
/// default [`SecretBackend::retrieve_identity`] delegates to
/// [`SecretBackend::retrieve`] with just `key`, so behaviour is unchanged for
/// every backend that does not opt in.
#[derive(Debug, Clone, Copy)]
pub struct LookupIdentity<'a> {
    /// The primary lookup key (the `rustconn/{name}` key or the bare UUID).
    pub key: &'a str,
    /// The connection's human-readable display name, when non-empty.
    pub name: Option<&'a str>,
    /// The connection's host, when non-empty.
    pub host: Option<&'a str>,
}

impl<'a> LookupIdentity<'a> {
    /// The bare alias candidates a root-search match may use, in priority
    /// order, skipping any that are absent.
    ///
    /// **Host before name:** a host/IP is a more specific identifier than a
    /// hand-entered display name, so when a vault holds entries titled both
    /// ways the host-titled one is the safer match. (The UUID/key is tried
    /// ahead of both by the caller for back-compat.)
    ///
    /// **Slash-leaf (issue #353):** a connection name such as
    /// `AME/DE/11/hanfile03` is a path the user organises by, but the vault
    /// entry is almost always titled by the bare leaf (`hanfile03`). For each
    /// alias that contains a `/`, the leaf after the last `/` is appended as an
    /// extra candidate, right after the full alias so the exact full-title
    /// match still wins first. This mirrors the KeePass path, whose
    /// `root_match_entry_path_multi` already extracts `candidate.rsplit('/')`
    /// as its basename; without it the two backends diverge and a slash-named
    /// connection resolves on KeePass but silently misses on Bitwarden.
    #[must_use]
    pub fn aliases(&self) -> Vec<&'a str> {
        let mut out: Vec<&'a str> = Vec::new();
        for alias in [self.host, self.name].into_iter().flatten() {
            out.push(alias);
            // Append the leaf of a slash-separated path, when it is a distinct,
            // non-empty tail (`a/b` -> `b`; `a/` -> nothing; `plain` -> nothing).
            if let Some(leaf) = alias.rsplit('/').next()
                && leaf != alias
                && !leaf.is_empty()
            {
                out.push(leaf);
            }
        }
        out
    }
}

/// Appends `cand` to `out` when it is non-blank (after trimming) and not yet
/// present under case-insensitive comparison. Shared by the root-search
/// candidate lists of the CLI-based backends (issue #353).
pub(crate) fn push_candidate<'c>(out: &mut Vec<&'c str>, cand: &'c str) {
    let cand = cand.trim();
    if !cand.is_empty() && !out.iter().any(|c| c.eq_ignore_ascii_case(cand)) {
        out.push(cand);
    }
}

/// Root-search candidate titles in priority order: `first` (the connection id
/// or key, for back-compat), then `aliases`. Blanks are dropped and duplicates
/// removed case-insensitively; empty `aliases` yields just `[first]`.
#[must_use]
pub(crate) fn dedup_candidates<'c>(first: &'c str, aliases: &[&'c str]) -> Vec<&'c str> {
    let mut out: Vec<&str> = Vec::with_capacity(1 + aliases.len());
    for cand in std::iter::once(first).chain(aliases.iter().copied()) {
        push_candidate(&mut out, cand);
    }
    out
}

/// Case-insensitive, whitespace-trimmed exact-token equality used by the
/// root-search fallback to decide whether a vault entry's title matches a
/// candidate (the UUID, the connection name, or the host).
///
/// Issue #353 deliberately uses **exact** (not substring) matching: a substring
/// match on a bare hostname like `db` would wrongly select an unrelated
/// `database-prod` entry and hand its credentials to the wrong connection. Only
/// a full-title match counts; case and surrounding whitespace are ignored
/// because vault titles are entered by hand.
#[must_use]
pub(crate) fn root_alias_eq(entry_title: &str, candidate: &str) -> bool {
    entry_title.trim().eq_ignore_ascii_case(candidate.trim())
}

/// Abstraction over secret storage backends
///
/// This trait defines the interface for storing, retrieving, and deleting
/// credentials from various secret storage backends like `KeePassXC` or libsecret.
#[async_trait]
pub trait SecretBackend: Send + Sync {
    /// Store credentials for a connection
    ///
    /// # Arguments
    /// * `connection_id` - Unique identifier for the connection
    /// * `credentials` - The credentials to store
    ///
    /// # Errors
    /// Returns `SecretError` if the storage operation fails
    async fn store(&self, connection_id: &str, credentials: &Credentials) -> SecretResult<()>;

    /// Retrieve credentials for a connection
    ///
    /// # Arguments
    /// * `connection_id` - Unique identifier for the connection
    ///
    /// # Returns
    /// `Some(Credentials)` if found, `None` if not found
    ///
    /// # Errors
    /// Returns `SecretError` if the retrieval operation fails
    async fn retrieve(&self, connection_id: &str) -> SecretResult<Option<Credentials>>;

    /// Retrieve credentials given the connection's full identity (key + name +
    /// host aliases).
    ///
    /// Issue #353: a root-search backend overrides this to also match a vault
    /// entry titled by the connection's name or host. The default delegates to
    /// [`Self::retrieve`] with the primary key alone, so a scoped backend — or
    /// any backend that has not opted in — behaves exactly as before and the
    /// aliases are ignored.
    ///
    /// # Errors
    /// Returns `SecretError` if the retrieval operation fails.
    async fn retrieve_identity(
        &self,
        identity: LookupIdentity<'_>,
    ) -> SecretResult<Option<Credentials>> {
        self.retrieve(identity.key).await
    }

    /// Whether a password is saved under `connection_id`, found without
    /// reading it.
    ///
    /// It is for showing whether a password is saved, so it must never unlock
    /// anything or ask the user: a backend that can only tell by reading the
    /// secret, or by unlocking a vault, answers `Ok(None)` ("cannot tell
    /// without reading"), which is the default.
    ///
    /// # Errors
    /// Returns `SecretError` if the backend could not be asked.
    async fn has_password(&self, connection_id: &str) -> SecretResult<Option<bool>> {
        let _ = connection_id;
        Ok(None)
    }

    /// Delete credentials for a connection
    ///
    /// # Arguments
    /// * `connection_id` - Unique identifier for the connection
    ///
    /// # Errors
    /// Returns `SecretError` if the deletion operation fails
    async fn delete(&self, connection_id: &str) -> SecretResult<()>;

    /// Check if the backend is available and operational
    ///
    /// # Returns
    /// `true` if the backend is available, `false` otherwise
    async fn is_available(&self) -> bool;

    /// Reports fine-grained backend availability.
    ///
    /// The default implementation derives from [`Self::is_available`], mapping
    /// `true` to [`BackendAvailability::Available`] and `false` to
    /// [`BackendAvailability::ClientMissing`]. Backends that can distinguish a
    /// present-but-unresponsive service should override this to return
    /// [`BackendAvailability::ServiceUnavailable`].
    async fn availability(&self) -> BackendAvailability {
        if self.is_available().await {
            BackendAvailability::Available
        } else {
            BackendAvailability::ClientMissing
        }
    }

    /// Returns the backend identifier
    ///
    /// # Returns
    /// A static string identifying this backend (e.g., "keepassxc", "libsecret")
    fn backend_id(&self) -> &'static str;

    /// Returns a human-readable name for this backend
    ///
    /// # Returns
    /// A static string with the display name (e.g., "`KeePassXC`", "GNOME Keyring")
    fn display_name(&self) -> &'static str;

    /// Whether this backend is in read-only mode.
    ///
    /// A read-only backend refuses every mutating operation ([`Self::store`],
    /// [`Self::delete`]) with [`SecretError::ReadOnly`](crate::error::SecretError::ReadOnly) and never touches the
    /// vault. Reads ([`Self::retrieve`]) are unaffected. The default is `false`
    /// — writes are allowed — so a backend that cannot be put in read-only mode
    /// (or has not been) keeps its historical behaviour.
    ///
    /// Backends model the flag however they construct themselves (typically a
    /// `bool` field set by a `with_read_only` builder); enforcement is uniform
    /// through [`Self::ensure_writable`].
    fn is_read_only(&self) -> bool {
        false
    }

    /// Returns `Ok(())` when a write may proceed, or
    /// [`SecretError::ReadOnly`](crate::error::SecretError::ReadOnly) naming this backend when it is read-only.
    ///
    /// Call this at the top of [`Self::store`] and [`Self::delete`] before any
    /// side effect, so a read-only vault is left completely untouched. Provided
    /// so every backend enforces read-only identically and the error message is
    /// consistent.
    ///
    /// # Errors
    /// Returns [`SecretError::ReadOnly`](crate::error::SecretError::ReadOnly) when [`Self::is_read_only`] is `true`.
    fn ensure_writable(&self) -> SecretResult<()> {
        if self.is_read_only() {
            Err(crate::error::SecretError::ReadOnly(
                self.display_name().to_string(),
            ))
        } else {
            Ok(())
        }
    }

    /// Whether this backend widens credential lookups to the entire vault/store
    /// root instead of only the hardcoded `RustConn` scope.
    ///
    /// By default (`false`) a backend looks for entries only under its
    /// `RustConn` folder / vault / group — the historical behaviour. When
    /// `true`, [`Self::retrieve`] searches from the vault root so credentials
    /// that live outside the `RustConn` subtree (e.g. entries the user created
    /// by hand, or imported from another tool) are found as well.
    ///
    /// This widens **reads only**. Writes continue to target the `RustConn`
    /// scope so that newly stored entries land in one predictable place and the
    /// root-prefix handling that issue #327 fixed is never exercised by a
    /// root-search read.
    fn searches_from_root(&self) -> bool {
        false
    }

    /// Whether this backend can list the login entries of its vault
    /// ([`Self::list_login_entries`]): the external vaults can, the stores
    /// `RustConn` keeps for itself cannot.
    fn lists_entries(&self) -> bool {
        false
    }

    /// The login entries of the vault, sorted by title, without passwords.
    ///
    /// # Errors
    /// [`SecretError::BackendUnavailable`](crate::error::SecretError::BackendUnavailable) when the backend does not list
    /// entries ([`Self::lists_entries`]); otherwise when the vault is locked or
    /// cannot be read.
    async fn list_login_entries(&self) -> SecretResult<Vec<super::VaultEntrySummary>> {
        Err(crate::error::SecretError::BackendUnavailable(format!(
            "{} does not list its entries",
            self.display_name()
        )))
    }

    /// The username and URL of `entry`, for filling a new connection in.
    ///
    /// The default returns what the listing carried; a backend whose listing
    /// leaves them out reads them here. Never reads the password.
    ///
    /// # Errors
    /// When the entry cannot be read.
    async fn entry_details(
        &self,
        entry: &super::VaultEntrySummary,
    ) -> SecretResult<super::EntryDetails> {
        Ok(entry.details())
    }

    /// The credentials of the entry `id` (from [`Self::list_login_entries`]);
    /// `None` when it no longer exists.
    ///
    /// # Errors
    /// [`SecretError::BackendUnavailable`](crate::error::SecretError::BackendUnavailable) when the backend does not list
    /// entries; otherwise when the vault is locked or cannot be read.
    async fn retrieve_entry(&self, id: &str) -> SecretResult<Option<Credentials>> {
        let _ = id;
        Err(crate::error::SecretError::BackendUnavailable(format!(
            "{} does not list its entries",
            self.display_name()
        )))
    }
}

#[cfg(test)]
mod capability_tests {
    use super::*;
    use crate::error::SecretError;
    use crate::models::Credentials;

    /// A minimal backend whose read-only / root-search state is set at
    /// construction, used to exercise the trait-provided enforcement in
    /// isolation from any real vault.
    struct FakeBackend {
        read_only: bool,
        root_search: bool,
    }

    #[async_trait]
    impl SecretBackend for FakeBackend {
        async fn store(&self, _id: &str, _creds: &Credentials) -> SecretResult<()> {
            self.ensure_writable()?;
            Ok(())
        }

        async fn retrieve(&self, _id: &str) -> SecretResult<Option<Credentials>> {
            Ok(None)
        }

        async fn delete(&self, _id: &str) -> SecretResult<()> {
            self.ensure_writable()?;
            Ok(())
        }

        async fn is_available(&self) -> bool {
            true
        }

        fn backend_id(&self) -> &'static str {
            "fake"
        }

        fn display_name(&self) -> &'static str {
            "Fake Backend"
        }

        fn is_read_only(&self) -> bool {
            self.read_only
        }

        fn searches_from_root(&self) -> bool {
            self.root_search
        }
    }

    #[test]
    fn defaults_are_writable_and_scoped() {
        // A backend that does not override the capability methods must behave
        // exactly as before: writable, scoped to the RustConn subtree.
        struct Bare;
        #[async_trait]
        impl SecretBackend for Bare {
            async fn store(&self, _id: &str, _c: &Credentials) -> SecretResult<()> {
                Ok(())
            }
            async fn retrieve(&self, _id: &str) -> SecretResult<Option<Credentials>> {
                Ok(None)
            }
            async fn delete(&self, _id: &str) -> SecretResult<()> {
                Ok(())
            }
            async fn is_available(&self) -> bool {
                true
            }
            fn backend_id(&self) -> &'static str {
                "bare"
            }
            fn display_name(&self) -> &'static str {
                "Bare"
            }
        }
        let b = Bare;
        assert!(!b.is_read_only());
        assert!(!b.searches_from_root());
        assert!(b.ensure_writable().is_ok());
    }

    #[tokio::test]
    async fn a_backend_that_cannot_tell_without_reading_says_so() {
        let backend = FakeBackend {
            read_only: false,
            root_search: false,
        };
        assert_eq!(backend.has_password("key").await.unwrap(), None);
    }

    #[tokio::test]
    async fn read_only_refuses_store_and_delete_without_touching_vault() {
        let b = FakeBackend {
            read_only: true,
            root_search: false,
        };
        let creds = Credentials::default();

        let store_err = b.store("conn-1", &creds).await.unwrap_err();
        let delete_err = b.delete("conn-1").await.unwrap_err();

        // Both must be the dedicated ReadOnly variant naming the backend, not a
        // generic StoreFailed/DeleteFailed that looks like the write was tried.
        match store_err {
            SecretError::ReadOnly(name) => assert_eq!(name, "Fake Backend"),
            other => panic!("expected ReadOnly, got {other:?}"),
        }
        match delete_err {
            SecretError::ReadOnly(name) => assert_eq!(name, "Fake Backend"),
            other => panic!("expected ReadOnly, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn writable_backend_allows_store_and_delete() {
        let b = FakeBackend {
            read_only: false,
            root_search: true,
        };
        let creds = Credentials::default();
        assert!(b.store("conn-1", &creds).await.is_ok());
        assert!(b.delete("conn-1").await.is_ok());
        assert!(b.searches_from_root());
    }

    /// Issue #353: a slash-separated connection name/host (`AME/DE/11/hanfile03`)
    /// yields the bare leaf (`hanfile03`) as an extra candidate, immediately
    /// after the full alias so an exact full-title match still wins first. This
    /// is what let Bitwarden diverge from KeePass — KeePass already extracted
    /// the basename, Bitwarden only ever had the full path.
    #[test]
    fn aliases_append_the_leaf_of_a_slash_path() {
        let id = LookupIdentity {
            key: "rustconn/whatever",
            name: Some("AME/DE/11/hanfile03"),
            host: Some("10.0.0.1"),
        };
        // Host first (no slash -> no leaf), then the slash name followed by its
        // leaf. Order matters: the full path precedes the leaf so a vault entry
        // titled by the full path is matched before one titled by the leaf.
        assert_eq!(
            id.aliases(),
            vec!["10.0.0.1", "AME/DE/11/hanfile03", "hanfile03"]
        );
    }

    /// Edge cases: a plain alias adds no leaf, a trailing slash adds no empty
    /// leaf, and an absent field contributes nothing.
    #[test]
    fn aliases_leaf_edges_are_safe() {
        // Plain name, no host: just the name, no spurious leaf.
        let plain = LookupIdentity {
            key: "k",
            name: Some("hanfile03"),
            host: None,
        };
        assert_eq!(plain.aliases(), vec!["hanfile03"]);

        // Trailing slash: leaf is empty and must be dropped, never pushed blank.
        let trailing = LookupIdentity {
            key: "k",
            name: Some("group/"),
            host: None,
        };
        assert_eq!(trailing.aliases(), vec!["group/"]);

        // No aliases at all.
        let bare = LookupIdentity {
            key: "k",
            name: None,
            host: None,
        };
        assert!(bare.aliases().is_empty());
    }

    #[test]
    fn dedup_candidates_trims_drops_blanks_and_dedups_case_insensitively() {
        let got = dedup_candidates(" id-1 ", &["Host", "", "  ", "host", "ID-1", "name"]);
        assert_eq!(got, vec!["id-1", "Host", "name"]);
        assert_eq!(dedup_candidates("only", &[]), vec!["only"]);
    }
}
