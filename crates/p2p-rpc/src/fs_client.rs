//! High-level RPC client helpers over a multiplexed encrypted tunnel stream.

use std::path::Path;
use std::time::Duration;

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use p2p_proto::{
    FileEntry, PowerActionKind, PowerResult, RpcData, RpcOp, RpcRequest, RpcResponse,
};
use p2p_tunnel::TunnelTcpStream;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::error::RpcError;
use crate::wire::{
    decode_frame, BinaryReadChunkMeta, BinaryThumbnailMeta, RawFrame, TunnelFrameStream,
};

/// Default streaming chunk size (64 KiB) for file uploads and downloads.
pub const DEFAULT_CHUNK_SIZE: usize = 64 * 1024;

/// Default timeout for a single RPC request/response round trip.
pub const RPC_CALL_TIMEOUT: Duration = Duration::from_secs(30);

/// Callback invoked during chunked transfers as `(bytes_transferred, total_bytes)`.
pub type ProgressCallback<'a> = &'a mut (dyn FnMut(u64, u64) + Send);

/// Decoded file chunk payload returned by [`RpcClient::read_chunk`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadChunkPayload {
    pub offset: u64,
    pub bytes: Vec<u8>,
    pub eof: bool,
    pub total_size: u64,
}

/// Decoded thumbnail payload returned by [`RpcClient::thumbnail`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThumbnailPayload {
    pub mime: String,
    pub bytes: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

/// Stateful client bound to a single `CONTROL_RPC_RULE_IDX` tunnel stream.
pub struct RpcClient {
    stream: TunnelFrameStream,
    next_id: u64,
}

impl RpcClient {
    /// Wrap a `TunnelTcpStream` opened on `CONTROL_RPC_RULE_IDX`.
    pub fn new(stream: TunnelTcpStream) -> Self {
        Self {
            stream: TunnelFrameStream::new(stream),
            next_id: 1,
        }
    }

    /// Gracefully close the underlying tunnel stream.
    pub async fn close(&mut self) {
        self.stream.close().await;
    }

