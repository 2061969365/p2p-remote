//! Remote file manager server handler with policy and path-traversal guards.

use std::collections::VecDeque;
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

/// Maximum decoded bytes allowed for a single `WriteChunk` RPC call (1 MiB).
pub const MAX_WRITE_CHUNK_LEN: usize = 1024 * 1024;

/// Upper bound on base64-encoded payload length for `WriteChunk` before decoding.
const MAX_WRITE_CHUNK_B64_LEN: usize = (MAX_WRITE_CHUNK_LEN / 3 + 1) * 4 + 1024;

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

#[cfg(any(target_os = "android", test))]
const ANDROID_ROOT_CANDIDATES: &[&str] = &["/storage/emulated/0", "/sdcard"];

#[cfg(any(target_os = "android", test))]
fn discover_android_roots_from(candidates: &[&str], fallback: PathBuf) -> Vec<String> {
    let mut roots = Vec::new();
    for candidate in candidates {
        if std::fs::read_dir(candidate).is_ok() {
            roots.push((*candidate).to_string());
        }
    }
    if roots.is_empty() {
        roots.push(fallback.to_string_lossy().into_owned());
    }
    roots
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
    #[cfg(target_os = "android")]
    {
        discover_android_roots_from(ANDROID_ROOT_CANDIDATES, std::env::temp_dir())
    }
    #[cfg(all(not(windows), not(target_os = "android")))]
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

/// Strip Windows extended-length verbatim prefixes (`\\?\` / `\\?\UNC\`) for display.
fn display_clean_path(path: &Path) -> String {
    let raw = path.to_string_lossy();
    if let Some(rest) = raw.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = raw.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        raw.into_owned()
    }
}

/// Resolve symlinks component-by-component without lexical `..` collapse across symlinks.
fn resolve_path_allowing_missing(path: &Path) -> Result<PathBuf, String> {
    let mut pending: VecDeque<Component<'_>> = path.components().collect();
    // Owned storage for symlink target strings expanded during traversal.
    let mut owned_queue: VecDeque<PathBuf> = pending
        .drain(..)
        .map(|c| {
            let mut pb = PathBuf::new();
            pb.push(c.as_os_str());
            pb
        })
        .collect();

    let mut current = PathBuf::new();
    let mut symlink_depth = 0usize;
    let mut missing_tail = false;

    while let Some(part_buf) = owned_queue.pop_front() {
        let Some(comp) = part_buf.components().next() else {
            continue;
        };
        match comp {
            Component::Prefix(prefix) => {
                current = PathBuf::from(prefix.as_os_str());
                missing_tail = false;
            }
            Component::RootDir => {
                current.push(comp.as_os_str());
                missing_tail = false;
            }
            Component::CurDir => {}
            Component::ParentDir => {
                if !is_filesystem_root(&current) {
                    current.pop();
                }
                if !missing_tail && current.exists() {
                    if let Ok(canon) = std::fs::canonicalize(&current) {
                        current = canon;
                    }
                }
            }
            Component::Normal(seg) => {
                let next = current.join(seg);
                if missing_tail {
                    current = next;
                    continue;
                }
                match std::fs::symlink_metadata(&next) {
                    Ok(meta) if meta.file_type().is_symlink() => {
                        symlink_depth += 1;
                        if symlink_depth > MAX_SYMLINK_DEPTH {
                            return Err(format!(
                                "too many levels of symbolic links resolving '{}'",
                                path.display()
                            ));
                        }
                        let target = std::fs::read_link(&next).map_err(|e| {
                            format!("failed to read symlink '{}': {e}", next.display())
                        })?;
                        let expanded: Vec<PathBuf> = target
                            .components()
                            .map(|c| {
                                let mut pb = PathBuf::new();
                                pb.push(c.as_os_str());
                                pb
                            })
                            .collect();
                        if target.is_absolute() {
                            current.clear();
                        }
                        for item in expanded.into_iter().rev() {
                            owned_queue.push_front(item);
                        }
                    }
                    Ok(_) => {
                        current = std::fs::canonicalize(&next).unwrap_or(next);
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                        if !current.as_os_str().is_empty() && current.exists() {
                            if let Ok(canon) = std::fs::canonicalize(&current) {
                                current = canon;
                            }
                        }
                        current.push(seg);
                        missing_tail = true;
                    }
                    Err(e) => {
                        return Err(format!(
                            "failed to inspect path component '{}': {e}",
                            next.display()
                        ));
                    }
                }
            }
        }
    }

    if current.as_os_str().is_empty() {
        return Err(format!("path '{}' resolved to empty path", path.display()));
    }
    Ok(current)
}

