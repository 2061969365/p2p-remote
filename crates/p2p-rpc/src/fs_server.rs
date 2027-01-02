//! Remote file manager server handler with policy and path-traversal guards.

use std::collections::VecDeque;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::UNIX_EPOCH;

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use p2p_proto::{FileEntry, RpcData, RpcOp};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt, SeekFrom};

/// Raw file chunk read result (zero Base64 overhead, used by Binary RPC v2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawChunkData {
    pub offset: u64,
    pub bytes: Vec<u8>,
    pub eof: bool,
    pub total_size: u64,
}

/// Raw thumbnail generation result (zero Base64 overhead, used by Binary RPC v2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawThumbnailData {
    pub mime: String,
    pub bytes: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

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
        RpcOp::ReadChunk {
            path, offset, len, ..
        } => handle_read_chunk(policy, &path, offset, len).await,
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
        RpcOp::Thumbnail { path, max_dim, .. } => handle_thumbnail(policy, &path, max_dim).await,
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

const READ_HANDLE_CACHE_MAX: usize = 8;
const READ_HANDLE_CACHE_TTL: std::time::Duration = std::time::Duration::from_secs(5);

struct CachedReadHandle {
    file: Arc<std::sync::Mutex<std::fs::File>>,
    canonical_path: PathBuf,
    opened_at: std::time::Instant,
    last_used_seq: u64,
}

#[cfg(windows)]
fn normalize_win_cache_path(path: &Path) -> String {
    display_clean_path(path)
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_ascii_lowercase()
}

#[cfg(windows)]
fn win_path_eq_or_descendant(candidate: &str, prefix: &str) -> bool {
    if candidate == prefix {
        return true;
    }
    candidate
        .strip_prefix(prefix)
        .is_some_and(|rest| rest.starts_with('\\'))
}

struct ReadHandleLruCache {
    seq: u64,
    entries: std::collections::HashMap<PathBuf, CachedReadHandle>,
}

impl ReadHandleLruCache {
    fn new() -> Self {
        Self {
            seq: 0,
            entries: std::collections::HashMap::new(),
        }
    }

    fn evict_expired(&mut self, now: std::time::Instant) {
        self.entries
            .retain(|_, v| now.saturating_duration_since(v.opened_at) <= READ_HANDLE_CACHE_TTL);
    }

    fn get(&mut self, key: &Path) -> Option<Arc<std::sync::Mutex<std::fs::File>>> {
        let now = std::time::Instant::now();
        if let Some(entry) = self.entries.get_mut(key) {
            if now.saturating_duration_since(entry.opened_at) <= READ_HANDLE_CACHE_TTL {
                self.seq = self.seq.wrapping_add(1);
                entry.last_used_seq = self.seq;
                return Some(Arc::clone(&entry.file));
            }
        }
        self.entries.remove(key);
        None
    }

    fn put(
        &mut self,
        key: PathBuf,
        canonical_path: PathBuf,
        file: Arc<std::sync::Mutex<std::fs::File>>,
    ) {
        let now = std::time::Instant::now();
        self.evict_expired(now);
        if !self.entries.contains_key(&key) && self.entries.len() >= READ_HANDLE_CACHE_MAX {
            if let Some(oldest_key) = self
                .entries
                .iter()
                .min_by_key(|(_, v)| v.last_used_seq)
                .map(|(k, _)| k.clone())
            {
                self.entries.remove(&oldest_key);
            }
        }
        self.seq = self.seq.wrapping_add(1);
        self.entries.insert(
            key,
            CachedReadHandle {
                file,
                canonical_path,
                opened_at: now,
                last_used_seq: self.seq,
            },
        );
    }

    fn remove(&mut self, key: &Path) {
        self.entries.remove(key);
    }