    /// Send a raw `RpcOp` and await its `RpcData` payload.
    pub async fn call(&mut self, op: RpcOp) -> Result<RpcData, RpcError> {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);
        let req = RpcRequest { id, op };
        let resp = tokio::time::timeout(RPC_CALL_TIMEOUT, async {
            self.stream.send_request(&req).await?;
            self.stream
                .recv_response()
                .await?
                .ok_or(RpcError::UnexpectedEof)
        })
        .await
        .map_err(|_| {
            RpcError::Io(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "rpc call timed out",
            ))
        })??;
        if resp.id != req.id {
            return Err(RpcError::ResponseIdMismatch {
                expected: req.id,
                got: resp.id,
            });
        }
        if !resp.ok {
            return Err(RpcError::Remote(
                resp.error.unwrap_or_else(|| "unknown error".to_string()),
            ));
        }
        resp.data.ok_or(RpcError::UnexpectedResponse)
    }

    /// List available filesystem roots on the remote peer.
    pub async fn list_roots(&mut self) -> Result<Vec<String>, RpcError> {
        match self.call(RpcOp::ListRoots).await? {
            RpcData::Roots { roots } => Ok(roots),
            _ => Err(RpcError::UnexpectedResponse),
        }
    }

    /// List entries inside `path` on the remote peer.
    pub async fn list_dir(&mut self, path: &str) -> Result<Vec<FileEntry>, RpcError> {
        match self
            .call(RpcOp::ListDir {
                path: path.to_string(),
            })
            .await?
        {
            RpcData::DirEntries { entries } => Ok(entries),
            _ => Err(RpcError::UnexpectedResponse),
        }
    }

    /// Query metadata for `path` on the remote peer.
    pub async fn stat(&mut self, path: &str) -> Result<FileEntry, RpcError> {
        match self
            .call(RpcOp::Stat {
                path: path.to_string(),
            })
            .await?
        {
            RpcData::FileStat { entry } => Ok(entry),
            _ => Err(RpcError::UnexpectedResponse),
        }
    }

    async fn call_raw(&mut self, op: RpcOp) -> Result<(u64, RawFrame), RpcError> {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);
        let req = RpcRequest { id, op };
        let frame = tokio::time::timeout(RPC_CALL_TIMEOUT, async {
            self.stream.send_request(&req).await?;
            self.stream
                .recv_frame_raw()
                .await?
                .ok_or(RpcError::UnexpectedEof)
        })
        .await
        .map_err(|_| {
            RpcError::Io(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "rpc call timed out",
            ))
        })??;
        Ok((id, frame))
    }

    /// Read a file chunk from `path` at `offset` (up to `len` bytes).
    ///
    /// Requests Binary RPC v2 (`binary: true`) for zero-Base64 transfer on modern peers
    /// while seamlessly falling back to legacy JSON `ChunkData` (`data_b64`) when talking
    /// to older v0.2.31 peers.
    pub async fn read_chunk(
        &mut self,
        path: &str,
        offset: u64,
        len: u32,
    ) -> Result<ReadChunkPayload, RpcError> {
        let (id, frame) = self
            .call_raw(RpcOp::ReadChunk {
                path: path.to_string(),
                offset,
                len,
                binary: true,
            })
            .await?;

        match frame {
            RawFrame::Binary { meta_json, payload } => {
                let meta: BinaryReadChunkMeta = serde_json::from_slice(&meta_json)?;
                if meta.id != id {
                    return Err(RpcError::ResponseIdMismatch {
                        expected: id,
                        got: meta.id,
                    });
                }
                if !meta.ok {
                    return Err(RpcError::UnexpectedResponse);
                }
                Ok(ReadChunkPayload {
                    offset: meta.offset,
                    bytes: payload,
                    eof: meta.eof,
                    total_size: meta.total_size,
                })
            }
            RawFrame::Json(json_bytes) => {
                let resp: RpcResponse = decode_frame(&json_bytes)?;
                if resp.id != id {
                    return Err(RpcError::ResponseIdMismatch {
                        expected: id,
                        got: resp.id,
                    });
                }
                if !resp.ok {
                    return Err(RpcError::Remote(
                        resp.error.unwrap_or_else(|| "unknown error".to_string()),
                    ));
                }
                match resp.data {
                    Some(RpcData::ChunkData {
                        offset: resp_offset,
                        data_b64,
                        eof,
                        total_size,
                    }) => {
                        let bytes = BASE64.decode(&data_b64)?;
                        Ok(ReadChunkPayload {
                            offset: resp_offset,
                            bytes,
                            eof,
                            total_size,
                        })
                    }
                    _ => Err(RpcError::UnexpectedResponse),
                }
            }
        }
    }

    /// Generate and fetch a JPEG thumbnail for `path` on the remote peer.
    ///
    /// Requests Binary RPC v2 (`binary: true`) for zero-Base64 transfer on modern peers
    /// while seamlessly falling back to legacy JSON `Thumbnail` (`data_b64`) on v0.2.31 peers.
    pub async fn thumbnail(
        &mut self,
        path: &str,
        max_dim: u32,
    ) -> Result<ThumbnailPayload, RpcError> {
        let (id, frame) = self
            .call_raw(RpcOp::Thumbnail {
                path: path.to_string(),
                max_dim,
                binary: true,
            })
            .await?;

        match frame {
            RawFrame::Binary { meta_json, payload } => {
                let meta: BinaryThumbnailMeta = serde_json::from_slice(&meta_json)?;
                if meta.id != id {
                    return Err(RpcError::ResponseIdMismatch {
                        expected: id,
                        got: meta.id,
                    });
                }
                if !meta.ok {
                    return Err(RpcError::UnexpectedResponse);
                }
                Ok(ThumbnailPayload {
                    mime: meta.mime,
                    bytes: payload,
                    width: meta.width,
                    height: meta.height,
                })
            }
            RawFrame::Json(json_bytes) => {
                let resp: RpcResponse = decode_frame(&json_bytes)?;
                if resp.id != id {
                    return Err(RpcError::ResponseIdMismatch {
                        expected: id,
                        got: resp.id,
                    });
                }
                if !resp.ok {
                    return Err(RpcError::Remote(
                        resp.error.unwrap_or_else(|| "unknown error".to_string()),
                    ));
                }
                match resp.data {
                    Some(RpcData::Thumbnail {
                        mime,
                        data_b64,
                        width,
                        height,
                    }) => {
                        let bytes = BASE64.decode(&data_b64)?;
                        Ok(ThumbnailPayload {
                            mime,
                            bytes,
                            width,
                            height,
                        })
                    }
                    _ => Err(RpcError::UnexpectedResponse),
                }
            }
        }
    }

    /// Create a directory (including missing parent directories) on the remote peer.
    pub async fn mkdir(&mut self, path: &str) -> Result<(), RpcError> {
        match self
            .call(RpcOp::Mkdir {
                path: path.to_string(),
            })
            .await?
        {
            RpcData::Unit => Ok(()),
            _ => Err(RpcError::UnexpectedResponse),
        }
    }

    /// Rename or move a file/directory on the remote peer.
    pub async fn rename(&mut self, from: &str, to: &str) -> Result<(), RpcError> {
        match self
            .call(RpcOp::Rename {
                from: from.to_string(),
                to: to.to_string(),
            })
            .await?
        {
            RpcData::Unit => Ok(()),
            _ => Err(RpcError::UnexpectedResponse),
        }
    }

    /// Delete a file or directory on the remote peer.
    pub async fn delete(&mut self, path: &str, recursive: bool) -> Result<(), RpcError> {
        match self
            .call(RpcOp::Delete {
                path: path.to_string(),
                recursive,
            })
            .await?
        {
            RpcData::Unit => Ok(()),
            _ => Err(RpcError::UnexpectedResponse),
        }
    }

    /// Request a remote power action.
    pub async fn power_action(
        &mut self,
        action: PowerActionKind,
        delay_secs: u32,
        confirm_token: &str,
    ) -> Result<PowerResult, RpcError> {
        match self
            .call(RpcOp::PowerAction {
                action,
                delay_secs,
                confirm_token: confirm_token.to_string(),
            })
            .await?
        {
            RpcData::Power { result } => Ok(result),
            _ => Err(RpcError::UnexpectedResponse),
        }
    }

    /// Stream a local file to `remote_path` in 64 KiB chunks with final SHA-256 verification.
    /// Returns the hex-encoded SHA-256 digest of the uploaded file.
    pub async fn upload_file(
        &mut self,
        local_path: &Path,
        remote_path: &str,
        mut on_progress: Option<ProgressCallback<'_>>,
    ) -> Result<String, RpcError> {
        let mut file = tokio::fs::File::open(local_path).await?;
        let total_size = file.metadata().await?.len();

        let mut hasher = Sha256::new();
        let mut cur_buf = vec![0u8; DEFAULT_CHUNK_SIZE];
        let mut next_buf = vec![0u8; DEFAULT_CHUNK_SIZE];
        let mut offset = 0u64;

        let mut cur_len = file.read(&mut cur_buf).await?;
        if cur_len == 0 {
            let expected_sha = hex::encode(hasher.finalize());
            let resp = self
                .call(RpcOp::WriteChunk {
                    path: remote_path.to_string(),
                    offset: 0,
                    data_b64: String::new(),
                    truncate: true,
                    sha256_final: Some(expected_sha.clone()),
                })
                .await?;
            match resp {
                RpcData::WriteAck {
                    sha256_verified: Some(true),
                    ..
                } => {
                    if let Some(cb) = on_progress.as_mut() {
                        cb(0, 0);
                    }
                    return Ok(expected_sha);
                }
                RpcData::WriteAck { .. } => {
                    return Err(RpcError::ChecksumMismatch {
                        path: remote_path.to_string(),
                    });
                }
                _ => return Err(RpcError::UnexpectedResponse),
            }
        }

        // 1-chunk lookahead ensures `sha256_final` is sent on the true final chunk even
        // if the local file shrinks or grows while being read.
        loop {
            let next_len = file.read(&mut next_buf).await?;
            let is_first = offset == 0;
            let is_last = next_len == 0;
            let chunk = &cur_buf[..cur_len];
            hasher.update(chunk);
            let sha256_final = if is_last {
                Some(hex::encode(hasher.clone().finalize()))
            } else {
                None
            };

            let resp = self
                .call(RpcOp::WriteChunk {
                    path: remote_path.to_string(),
                    offset,
                    data_b64: BASE64.encode(chunk),
                    truncate: is_first,
                    sha256_final,
                })
                .await?;

            match resp {
                RpcData::WriteAck {
                    sha256_verified, ..
                } => {
                    if is_last && sha256_verified != Some(true) {
                        return Err(RpcError::ChecksumMismatch {
                            path: remote_path.to_string(),
                        });
                    }
                }
                _ => return Err(RpcError::UnexpectedResponse),
            }

            offset = offset.saturating_add(cur_len as u64);
            if let Some(cb) = on_progress.as_mut() {
                cb(offset, total_size.max(offset));
            }

            if is_last {
                break;
            }
            std::mem::swap(&mut cur_buf, &mut next_buf);
            cur_len = next_len;
        }

        Ok(hex::encode(hasher.finalize()))
    }

    /// Stream `remote_path` to a local file in 64 KiB chunks.
    /// Returns the hex-encoded SHA-256 digest of the downloaded file.
    pub async fn download_file(
        &mut self,
        remote_path: &str,
        local_path: &Path,
        mut on_progress: Option<ProgressCallback<'_>>,
    ) -> Result<String, RpcError> {
        if let Some(parent) = local_path.parent() {
            if !parent.as_os_str().is_empty() && !parent.exists() {
                tokio::fs::create_dir_all(parent).await?;
            }
        }

        let mut file = tokio::fs::File::create(local_path).await?;
        let mut hasher = Sha256::new();
        let mut offset = 0u64;

        loop {
            let chunk = self
                .read_chunk(remote_path, offset, DEFAULT_CHUNK_SIZE as u32)
                .await?;

            if !chunk.bytes.is_empty() {
                file.write_all(&chunk.bytes).await?;
                hasher.update(&chunk.bytes);
                offset = offset.saturating_add(chunk.bytes.len() as u64);
            }

            if let Some(cb) = on_progress.as_mut() {
                cb(offset, chunk.total_size);
            }

            if chunk.eof {
                break;
            }
        }

        file.flush().await?;
        Ok(hex::encode(hasher.finalize()))
    }
}
