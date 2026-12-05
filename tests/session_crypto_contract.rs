//! Contract tests for `aex::crypto::SessionCrypto`.
//!
//! aex ships no crypto implementation. This test defines a dev-only X25519
//! provider (the same shape as `examples/session_crypto_x25519.rs`) and checks
//! the interface contract: roundtrip, unknown peer, tampered ciphertext, and
//! object safety.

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

struct TestX25519 {
    inner: Mutex<Inner>,
}

impl TestX25519 {
    fn new() -> Self {
        Self {
            inner: Mutex::new(Inner::default()),
        }
    }

    fn begin(&self) -> (Vec<u8>, Vec<u8>) {
        let secret = EphemeralSecret::random();
        let public = PublicKey::from(&secret);
        let mut id = [0u8; 16];
        getrandom::fill(&mut id).expect("OS RNG");
        let id = id.to_vec();
        self.inner
            .lock()
            .unwrap()
            .pending
            .insert(id.clone(), secret);
        (id, public.to_bytes().to_vec())
    }

    fn accept(&self, peer: &[u8], remote: &[u8]) -> Result<Vec<u8>> {
        let remote = parse_public(remote)?;
        let secret = EphemeralSecret::random();
        let public = PublicKey::from(&secret);
        let shared = secret.diffie_hellman(&remote);
        self.inner
            .lock()
            .unwrap()
            .sessions
            .insert(peer.to_vec(), Session { key: *shared.as_bytes() });
        Ok(public.to_bytes().to_vec())
    }

    fn finish(&self, peer: &[u8], handshake_id: &[u8], remote: &[u8]) -> Result<()> {
        let remote = parse_public(remote)?;
        let secret = self
            .inner
            .lock()
            .unwrap()
            .pending
            .remove(handshake_id)
            .ok_or_else(|| anyhow!("unknown handshake id"))?;
        let shared = secret.diffie_hellman(&remote);
        self.inner
            .lock()
            .unwrap()
            .sessions
            .insert(peer.to_vec(), Session { key: *shared.as_bytes() });
        Ok(())
    }
}

#[async_trait::async_trait]
impl SessionCrypto for TestX25519 {
    fn suite_id(&self) -> u16 {
        1
    }

    async fn has_session(&self, peer: &[u8]) -> bool {
        self.inner.lock().unwrap().sessions.contains_key(peer)
    }

    async fn encrypt(&self, peer: &[u8], plaintext: &[u8]) -> Result<Vec<u8>> {
        let key = self
            .inner
            .lock()
            .unwrap()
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
            .unwrap()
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

#[test]
fn session_crypto_is_object_safe() {
    let crypto: std::sync::Arc<dyn SessionCrypto> = std::sync::Arc::new(TestX25519::new());
    assert_eq!(crypto.suite_id(), 1);
}

#[tokio::test]
async fn example_provider_roundtrip() {
    let alice = TestX25519::new();
    let bob = TestX25519::new();

    let (id, alice_pub) = alice.begin();
    let bob_pub = bob.accept(b"alice", &alice_pub).unwrap();
    alice.finish(b"bob", &id, &bob_pub).unwrap();

    let ct = alice.encrypt(b"bob", b"hello").await.unwrap();
    assert_eq!(bob.decrypt(b"alice", &ct).await.unwrap(), b"hello");
}

#[tokio::test]
async fn unknown_peer_fails() {
    let crypto = TestX25519::new();
    assert!(!crypto.has_session(b"nobody").await);
    assert!(crypto.encrypt(b"nobody", b"x").await.is_err());
}

#[tokio::test]
async fn tampered_ciphertext_fails() {
    let alice = TestX25519::new();
    let bob = TestX25519::new();
    let (id, alice_pub) = alice.begin();
    let bob_pub = bob.accept(b"alice", &alice_pub).unwrap();
    alice.finish(b"bob", &id, &bob_pub).unwrap();

    let mut ct = alice.encrypt(b"bob", b"hello").await.unwrap();
    let last = ct.len() - 1;
    ct[last] ^= 0x01;
    assert!(bob.decrypt(b"alice", &ct).await.is_err());
}
