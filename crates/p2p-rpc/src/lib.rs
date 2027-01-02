//! Remote file management and power-control RPC over encrypted P2P tunnels.

pub mod error;
pub mod fs_client;
pub mod fs_server;
pub mod power_server;
pub mod server;
pub mod wire;

pub use error::RpcError;
pub use fs_client::{ReadChunkPayload, RpcClient, ThumbnailPayload, DEFAULT_CHUNK_SIZE};
pub use fs_server::{
    discover_os_roots, FsPolicy, RawChunkData, RawThumbnailData, MAX_READ_CHUNK_LEN,
    MAX_WRITE_CHUNK_LEN,
};
pub use power_server::{
    format_power_command, handle_power_action_async, handle_power_action_async_with_confirmation,
    handle_power_action_with_confirmation, OsPowerExecutor, PowerConfirmPolicy, PowerExecutor,
    PowerPolicy,
};
pub use server::{handle_rpc_stream, handle_rpc_stream_with_confirmation};
pub use wire::{
    decode_frame, encode_binary_frame, encode_frame, recv_request, recv_response, send_request,
    send_response, BinaryReadChunkMeta, BinaryThumbnailMeta, RawFrame, TunnelFrameStream,
    BINARY_FRAME_FLAG, MAX_FRAME_LEN,
};