    fn invalidate_path(&mut self, target: &Path) {
        if self.entries.is_empty() {
            return;
        }
        let canon = std::fs::canonicalize(target).ok();
        #[cfg(windows)]
        {
            let target_norm = normalize_win_cache_path(target);
            let canon_norm = canon.as_deref().map(normalize_win_cache_path);
            self.entries.retain(|k, v| {
                let k_norm = normalize_win_cache_path(k);
                let c_norm = normalize_win_cache_path(&v.canonical_path);
                let matches_target = win_path_eq_or_descendant(&k_norm, &target_norm)
                    || win_path_eq_or_descendant(&c_norm, &target_norm);
                let matches_canon = canon_norm.as_deref().is_some_and(|cn| {
                    win_path_eq_or_descendant(&k_norm, cn)
                        || win_path_eq_or_descendant(&c_norm, cn)
                });
                !matches_target && !matches_canon
            });
        }
        #[cfg(not(windows))]
        {
            self.entries.retain(|k, v| {
                let matches_target = k.starts_with(target) || v.canonical_path.starts_with(target);
                let matches_canon = canon
                    .as_deref()
                    .is_some_and(|cn| k.starts_with(cn) || v.canonical_path.starts_with(cn));
                !matches_target && !matches_canon
            });
        }
    }
}

fn read_handle_cache() -> &'static std::sync::Mutex<ReadHandleLruCache> {
    static CACHE: std::sync::OnceLock<std::sync::Mutex<ReadHandleLruCache>> =
        std::sync::OnceLock::new();
    CACHE.get_or_init(|| std::sync::Mutex::new(ReadHandleLruCache::new()))
}

fn invalidate_read_handle(path: &Path) {
    if let Ok(mut guard) = read_handle_cache().lock() {
        guard.invalidate_path(path);
    }
}

/// Read a file chunk into raw bytes (zero Base64 overhead) using the short-TTL
/// open-file read handle LRU cache.
pub async fn handle_read_chunk_raw(
    policy: &FsPolicy,
    raw_path: &str,
    offset: u64,
    len: u32,
) -> Result<RawChunkData, String> {
    let path = validate_path_cached_for_read(policy, raw_path).await?;
    let raw_owned = raw_path.to_string();
    let capped_len = len.min(MAX_READ_CHUNK_LEN);

    tokio::task::spawn_blocking(move || {
        let cached = read_handle_cache()
            .lock()
            .ok()
            .and_then(|mut guard| guard.get(&path));
        let from_cache = cached.is_some();

        let file_arc = if let Some(f) = cached {
            f
        } else {
            let meta = std::fs::metadata(&path)
                .map_err(|e| format!("stat '{}' failed: {e}", raw_owned))?;
            if meta.is_dir() {
                return Err(format!("'{}' is a directory", raw_owned));
            }
            if !meta.file_type().is_file() {
                return Err(format!("'{}' is not a regular file", raw_owned));
            }
            let total_size = meta.len();
            if total_size > 0 && offset > total_size {
                return Ok(RawChunkData {
                    offset,
                    bytes: Vec::new(),
                    eof: true,
                    total_size,
                });
            }
            let f = std::fs::File::open(&path)
                .map_err(|e| format!("open '{}' failed: {e}", raw_owned))?;
            let arc = Arc::new(std::sync::Mutex::new(f));
            // Only cache regular non-empty files; virtual 0-size files (/proc/*, /sys/*)
            // always open fresh to preserve per-open EOF semantics.
            if total_size > 0 {
                let canonical_path =
                    std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
                if let Ok(mut guard) = read_handle_cache().lock() {
                    guard.put(path.clone(), canonical_path, Arc::clone(&arc));
                }
            }
            arc
        };

        let read_outcome = (|| -> Result<RawChunkData, String> {
            let mut file = file_arc
                .lock()
                .map_err(|_| format!("read handle lock poisoned for '{}'", raw_owned))?;
            let meta = file
                .metadata()
                .map_err(|e| format!("stat '{}' failed: {e}", raw_owned))?;
            let total_size = meta.len();
            if total_size > 0 && offset > total_size {
                return Ok(RawChunkData {
                    offset,
                    bytes: Vec::new(),
                    eof: true,
                    total_size,
                });
            }

            std::io::Seek::seek(&mut *file, SeekFrom::Start(offset))
                .map_err(|e| format!("seek '{}' failed: {e}", raw_owned))?;
            let mut buf = vec![0u8; capped_len as usize];
            let mut filled = 0usize;
            while filled < buf.len() {
                match std::io::Read::read(&mut *file, &mut buf[filled..]) {
                    Ok(0) => break,
                    Ok(n) => filled += n,
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(e) => return Err(format!("read '{}' failed: {e}", raw_owned)),
                }
            }
            buf.truncate(filled);
            // For virtual files whose reported size is 0 (e.g. Linux `/proc/*`, `/sys/*`),
            // EOF is reached only when `read()` returns 0 bytes.
            let eof = if total_size == 0 {
                filled == 0
            } else {
                filled == 0 || offset.saturating_add(filled as u64) >= total_size
            };
            Ok(RawChunkData {
                offset,
                bytes: buf,
                eof,
                total_size,
            })
        })();

        if read_outcome.is_err() && from_cache {
            if let Ok(mut guard) = read_handle_cache().lock() {
                guard.remove(&path);
            }
        }
        read_outcome
    })
    .await
    .map_err(|e| format!("read_chunk task panicked: {e}"))?
}

