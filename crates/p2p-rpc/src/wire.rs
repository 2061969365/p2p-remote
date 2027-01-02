//! Length-prefixed (`u32` big-endian) JSON and Binary v2 wire framing for RPC messages.

use p2p_proto::{RpcRequest, RpcResponse};
use p2p_tunnel::TunnelTcpStream;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use crate::error::RpcError;

/// Maximum serialized RPC frame payload size (4 MiB).
pub const MAX_FRAME_LEN: usize = 4 * 1024 * 1024;

/// High-bit flag on the 4-byte BE frame header indicating a Binary RPC v2 frame.
/// Legacy JSON frame lengths are `<= MAX_FRAME_LEN` (4 MiB), so bit 31 is always `0`.
pub const BINARY_FRAME_FLAG: u32 = 0x8000_0000;

/// Initial chunk size when incrementally reading an untrusted frame payload (64 KiB).
const FRAME_READ_CHUNK: usize = 64 * 1024;

/// Raw wire frame received from a [`TunnelFrameStream`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RawFrame {
    /// Legacy JSON-encoded frame payload (header bit 31 == 0).
    Json(Vec<u8>),
    /// Binary RPC v2 frame (header bit 31 == 1): small JSON metadata + raw payload bytes.
    Binary {
        meta_json: Vec<u8>,
        payload: Vec<u8>,
    },
}

/// JSON metadata header carried in a Binary RPC v2 `ReadChunk` response frame.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BinaryReadChunkMeta {
    pub id: u64,
    pub ok: bool,
    #[serde(default)]
    pub offset: u64,
    pub eof: bool,
    pub total_size: u64,
}

/// JSON metadata header carried in a Binary RPC v2 `Thumbnail` response frame.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BinaryThumbnailMeta {
    pub id: u64,
    pub ok: bool,
    pub mime: String,
    pub width: u32,
    pub height: u32,
}

/// Serialize `meta` (JSON) and `payload` (raw bytes) into a Binary RPC v2 frame:
/// `[header: u32 BE with BINARY_FRAME_FLAG][meta_len: u16 BE][meta_json][raw_payload]`.
pub fn encode_binary_frame<T: Serialize>(meta: &T, payload: &[u8]) -> Result<Vec<u8>, RpcError> {
    let meta_json = serde_json::to_vec(meta)?;
    if meta_json.len() > u16::MAX as usize {
        return Err(RpcError::FrameTooLarge {
            len: meta_json.len(),
            max: u16::MAX as usize,
        });
    }
    let total_len = 2usize
        .checked_add(meta_json.len())
        .and_then(|n| n.checked_add(payload.len()))
        .ok_or(RpcError::FrameTooLarge {
            len: usize::MAX,
            max: MAX_FRAME_LEN,
        })?;
    if total_len > MAX_FRAME_LEN {
        return Err(RpcError::FrameTooLarge {
            len: total_len,
            max: MAX_FRAME_LEN,
        });
    }
    let header = (total_len as u32) | BINARY_FRAME_FLAG;
    let mut frame = Vec::with_capacity(4 + total_len);
    frame.extend_from_slice(&header.to_be_bytes());
    frame.extend_from_slice(&(meta_json.len() as u16).to_be_bytes());
    frame.extend_from_slice(&meta_json);
    frame.extend_from_slice(payload);
    Ok(frame)
}

/// Serialize `value` into a length-prefixed (`u32` BE) JSON frame.
pub fn encode_frame<T: Serialize>(value: &T) -> Result<Vec<u8>, RpcError> {
    let payload = serde_json::to_vec(value)?;
    if payload.len() > MAX_FRAME_LEN {
        return Err(RpcError::FrameTooLarge {
            len: payload.len(),
            max: MAX_FRAME_LEN,
        });
    }
    let mut frame = Vec::with_capacity(4 + payload.len());
    frame.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    frame.extend_from_slice(&payload);
    Ok(frame)
}

/// Deserialize a JSON RPC payload buffer.
pub fn decode_frame<T: DeserializeOwned>(payload: &[u8]) -> Result<T, RpcError> {
    if payload.len() > MAX_FRAME_LEN {
        return Err(RpcError::FrameTooLarge {
            len: payload.len(),
            max: MAX_FRAME_LEN,
        });
    }
    Ok(serde_json::from_slice(payload)?)
}

async fn write_frame<W, T>(writer: &mut W, value: &T) -> Result<(), RpcError>
where
    W: AsyncWrite + Unpin,
    T: Serialize,
{
    let frame = encode_frame(value)?;
    writer.write_all(&frame).await?;
    writer.flush().await?;
    Ok(())
}

