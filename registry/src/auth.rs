//! Login. Ollama has no user name and password for a private registry: it signs a request with
//! the key in ~/.ollama/id_ed25519, the way it logs in to ollama.com (server/auth.go):
//!
//!   1. the registry answers 401 with a realm on its own host;
//!   2. Ollama GETs that realm with `Authorization: <public key>:<signature>`, the signature
//!      being over "GET,<url>,<base64 of the hex SHA-256 of an empty body>";
//!   3. the registry returns a token, used as Bearer token from then on.
//!
//! Other OCI clients (oras, skopeo) use step 2 with a user name and password instead.
//!
//! Tokens only say who the client is. What it may do is looked up on every request, so a
//! change in the panel works at once.

use base64::prelude::*;
use ed25519_dalek::{Signature, VerifyingKey};
use hmac::{Hmac, KeyInit, Mac};
use sha2::{Digest, Sha256};
use std::time::{SystemTime, UNIX_EPOCH};
use subtle::ConstantTimeEq;

pub const TOKEN_TTL: u64 = 3600;
/// Blob links are used without a token (see registry::get_blob) for a whole download.
pub const LINK_TTL: u64 = 12 * 3600;
/// Largest clock difference accepted on a signed login.
const SKEW: u64 = 300;

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

pub struct Signer(Vec<u8>);

impl Signer {
    pub fn new(secret: Vec<u8>) -> Self {
        Self(secret)
    }

    fn mac(&self, kind: &str, message: &str) -> String {
        let mut mac = Hmac::<Sha256>::new_from_slice(&self.0).expect("any key length works");
        mac.update(kind.as_bytes());
        mac.update(b"\0");
        mac.update(message.as_bytes());
        hex::encode(mac.finalize().into_bytes())
    }

    pub fn token(&self, client_id: &str) -> String {
        let body = format!("mk1.{client_id}.{}", now() + TOKEN_TTL);
        let mac = self.mac("token", &body);
        format!("{body}.{mac}")
    }

    /// The client id in a valid token.
    pub fn verify_token(&self, token: &str) -> Option<String> {
        let (body, mac) = token.rsplit_once('.')?;
        if !same(mac, &self.mac("token", body)) {
            return None;
        }
        let mut parts = body.split('.');
        let (version, id, exp) = (parts.next()?, parts.next()?, parts.next()?);
        (version == "mk1" && exp.parse::<u64>().ok()? > now()).then(|| id.to_string())
    }

    /// Query string that opens one blob of one model without a token.
    pub fn link(&self, project: &str, model: &str, hex: &str) -> String {
        let exp = now() + LINK_TTL;
        format!("mk_exp={exp}&mk_sig={}", self.mac("link", &format!("{project}/{model}/{hex}/{exp}")))
    }

    pub fn verify_link(&self, project: &str, model: &str, hex: &str, exp: u64, sig: &str) -> bool {
        exp > now() && same(sig, &self.mac("link", &format!("{project}/{model}/{hex}/{exp}")))
    }
}

pub fn same(a: &str, b: &str) -> bool {
    a.as_bytes().ct_eq(b.as_bytes()).into()
}

pub fn sha256_hex(data: &[u8]) -> String {
    hex::encode(Sha256::digest(data))
}

/// The raw Ed25519 key in the base64 part of an OpenSSH public key.
pub fn parse_public_key(b64: &str) -> Option<VerifyingKey> {
    let blob = BASE64_STANDARD.decode(b64).ok()?;
    let mut rest = blob.as_slice();
    let mut field = || -> Option<&[u8]> {
        let len = u32::from_be_bytes(rest.get(..4)?.try_into().ok()?) as usize;
        let value = rest.get(4..4usize.checked_add(len)?)?;
        rest = &rest[4 + len..];
        Some(value)
    };
    if field()? != b"ssh-ed25519" {
        return None;
    }
    let key: [u8; 32] = field()?.try_into().ok()?;
    rest.is_empty().then(|| VerifyingKey::from_bytes(&key).ok()).flatten()
}

/// `SHA256:...` as ssh-keygen -l prints it.
pub fn fingerprint(b64: &str) -> String {
    let blob = BASE64_STANDARD.decode(b64).unwrap_or_default();
    format!("SHA256:{}", BASE64_STANDARD_NO_PAD.encode(Sha256::digest(blob)))
}