async fn handle_read_chunk(
    policy: &FsPolicy,
    raw_path: &str,
    offset: u64,
    len: u32,
) -> Result<RpcData, String> {
    let chunk = handle_read_chunk_raw(policy, raw_path, offset, len).await?;
    Ok(RpcData::ChunkData {
        offset: chunk.offset,
        data_b64: BASE64.encode(&chunk.bytes),
        eof: chunk.eof,
        total_size: chunk.total_size,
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
    invalidate_read_handle(&path);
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
    invalidate_read_handle(&from);
    invalidate_read_handle(&to);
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
    invalidate_read_handle(&path);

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

const DEFAULT_THUMB_MAX_DIM: u32 = 160;
const MIN_THUMB_MAX_DIM: u32 = 64;
const MAX_THUMB_MAX_DIM: u32 = 320;
const VIDEO_THUMB_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(4);

#[cfg(target_arch = "arm")]
const MAX_IMAGE_THUMB_BYTES: u64 = 10 * 1024 * 1024;
#[cfg(not(target_arch = "arm"))]
const MAX_IMAGE_THUMB_BYTES: u64 = 20 * 1024 * 1024;

#[cfg(target_arch = "arm")]
const MAX_IMAGE_THUMB_PIXELS: u64 = 4_000_000;
#[cfg(not(target_arch = "arm"))]
const MAX_IMAGE_THUMB_PIXELS: u64 = 40_000_000;

fn image_thumb_semaphore() -> &'static tokio::sync::Semaphore {
    static SEM: std::sync::OnceLock<tokio::sync::Semaphore> = std::sync::OnceLock::new();
    SEM.get_or_init(|| {
        #[cfg(target_arch = "arm")]
        let permits = 1;
        #[cfg(not(target_arch = "arm"))]
        let permits = 2;
        tokio::sync::Semaphore::new(permits)
    })
}

fn video_thumb_semaphore() -> &'static tokio::sync::Semaphore {
    static SEM: std::sync::OnceLock<tokio::sync::Semaphore> = std::sync::OnceLock::new();
    SEM.get_or_init(|| tokio::sync::Semaphore::new(1))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ThumbMediaKind {
    Image,
    Video,
    Unsupported,
}

fn classify_thumb_media(path: &Path) -> ThumbMediaKind {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "jpg" | "jpeg" | "png" | "webp" | "gif" | "bmp" => ThumbMediaKind::Image,
        "mp4" | "m4v" | "webm" | "mov" | "mkv" | "avi" | "ogv" | "ts" | "m2ts" | "mts"
        | "flv" | "f4v" | "wmv" | "asf" | "rmvb" | "rm" | "vob" | "mpg" | "mpeg" | "3gp"
        | "3g2" | "mxf" => ThumbMediaKind::Video,
        _ => ThumbMediaKind::Unsupported,
    }
}

fn clamp_thumb_dim(max_dim: u32) -> u32 {
    if max_dim == 0 {
        DEFAULT_THUMB_MAX_DIM
    } else {
        max_dim.clamp(MIN_THUMB_MAX_DIM, MAX_THUMB_MAX_DIM)
    }
}

fn find_ffmpeg_cli() -> Option<PathBuf> {
    if let Some(explicit) = std::env::var_os("P2P_FFMPEG_PATH") {
        let p = PathBuf::from(explicit);
        if p.is_file() {
            return Some(p);
        }
    }
    #[cfg(windows)]
    let names = ["ffmpeg.exe", "ffmpeg"];
    #[cfg(not(windows))]
    let names = ["ffmpeg"];

    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            for name in names {
                let candidate = dir.join(name);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
            #[cfg(windows)]
            if let Some(local_app_data) = dir.parent() {
                let winget_link = local_app_data
                    .join("Microsoft")
                    .join("WinGet")
                    .join("Links")
                    .join("ffmpeg.exe");
                if winget_link.is_file() {
                    return Some(winget_link);
                }
            }
        }
    }

    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            for name in names {
                let candidate = dir.join(name);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }

    #[cfg(windows)]
    {
        let mut extras: Vec<PathBuf> = Vec::new();
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            extras.push(
                PathBuf::from(local)
                    .join("Microsoft")
                    .join("WinGet")
                    .join("Links")
                    .join("ffmpeg.exe"),
            );
        }
        if let Some(profile) = std::env::var_os("USERPROFILE") {
            extras.push(
                PathBuf::from(profile)
                    .join("AppData")
                    .join("Local")
                    .join("Microsoft")
                    .join("WinGet")
                    .join("Links")
                    .join("ffmpeg.exe"),
            );
        }
        extras.push(PathBuf::from(r"C:\ProgramData\chocolatey\bin\ffmpeg.exe"));
        extras.push(PathBuf::from(r"C:\ffmpeg\bin\ffmpeg.exe"));
        for candidate in extras {
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    None
}

async fn run_ffmpeg_thumb_once(
    ffmpeg: &Path,
    input_path: &str,
    seek_secs: &str,
    max_dim: u32,
    timeout: std::time::Duration,
) -> Result<Vec<u8>, String> {
    let mut cmd = tokio::process::Command::new(ffmpeg);
    cmd.arg("-hide_banner")
        .arg("-loglevel")
        .arg("error")
        .arg("-threads")
        .arg("1")
        .arg("-ss")
        .arg(seek_secs)
        .arg("-i")
        .arg(input_path)
        .arg("-frames:v")
        .arg("1")
        .arg("-vf")
        .arg(format!(
            "scale='min({max_dim},iw)':'min({max_dim},ih)':force_original_aspect_ratio=decrease"
        ))
        .arg("-q:v")
        .arg("6")
        .arg("-f")
        .arg("image2pipe")
        .arg("-vcodec")
        .arg("mjpeg")
        .arg("pipe:1")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true);

    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let child = cmd
        .spawn()
        .map_err(|e| format!("thumbnail unsupported: ffmpeg spawn failed: {e}"))?;

    match tokio::time::timeout(timeout, child.wait_with_output()).await {
        Ok(Ok(output)) => Ok(output.stdout),
        Ok(Err(e)) => Err(format!("thumbnail unsupported: ffmpeg failed: {e}")),
        Err(_) => Err("thumbnail unsupported: ffmpeg timed out".to_string()),
    }
}

