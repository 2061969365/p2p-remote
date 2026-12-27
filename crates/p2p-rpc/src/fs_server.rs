//! Remote file manager server handler with policy and path-traversal guards.

use std::path::{Component, Path, PathBuf};
use std::time::UNIX_EPOCH;

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use p2p_proto::{FileEntry, RpcData, RpcOp};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt, SeekFrom};

/// Maximum bytes allowed for a single `ReadChunk` RPC call (1 MiB) so huge
/// requests cannot exhaust memory on constrained ARMv7 targets.
pub const MAX_READ_CHUNK_LEN: u32 = 1024 * 1024;

const MAX_SYMLINK_DEPTH: usize = 16;

/// Security policy governing remote file manager operations.
#[derive(Debug, Clone)]
pub struct FsPolicy {
    pub enabled: bool,
    /// When empty, all OS roots are permitted. When non-empty, every resolved
    /// path must reside strictly within one of these root directories.
    pub allowed_roots: Vec<PathBuf>,
    pub read_only: bool,
}

impl Default for FsPolicy {
    fn default() -> Self {
        Self {
            enabled: true,
            allowed_roots: Vec::new(),
            read_only: false,
        }
    }
}

/// Discover available filesystem roots on the current operating system.
pub fn discover_os_roots() -> Vec<String> {
    #[cfg(windows)]
    {
        let mut roots = Vec::new();
        for letter in b'A'..=b'Z' {
            let root = format!("{}:\\", letter as char);
            if Path::new(&root).exists() {
                roots.push(root);
            }
        }
        roots
    }
    #[cfg(not(windows))]
    {
        vec!["/".to_string()]
    }
}

fn is_filesystem_root(path: &Path) -> bool {
    let mut comps = path.components();
    matches!(
        (comps.next(), comps.next(), comps.next()),
        (Some(Component::RootDir), None, None)
            | (Some(Component::Prefix(_)), Some(Component::RootDir), None)
            | (Some(Component::Prefix(_)), None, None)
    )
}

fn canonicalize_allowing_missing(path: &Path) -> Result<PathBuf, String> {
    canonicalize_allowing_missing_depth(path, 0)
}

fn canonicalize_allowing_missing_depth(path: &Path, depth: usize) -> Result<PathBuf, String> {
    if depth > MAX_SYMLINK_DEPTH {
        return Err(format!(
            "too many levels of symbolic links resolving '{}'",
            path.display()
        ));
    }

    if path.exists() {
        return std::fs::canonicalize(path)
            .map_err(|e| format!("failed to canonicalize path '{}': {e}", path.display()));
    }

    let mut suffix = Vec::new();
    let mut cursor = path;
    while !cursor.exists() {
        if let Ok(sym_meta) = std::fs::symlink_metadata(cursor) {
            if sym_meta.file_type().is_symlink() {
                let target = std::fs::read_link(cursor)
                    .map_err(|e| format!("failed to read symlink '{}': {e}", cursor.display()))?;
                let mut resolved_target = if target.is_absolute() {
                    target
                } else {
                    match cursor.parent() {
                        Some(parent) => parent.join(target),
                        None => target,
                    }
                };
                for part in suffix.into_iter().rev() {
                    resolved_target.push(part);
                }
                if has_parent_dir(&resolved_target) {
                    // Normalize `..` components only when checking containment via recursion:
                    // first check if parent resolves; if target itself doesn't exist, still
                    // resolve the normalized path so outside-root dangling symlinks are rejected.
                    let normalized = normalize_lexical(&resolved_target);
                    return canonicalize_allowing_missing_depth(&normalized, depth + 1);
                }
                return canonicalize_allowing_missing_depth(&resolved_target, depth + 1);
            }
        }

        let Some(name) = cursor.file_name() else {
            return Err(format!(
                "path '{}' has no existing parent directory",
                path.display()
            ));
        };
        suffix.push(name.to_os_string());
        match cursor.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => cursor = parent,
            _ => {
                return Err(format!(
                    "path '{}' has no existing parent directory",
                    path.display()
                ));
            }
        }
    }

    let mut base = std::fs::canonicalize(cursor)
        .map_err(|e| format!("failed to canonicalize parent '{}': {e}", cursor.display()))?;
    for part in suffix.into_iter().rev() {
        base.push(part);
    }
    Ok(base)
}

