//! Ephemeral X25519 + PSK mutual HMAC-SHA256 handshake, HKDF-SHA256 key
//! derivation, ChaCha20-Poly1305 AEAD framing, and 4096-packet anti-replay window.

use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use base64::Engine;
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce};
use hkdf::Hkdf;
use hmac::{Hmac, Mac};
use rand::rngs::OsRng;
use rand::RngCore;
use sha2::Sha256;
use x25519_dalek::{PublicKey, StaticSecret};

type HmacSha256 = Hmac<Sha256>;

/// Required pre-shared key length in bytes.
pub const PSK_LEN: usize = 32;

/// Handshake packet magic prefix.
pub const HANDSHAKE_MAGIC: [u8; 4] = *b"P2PH";
/// Handshake initiation message type.
pub const HANDSHAKE_INIT: u8 = 1;
/// Handshake response message type.
pub const HANDSHAKE_RESP: u8 = 2;

/// Encrypted data packet magic prefix.
pub const DATA_MAGIC: [u8; 4] = *b"P2PD";
/// ChaCha20-Poly1305 authentication tag length in bytes.
pub const AEAD_TAG_LEN: usize = 16;

/// Size of the authenticated data packet header: magic(4) + session_id(4) + seq(8).
pub const DATA_HEADER_LEN: usize = 4 + 4 + 8;

/// Size of a handshake packet: magic(4) + type(1) + session_id(4) + pubkey(32) + nonce(16) + hmac(32).
pub const HANDSHAKE_PACKET_LEN: usize = 4 + 1 + 4 + 32 + 16 + 32;
const HANDSHAKE_BODY_LEN: usize = 4 + 1 + 4 + 32 + 16;
const NONCE_LEN: usize = 16;
const HMAC_LEN: usize = 32;
const REPLAY_WINDOW_WORDS: usize = 64;
const REPLAY_WINDOW_SIZE: u64 = (REPLAY_WINDOW_WORDS as u64) * 64; // 4096 packets

const INFO_I2R_PREFIX: &[u8] = b"p2p-remote-v1-i2r";
const INFO_R2I_PREFIX: &[u8] = b"p2p-remote-v1-r2i";

/// Errors produced by cryptographic handshake, AEAD, and replay protection.
#[derive(Debug, Clone, thiserror::Error)]
pub enum CryptoError {
    #[error("invalid PSK base64 encoding: {0}")]
    InvalidPskBase64(String),
    #[error("invalid PSK length: expected {PSK_LEN} bytes, got {0}")]
    InvalidPskLength(usize),
    #[error("invalid or truncated packet header")]
    InvalidHeader,
    #[error("unexpected handshake message type: {0}")]
    InvalidMessageType(u8),
    #[error("session id mismatch")]
    SessionMismatch,
    #[error("handshake authentication failed")]
    InvalidMac,
    #[error("AEAD encryption failed")]
    EncryptFailed,
    #[error("AEAD decryption failed")]
    DecryptFailed,
    #[error("replayed or stale packet sequence number")]
    ReplayDetected,
    #[error("sequence counter exhausted")]
    CounterExhausted,
}

/// Decode a standard base64-encoded 32-byte PSK.
pub fn decode_psk_base64(input: &str) -> Result<[u8; PSK_LEN], CryptoError> {
    let bytes = BASE64_STANDARD
        .decode(input.trim())
        .map_err(|e| CryptoError::InvalidPskBase64(e.to_string()))?;
    if bytes.len() != PSK_LEN {
        return Err(CryptoError::InvalidPskLength(bytes.len()));
    }
    let mut psk = [0u8; PSK_LEN];
    psk.copy_from_slice(&bytes);
    Ok(psk)
}

/// Generate a random 32-byte PSK encoded as standard base64.
pub fn generate_psk_base64() -> String {
    let mut psk = [0u8; PSK_LEN];
    OsRng.fill_bytes(&mut psk);
    BASE64_STANDARD.encode(psk)
}

/// Return true if `data` starts with the handshake magic and a known handshake type.
pub fn is_handshake_packet(data: &[u8]) -> bool {
    data.len() >= 5
        && data[..4] == HANDSHAKE_MAGIC
        && (data[4] == HANDSHAKE_INIT || data[4] == HANDSHAKE_RESP)
}

