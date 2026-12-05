//! Dev-only example: X25519 + XChaCha20-Poly1305 provider for the
//! `aex::crypto::SessionCrypto` interface.
//!
//! aex ships no encryption implementation. This file demonstrates how an
//! upper-layer application can implement the interface and inject it:
//!
//! ```ignore
//! let crypto: Arc<dyn SessionCrypto> = Arc::new(X25519SessionCrypto::new());
//! let gctx = Arc::new(GlobalContext::new(addr, Some(crypto)));
//! ```
//!
//! The algorithm crates are dev-dependencies only. This example is not
//! audited and is not a production recommendation.

use std::collections::HashMap;
use std::sync::Mutex;

use aex::crypto::SessionCrypto;
use anyhow::{anyhow, Result};
use chacha20poly1305::{
    XChaCha20Poly1305, XNonce,
    aead::{Aead, KeyInit},
};
use x25519_dalek::{EphemeralSecret, PublicKey};

struct Session {
    key: [u8; 32],
}

#[derive(Default)]
struct Inner {
    pending: HashMap<Vec<u8>, EphemeralSecret>,
    sessions: HashMap<Vec<u8>, Session>,
}

/// Minimal in-memory session store. The application owns this state; aex only
/// sees the `SessionCrypto` interface.
pub struct X25519SessionCrypto {
    inner: Mutex<Inner>,
}

impl X25519SessionCrypto {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(Inner::default()),
        }
    }

    fn random_id() -> Vec<u8> {
        let mut id = [0u8; 16];
        getrandom::fill(&mut id).expect("OS RNG");
        id.to_vec()
    }

    /// Initiator: return `(handshake_id, public_key_bytes)`.
    pub fn begin(&self) -> (Vec<u8>, Vec<u8>) {
        let secret = EphemeralSecret::random();
        let public = PublicKey::from(&secret);
        let id = Self::random_id();
        self.inner
            .lock()
            .expect("session store lock")
            .pending
            .insert(id.clone(), secret);
        (id, public.to_bytes().to_vec())
    }

    /// Responder: consume the initiator public key, return the responder
    /// public key bytes, and install the session under `peer`.
    pub fn accept(&self, peer: &[u8], remote: &[u8]) -> Result<Vec<u8>> {
        let remote = parse_public(remote)?;
        let secret = EphemeralSecret::random();
        let public = PublicKey::from(&secret);
        let shared = secret.diffie_hellman(&remote);
        self.inner
            .lock()
            .expect("session store lock")
            .sessions
            .insert(peer.to_vec(), Session { key: *shared.as_bytes() });
        Ok(public.to_bytes().to_vec())
    }

    /// Initiator: finish using the responder public key.
    pub fn finish(&self, peer: &[u8], handshake_id: &[u8], remote: &[u8]) -> Result<()> {
        let remote = parse_public(remote)?;
        let secret = self
            .inner
            .lock()
            .expect("session store lock")
            .pending
            .remove(handshake_id)
            .ok_or_else(|| anyhow!("unknown handshake id"))?;
        let shared = secret.diffie_hellman(&remote);
        self.inner
            .lock()
            .expect("session store lock")
            .sessions
            .insert(peer.to_vec(), Session { key: *shared.as_bytes() });
        Ok(())
    }
}

impl Default for X25519SessionCrypto {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait::async_trait]
impl SessionCrypto for X25519SessionCrypto {
    fn suite_id(&self) -> u16 {
        1
    }

    async fn has_session(&self, peer: &[u8]) -> bool {
        self.inner
            .lock()
            .expect("session store lock")
            .sessions
            .contains_key(peer)
    }

    async fn encrypt(&self, peer: &[u8], plaintext: &[u8]) -> Result<Vec<u8>> {
        let key = self
            .inner
            .lock()
            .expect("session store lock")
            .sessions
            .get(peer)
            .map(|s| s.key)
            .ok_or_else(|| anyhow!("no session for peer"))?;

        let mut nonce_bytes = [0u8; 24];
        getrandom::fill(&mut nonce_bytes).expect("OS RNG");
        let cipher = XChaCha20Poly1305::new(&key.into());
        let nonce = XNonce::try_from(nonce_bytes.as_slice()).expect("24-byte nonce");
        let ct = cipher
            .encrypt(&nonce, plaintext)
            .map_err(|_| anyhow!("encrypt failed"))?;
        Ok([nonce_bytes.to_vec(), ct].concat())
    }

    async fn decrypt(&self, peer: &[u8], ciphertext: &[u8]) -> Result<Vec<u8>> {
        let key = self
            .inner
            .lock()
            .expect("session store lock")
            .sessions
            .get(peer)
            .map(|s| s.key)
            .ok_or_else(|| anyhow!("no session for peer"))?;

        if ciphertext.len() < 24 {
            return Err(anyhow!("ciphertext too short"));
        }
        let (nonce_bytes, ct) = ciphertext.split_at(24);
        let cipher = XChaCha20Poly1305::new(&key.into());
        let nonce = XNonce::try_from(nonce_bytes).expect("24-byte nonce");
        cipher
            .decrypt(&nonce, ct)
            .map_err(|_| anyhow!("decrypt failed"))
    }
}

fn parse_public(bytes: &[u8]) -> Result<PublicKey> {
    let array: [u8; 32] = bytes
        .get(..32)
        .and_then(|s| s.try_into().ok())
        .ok_or_else(|| anyhow!("invalid public key length"))?;
    Ok(PublicKey::from(array))
}

#[tokio::main]
async fn main() -> Result<()> {
    let alice = X25519SessionCrypto::new();
    let bob = X25519SessionCrypto::new();
    let alice_id = b"alice";
    let bob_id = b"bob";

    let (handshake_id, alice_pub) = alice.begin();
    let bob_pub = bob.accept(alice_id, &alice_pub)?;
    alice.finish(bob_id, &handshake_id, &bob_pub)?;

    let ciphertext = alice.encrypt(bob_id, b"hello from aex").await?;
    let plaintext = bob.decrypt(alice_id, &ciphertext).await?;
    assert_eq!(plaintext, b"hello from aex");
    println!("session crypto roundtrip ok (suite_id={})", alice.suite_id());
    Ok(())
}
