use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileEntry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub size: u64,
    pub modified_unix: u64,
    pub readonly: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PowerActionKind {
    Reboot,
    Shutdown,
    Cancel,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PowerResult {
    pub accepted: bool,
    pub dry_run: bool,
    pub executed_command: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RpcRequest {
    pub id: u64,
    pub op: RpcOp,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum RpcOp {
    ListRoots,
    ListDir {
        path: String,
    },
    Stat {
        path: String,
    },
    ReadChunk {
        path: String,
        offset: u64,
        len: u32,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        binary: bool,
    },
    WriteChunk {
        path: String,
        offset: u64,
        data_b64: String,
        truncate: bool,
        sha256_final: Option<String>,
    },
    Mkdir {
        path: String,
    },
    Rename {
        from: String,
        to: String,
    },
    Delete {
        path: String,
        recursive: bool,
    },
    Thumbnail {
        path: String,
        max_dim: u32,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        binary: bool,
    },
    PowerAction {
        action: PowerActionKind,
        delay_secs: u32,
        confirm_token: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RpcResponse {
    pub id: u64,
    pub ok: bool,
    pub error: Option<String>,
    pub data: Option<RpcData>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RpcData {
    Roots {
        roots: Vec<String>,
    },
    DirEntries {
        entries: Vec<FileEntry>,
    },
    FileStat {
        entry: FileEntry,
    },
    ChunkData {
        offset: u64,
        data_b64: String,
        eof: bool,
        total_size: u64,
    },
    WriteAck {
        offset: u64,
        bytes_written: u64,
        sha256_verified: Option<bool>,
    },
    Unit,
    Thumbnail {
        mime: String,
        data_b64: String,
        width: u32,
        height: u32,
    },
    Power {
        result: PowerResult,
    },
}