fn has_parent_dir(path: &Path) -> bool {
    path.components().any(|c| matches!(c, Component::ParentDir))
}

fn validate_path_sync(
    policy: &FsPolicy,
    raw: &str,
    is_write: bool,
    follow_leaf_symlink: bool,
    forbid_allowed_root: bool,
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
    if !candidate.is_absolute() {
        return Err("path must be absolute".to_string());
    }
    if has_parent_dir(candidate) {
        return Err("path traversal ('..') is not allowed".to_string());
    }

    if policy.allowed_roots.is_empty() {
        return Ok(candidate.to_path_buf());
    }

    let resolved = if follow_leaf_symlink {
        resolve_path_allowing_missing(candidate)?
    } else if let (Some(parent), Some(name)) = (candidate.parent(), candidate.file_name()) {
        if parent.as_os_str().is_empty() {
            resolve_path_allowing_missing(candidate)?
        } else {
            resolve_path_allowing_missing(parent)?.join(name)
        }
    } else {
        resolve_path_allowing_missing(candidate)?
    };

    let mut root_err: Option<String> = None;
    let mut matched_root: Option<PathBuf> = None;
    for root in &policy.allowed_roots {
        match std::fs::canonicalize(root) {
            Ok(canon_root) => {
                if resolved.starts_with(&canon_root) {
                    matched_root = Some(canon_root);
                    break;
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

    if let Some(canon_root) = matched_root {
        if forbid_allowed_root && resolved == canon_root {
            return Err("refusing to modify allowed root directory".to_string());
        }
        return Ok(resolved);
    }

    if let Some(err) = root_err {
        return Err(format!(
            "access denied: '{}' is outside allowed roots ({err})",
            raw
        ));
    }
    Err(format!("access denied: '{}' is outside allowed roots", raw))
}

async fn validate_path(policy: &FsPolicy, raw: &str, is_write: bool) -> Result<PathBuf, String> {
    validate_path_async(policy, raw, is_write, true, false).await
}

async fn validate_path_async(
    policy: &FsPolicy,
    raw: &str,
    is_write: bool,
    follow_leaf_symlink: bool,
    forbid_allowed_root: bool,
) -> Result<PathBuf, String> {
    let policy_owned = policy.clone();
    let raw_owned = raw.to_string();
    tokio::task::spawn_blocking(move || {
        validate_path_sync(
            &policy_owned,
            &raw_owned,
            is_write,
            follow_leaf_symlink,
            forbid_allowed_root,
        )
    })
    .await
    .map_err(|e| format!("path validation task panicked: {e}"))?
}

fn metadata_to_entry(path: &Path, meta: &std::fs::Metadata) -> FileEntry {
    let clean_path = display_clean_path(path);
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| clean_path.clone());
    let modified_unix = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0);
    FileEntry {
        name,
        path: clean_path,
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
                match tokio::task::spawn_blocking(discover_os_roots).await {
                    Ok(roots) => Ok(RpcData::Roots { roots }),
                    Err(e) => Err(format!("discover_os_roots task panicked: {e}")),
                }
            } else {
                let roots = policy
                    .allowed_roots
                    .iter()
                    .map(|p| display_clean_path(p))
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
    let dir = validate_path(policy, raw_path, false).await?;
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
                let clean_path = display_clean_path(&entry_path);
                let name = entry_path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| clean_path.clone());
                FileEntry {
                    name,
                    path: clean_path,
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
    let path = validate_path(policy, raw_path, false).await?;
    let meta = tokio::fs::metadata(&path)
        .await
        .map_err(|e| format!("stat '{}' failed: {e}", raw_path))?;
    Ok(RpcData::FileStat {
        entry: metadata_to_entry(&path, &meta),
    })
}

fn read_path_cache() -> &'static std::sync::Mutex<
    std::collections::HashMap<(String, String), (std::time::Instant, PathBuf)>,
> {
    static CACHE: std::sync::OnceLock<
        std::sync::Mutex<
            std::collections::HashMap<(String, String), (std::time::Instant, PathBuf)>,
        >,
    > = std::sync::OnceLock::new();
    CACHE.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

fn policy_roots_fingerprint(policy: &FsPolicy) -> String {
    if policy.allowed_roots.is_empty() {
        return String::new();
    }
    policy
        .allowed_roots
        .iter()
        .map(|p| p.to_string_lossy())
        .collect::<Vec<_>>()
        .join("|")
}

async fn validate_path_cached_for_read(
    policy: &FsPolicy,
    raw_path: &str,
) -> Result<PathBuf, String> {
    const READ_PATH_CACHE_TTL: std::time::Duration = std::time::Duration::from_secs(5);
    const READ_PATH_CACHE_MAX: usize = 256;
    let key = (policy_roots_fingerprint(policy), raw_path.to_string());
    if let Ok(guard) = read_path_cache().lock() {
        if let Some((ts, cached)) = guard.get(&key) {
            if ts.elapsed() <= READ_PATH_CACHE_TTL {
                return Ok(cached.clone());
            }
        }
    }
    let validated = validate_path(policy, raw_path, false).await?;
    if let Ok(mut guard) = read_path_cache().lock() {
        if guard.len() >= READ_PATH_CACHE_MAX {
            let now = std::time::Instant::now();
            guard.retain(|_, (ts, _)| now.saturating_duration_since(*ts) <= READ_PATH_CACHE_TTL);
            if guard.len() >= READ_PATH_CACHE_MAX {
                guard.clear();
            }
        }
        guard.insert(key, (std::time::Instant::now(), validated.clone()));
    }
    Ok(validated)
}

async fn handle_read_chunk(
    policy: &FsPolicy,
    raw_path: &str,
    offset: u64,
    len: u32,
) -> Result<RpcData, String> {
    let path = validate_path_cached_for_read(policy, raw_path).await?;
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
    let mut filled = 0usize;
    while filled < buf.len() {
        let n = file
            .read(&mut buf[filled..])
            .await
            .map_err(|e| format!("read '{}' failed: {e}", raw_path))?;
        if n == 0 {
            break;
        }
        filled += n;
    }
    buf.truncate(filled);
    // For virtual files whose reported size is 0 (e.g. Linux `/proc/*`, `/sys/*`),
    // EOF is reached only when `read()` returns 0 bytes.
    let eof = if total_size == 0 {
        filled == 0
    } else {
        filled == 0 || offset.saturating_add(filled as u64) >= total_size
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
    if data_b64.len() > MAX_WRITE_CHUNK_B64_LEN {
        return Err(format!(
            "write chunk exceeds maximum allowed size ({MAX_WRITE_CHUNK_LEN} bytes)"
        ));
    }
    let path = validate_path(policy, raw_path, true).await?;
    let bytes = BASE64
        .decode(data_b64)
        .map_err(|e| format!("invalid base64 payload: {e}"))?;
    if bytes.len() > MAX_WRITE_CHUNK_LEN {
        return Err(format!(
            "write chunk exceeds maximum allowed size ({MAX_WRITE_CHUNK_LEN} bytes)"
        ));
    }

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
    let path = validate_path(policy, raw_path, true).await?;
    tokio::fs::create_dir_all(&path)
        .await
        .map_err(|e| format!("mkdir '{}' failed: {e}", raw_path))?;
    Ok(RpcData::Unit)
}

async fn handle_rename(policy: &FsPolicy, raw_from: &str, raw_to: &str) -> Result<RpcData, String> {
    let from = validate_path_async(policy, raw_from, true, false, true).await?;
    let to = validate_path_async(policy, raw_to, true, false, true).await?;
    if is_filesystem_root(&from) || is_filesystem_root(&to) {
        return Err("refusing to rename filesystem root".to_string());
    }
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
    let path = validate_path_async(policy, raw_path, true, false, true).await?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_clean_path_strips_windows_verbatim_prefix() {
        assert_eq!(
            display_clean_path(Path::new(r"\\?\C:\Users\demo")),
            r"C:\Users\demo"
        );
        assert_eq!(
            display_clean_path(Path::new(r"\\?\UNC\server\share\file.txt")),
            r"\\server\share\file.txt"
        );
        assert_eq!(display_clean_path(Path::new("/tmp/test")), "/tmp/test");
    }

    #[tokio::test]
    async fn validate_rejects_relative_paths_and_protects_allowed_root() {
        let base = std::env::temp_dir().join(format!(
            "p2p-rpc-fs-unit-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&base).unwrap();
        let policy = FsPolicy {
            enabled: true,
            allowed_roots: vec![base.clone()],
            read_only: false,
        };

        let rel_err = handle_fs_op(
            &policy,
            RpcOp::Stat {
                path: "relative/file.txt".to_string(),
            },
        )
        .await
        .unwrap()
        .unwrap_err();
        assert!(rel_err.contains("absolute"));

        let del_root_err = handle_fs_op(
            &policy,
            RpcOp::Delete {
                path: base.to_string_lossy().into_owned(),
                recursive: true,
            },
        )
        .await
        .unwrap()
        .unwrap_err();
        assert!(del_root_err.contains("allowed root"));

        let ren_root_err = handle_fs_op(
            &policy,
            RpcOp::Rename {
                from: base.to_string_lossy().into_owned(),
                to: base.join("moved").to_string_lossy().into_owned(),
            },
        )
        .await
        .unwrap()
        .unwrap_err();
        assert!(ren_root_err.contains("allowed root"));

        let huge_b64 = BASE64.encode(vec![0u8; MAX_WRITE_CHUNK_LEN + 1]);
        let write_err = handle_fs_op(
            &policy,
            RpcOp::WriteChunk {
                path: base.join("huge.bin").to_string_lossy().into_owned(),
                offset: 0,
                data_b64: huge_b64,
                truncate: true,
                sha256_final: None,
            },
        )
        .await
        .unwrap()
        .unwrap_err();
        assert!(write_err.contains("exceeds maximum allowed size"));

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn android_root_discovery_prefers_readable_candidates_and_falls_back() {
        let base = std::env::temp_dir().join(format!(
            "p2p-rpc-android-roots-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let existing = base.join("emulated_0");
        let missing = base.join("missing_sdcard");
        let fallback = base.join("fallback_tmp");
        std::fs::create_dir_all(&existing).unwrap();
        std::fs::create_dir_all(&fallback).unwrap();

        let existing_str = existing.to_string_lossy().into_owned();
        let missing_str = missing.to_string_lossy().into_owned();
        let roots = discover_android_roots_from(&[&existing_str, &missing_str], fallback.clone());
        assert_eq!(roots, vec![existing_str]);

        let fallback_roots = discover_android_roots_from(&[&missing_str], fallback.clone());
        assert_eq!(
            fallback_roots,
            vec![fallback.to_string_lossy().into_owned()]
        );

        assert_eq!(ANDROID_ROOT_CANDIDATES, ["/storage/emulated/0", "/sdcard"]);
        let _ = std::fs::remove_dir_all(&base);
    }
}