/// Return true if `data` starts with the data magic and is long enough for header + tag.
pub fn is_data_packet(data: &[u8]) -> bool {
    data.len() >= DATA_HEADER_LEN + AEAD_TAG_LEN && data[..4] == DATA_MAGIC
}

/// Sliding 4096-packet anti-replay bitmap window (`[u64; 64]`).
#[derive(Debug, Clone)]
struct ReplayWindow {
    highest: u64,
    bitmap: [u64; REPLAY_WINDOW_WORDS],
}

impl Default for ReplayWindow {
    fn default() -> Self {
        Self {
            highest: 0,
            bitmap: [0u64; REPLAY_WINDOW_WORDS],
        }
    }
}

impl ReplayWindow {
    fn is_set(&self, diff: u64) -> bool {
        let word = (diff / 64) as usize;
        let bit = diff % 64;
        (self.bitmap[word] & (1u64 << bit)) != 0
    }

    fn set_bit(&mut self, diff: u64) {
        let word = (diff / 64) as usize;
        let bit = diff % 64;
        self.bitmap[word] |= 1u64 << bit;
    }

    fn shift_left(&mut self, shift: u64) {
        if shift >= REPLAY_WINDOW_SIZE {
            self.bitmap = [0u64; REPLAY_WINDOW_WORDS];
            return;
        }
        let word_shift = (shift / 64) as usize;
        let bit_shift = (shift % 64) as u32;
        for i in (0..REPLAY_WINDOW_WORDS).rev() {
            if i < word_shift {
                self.bitmap[i] = 0;
            } else if bit_shift == 0 {
                self.bitmap[i] = self.bitmap[i - word_shift];
            } else {
                let lo = self.bitmap[i - word_shift] << bit_shift;
                let hi = if i > word_shift {
                    self.bitmap[i - word_shift - 1] >> (64 - bit_shift)
                } else {
                    0
                };
                self.bitmap[i] = lo | hi;
            }
        }
    }

    fn check(&self, seq: u64) -> bool {
        if seq == 0 {
            return false;
        }
        if seq > self.highest {
            return true;
        }
        let diff = self.highest - seq;
        if diff >= REPLAY_WINDOW_SIZE {
            return false;
        }
        !self.is_set(diff)
    }

    fn accept(&mut self, seq: u64) {
        if seq == 0 {
            return;
        }
        if seq > self.highest {
            let shift = seq - self.highest;
            self.shift_left(shift);
            self.bitmap[0] |= 1;
            self.highest = seq;
        } else {
            let diff = self.highest - seq;
            if diff < REPLAY_WINDOW_SIZE {
                self.set_bit(diff);
            }
        }
    }
}

/// Directional ChaCha20-Poly1305 AEAD cipher with monotonic counter and anti-replay window.
pub struct SessionCipher {
    tx_cipher: ChaCha20Poly1305,
    rx_cipher: ChaCha20Poly1305,
    tx_seq: u64,
    replay: ReplayWindow,
    session_id: u32,
}

impl SessionCipher {
    fn new(tx_key: [u8; 32], rx_key: [u8; 32], session_id: u32) -> Self {
        Self {
            tx_cipher: ChaCha20Poly1305::new(Key::from_slice(&tx_key)),
            rx_cipher: ChaCha20Poly1305::new(Key::from_slice(&rx_key)),
            tx_seq: 0,
            replay: ReplayWindow::default(),
            session_id,
        }
    }

    /// Return the negotiated session identifier.
    pub fn session_id(&self) -> u32 {
        self.session_id
    }

