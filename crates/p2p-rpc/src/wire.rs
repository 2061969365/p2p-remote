//! Length-prefixed (`u32` big-endian) JSON wire framing for RPC messages.

use p2p_proto::{RpcRequest, RpcResponse};
use p2p_tunnel::TunnelTcpStream;
use serde::de::DeserializeOwned;
use serde::Serialize;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use crate::error::RpcError;

/// Maximum serialized RPC frame payload size (4 MiB).
pub const MAX_FRAME_LEN: usize = 4 * 1024 * 1024;

/// Initial chunk size when incrementally reading an untrusted frame payload (64 KiB).
const FRAME_READ_CHUNK: usize = 64 * 1024;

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

    /// Gracefully close the sending half of the underlying tunnel stream.
    pub async fn close(&mut self) {
        self.stream.close().await;
    }

    /// Unwrap the underlying `TunnelTcpStream`.
    pub fn into_inner(self) -> TunnelTcpStream {
        self.stream
    }

    async fn recv_typed<T: DeserializeOwned>(&mut self) -> Result<Option<T>, RpcError> {
        while self.buf.len() < 4 {
            match self.stream.recv().await {
                Some(chunk) => self.buf.extend_from_slice(&chunk),
                None if self.buf.is_empty() => return Ok(None),
                None => return Err(RpcError::UnexpectedEof),
            }
        }
        let len = u32::from_be_bytes([self.buf[0], self.buf[1], self.buf[2], self.buf[3]]) as usize;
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
        let payload = self.buf[4..needed].to_vec();
        self.buf.drain(..needed);
        Ok(Some(decode_frame(&payload)?))
    }
}
