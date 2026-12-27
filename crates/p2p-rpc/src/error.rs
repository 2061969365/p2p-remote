//! Error types for the `p2p-rpc` crate.

use thiserror::Error;

/// Errors produced by RPC framing, client calls, server dispatch, or file/power operations.
#[derive(Debug, Error)]
pub enum RpcError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("JSON serialization error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("base64 decode error: {0}")]
    Base64(#[from] base64::DecodeError),

    #[error("frame length {len} exceeds maximum allowed {max}")]
    FrameTooLarge { len: usize, max: usize },

    #[error("unexpected EOF while reading RPC frame")]
    UnexpectedEof,

    #[error("RPC server returned error: {0}")]
    Remote(String),

    #[error("unexpected RPC response variant")]
    UnexpectedResponse,

    #[error("RPC response id mismatch: expected {expected}, got {got}")]
    ResponseIdMismatch { expected: u64, got: u64 },

    #[error("SHA-256 verification failed for {path}")]
    ChecksumMismatch { path: String },
}