/// Generate a non-blocking JPEG thumbnail in memory into raw bytes (zero Base64 overhead).
pub async fn handle_thumbnail_raw(
    policy: &FsPolicy,
    raw_path: &str,
    max_dim: u32,
) -> Result<RawThumbnailData, String> {
    let path = validate_path_cached_for_read(policy, raw_path).await?;
    let meta = tokio::fs::metadata(&path)
        .await
        .map_err(|e| format!("stat '{}' failed: {e}", raw_path))?;
    if meta.is_dir() {
        return Err("thumbnail unsupported: path is a directory".to_string());
    }
    if !meta.file_type().is_file() {
        return Err("thumbnail unsupported: not a regular file".to_string());
    }

    let max_dim = clamp_thumb_dim(max_dim);
    match classify_thumb_media(&path) {
        ThumbMediaKind::Image => {
            if meta.len() > MAX_IMAGE_THUMB_BYTES {
                return Err("thumbnail unsupported: file too large".to_string());
            }
            let _permit = image_thumb_semaphore()
                .try_acquire()
                .map_err(|_| "thumbnail busy".to_string())?;

            let path_owned = path.clone();
            let (jpeg_bytes, width, height) = tokio::task::spawn_blocking(move || {
                let reader = image::ImageReader::open(&path_owned)
                    .map_err(|e| format!("thumbnail open failed: {e}"))?
                    .with_guessed_format()
                    .map_err(|e| format!("thumbnail unsupported: image format error: {e}"))?;
                let (w, h) = reader
                    .into_dimensions()
                    .map_err(|e| format!("thumbnail unsupported: invalid image header: {e}"))?;
                if w == 0 || h == 0 || (w as u64).saturating_mul(h as u64) > MAX_IMAGE_THUMB_PIXELS
                {
                    return Err("thumbnail unsupported: image dimensions too large".to_string());
                }

                let img = image::ImageReader::open(&path_owned)
                    .map_err(|e| format!("thumbnail open failed: {e}"))?
                    .with_guessed_format()
                    .map_err(|e| format!("thumbnail unsupported: image format error: {e}"))?
                    .decode()
                    .map_err(|e| format!("thumbnail unsupported: image decode failed: {e}"))?;

                let resized = if w > max_dim || h > max_dim {
                    let filter = if w.max(h) > max_dim.saturating_mul(4) {
                        image::imageops::FilterType::Nearest
                    } else {
                        image::imageops::FilterType::Triangle
                    };
                    img.resize(max_dim, max_dim, filter)
                } else {
                    img
                };

                let rgb = resized.to_rgb8();
                let out_w = rgb.width();
                let out_h = rgb.height();
                let mut out = Vec::new();
                let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 72);
                encoder
                    .encode(rgb.as_raw(), out_w, out_h, image::ExtendedColorType::Rgb8)
                    .map_err(|e| format!("thumbnail encode failed: {e}"))?;
                Ok::<(Vec<u8>, u32, u32), String>((out, out_w, out_h))
            })
            .await
            .map_err(|e| format!("thumbnail task panicked: {e}"))??;

            Ok(RawThumbnailData {
                mime: "image/jpeg".to_string(),
                bytes: jpeg_bytes,
                width,
                height,
            })
        }
        ThumbMediaKind::Video => {
            let Some(ffmpeg) = find_ffmpeg_cli() else {
                return Err("thumbnail unsupported: ffmpeg unavailable".to_string());
            };
            let _permit = video_thumb_semaphore()
                .try_acquire()
                .map_err(|_| "thumbnail busy".to_string())?;

            let canonical = tokio::fs::canonicalize(&path)
                .await
                .unwrap_or_else(|_| path.clone());
            let clean_input = display_clean_path(&canonical);
            let deadline = std::time::Instant::now() + VIDEO_THUMB_TIMEOUT;

            let mut bytes =
                run_ffmpeg_thumb_once(&ffmpeg, &clean_input, "1", max_dim, VIDEO_THUMB_TIMEOUT)
                    .await?;
            if bytes.is_empty() {
                let remaining = deadline.saturating_duration_since(std::time::Instant::now());
                if remaining.is_zero() {
                    return Err("thumbnail unsupported: ffmpeg timed out".to_string());
                }
                bytes =
                    run_ffmpeg_thumb_once(&ffmpeg, &clean_input, "0", max_dim, remaining).await?;
            }
            if bytes.is_empty() {
                return Err("thumbnail unsupported: empty video thumbnail".to_string());
            }

            let (width, height) = image::ImageReader::with_format(
                std::io::Cursor::new(&bytes),
                image::ImageFormat::Jpeg,
            )
            .into_dimensions()
            .unwrap_or((0, 0));

            Ok(RawThumbnailData {
                mime: "image/jpeg".to_string(),
                bytes,
                width,
                height,
            })
        }
        ThumbMediaKind::Unsupported => Err("thumbnail unsupported: media type".to_string()),
    }
}

