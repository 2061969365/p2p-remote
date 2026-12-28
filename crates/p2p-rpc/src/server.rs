//! Server loop servicing framed RPC requests on a multiplexed tunnel stream.

use std::sync::Arc;

use p2p_proto::{RpcData, RpcOp, RpcResponse};
use p2p_tunnel::TunnelTcpStream;
use tracing::debug;

use crate::error::RpcError;
use crate::fs_server::{handle_fs_op, FsPolicy};
use crate::power_server::{
    handle_power_action_async_with_confirmation, PowerConfirmPolicy, PowerExecutor, PowerPolicy,
};
use crate::wire::TunnelFrameStream;

/// Service sequential RPC requests on a `CONTROL_RPC_RULE_IDX` tunnel stream until EOF.
pub async fn handle_rpc_stream(
    stream: TunnelTcpStream,
    fs_policy: FsPolicy,
    power_policy: PowerPolicy,
    executor: Arc<dyn PowerExecutor>,
) -> Result<(), RpcError> {
    handle_rpc_stream_with_confirmation(
        stream,
        fs_policy,
        power_policy,
        PowerConfirmPolicy::none(),
        executor,
    )
    .await
}

/// Service RPC requests with an optional server-side expected confirmation token.
pub async fn handle_rpc_stream_with_confirmation(
    stream: TunnelTcpStream,
    fs_policy: FsPolicy,
    power_policy: PowerPolicy,
    power_confirmation: PowerConfirmPolicy,
    executor: Arc<dyn PowerExecutor>,
) -> Result<(), RpcError> {
    let mut framed = TunnelFrameStream::new(stream);
    while let Some(req) = framed.recv_request().await? {
        debug!(id = req.id, "Handling RPC request");
        let outcome: Result<RpcData, String> = match req.op {
            RpcOp::PowerAction {
                action,
                delay_secs,
                confirm_token,
            } => handle_power_action_async_with_confirmation(
                power_policy.clone(),
                power_confirmation.clone(),
                Arc::clone(&executor),
                action,
                delay_secs,
                confirm_token,
            )
            .await
            .map(|result| RpcData::Power { result }),
            other => match handle_fs_op(&fs_policy, other).await {
                Some(res) => res,
                None => Err("unsupported RPC operation".to_string()),
            },
        };

        let resp = match outcome {
            Ok(data) => RpcResponse {
                id: req.id,
                ok: true,
                error: None,
                data: Some(data),
            },
            Err(err) => RpcResponse {
                id: req.id,
                ok: false,
                error: Some(err),
                data: None,
            },
        };

        framed.send_response(&resp).await?;
    }
    Ok(())
}