fn normalize_lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn has_parent_dir(path: &Path) -> bool {
    path.components().any(|c| matches!(c, Component::ParentDir))
}

fn validate_path(policy: &FsPolicy, raw: &str, is_write: bool) -> Result<PathBuf, String> {
    validate_path_inner(policy, raw, is_write, true)
}

fn validate_path_inner(
    policy: &FsPolicy,
    raw: &str,
    is_write: bool,
    follow_leaf_symlink: bool,
) -> Result<PathBuf, String> {
    if !policy.enabled {
        return Err("file manager is disabled by policy".to_string());
    }
    if is_write && policy.read_only {
        return Err("file manager is read-only by policy".to_string());
    }
    if raw.trim().is_empty() {
        return Err("path must not be empty".to_string());
    }

    let candidate = Path::new(raw);
    if has_parent_dir(candidate) {
        return Err("path traversal ('..') is not allowed".to_string());
    }

    if policy.allowed_roots.is_empty() {
        return Ok(candidate.to_path_buf());
    }

    let resolved = if follow_leaf_symlink {
        canonicalize_allowing_missing(candidate)?
    } else if let (Some(parent), Some(name)) = (candidate.parent(), candidate.file_name()) {
        if parent.as_os_str().is_empty() {
            canonicalize_allowing_missing(candidate)?
        } else {
            canonicalize_allowing_missing(parent)?.join(name)
        }
    } else {
        canonicalize_allowing_missing(candidate)?
    };

    let mut root_err: Option<String> = None;
    for root in &policy.allowed_roots {
        match std::fs::canonicalize(root) {
            Ok(canon_root) => {
                if resolved.starts_with(&canon_root) {
                    return Ok(resolved);
                }
            }
            Err(e) => {
                root_err = Some(format!(
                    "failed to canonicalize allowed root '{}': {e}",
                    root.display()
                ));
            }
        }
    }

    if let Some(err) = root_err {
        return Err(format!(
            "access denied: '{}' is outside allowed roots ({err})",
            raw
        ));
    }
    Err(format!("access denied: '{}' is outside allowed roots", raw))
}

fn metadata_to_entry(path: &Path, meta: &std::fs::Metadata) -> FileEntry {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string_lossy().into_owned());
    let modified_unix = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0);
    FileEntry {
        name,
        path: path.to_string_lossy().into_owned(),
        is_dir: meta.is_dir(),
        size: meta.len(),
        modified_unix,
        readonly: meta.permissions().readonly(),
    }
}

