//! # Crypto Interface
//!
//! aex is a network framework, not a cryptography library. This module only
//! defines the **interface** that a network application may implement to
//! provide P2P payload encryption. aex itself contains no concrete cipher,
//! key-exchange algorithm, signature scheme, or default implementation.
//!
//! ## Contract
//!
//! `SessionCrypto` is intentionally small: aex only needs to know whether a
//! session exists for a peer and how to encrypt/decrypt opaque bytes. The
//! implementation owns:
//!
//! - the key-exchange / handshake protocol,
//! - session storage, expiry and rotation,
//! - nonce generation and replay protection,
//! - zeroization and constant-time handling,
//! - the suite identifier used for negotiation.
//!
//! ## Peer identity
//!
//! `peer` is an opaque application-defined identifier. A common choice is the
//! peer's wallet/account address bytes, but aex does not interpret it.
//!
//! ## No default implementation
//!
//! There is deliberately no built-in X25519/ChaCha20/ML-KEM implementation.
//! See `examples/session_crypto_x25519.rs` for a **dev-dependency only**
//! example, and the "P2P Encryption Interface" section of `README.md` /
//! `README.zh.md` for the integration guide. The example is not audited and is
//! not a production recommendation; production systems should implement and
//! audit their own (preferably hybrid post-quantum) scheme.
//!
//! ## Errors
//!
//! `encrypt` returning `Err` means the caller must not send the payload;
//! `decrypt` returning `Err` means the frame must be dropped or the connection
//! closed. aex does not attempt to recover a session from an authentication
//! failure.

use anyhow::Result;

/// Pluggable P2P payload encryption.
///
/// Implementations must be thread-safe and are expected to be shared as
/// `Arc<dyn SessionCrypto>`.
#[async_trait::async_trait]
pub trait SessionCrypto: Send + Sync {
    /// Stable identifier for this crypto suite, used for peer negotiation.
    ///
    /// The value space is application-defined. aex does not assign meanings.
    fn suite_id(&self) -> u16;

    /// Whether a usable session exists for `peer`.
    async fn has_session(&self, peer: &[u8]) -> bool;

    /// Encrypt `plaintext` for `peer`.
    ///
    /// The returned bytes must be self-contained (nonce/header included if the
    /// implementation needs them).
    async fn encrypt(&self, peer: &[u8], plaintext: &[u8]) -> Result<Vec<u8>>;

    /// Decrypt bytes previously produced by [`SessionCrypto::encrypt`] for
    /// `peer`. Authentication failures must return `Err`.
    async fn decrypt(&self, peer: &[u8], ciphertext: &[u8]) -> Result<Vec<u8>>;
}
