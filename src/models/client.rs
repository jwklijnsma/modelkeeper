use laravel::model::{Faker, HasMany, IntoCreate, create, factory, model};
use laravel::prelude::*;
use laravel::time::Timestamp;
use modelkeeper_registry::auth;
use serde::{Deserialize, Serialize};

use crate::models::Grant;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Enum)]
#[serde(rename_all = "snake_case")]
pub enum ClientKind {
    /// An Ollama server, known by the key in ~/.ollama/id_ed25519.pub.
    Ollama,
    /// oras, skopeo or a script, known by a random token.
    Token,
}

#[model]
pub struct Client {
    pub id: u64,
    pub name: String,
    pub kind: ClientKind,
    pub public_key: Option<String>,
    #[serde(skip)]
    pub token_sha256: Option<String>,
    #[default]
    pub active: bool,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,

    #[has_many]
    pub grants: HasMany<Grant>,
}

impl Client {
    /// A new random token and its hash. Only the hash is stored.
    pub fn new_token() -> laravel::Result<(String, String)> {
        let mut random = [0u8; 32];
        getrandom::fill(&mut random)?;
        let token = format!("mk_{}", hex::encode(random));
        let hash = auth::sha256_hex(token.as_bytes());
        Ok((token, hash))
    }

    /// The key in the text of an id_ed25519.pub file, or just the key itself.
    pub fn parse_key(text: &str) -> Option<String> {
        let mut words = text.split_whitespace();
        let first = words.next()?;
        let key = if first == "ssh-ed25519" { words.next()? } else { first };
        auth::parse_public_key(key).map(|_| key.to_string())
    }
}

#[factory(Client)]
pub struct ClientFactory;

impl ClientFactory {
    fn definition(fake: &mut Faker) -> impl IntoCreate<Client> {
        create!(Client { name: format!("client-{}", fake.unique().number(1..=1_000_000)), kind: ClientKind::Ollama })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "AAAAC3NzaC1lZDI1NTE5AAAAINdamAGCsQq31Uv+08lkBzoO4XLz2qYjJa8CGmj3B1Ea";

    #[test]
    fn keys_are_read_from_the_file_or_bare() {
        let line = format!("ssh-ed25519 {KEY} ollama@gpu-1\n");
        assert_eq!(Client::parse_key(&line).as_deref(), Some(KEY));
        assert_eq!(Client::parse_key(KEY).as_deref(), Some(KEY));
    }

    #[test]
    fn anything_else_is_not_a_key() {
        for bad in ["", "ssh-ed25519", "ssh-rsa AAAAB3NzaC1yc2E", "-----BEGIN OPENSSH PRIVATE KEY-----", &KEY[..40]] {
            assert_eq!(Client::parse_key(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_token_is_random_and_only_its_hash_is_kept() {
        let (a, hash) = Client::new_token().unwrap();
        let (b, _) = Client::new_token().unwrap();
        assert_ne!(a, b);
        assert_eq!(hash, auth::sha256_hex(a.as_bytes()));
    }
}
