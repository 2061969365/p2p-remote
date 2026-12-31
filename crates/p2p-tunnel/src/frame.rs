//! Multiplexed tunnel frame codec carried inside AEAD-encrypted packets.

/// Maximum TCP stream chunk size in bytes, fitting under a 1472B UDP payload
/// after AEAD header, tag, and frame headers.
pub const MAX_STREAM_CHUNK: usize = 1180;

const FRAME_TCP_OPEN: u8 = 1;
const FRAME_TCP_OPEN_OK: u8 = 2;
const FRAME_TCP_DATA: u8 = 3;
const FRAME_TCP_ACK: u8 = 4;
const FRAME_TCP_FIN: u8 = 5;
const FRAME_TCP_RST: u8 = 6;
const FRAME_UDP_DATA: u8 = 7;
const FRAME_UDP_FEC: u8 = 8;
const FRAME_HEARTBEAT: u8 = 9;
const FRAME_HEARTBEAT_ACK: u8 = 10;
const FRAME_CLOSE: u8 = 11;
/// Fragmented UDP datagram (`0x0C`; `FRAME_CLOSE` already occupies `11` / `0x0B`).
const FRAME_UDP_FRAG: u8 = 12;
/// Receiver-reported UDP RX loss in basis points (`0..=10_000` = `0.00%..=100.00%`).
/// Sent alongside `HeartbeatAck` so Wave 28h peers ignore it without dropping RTT acks.
const FRAME_UDP_LOSS_REPORT: u8 = 13;

/// Errors produced when decoding multiplexed tunnel frames.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FrameError {
    #[error("empty frame buffer")]
    Empty,
    #[error("unknown frame type: {0}")]
    UnknownType(u8),
    #[error("truncated frame payload")]
    Truncated,
    #[error("invalid boolean value: {0}")]
    InvalidBool(u8),
    #[error("trailing bytes after frame payload")]
    LengthMismatch,
}

/// Multiplexed control, reliable TCP stream, and zero-HoL UDP frames.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Frame {
    TcpOpen {
        stream_id: u32,
        rule_idx: u16,
    },
    TcpOpenOk {
        stream_id: u32,
        ok: bool,
    },
    TcpData {
        stream_id: u32,
        seq: u32,
        data: Vec<u8>,
    },
    TcpAck {
        stream_id: u32,
        ack_seq: u32,
        window: u32,
    },
    TcpFin {
        stream_id: u32,
        seq: u32,
    },
    TcpRst {
        stream_id: u32,
    },
    UdpData {
        channel_id: u16,
        seq: u32,
        data: Vec<u8>,
    },
    UdpFec {
        channel_id: u16,
        group_id: u32,
        k: u8,
        parity: Vec<u8>,
    },
    UdpFrag {
        channel_id: u16,
        msg_id: u32,
        frag_idx: u8,
        frag_count: u8,
        payload: Vec<u8>,
    },
    Heartbeat {
        ts_us: u64,
    },
    HeartbeatAck {
        ts_us: u64,
    },
    UdpLossReport {
        loss_bps: u16,
    },
    Close,
}