async fn read_frame<R, T>(reader: &mut R) -> Result<Option<T>, RpcError>
where
    R: AsyncRead + Unpin,
    T: DeserializeOwned,
{
    let mut len_buf = [0u8; 4];
    let first = reader.read(&mut len_buf[..1]).await?;
    if first == 0 {
        return Ok(None);
    }
    reader.read_exact(&mut len_buf[1..]).await?;
    let len = u32::from_be_bytes(len_buf) as usize;
    if len > MAX_FRAME_LEN {
        return Err(RpcError::FrameTooLarge {
            len,
            max: MAX_FRAME_LEN,
        });
    }
    // Grow incrementally so an untrusted length header cannot force an immediate
    // multi-megabyte allocation before bytes actually arrive on the stream.
    const WIRE_READ_BUF_SIZE: usize = 64 * 1024;
    let mut payload = Vec::with_capacity(len.min(FRAME_READ_CHUNK));
    let mut chunk_buf = vec![0u8; WIRE_READ_BUF_SIZE];
    let mut remaining = len;
    while remaining > 0 {
        let want = remaining.min(chunk_buf.len());
        let n = reader.read(&mut chunk_buf[..want]).await?;
        if n == 0 {
            return Err(RpcError::UnexpectedEof);
        }
        payload.extend_from_slice(&chunk_buf[..n]);
        remaining -= n;
    }
    Ok(Some(decode_frame(&payload)?))
}

/// Send an `RpcRequest` over an `AsyncWrite + Unpin` transport.
pub async fn send_request<W: AsyncWrite + Unpin>(
    writer: &mut W,
    req: &RpcRequest,
) -> Result<(), RpcError> {
    write_frame(writer, req).await
}

/// Receive an `RpcRequest` from an `AsyncRead + Unpin` transport.
/// Returns `Ok(None)` on clean EOF before the next frame header.
pub async fn recv_request<R: AsyncRead + Unpin>(
    reader: &mut R,
) -> Result<Option<RpcRequest>, RpcError> {
    read_frame(reader).await
}

/// Send an `RpcResponse` over an `AsyncWrite + Unpin` transport.
pub async fn send_response<W: AsyncWrite + Unpin>(
    writer: &mut W,
    resp: &RpcResponse,
) -> Result<(), RpcError> {
    write_frame(writer, resp).await
}

/// Receive an `RpcResponse` from an `AsyncRead + Unpin` transport.
/// Returns `Ok(None)` on clean EOF before the next frame header.
pub async fn recv_response<R: AsyncRead + Unpin>(
    reader: &mut R,
) -> Result<Option<RpcResponse>, RpcError> {
    read_frame(reader).await
}

/// Buffered length-prefixed JSON frame adapter over a `TunnelTcpStream`.
pub struct TunnelFrameStream {
    stream: TunnelTcpStream,
    buf: Vec<u8>,
}

impl TunnelFrameStream {
    /// Wrap a `TunnelTcpStream` for framed RPC messaging.
    pub fn new(stream: TunnelTcpStream) -> Self {
        Self {
            stream,
            buf: Vec::new(),
        }
    }

    /// Return the underlying multiplexed stream ID.
    pub fn stream_id(&self) -> u32 {
        self.stream.stream_id()
    }

    /// Send a framed `RpcRequest`.
    pub async fn send_request(&mut self, req: &RpcRequest) -> Result<(), RpcError> {
        let frame = encode_frame(req)?;
        self.stream.send(&frame).await?;
        Ok(())
    }

    /// Receive a framed `RpcRequest`, or `Ok(None)` on clean EOF.
    pub async fn recv_request(&mut self) -> Result<Option<RpcRequest>, RpcError> {
        self.recv_typed().await
    }

    /// Send a framed `RpcResponse`.
    pub async fn send_response(&mut self, resp: &RpcResponse) -> Result<(), RpcError> {
        let frame = encode_frame(resp)?;
        self.stream.send(&frame).await?;
        Ok(())
    }

    /// Receive a framed `RpcResponse`, or `Ok(None)` on clean EOF.
    pub async fn recv_response(&mut self) -> Result<Option<RpcResponse>, RpcError> {
        self.recv_typed().await
    }

    /// Send a Binary RPC v2 frame (small JSON metadata + raw binary payload).
    pub async fn send_binary_frame<T: Serialize>(
        &mut self,
        meta: &T,
        payload: &[u8],
    ) -> Result<(), RpcError> {
        let frame = encode_binary_frame(meta, payload)?;
        self.stream.send(&frame).await?;
        Ok(())
    }

