use serde::{Deserialize, Serialize};

use crate::rpc::{PowerActionKind, PowerResult, RpcData, RpcOp};
use crate::types::{DeviceInfo, LinkStatus, NetworkConfig, UpdateStage};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerEndpointInfo {
    pub device_id: String,
    pub nat_type: String,
    pub port_step: i32,
    pub ipv4_candidates: Vec<String>,
    pub ipv6_candidates: Vec<String>,
    pub online: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AgentToController {
    Register {
        device: DeviceInfo,
        token: String,
    },
    Heartbeat {
        device: DeviceInfo,
    },
    PunchOffer {
        to_device_id: String,
        session_id: String,
        psk_hint: String,
        candidates: Vec<String>,
        ipv6_candidates: Vec<String>,
        nat_type: String,
        port_step: i32,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        force_repunch: bool,
    },
    PunchAnswer {
        to_device_id: String,
        session_id: String,
        candidates: Vec<String>,
        ipv6_candidates: Vec<String>,
        nat_type: String,
        port_step: i32,
    },
    LinkReport {
        links: Vec<LinkStatus>,
    },
    FileProxyResponse {
        request_id: String,
        ok: bool,
        #[serde(default)]
        error: Option<String>,
        #[serde(default)]
        data: Option<RpcData>,
    },
    UpdateProgress {
        job_id: String,
        stage: UpdateStage,
        #[serde(default)]
        progress_pct: Option<u8>,
        #[serde(default)]
        downloaded_bytes: Option<u64>,
        #[serde(default)]
        total_bytes: Option<u64>,
        #[serde(default)]
        current_version: Option<String>,
        #[serde(default)]
        target_version: Option<String>,
        #[serde(default)]
        message: Option<String>,
        #[serde(default)]
        error: Option<String>,
    },
    PowerControlResponse {
        request_id: String,
        ok: bool,
        #[serde(default)]
        result: Option<PowerResult>,
        #[serde(default)]
        error: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ControllerToAgent {
    Welcome {
        protocol_version: u32,
        device_id: String,
        config: NetworkConfig,
        #[serde(default)]
        stun_addr: Option<String>,
    },
    ConfigPush {
        config: NetworkConfig,
        #[serde(default)]
        peer_endpoints: Vec<PeerEndpointInfo>,
    },
    ReconcileNow,
    PeerCandidates {
        from_device_id: String,
        session_id: String,
        is_answer: bool,
        psk_hint: Option<String>,
        candidates: Vec<String>,
        ipv6_candidates: Vec<String>,
        nat_type: String,
        port_step: i32,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        force_repunch: bool,
    },
    TriggerTransferTask {
        task_id: String,
        target_device_id: String,
    },
    TriggerPowerCheck {
        task_id: String,
        target_device_id: String,
    },
    FileProxyRequest {
        request_id: String,
        op: RpcOp,
    },
    UpdateCommand {
        job_id: String,
        target_version: String,
        download_url: String,
        sha256: String,
        #[serde(default)]
        size_bytes: u64,
        #[serde(default)]
        force: bool,
        #[serde(default)]
        component: Option<String>,
        #[serde(default)]
        tray_download_url: Option<String>,
        #[serde(default)]
        tray_sha256: Option<String>,
    },
    PowerControlRequest {
        request_id: String,
        action: PowerActionKind,
        delay_secs: u32,
        confirm_token: String,
    },
    Error {
        code: String,
        message: String,
    },
}
