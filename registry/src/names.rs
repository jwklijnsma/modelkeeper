//! Names of projects, models, tags and digests. They end up in file paths, so everything that
//! is not plainly valid is refused here. The rules are Ollama's own (types/model/name.go).

fn valid(s: &str, dots: bool) -> bool {
    let b = s.as_bytes();
    !b.is_empty()
        && b.len() <= 80
        && (b[0].is_ascii_alphanumeric() || b[0] == b'_')
        && b.iter().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-') || (dots && *c == b'.'))
}

pub fn valid_project(s: &str) -> bool {
    valid(s, false)
}

pub fn valid_model(s: &str) -> bool {
    valid(s, true)
}

pub fn valid_tag(s: &str) -> bool {
    valid(s, true)
}

/// The hex part of `sha256:<64 lowercase hex>`; None for anything else.
pub fn digest_hex(digest: &str) -> Option<&str> {
    let hex = digest.strip_prefix("sha256:")?;
    is_hex256(hex).then_some(hex)
}

pub fn is_hex256(hex: &str) -> bool {
    hex.len() == 64 && hex.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_follow_ollamas_rules() {
        for ok in ["qwen3", "Llama-3.2_1b", "_x", "q4_K_M"] {
            assert!(valid_model(ok), "{ok}");
        }
        for bad in ["", ".", "..", ".hidden", "-x", "a/b", "a b", "a\0", "é", &"x".repeat(81)] {
            assert!(!valid_model(bad), "{bad:?}");
        }
        assert!(!valid_project("a.b"));
    }

    #[test]
    fn digests_are_sha256_only() {
        assert!(digest_hex(&format!("sha256:{}", "a".repeat(64))).is_some());
        assert!(digest_hex(&format!("sha256:{}", "A".repeat(64))).is_none());
        assert!(digest_hex(&format!("sha512:{}", "a".repeat(64))).is_none());
        assert!(digest_hex("sha256:../../etc/passwd").is_none());
    }
}