/// Checks Ollama's `<public key>:<signature>` header for one of the URLs the request may have
/// been sent to, and that it was made just now. Returns the public key (base64).
pub fn verify_ollama(header: &str, urls: &[String], ts: Option<u64>) -> Option<String> {
    let (key, signature) = header.split_once(':')?;
    if ts?.abs_diff(now()) > SKEW {
        return None;
    }
    let verifier = parse_public_key(key)?;
    let signature = Signature::from_slice(&BASE64_STANDARD.decode(signature).ok()?).ok()?;
    let empty = BASE64_STANDARD.encode(sha256_hex(b""));
    urls.iter()
        .any(|url| verifier.verify_strict(format!("GET,{url},{empty}").as_bytes(), &signature).is_ok())
        .then(|| key.to_string())
}

/// `Basic` credentials.
pub fn parse_basic(value: &str) -> Option<(String, String)> {
    let raw = String::from_utf8(BASE64_STANDARD.decode(value.trim()).ok()?).ok()?;
    let (user, password) = raw.split_once(':')?;
    Some((user.to_string(), password.to_string()))
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use ed25519_dalek::{Signer as _, SigningKey};

    pub fn openssh(key: &SigningKey) -> String {
        let mut blob = Vec::new();
        for part in [b"ssh-ed25519".as_slice(), key.verifying_key().as_bytes()] {
            blob.extend((part.len() as u32).to_be_bytes());
            blob.extend(part);
        }
        BASE64_STANDARD.encode(blob)
    }

    fn sign(key: &SigningKey, url: &str) -> String {
        let empty = BASE64_STANDARD.encode(sha256_hex(b""));
        let sig = key.sign(format!("GET,{url},{empty}").as_bytes());
        format!("{}:{}", openssh(key), BASE64_STANDARD.encode(sig.to_bytes()))
    }

    #[test]
    fn an_ollama_signature_is_accepted_once_it_matches_url_key_and_time() {
        let key = SigningKey::from_bytes(&[7; 32]);
        let url = "http://models.lan/v2/token?nonce=x&ts=1".to_string();
        let header = sign(&key, &url);
        assert_eq!(verify_ollama(&header, std::slice::from_ref(&url), Some(now())), Some(openssh(&key)));
        // another URL (another registry), an old request, no time, another key
        assert_eq!(verify_ollama(&header, &["http://evil.lan/v2/token?nonce=x&ts=1".into()], Some(now())), None);
        assert_eq!(verify_ollama(&header, std::slice::from_ref(&url), Some(now() - 3600)), None);
        assert_eq!(verify_ollama(&header, std::slice::from_ref(&url), None), None);
        let other = openssh(&SigningKey::from_bytes(&[8; 32]));
        let forged = format!("{other}:{}", header.split_once(':').unwrap().1);
        assert_eq!(verify_ollama(&forged, &[url], Some(now())), None);
    }

    #[test]
    fn hostile_keys_do_not_panic() {
        for bad in ["", "AAAA", "////", "AAAAC3NzaC1lZDI1NTE5", "/////wAA"] {
            assert!(parse_public_key(bad).is_none());
        }
    }

    #[test]
    fn tokens_and_links() {
        let s = Signer::new(vec![1; 32]);
        let token = s.token("42");
        assert_eq!(s.verify_token(&token).as_deref(), Some("42"));
        assert_eq!(s.verify_token(&token.replace(".42.", ".43.")), None);
        assert_eq!(Signer::new(vec![2; 32]).verify_token(&token), None);
        assert_eq!(s.verify_token(""), None);

        let hex = "a".repeat(64);
        let link = s.link("team", "m", &hex);
        let (exp, sig) = link.strip_prefix("mk_exp=").unwrap().split_once("&mk_sig=").unwrap();
        let exp = exp.parse().unwrap();
        assert!(s.verify_link("team", "m", &hex, exp, sig));
        assert!(!s.verify_link("other", "m", &hex, exp, sig));
        assert!(!s.verify_link("team", "m", &hex, exp + 1, sig));
    }
}