/// Encode a `Frame` into big-endian wire bytes.
pub fn encode_frame(frame: &Frame) -> Vec<u8> {
    match frame {
        Frame::TcpOpen {
            stream_id,
            rule_idx,
        } => {
            let mut out = Vec::with_capacity(7);
            out.push(FRAME_TCP_OPEN);
            out.extend_from_slice(&stream_id.to_be_bytes());
            out.extend_from_slice(&rule_idx.to_be_bytes());
            out
        }
        Frame::TcpOpenOk { stream_id, ok } => {
            let mut out = Vec::with_capacity(6);
            out.push(FRAME_TCP_OPEN_OK);
            out.extend_from_slice(&stream_id.to_be_bytes());
            out.push(u8::from(*ok));
            out
        }
        Frame::TcpData {
            stream_id,
            seq,
            data,
        } => {
            let len = data.len().min(u16::MAX as usize) as u16;
            let mut out = Vec::with_capacity(11 + len as usize);
            out.push(FRAME_TCP_DATA);
            out.extend_from_slice(&stream_id.to_be_bytes());
            out.extend_from_slice(&seq.to_be_bytes());
            out.extend_from_slice(&len.to_be_bytes());
            out.extend_from_slice(&data[..len as usize]);
            out
        }
        Frame::TcpAck {
            stream_id,
            ack_seq,
            window,
        } => {
            let mut out = Vec::with_capacity(13);
            out.push(FRAME_TCP_ACK);
            out.extend_from_slice(&stream_id.to_be_bytes());
            out.extend_from_slice(&ack_seq.to_be_bytes());
            out.extend_from_slice(&window.to_be_bytes());
            out
        }
        Frame::TcpFin { stream_id, seq } => {
            let mut out = Vec::with_capacity(9);
            out.push(FRAME_TCP_FIN);
            out.extend_from_slice(&stream_id.to_be_bytes());
            out.extend_from_slice(&seq.to_be_bytes());
            out
        }
        Frame::TcpRst { stream_id } => {
            let mut out = Vec::with_capacity(5);
            out.push(FRAME_TCP_RST);
            out.extend_from_slice(&stream_id.to_be_bytes());
            out
        }
        Frame::UdpData {
            channel_id,
            seq,
            data,
        } => {
            let len = data.len().min(u16::MAX as usize) as u16;
            let mut out = Vec::with_capacity(9 + len as usize);
            out.push(FRAME_UDP_DATA);
            out.extend_from_slice(&channel_id.to_be_bytes());
            out.extend_from_slice(&seq.to_be_bytes());
            out.extend_from_slice(&len.to_be_bytes());
            out.extend_from_slice(&data[..len as usize]);
            out
        }
        Frame::UdpFec {
            channel_id,
            group_id,
            k,
            parity,
        } => {
            let len = parity.len().min(u16::MAX as usize) as u16;
            let mut out = Vec::with_capacity(10 + len as usize);
            out.push(FRAME_UDP_FEC);
            out.extend_from_slice(&channel_id.to_be_bytes());
            out.extend_from_slice(&group_id.to_be_bytes());
            out.push(*k);
            out.extend_from_slice(&len.to_be_bytes());
            out.extend_from_slice(&parity[..len as usize]);
            out
        }
        Frame::UdpFrag {
            channel_id,
            msg_id,
            frag_idx,
            frag_count,
            payload,
        } => {
            let len = payload.len().min(u16::MAX as usize) as u16;
            let mut out = Vec::with_capacity(11 + len as usize);
            out.push(FRAME_UDP_FRAG);
            out.extend_from_slice(&channel_id.to_be_bytes());
            out.extend_from_slice(&msg_id.to_be_bytes());
            out.push(*frag_idx);
            out.push(*frag_count);
            out.extend_from_slice(&len.to_be_bytes());
            out.extend_from_slice(&payload[..len as usize]);
            out
        }
        Frame::Heartbeat { ts_us } => {
            let mut out = Vec::with_capacity(9);
            out.push(FRAME_HEARTBEAT);
            out.extend_from_slice(&ts_us.to_be_bytes());
            out
        }
        Frame::HeartbeatAck { ts_us } => {
            let mut out = Vec::with_capacity(9);
            out.push(FRAME_HEARTBEAT_ACK);
            out.extend_from_slice(&ts_us.to_be_bytes());
            out
        }
        Frame::UdpLossReport { loss_bps } => {
            let mut out = Vec::with_capacity(3);
            out.push(FRAME_UDP_LOSS_REPORT);
            out.extend_from_slice(&loss_bps.min(&10_000).to_be_bytes());
            out
        }
        Frame::Close => vec![FRAME_CLOSE],
    }
}