async fn sha256_file_hex(path: &Path) -> Result<String, String> {
    let mut file = tokio::fs::File::open(path)
        .await
        .map_err(|e| format!("failed to open '{}' for hashing: {e}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = file
            .read(&mut buf)
            .await
            .map_err(|e| format!("failed to read '{}' for hashing: {e}", path.display()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}

/// Dispatch a file-manager `RpcOp` according to `policy`.
/// Returns `None` if `op` is not a file-manager operation.
pub async fn handle_fs_op(policy: &FsPolicy, op: RpcOp) -> Option<Result<RpcData, String>> {
    Some(match op {
        RpcOp::ListRoots => {
            if !policy.enabled {
                Err("file manager is disabled by policy".to_string())
            } else if policy.allowed_roots.is_empty() {
                Ok(RpcData::Roots {
                    roots: discover_os_roots(),
                })
            } else {
                let roots = policy
                    .allowed_roots
                    .iter()
                    .map(|p| p.to_string_lossy().into_owned())
                    .collect();
                Ok(RpcData::Roots { roots })
            }
        }
        RpcOp::ListDir { path } => handle_list_dir(policy, &path).await,
        RpcOp::Stat { path } => handle_stat(policy, &path).await,
        RpcOp::ReadChunk { path, offset, len } => {
            handle_read_chunk(policy, &path, offset, len).await
        }
        RpcOp::WriteChunk {
            path,
            offset,
            data_b64,
            truncate,
            sha256_final,
        } => {
            handle_write_chunk(
                policy,
                &path,
                offset,
                &data_b64,
                truncate,
                sha256_final.as_deref(),
            )
            .await
        }
        RpcOp::Mkdir { path } => handle_mkdir(policy, &path).await,
        RpcOp::Rename { from, to } => handle_rename(policy, &from, &to).await,
        RpcOp::Delete { path, recursive } => handle_delete(policy, &path, recursive).await,
        RpcOp::PowerAction { .. } => return None,
    })
}

async fn handle_list_dir(policy: &FsPolicy, raw_path: &str) -> Result<RpcData, String> {
    let dir = validate_path(policy, raw_path, false)?;
    let mut rd = tokio::fs::read_dir(&dir)
        .await
        .map_err(|e| format!("read_dir '{}' failed: {e}", raw_path))?;
    let mut entries = Vec::new();
    while let Some(item) = rd
        .next_entry()
        .await
        .map_err(|e| format!("read_dir entry '{}' failed: {e}", raw_path))?
    {
        let entry_path = item.path();
        // Follow symlinks first so Debian/Armbian `/bin`, `/lib`, `/sbin` report `is_dir: true`.
        let meta = match tokio::fs::metadata(&entry_path).await {
            Ok(m) => Some(m),
            Err(_) => item.metadata().await.ok(),
        };
        let entry = match meta {
            Some(m) => metadata_to_entry(&entry_path, &m),
            None => {
                let name = entry_path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| entry_path.to_string_lossy().into_owned());
                FileEntry {
                    name,
                    path: entry_path.to_string_lossy().into_owned(),
                    is_dir: false,
                    size: 0,
                    modified_unix: 0,
                    readonly: true,
                }
            }
        };
        entries.push(entry);
    }
    entries.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| {
                a.name
                    .to_ascii_lowercase()
                    .cmp(&b.name.to_ascii_lowercase())
            })
            .then_with(|| a.name.cmp(&b.name))
    });
    Ok(RpcData::DirEntries { entries })
}

async fn handle_stat(policy: &FsPolicy, raw_path: &str) -> Result<RpcData, String> {
    let path = validate_path(policy, raw_path, false)?;
    let meta = tokio::fs::metadata(&path)
        .await
        .map_err(|e| format!("stat '{}' failed: {e}", raw_path))?;
    Ok(RpcData::FileStat {
        entry: metadata_to_entry(&path, &meta),
    })
}

async fn handle_read_chunk(
    policy: &FsPolicy,
    raw_path: &str,
    offset: u64,
    len: u32,
) -> Result<RpcData, String> {
    let path = validate_path(policy, raw_path, false)?;
    let meta = tokio::fs::metadata(&path)
        .await
        .map_err(|e| format!("stat '{}' failed: {e}", raw_path))?;
    if meta.is_dir() {
        return Err(format!("'{}' is a directory", raw_path));
    }
    if !meta.file_type().is_file() {
        return Err(format!("'{}' is not a regular file", raw_path));
    }

    let capped_len = len.min(MAX_READ_CHUNK_LEN);
    let total_size = meta.len();
    if total_size > 0 && offset > total_size {
        return Ok(RpcData::ChunkData {
            offset,
            data_b64: String::new(),
            eof: true,
            total_size,
        });
    }

    let mut file = tokio::fs::File::open(&path)
        .await
        .map_err(|e| format!("open '{}' failed: {e}", raw_path))?;
    file.seek(SeekFrom::Start(offset))
        .await
        .map_err(|e| format!("seek '{}' failed: {e}", raw_path))?;
    let mut buf = vec![0u8; capped_len as usize];
    let n = file
        .read(&mut buf)
        .await
        .map_err(|e| format!("read '{}' failed: {e}", raw_path))?;
    buf.truncate(n);
    // For virtual files whose reported size is 0 (e.g. Linux `/proc/*`, `/sys/*`),
    // EOF is reached only when `read()` returns 0 bytes.
    let eof = if total_size == 0 {
        n == 0
    } else {
        n == 0 || offset.saturating_add(n as u64) >= total_size
    };
    Ok(RpcData::ChunkData {
        offset,
        data_b64: BASE64.encode(&buf),
        eof,
        total_size,
    })
}

