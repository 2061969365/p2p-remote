//! Exact 4-byte magic matching ported from `p2p-repro/punch/magic.py`.

use crate::constants::{MAGIC_LEN, REQUEST_MAGIC, RESPONSE_MAGIC};

/// Returns `true` iff `data` is exactly the 4-byte request magic `05 84 95 04`.
pub fn is_request(data: &[u8]) -> bool {
    data.len() == MAGIC_LEN && data == REQUEST_MAGIC
}

/// Returns `true` iff `data` is exactly the 4-byte response magic `FE 73 A4 C6`.
pub fn is_response(data: &[u8]) -> bool {
    data.len() == MAGIC_LEN && data == RESPONSE_MAGIC
}

/// Returns `Some(RESPONSE_MAGIC)` iff `is_request(data)`, otherwise `None`.
pub fn response_for(data: &[u8]) -> Option<[u8; 4]> {
    if is_request(data) {
        Some(RESPONSE_MAGIC)
    } else {
        None
    }
}