    /// Seal `plaintext` into:
    /// `DATA_MAGIC(4) || session_id(4 BE) || seq(8 BE) || ciphertext_with_tag`.
    pub fn seal(&mut self, plaintext: &[u8]) -> Result<Vec<u8>, CryptoError> {
        let seq = self
            .tx_seq
            .checked_add(1)
            .ok_or(CryptoError::CounterExhausted)?;
        self.tx_seq = seq;

        let mut header = [0u8; DATA_HEADER_LEN];
        header[0..4].copy_from_slice(&DATA_MAGIC);
        header[4..8].copy_from_slice(&self.session_id.to_be_bytes());
        header[8..16].copy_from_slice(&seq.to_be_bytes());

        let nonce_bytes = seq_to_nonce(seq);
        let ciphertext = self
            .tx_cipher
            .encrypt(
                Nonce::from_slice(&nonce_bytes),
                Payload {
                    msg: plaintext,
                    aad: &header,
                },
            )
            .map_err(|_| CryptoError::EncryptFailed)?;

        let mut out = Vec::with_capacity(DATA_HEADER_LEN + ciphertext.len());
        out.extend_from_slice(&header);
        out.extend_from_slice(&ciphertext);
        Ok(out)
    }

    /// Validate header, check anti-replay window, decrypt AEAD with header as AAD,
    /// and update the anti-replay window only after authentication succeeds.
    pub fn open(&mut self, packet: &[u8]) -> Result<(u64, Vec<u8>), CryptoError> {
        if packet.len() < DATA_HEADER_LEN + AEAD_TAG_LEN {
            return Err(CryptoError::InvalidHeader);
        }
        if packet[..4] != DATA_MAGIC {
            return Err(CryptoError::InvalidHeader);
        }
        let sid = u32::from_be_bytes(
            packet[4..8]
                .try_into()
                .map_err(|_| CryptoError::InvalidHeader)?,
        );
        if sid != self.session_id {
            return Err(CryptoError::SessionMismatch);
        }
        let seq = u64::from_be_bytes(
            packet[8..16]
                .try_into()
                .map_err(|_| CryptoError::InvalidHeader)?,
        );
        if !self.replay.check(seq) {
            return Err(CryptoError::ReplayDetected);
        }

        let header = &packet[..DATA_HEADER_LEN];
        let ciphertext = &packet[DATA_HEADER_LEN..];
        let nonce_bytes = seq_to_nonce(seq);
        let plaintext = self
            .rx_cipher
            .decrypt(
                Nonce::from_slice(&nonce_bytes),
                Payload {
                    msg: ciphertext,
                    aad: header,
                },
            )
            .map_err(|_| CryptoError::DecryptFailed)?;

        self.replay.accept(seq);
        Ok((seq, plaintext))
    }
}

fn seq_to_nonce(seq: u64) -> [u8; 12] {
    let mut nonce = [0u8; 12];
    nonce[4..12].copy_from_slice(&seq.to_be_bytes());
    nonce
}

fn derive_directional_keys(
    psk: &[u8; PSK_LEN],
    dh_shared: &[u8; 32],
    session_id: u32,
    init_nonce: &[u8; NONCE_LEN],
    resp_nonce: &[u8; NONCE_LEN],
) -> ([u8; 32], [u8; 32]) {
    let hk = Hkdf::<Sha256>::new(Some(psk), dh_shared);

    let mut info_i2r = Vec::with_capacity(INFO_I2R_PREFIX.len() + 4 + NONCE_LEN * 2);
    info_i2r.extend_from_slice(INFO_I2R_PREFIX);
    info_i2r.extend_from_slice(&session_id.to_be_bytes());
    info_i2r.extend_from_slice(init_nonce);
    info_i2r.extend_from_slice(resp_nonce);

    let mut info_r2i = Vec::with_capacity(INFO_R2I_PREFIX.len() + 4 + NONCE_LEN * 2);
    info_r2i.extend_from_slice(INFO_R2I_PREFIX);
    info_r2i.extend_from_slice(&session_id.to_be_bytes());
    info_r2i.extend_from_slice(init_nonce);
    info_r2i.extend_from_slice(resp_nonce);

    let mut key_i2r = [0u8; 32];
    let mut key_r2i = [0u8; 32];
    hk.expand(&info_i2r, &mut key_i2r)
        .expect("HKDF expand 32 bytes cannot fail");
    hk.expand(&info_r2i, &mut key_r2i)
        .expect("HKDF expand 32 bytes cannot fail");
    (key_i2r, key_r2i)
}

/// Ephemeral X25519 + PSK handshake state for either initiator or responder.
pub struct HandshakeState {
    psk: [u8; PSK_LEN],
    secret: StaticSecret,
    public: PublicKey,
    nonce: [u8; NONCE_LEN],
    session_id: u32,
}