/// Decode a `Frame` from big-endian wire bytes.
pub fn decode_frame(data: &[u8]) -> Result<Frame, FrameError> {
    if data.is_empty() {
        return Err(FrameError::Empty);
    }
    let frame_type = data[0];
    let mut r = Reader {
        buf: &data[1..],
        pos: 0,
    };

    let frame = match frame_type {
        FRAME_TCP_OPEN => Frame::TcpOpen {
            stream_id: r.read_u32()?,
            rule_idx: r.read_u16()?,
        },
        FRAME_TCP_OPEN_OK => {
            let stream_id = r.read_u32()?;
            let ok = match r.read_u8()? {
                0 => false,
                1 => true,
                v => return Err(FrameError::InvalidBool(v)),
            };
            Frame::TcpOpenOk { stream_id, ok }
        }
        FRAME_TCP_DATA => {
            let stream_id = r.read_u32()?;
            let seq = r.read_u32()?;
            let len = r.read_u16()? as usize;
            let payload = r.read_bytes(len)?.to_vec();
            Frame::TcpData {
                stream_id,
                seq,
                data: payload,
            }
        }
        FRAME_TCP_ACK => Frame::TcpAck {
            stream_id: r.read_u32()?,
            ack_seq: r.read_u32()?,
            window: r.read_u32()?,
        },
        FRAME_TCP_FIN => Frame::TcpFin {
            stream_id: r.read_u32()?,
            seq: r.read_u32()?,
        },
        FRAME_TCP_RST => Frame::TcpRst {
            stream_id: r.read_u32()?,
        },
        FRAME_UDP_DATA => {
            let channel_id = r.read_u16()?;
            let seq = r.read_u32()?;
            let len = r.read_u16()? as usize;
            let payload = r.read_bytes(len)?.to_vec();
            Frame::UdpData {
                channel_id,
                seq,
                data: payload,
            }
        }
        FRAME_UDP_FEC => {
            let channel_id = r.read_u16()?;
            let group_id = r.read_u32()?;
            let k = r.read_u8()?;
            let len = r.read_u16()? as usize;
            let parity = r.read_bytes(len)?.to_vec();
            Frame::UdpFec {
                channel_id,
                group_id,
                k,
                parity,
            }
        }
        FRAME_UDP_FRAG => {
            let channel_id = r.read_u16()?;
            let msg_id = r.read_u32()?;
            let frag_idx = r.read_u8()?;
            let frag_count = r.read_u8()?;
            let len = r.read_u16()? as usize;
            let payload = r.read_bytes(len)?.to_vec();
            Frame::UdpFrag {
                channel_id,
                msg_id,
                frag_idx,
                frag_count,
                payload,
            }
        }
        FRAME_HEARTBEAT => Frame::Heartbeat {
            ts_us: r.read_u64()?,
        },
        FRAME_HEARTBEAT_ACK => Frame::HeartbeatAck {
            ts_us: r.read_u64()?,
        },
        FRAME_UDP_LOSS_REPORT => Frame::UdpLossReport {
            loss_bps: r.read_u16()?.min(10_000),
        },
        FRAME_CLOSE => Frame::Close,
        other => return Err(FrameError::UnknownType(other)),
    };

    if r.pos != r.buf.len() {
        return Err(FrameError::LengthMismatch);
    }
    Ok(frame)
}

struct Reader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn read_bytes(&mut self, n: usize) -> Result<&'a [u8], FrameError> {
        let end = self.pos.checked_add(n).ok_or(FrameError::Truncated)?;
        if end > self.buf.len() {
            return Err(FrameError::Truncated);
        }
        let slice = &self.buf[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    fn read_u8(&mut self) -> Result<u8, FrameError> {
        Ok(self.read_bytes(1)?[0])
    }

    fn read_u16(&mut self) -> Result<u16, FrameError> {
        let b = self.read_bytes(2)?;
        Ok(u16::from_be_bytes([b[0], b[1]]))
    }

    fn read_u32(&mut self) -> Result<u32, FrameError> {
        let b = self.read_bytes(4)?;
        Ok(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn read_u64(&mut self) -> Result<u64, FrameError> {
        let b = self.read_bytes(8)?;
        Ok(u64::from_be_bytes([
            b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        ]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn udp_frag_roundtrip() {
        let frame = Frame::UdpFrag {
            channel_id: 42,
            msg_id: 0xDEAD_BEEF,
            frag_idx: 1,
            frag_count: 4,
            payload: vec![0xAB; 1150],
        };
        let encoded = encode_frame(&frame);
        assert_eq!(encoded[0], FRAME_UDP_FRAG);
        let decoded = decode_frame(&encoded).expect("decode UdpFrag");
        assert_eq!(decoded, frame);
    }

    #[test]
    fn wave28i_udp_loss_report_roundtrip_and_heartbeat_ack_exact_9_bytes() {
        let ack = encode_frame(&Frame::HeartbeatAck { ts_us: 123_456 });
        assert_eq!(ack.len(), 9);
        assert_eq!(ack[0], FRAME_HEARTBEAT_ACK);
        let mut oversized_ack = ack.clone();
        oversized_ack.extend_from_slice(&[0u8, 0u8]);
        assert!(matches!(
            decode_frame(&oversized_ack),
            Err(FrameError::LengthMismatch)
        ));

        for bps in [0u16, 250, 2500, 10_000] {
            let encoded = encode_frame(&Frame::UdpLossReport { loss_bps: bps });
            assert_eq!(encoded.len(), 3);
            assert_eq!(encoded[0], FRAME_UDP_LOSS_REPORT);
            assert_eq!(
                decode_frame(&encoded).expect("decode UdpLossReport"),
                Frame::UdpLossReport { loss_bps: bps }
            );
        }
        let clamped = encode_frame(&Frame::UdpLossReport { loss_bps: 15_000 });
        assert_eq!(
            decode_frame(&clamped).expect("decode clamped UdpLossReport"),
            Frame::UdpLossReport { loss_bps: 10_000 }
        );
    }
}