/// Generate a non-blocking JPEG thumbnail in memory (zero disk temp files).
pub async fn handle_thumbnail(
    policy: &FsPolicy,
    raw_path: &str,
    max_dim: u32,
) -> Result<RpcData, String> {
    let thumb = handle_thumbnail_raw(policy, raw_path, max_dim).await?;
    Ok(RpcData::Thumbnail {
        mime: thumb.mime,
        data_b64: BASE64.encode(&thumb.bytes),
        width: thumb.width,
        height: thumb.height,
    })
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

    #[tokio::test]
    async fn handle_thumbnail_generates_jpeg_for_png_and_jpeg_and_enforces_limits() {
        let base = std::env::temp_dir().join(format!(
            "p2p-rpc-thumb-test-{}-{}",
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

        // 1. PNG image (400x200) -> resized to 160x80 JPEG
        let png_path = base.join("sample.png");
        let img = image::RgbImage::from_fn(400, 200, |x, y| {
            image::Rgb([(x % 256) as u8, (y % 256) as u8, 128])
        });
        img.save_with_format(&png_path, image::ImageFormat::Png)
            .unwrap();

        let res = handle_fs_op(
            &policy,
            RpcOp::Thumbnail {
                path: png_path.to_string_lossy().into_owned(),
                max_dim: 0, // default 160
                binary: false,
            },
        )
        .await
        .unwrap()
        .expect("png thumbnail should succeed");
        match res {
            RpcData::Thumbnail {
                mime,
                data_b64,
                width,
                height,
            } => {
                assert_eq!(mime, "image/jpeg");
                assert_eq!(width, 160);
                assert_eq!(height, 80);
                let bytes = BASE64.decode(&data_b64).unwrap();
                assert!(bytes.starts_with(&[0xFF, 0xD8, 0xFF]));
            }
            other => panic!("unexpected RpcData: {other:?}"),
        }

        // 2. JPEG image (500x500) with max_dim=1000 clamped to 320 -> 320x320 JPEG
        let jpg_path = base.join("photo.jpg");
        let img2 = image::RgbImage::from_pixel(500, 500, image::Rgb([32, 160, 220]));
        img2.save_with_format(&jpg_path, image::ImageFormat::Jpeg)
            .unwrap();

        let res2 = handle_thumbnail(&policy, &jpg_path.to_string_lossy(), 1000)
            .await
            .expect("jpeg thumbnail should succeed");
        match res2 {
            RpcData::Thumbnail {
                mime,
                width,
                height,
                ..
            } => {
                assert_eq!(mime, "image/jpeg");
                assert_eq!(width, 320);
                assert_eq!(height, 320);
            }
            other => panic!("unexpected RpcData: {other:?}"),
        }

        // 3. Unsupported media type (.txt) -> "thumbnail unsupported"
        let txt_path = base.join("notes.txt");
        std::fs::write(&txt_path, b"hello world").unwrap();
        let err_txt = handle_thumbnail(&policy, &txt_path.to_string_lossy(), 160)
            .await
            .unwrap_err();
        assert!(err_txt.contains("thumbnail unsupported"));

        // 4. Oversized file (> MAX_IMAGE_THUMB_BYTES) -> "thumbnail unsupported: file too large"
        let big_path = base.join("huge.jpg");
        let big_file = std::fs::File::create(&big_path).unwrap();
        big_file.set_len(MAX_IMAGE_THUMB_BYTES + 1).unwrap();
        drop(big_file);
        let err_big = handle_thumbnail(&policy, &big_path.to_string_lossy(), 160)
            .await
            .unwrap_err();
        assert!(err_big.contains("thumbnail unsupported: file too large"));

        // 5. Busy semaphore immediately returns "thumbnail busy" without blocking
        let sem = image_thumb_semaphore();
        let mut held = Vec::new();
        while let Ok(p) = sem.try_acquire() {
            held.push(p);
        }
        let err_busy = handle_thumbnail(&policy, &png_path.to_string_lossy(), 160)
            .await
            .unwrap_err();
        assert!(err_busy.contains("thumbnail busy"));
        drop(held);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn read_handle_cache_invalidates_on_rename_delete_and_write() {
        let base = std::env::temp_dir().join(format!(
            "p2p-rpc-handle-cache-{}-{}",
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

        // 1. Read twice (populates + hits open-file read handle cache), then Rename immediately.
        let src_path = base.join("stream.bin");
        let renamed_path = base.join("stream_renamed.bin");
        std::fs::write(&src_path, b"0123456789abcdef").unwrap();

        let c1 = handle_read_chunk_raw(&policy, &src_path.to_string_lossy(), 0, 8)
            .await
            .expect("first read chunk");
        assert_eq!(c1.bytes, b"01234567");
        assert!(!c1.eof);

        let c2 = handle_read_chunk_raw(&policy, &src_path.to_string_lossy(), 8, 8)
            .await
            .expect("second cached read chunk");
        assert_eq!(c2.bytes, b"89abcdef");
        assert!(c2.eof);

        handle_fs_op(
            &policy,
            RpcOp::Rename {
                from: src_path.to_string_lossy().into_owned(),
                to: renamed_path.to_string_lossy().into_owned(),
            },
        )
        .await
        .unwrap()
        .expect("rename right after ReadChunk must succeed without Windows sharing violation");
        assert!(!src_path.exists());
        assert!(renamed_path.exists());

        // 2. Read renamed file (caches open handle), then Delete immediately.
        let c3 = handle_read_chunk_raw(&policy, &renamed_path.to_string_lossy(), 0, 16)
            .await
            .expect("read renamed");
        assert_eq!(c3.bytes, b"0123456789abcdef");

        handle_fs_op(
            &policy,
            RpcOp::Delete {
                path: renamed_path.to_string_lossy().into_owned(),
                recursive: false,
            },
        )
        .await
        .unwrap()
        .expect("delete right after ReadChunk must succeed without Windows sharing violation");
        assert!(!renamed_path.exists());

        // 3. Read file inside subdir, then recursively delete parent subdir.
        let subdir = base.join("nested");
        std::fs::create_dir_all(&subdir).unwrap();
        let nested_file = subdir.join("clip.mp4");
        std::fs::write(&nested_file, b"video-data-bytes").unwrap();
        let c4 = handle_read_chunk_raw(&policy, &nested_file.to_string_lossy(), 0, 16)
            .await
            .expect("read nested");
        assert_eq!(c4.bytes, b"video-data-bytes");

        handle_fs_op(
            &policy,
            RpcOp::Delete {
                path: subdir.to_string_lossy().into_owned(),
                recursive: true,
            },
        )
        .await
        .unwrap()
        .expect("recursive delete of parent dir must invalidate cached child read handles");
        assert!(!subdir.exists());

        // 4. WriteChunk invalidates cached read handle so subsequent read sees updated data.
        let rw_path = base.join("mutable.txt");
        std::fs::write(&rw_path, b"old-content").unwrap();
        let before = handle_read_chunk_raw(&policy, &rw_path.to_string_lossy(), 0, 64)
            .await
            .expect("read before write");
        assert_eq!(before.bytes, b"old-content");

        handle_fs_op(
            &policy,
            RpcOp::WriteChunk {
                path: rw_path.to_string_lossy().into_owned(),
                offset: 0,
                data_b64: BASE64.encode(b"new-updated-payload"),
                truncate: true,
                sha256_final: None,
            },
        )
        .await
        .unwrap()
        .expect("write chunk after read");

        let after = handle_read_chunk_raw(&policy, &rw_path.to_string_lossy(), 0, 64)
            .await
            .expect("read after write");
        assert_eq!(after.bytes, b"new-updated-payload");

        let _ = std::fs::remove_dir_all(&base);
    }
}