async fn handle_write_chunk(
    policy: &FsPolicy,
    raw_path: &str,
    offset: u64,
    data_b64: &str,
    truncate: bool,
    sha256_final: Option<&str>,
) -> Result<RpcData, String> {
    if truncate && offset > 0 {
        return Err("invalid request: cannot combine truncate=true with offset > 0".to_string());
    }
    let path = validate_path(policy, raw_path, true)?;
    let bytes = BASE64
        .decode(data_b64)
        .map_err(|e| format!("invalid base64 payload: {e}"))?;

    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() && !parent.exists() {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(|e| format!("create_dir_all '{}' failed: {e}", parent.display()))?;
        }
    }

    let mut file = tokio::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(truncate)
        .open(&path)
        .await
        .map_err(|e| format!("open '{}' for write failed: {e}", raw_path))?;

    file.seek(SeekFrom::Start(offset))
        .await
        .map_err(|e| format!("seek '{}' for write failed: {e}", raw_path))?;
    file.write_all(&bytes)
        .await
        .map_err(|e| format!("write '{}' failed: {e}", raw_path))?;
    file.flush()
        .await
        .map_err(|e| format!("flush '{}' failed: {e}", raw_path))?;
    drop(file);

    let sha256_verified = match sha256_final {
        Some(expected) => {
            let actual = sha256_file_hex(&path).await?;
            Some(actual.eq_ignore_ascii_case(expected.trim()))
        }
        None => None,
    };

    Ok(RpcData::WriteAck {
        offset,
        bytes_written: bytes.len() as u64,
        sha256_verified,
    })
}

async fn handle_mkdir(policy: &FsPolicy, raw_path: &str) -> Result<RpcData, String> {
    let path = validate_path(policy, raw_path, true)?;
    tokio::fs::create_dir_all(&path)
        .await
        .map_err(|e| format!("mkdir '{}' failed: {e}", raw_path))?;
    Ok(RpcData::Unit)
}

async fn handle_rename(policy: &FsPolicy, raw_from: &str, raw_to: &str) -> Result<RpcData, String> {
    let from = validate_path(policy, raw_from, true)?;
    let to = validate_path(policy, raw_to, true)?;
    tokio::fs::rename(&from, &to)
        .await
        .map_err(|e| format!("rename '{}' -> '{}' failed: {e}", raw_from, raw_to))?;
    Ok(RpcData::Unit)
}

async fn handle_delete(
    policy: &FsPolicy,
    raw_path: &str,
    recursive: bool,
) -> Result<RpcData, String> {
    if is_filesystem_root(Path::new(raw_path.trim())) {
        return Err("refusing to delete filesystem root".to_string());
    }
    let path = validate_path_inner(policy, raw_path, true, false)?;
    if is_filesystem_root(&path) {
        return Err("refusing to delete filesystem root".to_string());
    }

    let meta = tokio::fs::symlink_metadata(&path)
        .await
        .map_err(|e| format!("stat '{}' before delete failed: {e}", raw_path))?;
    if meta.file_type().is_symlink() {
        #[cfg(windows)]
        {
            use std::os::windows::fs::FileTypeExt;
            if meta.file_type().is_symlink_dir() {
                tokio::fs::remove_dir(&path)
                    .await
                    .map_err(|e| format!("remove_dir symlink '{}' failed: {e}", raw_path))?;
            } else {
                tokio::fs::remove_file(&path)
                    .await
                    .map_err(|e| format!("remove_file symlink '{}' failed: {e}", raw_path))?;
            }
        }
        #[cfg(not(windows))]
        {
            tokio::fs::remove_file(&path)
                .await
                .map_err(|e| format!("remove_file symlink '{}' failed: {e}", raw_path))?;
        }
    } else if meta.is_dir() {
        if recursive {
            tokio::fs::remove_dir_all(&path)
                .await
                .map_err(|e| format!("remove_dir_all '{}' failed: {e}", raw_path))?;
        } else {
            tokio::fs::remove_dir(&path)
                .await
                .map_err(|e| format!("remove_dir '{}' failed: {e}", raw_path))?;
        }
    } else {
        tokio::fs::remove_file(&path)
            .await
            .map_err(|e| format!("remove_file '{}' failed: {e}", raw_path))?;
    }
    Ok(RpcData::Unit)
}