impl HandshakeState {
    /// Create a new initiator handshake state with a fresh ephemeral X25519 keypair.
    pub fn new_initiator(psk: [u8; PSK_LEN]) -> Self {
        let secret = StaticSecret::random_from_rng(OsRng);
        let public = PublicKey::from(&secret);
        let mut nonce = [0u8; NONCE_LEN];
        OsRng.fill_bytes(&mut nonce);
        let mut sid_bytes = [0u8; 4];
        OsRng.fill_bytes(&mut sid_bytes);
        let session_id = u32::from_be_bytes(sid_bytes);
        Self {
            psk,
            secret,
            public,
            nonce,
            session_id,
        }
    }

    /// Create a new responder handshake state with a fresh ephemeral X25519 keypair.
    pub fn new_responder(psk: [u8; PSK_LEN]) -> Self {
        Self::new_initiator(psk)
    }

    /// Return the local session id generated for this handshake state.
    pub fn session_id(&self) -> u32 {
        self.session_id
    }

    /// Build the handshake INIT packet:
    /// `P2PH(4) || INIT(1) || session_id(4) || pubkey(32) || nonce(16) || hmac_sha256(32)`.
    pub fn build_init(&self) -> Vec<u8> {
        let mut pkt = Vec::with_capacity(HANDSHAKE_PACKET_LEN);
        pkt.extend_from_slice(&HANDSHAKE_MAGIC);
        pkt.push(HANDSHAKE_INIT);
        pkt.extend_from_slice(&self.session_id.to_be_bytes());
        pkt.extend_from_slice(self.public.as_bytes());
        pkt.extend_from_slice(&self.nonce);

        let mut mac =
            <HmacSha256 as Mac>::new_from_slice(&self.psk).expect("HMAC accepts any key length");
        mac.update(&pkt);
        pkt.extend_from_slice(&mac.finalize().into_bytes());
        pkt
    }

    /// Validate an incoming INIT packet and return `(resp_packet, responder_cipher)`.
    pub fn handle_init(&self, packet: &[u8]) -> Result<(Vec<u8>, SessionCipher), CryptoError> {
        if packet.len() != HANDSHAKE_PACKET_LEN {
            return Err(CryptoError::InvalidHeader);
        }
        if packet[..4] != HANDSHAKE_MAGIC {
            return Err(CryptoError::InvalidHeader);
        }
        if packet[4] != HANDSHAKE_INIT {
            return Err(CryptoError::InvalidMessageType(packet[4]));
        }

        let body = &packet[..HANDSHAKE_BODY_LEN];
        let tag = &packet[HANDSHAKE_BODY_LEN..HANDSHAKE_BODY_LEN + HMAC_LEN];

        let mut mac =
            <HmacSha256 as Mac>::new_from_slice(&self.psk).expect("HMAC accepts any key length");
        mac.update(body);
        mac.verify_slice(tag).map_err(|_| CryptoError::InvalidMac)?;

        let init_session_id = u32::from_be_bytes(
            packet[5..9]
                .try_into()
                .map_err(|_| CryptoError::InvalidHeader)?,
        );
        let init_pub_bytes: [u8; 32] = packet[9..41]
            .try_into()
            .map_err(|_| CryptoError::InvalidHeader)?;
        let init_nonce: [u8; NONCE_LEN] = packet[41..57]
            .try_into()
            .map_err(|_| CryptoError::InvalidHeader)?;

        let init_pub = PublicKey::from(init_pub_bytes);
        let dh = self.secret.diffie_hellman(&init_pub);
        let (key_i2r, key_r2i) = derive_directional_keys(
            &self.psk,
            dh.as_bytes(),
            init_session_id,
            &init_nonce,
            &self.nonce,
        );

        let mut resp = Vec::with_capacity(HANDSHAKE_PACKET_LEN);
        resp.extend_from_slice(&HANDSHAKE_MAGIC);
        resp.push(HANDSHAKE_RESP);
        resp.extend_from_slice(&init_session_id.to_be_bytes());
        resp.extend_from_slice(self.public.as_bytes());
        resp.extend_from_slice(&self.nonce);

        let mut resp_mac =
            <HmacSha256 as Mac>::new_from_slice(&self.psk).expect("HMAC accepts any key length");
        resp_mac.update(&resp);
        resp_mac.update(&init_pub_bytes);
        resp_mac.update(&init_nonce);
        resp.extend_from_slice(&resp_mac.finalize().into_bytes());

        // Responder transmits on r2i and receives on i2r.
        let cipher = SessionCipher::new(key_r2i, key_i2r, init_session_id);
        Ok((resp, cipher))
    }

