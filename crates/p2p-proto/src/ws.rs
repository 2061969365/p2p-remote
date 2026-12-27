use serde::{Deserialize, Serialize};

use crate::types::{DeviceInfo, LinkStatus, NetworkConfig};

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
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ControllerToAgent {
    Welcome {
        protocol_version: u32,
        device_id: String,
        config: NetworkConfig,
    },
    ConfigPush {
        config: NetworkConfig,
    },
    PeerCandidates {
        from_device_id: String,
        session_id: String,
        is_answer: bool,
        psk_hint: Option<String>,
        candidates: Vec<String>,
        ipv6_candidates: Vec<String>,
        nat_type: String,
        port_step: i32,
    },
    TriggerTransferTask {
        task_id: String,
        target_device_id: String,
    },
    TriggerPowerCheck {
        task_id: String,
        target_device_id: String,
    },
    Error {
        code: String,
        message: String,
    },
}