    /// Receive the next wire frame, distinguishing legacy JSON frames from Binary RPC v2 frames.
    /// Returns `Ok(None)` on clean EOF before the next frame header.
    pub async fn recv_frame_raw(&mut self) -> Result<Option<RawFrame>, RpcError> {
        while self.buf.len() < 4 {
            match self.stream.recv().await {
                Some(chunk) => self.buf.extend_from_slice(&chunk),
                None if self.buf.is_empty() => return Ok(None),
                None => return Err(RpcError::UnexpectedEof),
            }
        }
        let header = u32::from_be_bytes([self.buf[0], self.buf[1], self.buf[2], self.buf[3]]);
        let is_binary = (header & BINARY_FRAME_FLAG) != 0;
        let len = (header & !BINARY_FRAME_FLAG) as usize;
        if len > MAX_FRAME_LEN {
            return Err(RpcError::FrameTooLarge {
                len,
                max: MAX_FRAME_LEN,
            });
        }
        let needed = 4 + len;
        while self.buf.len() < needed {
            match self.stream.recv().await {
                Some(chunk) => self.buf.extend_from_slice(&chunk),
                None => return Err(RpcError::UnexpectedEof),
            }
        }
        let frame_res = if is_binary {
            if len < 2 {
                Err(RpcError::Io(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "truncated binary RPC frame",
                )))
            } else {
                let meta_len = u16::from_be_bytes([self.buf[4], self.buf[5]]) as usize;
                if 2 + meta_len > len {
                    Err(RpcError::Io(std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        "binary RPC metadata length exceeds frame size",
                    )))
                } else {
                    let meta_json = self.buf[6..6 + meta_len].to_vec();
                    let payload = self.buf[6 + meta_len..needed].to_vec();
                    Ok(RawFrame::Binary { meta_json, payload })
                }
            }
        } else {
            Ok(RawFrame::Json(self.buf[4..needed].to_vec()))
        };
        self.buf.drain(..needed);
        if self.buf.is_empty() && self.buf.capacity() > 256 * 1024 {
            self.buf.shrink_to(64 * 1024);
        }
        frame_res.map(Some)
    }

    /// Gracefully close the sending half of the underlying tunnel stream.
    pub async fn close(&mut self) {
        self.stream.close().await;
    }

    /// Unwrap the underlying `TunnelTcpStream`.
    pub fn into_inner(self) -> TunnelTcpStream {
        self.stream
    }

    async fn recv_typed<T: DeserializeOwned>(&mut self) -> Result<Option<T>, RpcError> {
        match self.recv_frame_raw().await? {
            None => Ok(None),
            Some(RawFrame::Json(payload)) => Ok(Some(decode_frame(&payload)?)),
            Some(RawFrame::Binary { .. }) => Err(RpcError::UnexpectedResponse),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::time::Duration;

    use p2p_proto::RpcOp;
    use p2p_tunnel::{in_memory_pair, FaultConfig, IncomingStreamEvent, TunnelConfig, TunnelSession};

    #[tokio::test]
    async fn tunnel_frame_stream_shrinks_buffer_after_large_frame() {
        let (t_a, t_b) = in_memory_pair(FaultConfig::default(), FaultConfig::default());
        let cfg = TunnelConfig {
            psk: [0x3Cu8; 32],
            handshake_timeout: Duration::from_secs(5),
            ..TunnelConfig::default()
        };
        let (init_res, resp_res) = tokio::join!(
            TunnelSession::connect_initiator(Arc::new(t_a), cfg.clone()),
            TunnelSession::accept_responder(Arc::new(t_b), cfg),
        );
        let (client_sess, _client_rx) = init_res.expect("initiator connect");
        let (server_sess, mut server_rx) = resp_res.expect("responder accept");

        let client_stream = client_sess.open_tcp(0).await.expect("open tcp");
        let server_stream = tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                if let Some(IncomingStreamEvent::TcpOpen { stream, .. }) = server_rx.recv().await {
                    break stream;
                }
            }
        })
        .await
        .expect("server received TcpOpen");

        let mut tx = TunnelFrameStream::new(client_stream);
        let mut rx = TunnelFrameStream::new(server_stream);

        let large_req = RpcRequest {
            id: 7,
            op: RpcOp::WriteChunk {
                path: "/tmp/big.bin".to_string(),
                offset: 0,
                data_b64: "A".repeat(320 * 1024),
                truncate: true,
                sha256_final: None,
            },
        };
        let send_task = tokio::spawn(async move {
            tx.send_request(&large_req).await.expect("send large frame");
            tx
        });

        let got = rx
            .recv_request()
            .await
            .expect("recv large frame")
            .expect("frame present");
        assert_eq!(got.id, 7);
        assert!(rx.buf.is_empty());
        assert!(
            rx.buf.capacity() <= 256 * 1024,
            "expected buf capacity to shrink after >256KiB frame, got {}",
            rx.buf.capacity()
        );

        let _tx = send_task.await.expect("send task");
        client_sess.close().await;
        server_sess.close().await;
    }

    #[tokio::test]
    async fn binary_frame_v2_and_json_roundtrip_on_same_tunnel_stream() {
        let meta = BinaryReadChunkMeta {
            id: 42,
            ok: true,
            offset: 1024,
            eof: false,
            total_size: 4096,
        };
        let raw_bytes: Vec<u8> = (0..512).map(|i| (i % 256) as u8).collect();
        let encoded = encode_binary_frame(&meta, &raw_bytes).expect("encode binary frame");
        let header = u32::from_be_bytes([encoded[0], encoded[1], encoded[2], encoded[3]]);
        assert_ne!(header & BINARY_FRAME_FLAG, 0, "bit 31 must be set");
        let total_len = (header & !BINARY_FRAME_FLAG) as usize;
        assert_eq!(total_len + 4, encoded.len());

        let (t_a, t_b) = in_memory_pair(FaultConfig::default(), FaultConfig::default());
        let cfg = TunnelConfig {
            psk: [0x5Au8; 32],
            handshake_timeout: Duration::from_secs(5),
            ..TunnelConfig::default()
        };
        let (init_res, resp_res) = tokio::join!(
            TunnelSession::connect_initiator(Arc::new(t_a), cfg.clone()),
            TunnelSession::accept_responder(Arc::new(t_b), cfg),
        );
        let (client_sess, _client_rx) = init_res.expect("initiator connect");
        let (server_sess, mut server_rx) = resp_res.expect("responder accept");

        let client_stream = client_sess.open_tcp(0).await.expect("open tcp");
        let server_stream = tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                if let Some(IncomingStreamEvent::TcpOpen { stream, .. }) = server_rx.recv().await {
                    break stream;
                }
            }
        })
        .await
        .expect("server received TcpOpen");

        let mut tx = TunnelFrameStream::new(client_stream);
        let mut rx = TunnelFrameStream::new(server_stream);

        let json_req = RpcRequest {
            id: 1,
            op: RpcOp::ListRoots,
        };
        let thumb_meta = BinaryThumbnailMeta {
            id: 43,
            ok: true,
            mime: "image/jpeg".to_string(),
            width: 160,
            height: 90,
        };
        let fake_jpeg = vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10, 0x4A, 0x46, 0x49, 0x46];
        let json_resp = RpcResponse {
            id: 44,
            ok: true,
            error: None,
            data: Some(p2p_proto::RpcData::Unit),
        };

        let meta_send = meta.clone();
        let raw_send = raw_bytes.clone();
        let thumb_meta_send = thumb_meta.clone();
        let jpeg_send = fake_jpeg.clone();
        let req_send = json_req.clone();
        let resp_send = json_resp.clone();

        let send_task = tokio::spawn(async move {
            tx.send_request(&req_send).await.expect("send json req");
            tx.send_binary_frame(&meta_send, &raw_send)
                .await
                .expect("send binary chunk");
            tx.send_binary_frame(&thumb_meta_send, &jpeg_send)
                .await
                .expect("send binary thumb");
            tx.send_response(&resp_send).await.expect("send json resp");
            tx
        });

        // 1. Legacy JSON request decoded seamlessly via recv_request.
        let got_req = rx
            .recv_request()
            .await
            .expect("recv json req")
            .expect("present");
        assert_eq!(got_req, json_req);

        // 2. Binary ReadChunk frame decoded via recv_frame_raw.
        match rx
            .recv_frame_raw()
            .await
            .expect("recv binary chunk")
            .expect("present")
        {
            RawFrame::Binary { meta_json, payload } => {
                let decoded_meta: BinaryReadChunkMeta =
                    serde_json::from_slice(&meta_json).expect("decode chunk meta");
                assert_eq!(decoded_meta, meta);
                assert_eq!(payload, raw_bytes);
            }
            other => panic!("expected Binary frame, got {other:?}"),
        }

        // 3. Binary Thumbnail frame decoded via recv_frame_raw.
        match rx
            .recv_frame_raw()
            .await
            .expect("recv binary thumb")
            .expect("present")
        {
            RawFrame::Binary { meta_json, payload } => {
                let decoded_meta: BinaryThumbnailMeta =
                    serde_json::from_slice(&meta_json).expect("decode thumb meta");
                assert_eq!(decoded_meta, thumb_meta);
                assert_eq!(payload, fake_jpeg);
            }
            other => panic!("expected Binary frame, got {other:?}"),
        }

        // 4. Subsequent legacy JSON response decoded cleanly via recv_response.
        let got_resp = rx
            .recv_response()
            .await
            .expect("recv json resp")
            .expect("present");
        assert_eq!(got_resp, json_resp);

        let _tx = send_task.await.expect("send task");
        client_sess.close().await;
        server_sess.close().await;
    }
}