    /// Validate an incoming RESP packet and return `initiator_cipher`.
    pub fn handle_resp(&self, packet: &[u8]) -> Result<SessionCipher, CryptoError> {
        if packet.len() != HANDSHAKE_PACKET_LEN {
            return Err(CryptoError::InvalidHeader);
        }
        if packet[..4] != HANDSHAKE_MAGIC {
            return Err(CryptoError::InvalidHeader);
        }
        if packet[4] != HANDSHAKE_RESP {
            return Err(CryptoError::InvalidMessageType(packet[4]));
        }

        let resp_session_id = u32::from_be_bytes(
            packet[5..9]
                .try_into()
                .map_err(|_| CryptoError::InvalidHeader)?,
        );
        if resp_session_id != self.session_id {
            return Err(CryptoError::SessionMismatch);
        }

        let body = &packet[..HANDSHAKE_BODY_LEN];
        let tag = &packet[HANDSHAKE_BODY_LEN..HANDSHAKE_BODY_LEN + HMAC_LEN];

        let mut mac =
            <HmacSha256 as Mac>::new_from_slice(&self.psk).expect("HMAC accepts any key length");
        mac.update(body);
        mac.update(self.public.as_bytes());
        mac.update(&self.nonce);
        mac.verify_slice(tag).map_err(|_| CryptoError::InvalidMac)?;

        let resp_pub_bytes: [u8; 32] = packet[9..41]
            .try_into()
            .map_err(|_| CryptoError::InvalidHeader)?;
        let resp_nonce: [u8; NONCE_LEN] = packet[41..57]
            .try_into()
            .map_err(|_| CryptoError::InvalidHeader)?;

        let resp_pub = PublicKey::from(resp_pub_bytes);
        let dh = self.secret.diffie_hellman(&resp_pub);
        let (key_i2r, key_r2i) = derive_directional_keys(
            &self.psk,
            dh.as_bytes(),
            self.session_id,
            &self.nonce,
            &resp_nonce,
        );

        // Initiator transmits on i2r and receives on r2i.
        Ok(SessionCipher::new(key_i2r, key_r2i, self.session_id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replay_window_4096_reordering_and_bounds() {
        let mut w = ReplayWindow::default();
        assert!(!w.check(0));

        // Jump to seq 5000.
        assert!(w.check(5000));
        w.accept(5000);
        assert!(!w.check(5000));

        // Window boundary: delta = 4095 accepted; delta = 4096 rejected.
        assert!(w.check(5000 - 4095));
        assert!(!w.check(5000 - 4096));
        w.accept(5000 - 4095);
        assert!(!w.check(5000 - 4095));

        // Cross-word boundaries inside [905, 5000].
        for seq in [4999, 4937, 4936, 4935, 4872, 4744, 4616, 4552, 906] {
            assert!(w.check(seq), "expected seq {seq} to be accepted");
            w.accept(seq);
            assert!(!w.check(seq), "expected duplicate seq {seq} to be rejected");
        }

        // Advance by 65 (word_shift=1, bit_shift=1) and confirm shifted bits remain rejected.
        assert!(w.check(5065));
        w.accept(5065);
        assert!(!w.check(5000));
        assert!(!w.check(4936));
        assert!(!w.check(969)); // diff = 4096
        assert!(w.check(970)); // diff = 4095
        assert!(!w.check(905)); // previously accepted & now outside window

        // Exact shift = 64.
        w.accept(5129);
        assert!(!w.check(5065));
        assert!(w.check(5128));

        // Jump >= 4096 clears old window.
        w.accept(20000);
        assert!(!w.check(20000 - 4096)); // diff = 4096
        assert!(w.check(20000 - 4095)); // diff = 4095
    }
}
