use axum::http::{header, HeaderMap};
use rand::RngCore;

use crate::state::AppState;

/// Single master bearer token protecting all non-public controller endpoints.
#[derive(Clone)]
pub struct MasterToken(String);

impl std::fmt::Debug for MasterToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("MasterToken(***)")
    }
}

impl MasterToken {
    pub fn new(token: impl Into<String>) -> Self {
        Self(token.into())
    }

    /// Generates a cryptographically random 32-character lowercase hex token.
    pub fn generate_random() -> String {
        let mut bytes = [0u8; 16];
        rand::thread_rng().fill_bytes(&mut bytes);
        hex::encode(bytes)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Constant-time comparison against a candidate token string.
    pub fn verify(&self, candidate: &str) -> bool {
        constant_time_eq(self.0.as_bytes(), candidate.as_bytes())
    }
}

/// Constant-time byte-slice comparison to avoid timing side channels.
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Extracts a token from `Authorization: Bearer <token>`, `X-Master-Token: <token>`,
/// or `?token=<token>` query parameter (in that precedence order).
pub fn extract_token(headers: &HeaderMap, query_token: Option<&str>) -> Option<String> {
    if let Some(auth) = headers.get(header::AUTHORIZATION) {
        if let Ok(value) = auth.to_str() {
            let mut parts = value.split_whitespace();
            if let (Some(scheme), Some(token), None) = (parts.next(), parts.next(), parts.next()) {
                if scheme.eq_ignore_ascii_case("bearer") && !token.is_empty() {
                    return Some(token.to_string());
                }
            }
        }
    }

    if let Some(val) = headers.get("x-master-token") {
        if let Ok(s) = val.to_str() {
            let token = s.trim();
            if !token.is_empty() {
                return Some(token.to_string());
            }
        }
    }

    if let Some(q) = query_token {
        let token = q.trim();
        if !token.is_empty() {
            return Some(token.to_string());
        }
    }

    None
}

/// Returns `true` if the request supplies a valid master token.
pub fn is_authorized(state: &AppState, headers: &HeaderMap, query_token: Option<&str>) -> bool {
    match extract_token(headers, query_token) {
        Some(candidate) => state.master_token.verify(&candidate),
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn random_token_is_32_hex_chars() {
        let tok = MasterToken::generate_random();
        assert_eq!(tok.len(), 32);
        assert!(tok.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn constant_time_compare() {
        let tok = MasterToken::new("0123456789abcdef0123456789abcdef");
        assert!(tok.verify("0123456789abcdef0123456789abcdef"));
        assert!(!tok.verify("0123456789abcdef0123456789abcdee"));
        assert!(!tok.verify("short"));
    }

    #[test]
    fn extract_token_case_insensitive_bearer() {
        let mut h = HeaderMap::new();
        h.insert(header::AUTHORIZATION, "BEARER   my-tok".parse().unwrap());
        assert_eq!(extract_token(&h, None).as_deref(), Some("my-tok"));

        h.insert(header::AUTHORIZATION, "BeArEr abc".parse().unwrap());
        assert_eq!(extract_token(&h, None).as_deref(), Some("abc"));

        h.insert(header::AUTHORIZATION, "Bearer a b".parse().unwrap());
        assert_eq!(extract_token(&h, None), None);
    }
}
