// FastP2P-style Unified Web Console API & Pure Helpers (ES2022, zero dependencies)

export const DEFAULT_VIRTUAL_CIDR = "10.3.2.0/24";
export const DEFAULT_UDP_FEC_K = 4;
export const UDP_FEC_MIN = 1;
export const UDP_FEC_MAX = 64;
export const DEFAULT_DENSE_LARGE_STEP_WINDOW = 256;
export const DEFAULT_LOCAL_AGENT_ORIGIN = "http://127.0.0.1:18800";

export const TOKEN_STORAGE_KEY = "p2p_remote_master_token";
export const LOCAL_AGENT_STORAGE_KEY = "p2p_remote_local_agent_origin";
export const HOST_HOME_DIRS_STORAGE_KEY = "p2p_host_home_dirs";
export const HOST_CUSTOM_SHORTCUTS_STORAGE_KEY = "p2p_host_custom_shortcuts";
export const FILE_VIEW_MODE_STORAGE_KEY = "p2p_file_view_mode";
export const VIDEO_RESUME_STORAGE_KEY = "p2p_video_resume_v1";
export const VIDEO_RESUME_MAX_ENTRIES = 60;
export const SHORTCUT_PREFS_STORAGE_KEY = "p2p_shortcut_prefs_v1";
export const PROXY_CHUNKED_THRESHOLD_BYTES = 16 * 1024 * 1024;
export const PROXY_CHUNK_SIZE_BYTES = 4 * 1024 * 1024;

export const NETWORK_MODES = Object.freeze({
  PORT_FORWARD: "port_forward",
  TUN_MESH: "tun_mesh",
  HYBRID: "hybrid",
});

export const TRANSPORT_PREFS = Object.freeze({
  IPV6_FIRST: "ipv6_first",
  IPV4_ONLY: "ipv4_only",
});

/**
 * Generates the 9 Sunshine/Moonlight streaming preset port mapping rules:
 * TCP 47984, 47989, 47990, 48010 and UDP 47998, 47999, 48000, 48002, 48010.
 */
export function buildSunshinePreset(sourceDeviceId = "", targetDeviceId = "") {
  const src = String(sourceDeviceId || "").trim();
  const dst = String(targetDeviceId || "").trim();
  const idPrefix = src ? `sunshine-${src}` : "sunshine";
  const entries = [
    ["tcp", 47984, "Sunshine HTTPS"],
    ["tcp", 47989, "Sunshine HTTP"],
    ["tcp", 47990, "Sunshine Web UI"],
    ["tcp", 48010, "Sunshine RTSP"],
    ["udp", 47998, "Sunshine Video"],
    ["udp", 47999, "Sunshine Control"],
    ["udp", 48000, "Sunshine Audio"],
    ["udp", 48002, "Sunshine Mic"],
    ["udp", 48010, "Sunshine RTSP (UDP)"],
  ];

  return entries.map(([proto, port, label]) => ({
    id: `${idPrefix}-${proto}-${port}`,
    name: label,
    preset: "sunshine",
    source_device_id: src,
    target_device_id: dst,
    proto,
    listen_addr: `127.0.0.1:${port}`,
    target_addr: `127.0.0.1:${port}`,
    enabled: true,
  }));
}

export function buildSshPreset(
  sourceDeviceId = "",
  targetDeviceId = "",
  listenPort = 2222,
  targetPort = 22,
) {
  return {
    id: `ssh-tcp-${listenPort}`,
    name: "SSH 远程终端",
    preset: "ssh",
    source_device_id: String(sourceDeviceId || ""),
    target_device_id: String(targetDeviceId || ""),
    proto: "tcp",
    listen_addr: `127.0.0.1:${listenPort}`,
    target_addr: `127.0.0.1:${targetPort}`,
    enabled: true,
  };
}

export function buildRdpPreset(
  sourceDeviceId = "",
  targetDeviceId = "",
  listenPort = 13389,
  targetPort = 3389,
) {
  return {
    id: `rdp-tcp-${listenPort}`,
    name: "RDP 远程桌面",
    preset: "rdp",
    source_device_id: String(sourceDeviceId || ""),
    target_device_id: String(targetDeviceId || ""),
    proto: "tcp",
    listen_addr: `127.0.0.1:${listenPort}`,
    target_addr: `127.0.0.1:${targetPort}`,
    enabled: true,
  };
}

/**
 * Unwraps control-plane network config responses that may return { config, pushed_to }
 * instead of a bare NetworkConfig object.
 */
export function unwrapNetworkResponse(res) {
  if (!res || typeof res !== "object") return null;
  if (res.config && typeof res.config === "object") return res.config;
  return res;
}

/**
 * Builds an Android/deep-link binding URI containing controller URL, optional token,
 * and optional fallback direct controller URL.
 */
export function buildBindUri(controllerUrl, token = "", fallbackControllerUrl = "") {
  const base = String(controllerUrl || "").trim().replace(/\/+$/, "");
  let uri = `p2p-remote://bind?controller=${encodeURIComponent(base)}`;
  const cleanToken = String(token || "").trim();
  if (cleanToken) {
    uri += `&token=${encodeURIComponent(cleanToken)}`;
  }
  const cleanFallback = String(fallbackControllerUrl || "").trim().replace(/\/+$/, "");
  if (cleanFallback) {
    uri += `&fallback=${encodeURIComponent(cleanFallback)}`;
  }
  return uri;
}

/**
 * Extracts a Master Token from either a raw token string or a pasted
 * `p2p-remote://bind?controller=...&token=...` URI.
 */
export function extractTokenFromInput(raw) {
  const trimmed = String(raw ?? "").trim().replace(/^["'`]+|["'`]+$/g, "").trim();
  if (!trimmed) {
    return { token: "", extractedFromUri: false, controllerUrl: "", fallbackControllerUrl: "" };
  }
  if (/^p2p-remote:\/\/bind\b/i.test(trimmed)) {
    try {
      const normalized = trimmed.replace(/^p2p-remote:\/\//i, "https://");
      const parsed = new URL(normalized);
      const tok = String(parsed.searchParams.get("token") || "").trim();
      const ctrl = String(parsed.searchParams.get("controller") || "").trim();
      const fallback = String(parsed.searchParams.get("fallback") || "").trim();
      if (tok) {
        return {
          token: tok,
          extractedFromUri: true,
          controllerUrl: ctrl,
          fallbackControllerUrl: fallback,
        };
      }
    } catch {
      const match = trimmed.match(/[?&]token=([^&#\s]+)/i);
      if (match?.[1]) {
        let decoded = match[1].trim();
        try {
          decoded = decodeURIComponent(decoded).trim();
        } catch {
          // Keep raw captured value on malformed percent-encoding.
        }
        if (decoded) {
          return { token: decoded, extractedFromUri: true, controllerUrl: "", fallbackControllerUrl: "" };
        }
      }
    }
  }
  return { token: trimmed, extractedFromUri: false, controllerUrl: "", fallbackControllerUrl: "" };
}

/**
 * Returns the single longest matching root path respecting separator boundaries.
 */
export function findActiveRoot(roots, currentPath) {
  const path = String(currentPath || "").trim();
  if (!path || !Array.isArray(roots) || !roots.length) return "";
  let best = "";
  for (const rawRoot of roots) {
    const root = String(rawRoot || "").trim();
    if (!root) continue;
    const isWin = /^[A-Za-z]:/.test(root) || /^[A-Za-z]:/.test(path);
    if (isWin) {
      const normRoot = root.replace(/\//g, "\\").replace(/\\+$/, "").toLowerCase();
      const normPath = path.replace(/\//g, "\\").replace(/\\+$/, "").toLowerCase();
      const matched = normPath === normRoot || normPath.startsWith(`${normRoot}\\`);
      if (matched && root.length > best.length) {
        best = root;
      }
    } else {
      const normRoot = root === "/" ? "/" : root.replace(/\/+$/, "");
      const normPath = path === "/" ? "/" : path.replace(/\/+$/, "");
      const matched =
        normRoot === "/"
          ? normPath.startsWith("/")
          : normPath === normRoot || normPath.startsWith(`${normRoot}/`);
      if (matched && root.length > best.length) {
        best = root;
      }
    }
  }
  return best;
}

/**
 * Checks whether `root` is the active (longest separator-boundary matching) root for `currentPath`.
 */
export function isRootActive(root, currentPath, roots = null) {
  const cleanRoot = String(root || "").trim();
  if (!cleanRoot) return false;
  if (Array.isArray(roots) && roots.length > 0) {
    return findActiveRoot(roots, currentPath) === cleanRoot;
  }
  const path = String(currentPath || "").trim();
  if (!path) return false;
  if (/^[A-Za-z]:/.test(cleanRoot) || /^[A-Za-z]:/.test(path)) {
    const normRoot = cleanRoot.replace(/\//g, "\\").replace(/\\+$/, "").toLowerCase();
    const normPath = path.replace(/\//g, "\\").replace(/\\+$/, "").toLowerCase();
    return normPath === normRoot || normPath.startsWith(`${normRoot}\\`);
  }
  const normRoot = cleanRoot === "/" ? "/" : cleanRoot.replace(/\/+$/, "");
  const normPath = path === "/" ? "/" : path.replace(/\/+$/, "");
  if (normRoot === "/") {
    return normPath === "/";
  }
  return normPath === normRoot || normPath.startsWith(`${normRoot}/`);
}

/**
 * Validates a single file or directory segment name (rejects empty, ".", "..", "/", "\\", "\0").
 */
export function validateSingleSegmentName(name) {
  const raw = String(name ?? "");
  const trimmed = raw.trim();
  if (!trimmed) return { ok: false, error: "名称不能为空" };
  if (trimmed === "." || trimmed === "..") return { ok: false, error: "名称不能为 . 或 .." };
  if (/[\/\\\0]/.test(raw)) return { ok: false, error: "名称不能包含 /、\\ 或空字符" };
  return { ok: true, value: trimmed };
}

function isValidIpv4Host(host) {
  const parts = String(host || "").split(".");
  if (parts.length !== 4) return false;
  return parts.every((part) => /^(0|[1-9]\d{0,2})$/.test(part) && Number(part) <= 255);
}

function parseIpv4ToU32(raw) {
  const text = String(raw ?? "").trim();
  const parts = text.split(".");
  if (parts.length !== 4) return null;
  let acc = 0;
  for (const part of parts) {
    if (!/^(0|[1-9]\d{0,2})$/.test(part)) return null;
    const octet = Number(part);
    if (octet < 0 || octet > 255) return null;
    acc = ((acc << 8) | octet) >>> 0;
  }
  return acc >>> 0;
}

function u32ToIpv4(ip) {
  const v = ip >>> 0;
  return `${(v >>> 24) & 255}.${(v >>> 16) & 255}.${(v >>> 8) & 255}.${v & 255}`;
}

function parseIpv4Cidr(cidr) {
  const raw = String(cidr ?? "").trim();
  const slash = raw.indexOf("/");
  if (slash <= 0 || slash !== raw.lastIndexOf("/")) return null;
  const ipPart = raw.slice(0, slash);
  const prefixPart = raw.slice(slash + 1);
  if (!/^\d{1,2}$/.test(prefixPart)) return null;
  const prefix = Number(prefixPart);
  if (!Number.isInteger(prefix) || prefix < 1 || prefix > 30) return null;
  const baseIp = parseIpv4ToU32(ipPart);
  if (baseIp === null) return null;
  const mask = (0xffffffff << (32 - prefix)) >>> 0;
  const hostMask = (~mask) >>> 0;
  const network = (baseIp & mask) >>> 0;
  const broadcast = (network | hostMask) >>> 0;
  return { prefix, mask, hostMask, network, broadcast };
}

/**
 * Reconciles member virtual IPs to fit within `virtualCidr` (IPv4 /1../30):
 * - Keeps valid, in-subnet, non-duplicate member IPs unchanged.
 * - Remaps out-of-subnet/invalid/duplicate/empty IPs by preserving their host suffix when available,
 *   or allocating the lowest unused host IP in [network + 1, broadcast - 1].
 * - Returns shallow-copied members untouched when `virtualCidr` is invalid or incomplete.
 */
export function reconcileMemberVirtualIps(virtualCidr, members) {
  if (!Array.isArray(members)) return [];
  const parsed = parseIpv4Cidr(virtualCidr);
  if (!parsed) {
    return members.map((m) => ({ ...m }));
  }

  const { mask, hostMask, network, broadcast } = parsed;
  const isValidHost = (ip) =>
    ((ip & mask) >>> 0) === network && ip !== network && ip !== broadcast;

  const result = members.map((m) => ({ ...m }));
  const assigned = new Array(result.length).fill(false);
  const used = new Set();

  // Pass 1: keep valid, in-subnet, unique IPs as-is.
  for (let i = 0; i < result.length; i += 1) {
    const existingIp = parseIpv4ToU32(result[i]?.virtual_ip);
    if (existingIp !== null && isValidHost(existingIp) && !used.has(existingIp)) {
      used.add(existingIp);
      result[i].virtual_ip = u32ToIpv4(existingIp);
      assigned[i] = true;
    }
  }

  // Pass 2: remap remaining members (preserving host suffix if available, else lowest unused host).
  let nextHost = (network + 1) >>> 0;
  for (let i = 0; i < result.length; i += 1) {
    if (assigned[i]) continue;
    const oldIp = parseIpv4ToU32(result[i]?.virtual_ip);
    if (oldIp !== null) {
      const candidate = (network | (oldIp & hostMask)) >>> 0;
      if (isValidHost(candidate) && !used.has(candidate)) {
        used.add(candidate);
        result[i].virtual_ip = u32ToIpv4(candidate);
        assigned[i] = true;
        continue;
      }
    }
    while (nextHost < broadcast && used.has(nextHost)) {
      nextHost = (nextHost + 1) >>> 0;
    }
    if (nextHost < broadcast) {
      used.add(nextHost);
      result[i].virtual_ip = u32ToIpv4(nextHost);
      assigned[i] = true;
      nextHost = (nextHost + 1) >>> 0;
    }
  }

  return result;
}

/**
 * Parses an IPv4 or [IPv6] host:port mapping address. Hostnames are rejected to
 * stay aligned with the backend SocketAddr parser.
 */
export function parseMappingAddr(addr) {
  const raw = String(addr ?? "").trim();
  if (!raw) return null;
  const match = raw.match(/^(?:\[([^\]]+)\]|([^:\s\[\]]+)):(\d+)$/);
  if (!match) return null;
  const port = Number(match[3]);
  if (!Number.isInteger(port) || port < 1 || port > 65535) return null;
  if (match[1]) {
    const literal = match[1].trim();
    if (!literal || !literal.includes(":") || !/^[0-9A-Fa-f:.]+$/.test(literal)) return null;
    try {
      const parsed = new URL(`http://[${literal}]:${port}/`);
      const host = parsed.hostname.toLowerCase();
      return { host, port, family: 6, normalized: `${host}:${port}` };
    } catch {
      return null;
    }
  }
  const host = match[2].trim();
  if (!isValidIpv4Host(host)) return null;
  return { host, port, family: 4, normalized: `${host}:${port}` };
}

/**
 * Validates IPv4:port and [IPv6]:port mapping addresses with port in 1..65535.
 */
export function validateMappingAddr(addr) {
  return Boolean(parseMappingAddr(addr));
}

export function normalizeMappingAddr(addr) {
  const parsed = parseMappingAddr(addr);
  return parsed ? parsed.normalized : String(addr ?? "").trim().toLowerCase();
}

/**
 * Normalizes user-entered port mapping address:
 * - Bare port (e.g. "8080") -> "127.0.0.1:8080"
 * - Full IPv4:port or [IPv6]:port -> normalized address
 */
export function normalizePortAddrInput(raw) {
  const trimmed = String(raw ?? "").trim();
  if (!trimmed) return "";
  if (/^\d{1,5}$/.test(trimmed)) {
    const port = Number(trimmed);
    if (Number.isInteger(port) && port >= 1 && port <= 65535) {
      return `127.0.0.1:${port}`;
    }
  }
  const parsed = parseMappingAddr(trimmed);
  return parsed ? parsed.normalized : trimmed;
}

/**
 * Selects optimal video playback strategy:
 * - .ts/.m2ts/.mts on direct channel with local ffmpeg -> "compat_remux" (zero-reencode fMP4)
 * - .ts/.m2ts/.mts without local ffmpeg -> "mpegts" (when supported) or "native"
 * - All other formats -> "native"
 */
const BROWSER_UNSUPPORTED_VIDEO_EXTS = new Set([
  "avi", "wmv", "asf", "rmvb", "rm", "vob", "mpg", "mpeg", "flv", "f4v", "mxf",
]);

export function chooseVideoPlaybackStrategy({
  ext = "",
  channel = "direct",
  localFfmpegAvailable = false,
  mpegtsSupported = false,
} = {}) {
  const cleanExt = String(ext || "").trim().toLowerCase();
  const isMpegTs = cleanExt === "ts" || cleanExt === "m2ts" || cleanExt === "mts";
  if (isMpegTs) {
    if (channel === "direct" && Boolean(localFfmpegAvailable)) {
      return "compat_remux";
    }
    if (mpegtsSupported) {
      return "mpegts";
    }
    return "native";
  }
  if (BROWSER_UNSUPPORTED_VIDEO_EXTS.has(cleanExt) && channel === "direct" && Boolean(localFfmpegAvailable)) {
    return "compat_transcode";
  }
  return "native";
}

/**
 * Returns true when browser native playback failure or videoWidth===0 should
 * seamlessly auto-switch to local ffmpeg ?compat=1 transcoding.
 */
export function shouldAutoSwitchToCompat({
  channel = "direct",
  localFfmpegAvailable = false,
  compatMode = false,
} = {}) {
  return !compatMode && channel === "direct" && Boolean(localFfmpegAvailable);
}

/**
 * Matches the backend unique key: (source_device_id, proto, listen_addr).
 */
export function mappingRuleDedupeKey(rule) {
  const source = String(rule?.source_device_id || "").trim();
  const proto = String(rule?.proto || "tcp").trim().toLowerCase() === "udp" ? "udp" : "tcp";
  return `${source}\u0000${proto}\u0000${normalizeMappingAddr(rule?.listen_addr)}`;
}

export function findMappingRuleConflicts(existingRules, candidateRules) {
  const existing = Array.isArray(existingRules) ? existingRules : [];
  const candidates = (Array.isArray(candidateRules) ? candidateRules : [candidateRules]).filter(Boolean);
  const keys = new Set(existing.map(mappingRuleDedupeKey));
  const accepted = [];
  const conflicts = [];
  for (const rule of candidates) {
    const key = mappingRuleDedupeKey(rule);
    if (keys.has(key)) {
      conflicts.push(rule);
    } else {
      keys.add(key);
      accepted.push(rule);
    }
  }
  return { accepted, conflicts };
}

export function summarizePresetRules(rules) {
  const list = (Array.isArray(rules) ? rules : [rules]).filter(Boolean);
  const ports = { tcp: [], udp: [] };
  for (const rule of list) {
    const proto = String(rule.proto || "tcp").toLowerCase() === "udp" ? "udp" : "tcp";
    const listen = String(rule.listen_addr || "");
    const port = listen.slice(listen.lastIndexOf(":") + 1);
    if (port && !ports[proto].includes(port)) ports[proto].push(port);
  }
  const portLines = [];
  if (ports.tcp.length) portLines.push(`TCP 端口 ${ports.tcp.join(" / ")}`);
  if (ports.udp.length) portLines.push(`UDP 端口 ${ports.udp.join(" / ")}`);
  return {
    count: list.length,
    portLines,
    ruleLines: list.map((r) => `${String(r.proto || "tcp").toUpperCase()} ${r.listen_addr} → ${r.target_addr}`),
  };
}

export function formatRelayPolicyLabel(allowFileProxy = false) {
  return allowFileProxy ? "直连优先 · 零中继（应急文件代理除外）" : "直连优先 · 零中继";
}

export function normalizeUdpFecK(value, fallback = DEFAULT_UDP_FEC_K) {
  const n = Number(value);
  if (!Number.isFinite(n)) return fallback;
  const k = Math.trunc(n);
  if (k < UDP_FEC_MIN || k > UDP_FEC_MAX) return fallback;
  return k;
}

/**
 * Ensures a URL uses http:// or https:// before placing it in an <a href>.
 */
export function isSafeHttpUrl(url) {
  const raw = String(url || "").trim();
  return /^https?:\/\//i.test(raw);
}

/**
 * Builds a validated NetworkConfig payload matching p2p-proto::types::NetworkConfig.
 * Always enforces allow_relay: false (zero-relay architecture).
 */
export function buildNetworkPayload(draft = {}) {
  const validModes = new Set([
    NETWORK_MODES.PORT_FORWARD,
    NETWORK_MODES.TUN_MESH,
    NETWORK_MODES.HYBRID,
  ]);
  const validPrefs = new Set([
    TRANSPORT_PREFS.IPV6_FIRST,
    TRANSPORT_PREFS.IPV4_ONLY,
  ]);

  const mode = validModes.has(draft.mode)
    ? draft.mode
    : NETWORK_MODES.PORT_FORWARD;
  const transportPref = validPrefs.has(draft.transport_pref)
    ? draft.transport_pref
    : TRANSPORT_PREFS.IPV6_FIRST;

  const udpFecK = normalizeUdpFecK(draft.udp_fec_k);

  const winNum = Number(draft.dense_large_step_window);
  const denseWindow =
    Number.isFinite(winNum) && winNum > 0
      ? Math.trunc(winNum)
      : DEFAULT_DENSE_LARGE_STEP_WINDOW;

  const members = Array.isArray(draft.members)
    ? draft.members.map((m) => ({
        device_id: String(m.device_id || "").trim(),
        name: String(m.name || m.device_id || "").trim(),
        virtual_ip: m.virtual_ip ? String(m.virtual_ip).trim() : null,
        shared_routes: Array.isArray(m.shared_routes)
          ? m.shared_routes.map((r) => String(r).trim()).filter(Boolean)
          : [],
        role_hint: m.role_hint ? String(m.role_hint).trim() : null,
      })).filter((m) => m.device_id.length > 0)
    : [];

  const portMappings = Array.isArray(draft.port_mappings)
    ? draft.port_mappings.map((r, idx) => ({
        id: String(r.id || `rule-${idx + 1}`).trim(),
        name: String(r.name || "自定义规则").trim(),
        preset: r.preset ? String(r.preset).trim() : null,
        source_device_id: String(r.source_device_id || "").trim(),
        target_device_id: String(r.target_device_id || "").trim(),
        proto: String(r.proto || "tcp").toLowerCase() === "udp" ? "udp" : "tcp",
        listen_addr: String(r.listen_addr || "").trim(),
        target_addr: String(r.target_addr || "").trim(),
        enabled: r.enabled !== false,
      }))
    : [];

  const updatedAt = Number.isFinite(Number(draft.updated_at_unix)) && Number(draft.updated_at_unix) > 0
    ? Math.trunc(Number(draft.updated_at_unix))
    : Math.floor(Date.now() / 1000);

  return {
    mode,
    virtual_cidr: String(draft.virtual_cidr || DEFAULT_VIRTUAL_CIDR).trim() || DEFAULT_VIRTUAL_CIDR,
    transport_pref: transportPref,
    udp_fec_k: udpFecK,
    dense_large_step_window: denseWindow,
    // Strictly enforced: relay traffic is forbidden in p2p-remote.
    allow_relay: false,
    // Opt-in emergency file-only proxy through controller for agentless browsers.
    allow_file_proxy: Boolean(draft.allow_file_proxy),
    members,
    port_mappings: portMappings,
    updated_at_unix: updatedAt,
  };
}

export function formatBytes(bytes) {
  const n = Number(bytes);
  if (!Number.isFinite(n) || n <= 0) return "0 B";
  const units = ["B", "KB", "MB", "GB", "TB"];
  const exp = Math.min(Math.floor(Math.log(n) / Math.log(1024)), units.length - 1);
  const value = n / 1024 ** exp;
  return exp === 0 ? `${Math.round(value)} B` : `${value.toFixed(value >= 100 ? 0 : 1)} ${units[exp]}`;
}

export function formatSpeed(bytesPerSec) {
  const n = Number(bytesPerSec);
  if (!Number.isFinite(n) || n <= 0) return "0 B/s";
  if (n < 1024) return `${Math.round(n)} B/s`;
  if (n < 1024 * 1024) {
    const kb = n / 1024;
    return `${kb.toFixed(kb >= 100 ? 0 : 1)} KB/s`;
  }
  const mb = n / (1024 * 1024);
  if (mb < 1024) {
    return `${mb.toFixed(mb >= 100 ? 0 : 1)} MB/s`;
  }
  return `${(mb / 1024).toFixed(2)} GB/s`;
}

export function formatRtt(rttMs) {
  if (rttMs === null || rttMs === undefined || rttMs === "") return "—";
  const n = Number(rttMs);
  if (!Number.isFinite(n) || n < 0) return "—";
  if (n === 0) return "< 0.1 ms";
  return `${n.toFixed(n < 10 ? 1 : 0)} ms`;
}

/**
 * Maps raw NAT strings (including legacy "LinearSymmeric" / "RandomSymmeric" typos)
 * into crisp Chinese labels and visual tones.
 */
export function formatNatBadge(natType, online = true) {
  const raw = String(natType ?? "").trim();
  const key = raw.toLowerCase();
  const isOffline = online === false;

  if (key === "none" || key === "open" || key === "public") {
    return { label: "公网直连", tone: isOffline ? "offline" : "online", raw };
  }
  if (key === "cone" || key === "full_cone" || key === "restricted_cone" || key === "port_restricted") {
    return { label: "Cone NAT", tone: isOffline ? "offline" : "info", raw };
  }
  if (
    key === "linearsymmeric" ||
    key === "linearsymmetric" ||
    key === "linear_symmetric" ||
    key === "symmetric_linear"
  ) {
    return { label: "线性对称 NAT", tone: isOffline ? "offline" : "warn", raw };
  }
  if (
    key === "randomsymmeric" ||
    key === "randomsymmetric" ||
    key === "random_symmetric" ||
    key === "symmetric_random" ||
    key === "symmetric"
  ) {
    return { label: "随机对称 NAT", tone: isOffline ? "offline" : "warn", raw };
  }
  if (isOffline) {
    return { label: "未探测", tone: "offline", raw };
  }
  return { label: "NAT 探测中…", tone: "warn", raw };
}

/**
 * Maps a LinkStatus object into a unified phase/mode descriptor.
 * Disconnected/failed states always have connected=false so stale RTT is never shown.
 */
export function formatLinkPhase(link) {
  if (!link || typeof link !== "object") {
    return {
      label: "未连接",
      stateLabel: "未连接",
      pathLabel: "—",
      tone: "offline",
      connected: false,
      isFailed: false,
      isActive: false,
      detail: "",
    };
  }
  const st = String(link.state || "").trim().toLowerCase();
  const phase = String(link.phase || st).trim().toLowerCase();
  const pathKind = String(link.path_kind || "").trim().toLowerCase();
  const detail = String(link.phase_detail || "").trim();

  if (st === "connected") {
    if (pathKind === "direct_lan") {
      return {
        label: "局域网直连",
        stateLabel: "已连接",
        pathLabel: "局域网直连",
        tone: "online",
        connected: true,
        isFailed: false,
        isActive: true,
        detail,
      };
    }
    if (pathKind === "direct_ipv6") {
      return {
        label: "IPv6 直连",
        stateLabel: "已连接",
        pathLabel: "IPv6 直连",
        tone: "online",
        connected: true,
        isFailed: false,
        isActive: true,
        detail,
      };
    }
    if (pathKind === "punch_ipv4") {
      return {
        label: "IPv4 打洞直连",
        stateLabel: "已连接",
        pathLabel: "IPv4 打洞直连",
        tone: "info",
        connected: true,
        isFailed: false,
        isActive: true,
        detail,
      };
    }
    return {
      label: "IPv4 直连",
      stateLabel: "已连接",
      pathLabel: "IPv4 直连",
      tone: "info",
      connected: true,
      isFailed: false,
      isActive: true,
      detail,
    };
  }

  if (phase === "probing" || phase === "discovering" || st === "probing" || st === "discovering") {
    return {
      label: "NAT/路径探测中",
      stateLabel: "NAT/路径探测中",
      pathLabel: "探测中",
      tone: "warn",
      connected: false,
      isFailed: false,
      isActive: true,
      detail,
    };
  }
  if (phase === "punching_ipv6" || st === "punching_ipv6") {
    return {
      label: "IPv6 探测中",
      stateLabel: "IPv6 探测中",
      pathLabel: "IPv6 探测中",
      tone: "warn",
      connected: false,
      isFailed: false,
      isActive: true,
      detail,
    };
  }
  if (phase === "punching_ipv4" || phase === "punching" || st === "punching_ipv4" || st === "punching") {
    return {
      label: "IPv4 打洞中",
      stateLabel: "IPv4 打洞中",
      pathLabel: "IPv4 打洞中",
      tone: "warn",
      connected: false,
      isFailed: false,
      isActive: true,
      detail,
    };
  }
  if (phase === "handshaking" || st === "handshaking" || st === "connecting") {
    return {
      label: "加密握手中",
      stateLabel: "加密握手中",
      pathLabel: "握手中",
      tone: "warn",
      connected: false,
      isFailed: false,
      isActive: true,
      detail,
    };
  }
  if (st === "failed" || st === "error" || phase === "failed") {
    return {
      label: "打洞失败",
      stateLabel: "打洞失败",
      pathLabel: "—",
      tone: "danger",
      connected: false,
      isFailed: true,
      isActive: false,
      detail,
    };
  }
  if (st === "disconnected" || st === "closed" || st === "offline" || phase === "disconnected") {
    return {
      label: "已断开",
      stateLabel: "已断开",
      pathLabel: "—",
      tone: "offline",
      connected: false,
      isFailed: false,
      isActive: false,
      detail,
    };
  }
  return {
    label: link.state || "未知",
    stateLabel: link.state || "未知",
    pathLabel: "—",
    tone: "offline",
    connected: false,
    isFailed: false,
    isActive: false,
    detail,
  };
}

function linkPairRank(link) {
  const phase = formatLinkPhase(link);
  const kind = String(link?.path_kind || "").toLowerCase();
  if (phase.connected) {
    if (kind === "direct_lan") return 40;
    if (kind === "direct_ipv6") return 30;
    if (kind === "punch_ipv4") return 20;
    return 15;
  }
  if (phase.isActive) return 10;
  if (phase.isFailed) return 2;
  return 1;
}

function sortLinksByQuality(list) {
  return [...list].sort((a, b) => {
    const rd = linkPairRank(b) - linkPairRank(a);
    if (rd !== 0) return rd;
    return (Number(a?.rtt_ms) || Infinity) - (Number(b?.rtt_ms) || Infinity);
  });
}

/**
 * Returns the peer device ID opposite `deviceId` in `link`, or "".
 */
export function peerDeviceIdForLink(link, deviceId) {
  if (!link || !deviceId) return "";
  if (link.from_device_id === deviceId) return String(link.to_device_id || "");
  if (link.to_device_id === deviceId) return String(link.from_device_id || "");
  return "";
}

/**
 * Returns ONLY the link between `selfDeviceId` and `deviceId`, or null if unknown/absent.
 */
export function findSelfLink(links, selfDeviceId, deviceId) {
  const selfId = String(selfDeviceId || "").trim();
  const devId = String(deviceId || "").trim();
  if (!selfId || !devId || selfId === devId || !Array.isArray(links) || !links.length) {
    return null;
  }
  const matches = links.filter(
    (l) =>
      (l.from_device_id === selfId && l.to_device_id === devId) ||
      (l.from_device_id === devId && l.to_device_id === selfId),
  );
  if (!matches.length) return null;
  return sortLinksByQuality(matches)[0];
}

/**
 * Returns links involving `deviceId` and OTHER devices (excluding `selfDeviceId` when known).
 */
export function findOtherLinks(links, selfDeviceId, deviceId) {
  const selfId = String(selfDeviceId || "").trim();
  const devId = String(deviceId || "").trim();
  if (!devId || !Array.isArray(links) || !links.length) {
    return [];
  }
  const related = links.filter((l) => {
    const involvesDev = l.from_device_id === devId || l.to_device_id === devId;
    if (!involvesDev) return false;
    if (selfId) {
      return l.from_device_id !== selfId && l.to_device_id !== selfId;
    }
    return true;
  });
  return sortLinksByQuality(related);
}

/**
 * Computes the truthful fleet-wide Topbar summary from all reported links.
 */
export function formatTopbarFleetSummary(links = []) {
  const seen = new Map();
  for (const l of Array.isArray(links) ? links : []) {
    if (!l || typeof l !== "object") continue;
    const a = String(l.from_device_id || "").trim();
    const b = String(l.to_device_id || "").trim();
    const key = a && b ? (a < b ? `${a}\0${b}` : `${b}\0${a}`) : `${a}\0${b}\0${seen.size}`;
    const prev = seen.get(key);
    if (!prev || linkPairRank(l) > linkPairRank(prev)) {
      seen.set(key, l);
    }
  }

  let connectedPairs = 0;
  let punchingCount = 0;
  let failedCount = 0;

  for (const l of seen.values()) {
    const phase = formatLinkPhase(l);
    if (phase.connected) {
      connectedPairs += 1;
    } else if (phase.isActive) {
      punchingCount += 1;
    } else if (phase.isFailed) {
      failedCount += 1;
    }
  }

  if (connectedPairs > 0) {
    const parts = [`${connectedPairs} 条直连`];
    if (punchingCount > 0) {
      parts.push(`${punchingCount} 条打洞中`);
    }
    parts.push("零中继");
    return {
      text: parts.join(" · "),
      cls: "",
      connectedPairs,
      punchingCount,
      failedCount,
    };
  }

  if (punchingCount > 0) {
    return {
      text: `${punchingCount} 条打洞中`,
      cls: "is-warn",
      connectedPairs,
      punchingCount,
      failedCount,
    };
  }

  if (failedCount > 0) {
    return {
      text: "暂无直连隧道",
      cls: "is-danger",
      connectedPairs,
      punchingCount,
      failedCount,
    };
  }

  return {
    text: "暂无直连隧道",
    cls: "is-wait",
    connectedPairs,
    punchingCount,
    failedCount,
  };
}

/**
 * Validates a Sunshine target choice to prevent same-device rules and warn on non-Windows targets.
 */
export function evaluateSunshineTarget(sourceDeviceId, targetDev) {
  const srcId = String(sourceDeviceId || "").trim();
  const targetId = String(targetDev?.device_id || "").trim();
  if (!srcId || !targetId || srcId === targetId) {
    return {
      allowed: false,
      warnNonWindows: false,
      reason: "无法将设备映射到自身，请先接入至少 2 台设备",
    };
  }
  const osKey = String(targetDev?.os || "").trim().toLowerCase();
  const warnNonWindows = osKey !== "windows";
  return {
    allowed: true,
    warnNonWindows,
    reason: warnNonWindows
      ? `目标设备系统为 ${targetDev?.os || "未知"}，并非 Windows，Sunshine 串流通常需部署在 Windows 主机`
      : "",
  };
}

export function isLocalAgentUnreachable(err) {
  if (!err) return true;
  if (err.name === "AbortError" || err.name === "TimeoutError") return true;
  if (err instanceof TypeError) return true;
  const status = Number(err.status);
  if (Number.isFinite(status) && status > 0) return false;
  return true;
}

export function shouldAutoFallbackToProxy(err, allowFileProxy) {
  if (!allowFileProxy) return false;
  return isLocalAgentUnreachable(err) || Number(err?.status) === 502;
}

export function formatRelativeTime(unixSecs, nowSecs = Math.floor(Date.now() / 1000)) {
  const ts = Number(unixSecs);
  if (!Number.isFinite(ts) || ts <= 0) return "从未";
  const diff = Math.max(0, Math.floor(nowSecs - ts));
  if (diff < 10) return "刚刚";
  if (diff < 60) return `${diff} 秒前`;
  if (diff < 3600) return `${Math.floor(diff / 60)} 分钟前`;
  if (diff < 86400) return `${Math.floor(diff / 3600)} 小时前`;
  return `${Math.floor(diff / 86400)} 天前`;
}

export function formatDateTime(unixSecs) {
  const ts = Number(unixSecs);
  if (!Number.isFinite(ts) || ts <= 0) return "—";
  const d = new Date(ts * 1000);
  const pad = (v) => String(v).padStart(2, "0");
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}`;
}

export function joinRemotePath(base, name) {
  const cleanName = String(name || "").trim().replace(/^[/\\]+/, "");
  if (!cleanName) return base || "/";
  if (!base || base === "/") return `/${cleanName}`;
  const isWin = /^[A-Za-z]:/.test(base) || base.includes("\\");
  const sep = isWin ? "\\" : "/";
  const trimmedBase = base.replace(/[/\\]+$/, "");
  if (isWin && /^[A-Za-z]:$/.test(trimmedBase)) {
    return `${trimmedBase}\\${cleanName}`;
  }
  return `${trimmedBase}${sep}${cleanName}`;
}

export function parentRemotePath(path) {
  const raw = String(path || "").trim();
  if (!raw || raw === "/") return "/";
  const isWin = /^[A-Za-z]:/.test(raw);
  if (isWin) {
    const norm = raw.replace(/\//g, "\\").replace(/\\+$/, "");
    if (/^[A-Za-z]:$/.test(norm)) return `${norm}\\`;
    const idx = norm.lastIndexOf("\\");
    if (idx <= 2) return `${norm.slice(0, 2)}\\`;
    return norm.slice(0, idx);
  }
  const norm = raw.replace(/\/+$/, "");
  const idx = norm.lastIndexOf("/");
  if (idx <= 0) return "/";
  return norm.slice(0, idx);
}

export function splitBreadcrumbs(path) {
  const raw = String(path || "").trim();
  if (!raw) return [{ label: "/", path: "/" }];
  if (/^[A-Za-z]:/.test(raw)) {
    const norm = raw.replace(/\//g, "\\").replace(/\\+$/, "");
    const parts = norm.split("\\").filter(Boolean);
    if (parts.length === 0) return [{ label: raw, path: raw }];
    const crumbs = [];
    let acc = "";
    parts.forEach((part, i) => {
      acc = i === 0 ? `${part}\\` : `${acc.replace(/\\$/, "")}\\${part}`;
      crumbs.push({ label: part, path: acc });
    });
    return crumbs;
  }
  const parts = raw.split("/").filter(Boolean);
  const crumbs = [{ label: "/", path: "/" }];
  let acc = "";
  for (const part of parts) {
    acc += `/${part}`;
    crumbs.push({ label: part, path: acc });
  }
  return crumbs;
}

export function sanitizeOrigin(url) {
  const trimmed = String(url || "").trim().replace(/\/+$/, "");
  if (!trimmed) return DEFAULT_LOCAL_AGENT_ORIGIN;
  if (!/^https?:\/\//i.test(trimmed)) return DEFAULT_LOCAL_AGENT_ORIGIN;
  return trimmed;
}

export function loadStoredToken() {
  try {
    return globalThis.localStorage?.getItem(TOKEN_STORAGE_KEY) || "";
  } catch {
    return "";
  }
}

export function saveStoredToken(token) {
  try {
    if (token) {
      globalThis.localStorage?.setItem(TOKEN_STORAGE_KEY, token);
    } else {
      globalThis.localStorage?.removeItem(TOKEN_STORAGE_KEY);
    }
  } catch {
    // Ignore storage errors (private mode, non-browser environments).
  }
}

export function loadLocalAgentOrigin() {
  try {
    return sanitizeOrigin(globalThis.localStorage?.getItem(LOCAL_AGENT_STORAGE_KEY));
  } catch {
    return DEFAULT_LOCAL_AGENT_ORIGIN;
  }
}

export function saveLocalAgentOrigin(origin) {
  const clean = sanitizeOrigin(origin);
  try {
    globalThis.localStorage?.setItem(LOCAL_AGENT_STORAGE_KEY, clean);
  } catch {
    // Ignore storage errors.
  }
  return clean;
}

export class ApiError extends Error {
  constructor(message, status = 0, payload = null) {
    super(message);
    this.name = "ApiError";
    this.status = status;
    this.payload = payload;
    this.code =
      payload && typeof payload === "object"
        ? String(payload.error || payload.code || "").trim()
        : "";
  }
}

const ERROR_CODE_HINTS = Object.freeze({
  invalid_network_config: {
    reason: "组网配置未通过校验",
    suggestion: "请检查虚拟网段、UDP FEC（1–64）、成员虚拟 IP 和端口映射监听地址后再保存。",
  },
  relay_forbidden: {
    reason: "当前产品禁止隧道中继",
    suggestion: "请保持 allow_relay=false；只有应急文件代理允许文件字节经控制中心转发。",
  },
  invalid_install_parameter: {
    reason: "安装参数包含非法字符",
    suggestion: "请检查控制中心地址和 Master Token，去除控制字符或中文引号后重试。",
  },
  unsupported_platform: {
    reason: "暂不支持该安装平台",
    suggestion: "请选择 Windows、Linux 或 Android 平台后重试。",
  },
  unauthorized: {
    reason: "Master Token 未授权或已失效",
    suggestion: "请点击右上角 Token，重新输入控制中心配置的 Master Token。",
  },
  device_not_found: {
    reason: "设备不存在或已被移除",
    suggestion: "请刷新设备列表，确认设备已重新注册并在线。",
  },
  device_offline: {
    reason: "目标设备当前离线",
    suggestion: "请确认设备已开机且 Agent 正在运行，待其重新上线后再试。",
  },
  file_proxy_disabled: {
    reason: "应急文件代理未开启",
    suggestion: "请到「组网与映射」将「应急文件代理」设为开启，或改用本机直连。",
  },
  payload_too_large: {
    reason: "文件或请求内容过大（HTTP 413）",
    suggestion: "控制中心单文件上限 128 MiB；若经由 Cloudflare Free 代理，单次上传限制为 100 MB。大文件请切换「本机直连」（P2P）或改用直连域名（direct.*）上传。",
  },
  not_found: {
    reason: "请求的资源不存在",
    suggestion: "请刷新页面，确认设备、目录或文件仍然存在。",
  },
  internal_error: {
    reason: "控制中心内部错误",
    suggestion: "请稍后重试；若持续出现，请查看控制中心日志。",
  },
});

function extractErrorMessage(err) {
  if (!err) return "";
  if (typeof err === "string") return err.trim();
  const payload = err.payload;
  const parts = [];
  if (err.message) parts.push(String(err.message));
  if (payload && typeof payload === "object") {
    if (payload.error) parts.push(String(payload.error));
    if (payload.message) parts.push(String(payload.message));
  } else if (typeof payload === "string" && payload.trim()) {
    parts.push(payload.trim());
  }
  return parts.join(" · ").trim();
}

function extractErrorCode(err) {
  if (!err) return "";
  const payload = err.payload;
  const candidates = [];
  if (typeof err === "object") {
    if (err.code) candidates.push(err.code);
    if (err.error) candidates.push(err.error);
    if (payload && typeof payload === "object") {
      if (payload.error) candidates.push(payload.error);
      if (payload.code) candidates.push(payload.code);
    }
  }
  for (const raw of candidates) {
    const key = String(raw || "").trim().toLowerCase();
    if (ERROR_CODE_HINTS[key]) return key;
  }
  return "";
}

/**
 * Converts machine error codes / raw backend messages into a user-facing
 * Chinese reason plus an actionable next step.
 */
export function explainError(err, options = {}) {
  const opts = typeof options === "string" ? { fallback: options } : options || {};
  const fallback = opts.fallback || "操作失败";
  const context = String(opts.context || "").trim();
  const message = extractErrorMessage(err);
  const lower = message.toLowerCase();
  const code = extractErrorCode(err);
  const status = Number(err?.status) || 0;
  const payloadError =
    err && typeof err === "object" && err.payload && typeof err.payload === "object"
      ? String(err.payload.error || "").trim().toLowerCase()
      : "";

  const make = (reason, suggestion) => ({
    code: code || payloadError,
    reason,
    suggestion,
    text: `${reason}。${suggestion}`,
  });

  if (/udp_fec_k must be in 1\.\.=64|udp_fec_k.*1.*64/.test(lower)) {
    return make("UDP FEC 系数必须在 1–64 之间", "请在「组网与映射」重新选择 1–64 之间的 FEC 数值（推荐 k=4）后再保存");
  }
  if (/invalid ipv4 virtual_cidr/.test(lower)) {
    return make("虚拟网段不是合法的 IPv4 CIDR", "请填写形如 10.3.2.0/24 的网段后重试");
  }
  if (/invalid listen_addr|invalid target_addr|invalid socket address/.test(lower)) {
    return make("端口映射地址格式无效", "请填写 IPv4 或 [IPv6] 加端口，例如 127.0.0.1:8080（不支持 localhost 等主机名）");
  }
  if (/duplicate port mapping listener/.test(lower)) {
    return make("同一来源设备重复监听同一端口", "请删除或修改冲突规则；同一「来源 + 协议 + 监听地址」只能出现一次");
  }
  if (/duplicate member virtual_ip/.test(lower)) {
    return make("成员虚拟 IP 重复", "请为每位成员分配不同的虚拟 IP 后再保存");
  }
  if (/payload too large|payload_too_large|exceeds maximum allowed size|content-length.*exceeds|request entity too large/.test(lower) || status === 413) {
    if (context === "proxy-fs-upload") {
      return make(
        "上传文件超过代理上限（HTTP 413）",
        "Cloudflare Free 代理单次上传上限为 100 MB（控制中心单文件上限 128 MiB）；大文件请切换至「本机直连」（P2P）或改用直连域名（direct.*）上传",
      );
    }
    return make(
      "文件或请求内容过大（HTTP 413）",
      "单文件上限 128 MiB（经 Cloudflare Free 代理时上限为 100 MB）；大文件请切换至「本机直连」（P2P）或改用直连域名（direct.*）上传",
    );
  }
  if (/confirm_token must not be empty/.test(lower)) {
    return make("缺少电源操作确认词", "请按提示输入完整确认词（REBOOT 或 SHUTDOWN）后重试");
  }
  if (/disabled by policy/.test(lower)) {
    return make("目标设备已禁用该操作", "请检查目标设备的电源控制安全策略，或先在设备上开启对应能力");
  }
  if (/peer_offline|peer offline|target device .*offline/.test(lower) || code === "device_offline") {
    return make("目标设备当前离线", "请确认设备已开机且 Agent 正在运行，待其重新上线后再试");
  }
  if (code === "device_not_found") {
    return make("设备不存在或已被移除", "请刷新设备列表，确认设备已重新注册并在线");
  }
  if (/no such file|os error 2/.test(lower)) {
    return make("找不到指定文件或目录", "请刷新文件列表，确认路径仍然存在后再操作");
  }
  if (code === "not_found" || /\bnot found\b/.test(lower)) {
    return make("请求的资源不存在", "请刷新页面，确认设备、目录或文件仍然存在");
  }
  if (/access denied|permission denied|outside allowed roots|path traversal|is a directory|not a regular file|read-only/.test(lower)) {
    return make("文件操作被拒绝", "请确认文件未被占用、不是只读文件，且路径位于共享目录内");
  }
  if (/(failed to fetch|networkerror|load failed|fetch failed|network error)/.test(lower) || (err && err.name === "TypeError")) {
    if (context === "local-agent") {
      return make("未检测到本机 Agent 或网络中断", "请确认运行 P2P Agent 的电脑已启动托盘程序；远程电源需在装有 Agent 的电脑上操作，或改用手机 App");
    }
    return make("无法连接控制中心", "请确认控制中心正在运行且地址可达，稍后点击刷新重试");
  }
  if (status === 502) {
    return make("本机 Agent 无法连接目标设备", "请先在设备页确认两者已建立直连，或稍后重试");
  }
  if (status === 401 || code === "unauthorized" || payloadError === "unauthorized") {
    return make("Master Token 未授权或已失效", "请点击右上角 Token，重新输入控制中心配置的 Master Token");
  }
  if (code && ERROR_CODE_HINTS[code]) {
    return make(ERROR_CODE_HINTS[code].reason, ERROR_CODE_HINTS[code].suggestion);
  }
  if (status === 400) {
    return make("请求参数未被接受", "请检查表单内容（地址、端口、FEC 等）后重试");
  }
  if (status === 403) {
    return make("操作被策略禁止", "请检查目标设备的安全策略或应急文件代理开关");
  }
  if (status === 404) {
    return make("请求的资源不存在", "请刷新页面，确认设备、目录或文件仍然存在");
  }
  if (status >= 500) {
    return make("控制中心内部错误", "请稍后重试；若持续出现，请查看控制中心日志");
  }
  if (message && /[\u4e00-\u9fff]/.test(message)) {
    return make(message, "请稍后重试；若持续失败，请刷新页面或查看控制中心日志");
  }
  return make(fallback, "请稍后重试；若持续失败，请刷新页面并查看控制中心日志");
}

export function humanizeError(err, fallbackOrOptions = "操作失败") {
  return explainError(err, fallbackOrOptions).text;
}

export class ConsoleApi {
  constructor({ onUnauthorized = null, baseUrl = "" } = {}) {
    this.baseUrl = String(baseUrl || "").replace(/\/+$/, "");
    this.token = loadStoredToken();
    this.localAgentOrigin = loadLocalAgentOrigin();
    this.onUnauthorized = onUnauthorized;
  }

  setToken(token) {
    this.token = String(token || "").trim();
    saveStoredToken(this.token);
  }

  clearToken() {
    this.token = "";
    saveStoredToken("");
  }

  setLocalAgentOrigin(origin) {
    this.localAgentOrigin = saveLocalAgentOrigin(origin);
    return this.localAgentOrigin;
  }

  async request(path, options = {}, { base = this.baseUrl, includeAuth = true } = {}) {
    const { timeoutMs = 30_000, signal: externalSignal, ...fetchOptions } = options;
    const headers = new Headers(fetchOptions.headers || {});
    if (includeAuth && this.token && !headers.has("Authorization")) {
      headers.set("Authorization", `Bearer ${this.token}`);
    }
    if (fetchOptions.body && typeof fetchOptions.body === "string" && !headers.has("Content-Type")) {
      headers.set("Content-Type", "application/json");
    }

    const controller = new AbortController();
    let timerId = null;
    const onExternalAbort = () => controller.abort(externalSignal?.reason);
    if (externalSignal) {
      if (externalSignal.aborted) {
        controller.abort(externalSignal.reason);
      } else {
        externalSignal.addEventListener("abort", onExternalAbort, { once: true });
      }
    }
    if (Number.isFinite(timeoutMs) && timeoutMs > 0) {
      timerId = setTimeout(() => {
        controller.abort(
          Object.assign(new Error(`请求超时 (${Math.round(timeoutMs / 1000)}s)`), {
            name: "TimeoutError",
          }),
        );
      }, timeoutMs);
    }

    let res;
    let payload;
    try {
      res = await fetch(`${base}${path}`, {
        ...fetchOptions,
        headers,
        signal: controller.signal,
      });

      if (res.status === 401 && includeAuth && base === this.baseUrl) {
        if (typeof this.onUnauthorized === "function") {
          this.onUnauthorized();
        }
        throw new ApiError("Master Token 未授权或已失效", 401);
      }
      if (res.status === 401 && includeAuth) {
        throw new ApiError("本地 Agent Master Token 未授权或已失效", 401);
      }

      const contentType = res.headers.get("content-type") || "";
      const isJson = contentType.includes("application/json");
      payload = isJson ? await res.json().catch(() => null) : await res.text().catch(() => "");
    } finally {
      if (timerId !== null) clearTimeout(timerId);
      if (externalSignal) {
        externalSignal.removeEventListener("abort", onExternalAbort);
      }
    }

    if (!res.ok) {
      const msg =
        (payload && typeof payload === "object" && (payload.message || payload.error)) ||
        (typeof payload === "string" && payload.trim()) ||
        `请求失败 (HTTP ${res.status})`;
      throw new ApiError(msg, res.status, payload);
    }

    return payload;
  }

  // Control-plane endpoints
  async verifyToken(token) {
    const clean = String(token || "").trim();
    if (!clean) {
      throw new ApiError("请输入 Master Token", 400);
    }
    const res = await fetch(`${this.baseUrl}/api/v1/auth/verify`, {
      method: "POST",
      headers: {
        Authorization: `Bearer ${clean}`,
      },
    });
    if (res.status === 401) {
      throw new ApiError("Master Token 无效或未授权", 401);
    }
    const contentType = res.headers.get("content-type") || "";
    const isJson = contentType.includes("application/json");
    const payload = isJson ? await res.json().catch(() => null) : await res.text().catch(() => "");
    if (!res.ok) {
      const msg =
        (payload && typeof payload === "object" && (payload.message || payload.error)) ||
        (typeof payload === "string" && payload.trim()) ||
        `验证失败 (HTTP ${res.status})`;
      throw new ApiError(msg, res.status, payload);
    }
    return payload ?? { ok: true };
  }

  getDevices() {
    return this.request("/api/v1/devices");
  }

  deleteDevice(deviceId) {
    return this.request(`/api/v1/devices/${encodeURIComponent(deviceId)}`, {
      method: "DELETE",
    });
  }

  async pruneOfflineDevices(fallbackOfflineIds = []) {
    try {
      return await this.request("/api/v1/devices/prune-offline", {
        method: "POST",
      });
    } catch (err) {
      const status = Number(err?.status);
      if (status !== 404 && status !== 405) {
        throw err;
      }
    }

    const ids = Array.from(
      new Set(
        (Array.isArray(fallbackOfflineIds) ? fallbackOfflineIds : [])
          .map((id) => String(id ?? "").trim())
          .filter(Boolean),
      ),
    );
    const deleted = [];
    let firstError = null;
    for (const id of ids) {
      try {
        await this.deleteDevice(id);
        deleted.push(id);
      } catch (err) {
        if (err?.status === 401) throw err;
        if (!firstError) firstError = err;
      }
    }
    if (ids.length && !deleted.length && firstError) {
      throw firstError;
    }
    return { ok: true, deleted, deleted_count: deleted.length };
  }

  triggerReconnect(deviceId) {
    return this.request(`/api/v1/devices/${encodeURIComponent(deviceId)}/reconnect`, {
      method: "POST",
    });
  }

  eventsUrl() {
    const q = new URLSearchParams();
    if (this.token) {
      q.set("token", this.token);
    }
    const qs = q.toString();
    return `${this.baseUrl}/api/v1/events${qs ? `?${qs}` : ""}`;
  }

  getLocalStatus(options = {}) {
    return this.request(
      "/local-api/status",
      options?.signal ? { signal: options.signal } : {},
      { base: this.localAgentOrigin, includeAuth: true },
    );
  }

  sendPowerActionViaController(deviceId, action, delaySecs = 5, confirmToken = "", options = {}) {
    return this.request(`/api/v1/devices/${encodeURIComponent(deviceId)}/power`, {
      method: "POST",
      signal: options?.signal,
      body: JSON.stringify({
        action,
        delay_secs: delaySecs,
        confirm_token: confirmToken || "web-console-confirm",
      }),
    });
  }

  async sendPowerAction(deviceId, action, delaySecs = 5, confirmToken = "", options = {}) {
    if (options?.preferController) {
      return this.sendPowerActionViaController(deviceId, action, delaySecs, confirmToken, options);
    }
    try {
      return await this.request(
        "/local-api/power",
        {
          method: "POST",
          signal: options?.signal,
          body: JSON.stringify({
            peer: deviceId,
            action,
            delay_secs: delaySecs,
            confirm_token: confirmToken || "web-console-confirm",
          }),
        },
        { base: this.localAgentOrigin, includeAuth: true },
      );
    } catch (err) {
      const status = Number(err?.status);
      if (isLocalAgentUnreachable(err) || status === 502 || status === 503 || status === 504) {
        return this.sendPowerActionViaController(deviceId, action, delaySecs, confirmToken, options);
      }
      throw err;
    }
  }

  getNetwork() {
    return this.request("/api/v1/network");
  }

  async saveNetwork(draft) {
    const payload = buildNetworkPayload(draft);
    const body = JSON.stringify(payload);
    try {
      return await this.request("/api/v1/network", {
        method: "PUT",
        body,
      });
    } catch (err) {
      const status = Number(err?.status);
      if (status === 405 || status === 501) {
        return this.request("/api/v1/network", {
          method: "POST",
          body,
        });
      }
      throw err;
    }
  }

  getLinks() {
    return this.request("/api/v1/links");
  }

  getInstallInfo(platform) {
    return this.request(`/api/v1/install/${encodeURIComponent(platform)}`);
  }

  getReleases() {
    return this.request("/api/v1/releases");
  }

  getReleaseManifest() {
    return this.request("/api/v1/releases/manifest");
  }

  refreshReleaseManifest() {
    return this.request("/api/v1/releases/refresh", { method: "POST" });
  }

  getUpdateJobs() {
    return this.request("/api/v1/updates");
  }

  triggerDeviceUpdate(deviceId, { force = false } = {}) {
    return this.request(`/api/v1/devices/${encodeURIComponent(deviceId)}/update`, {
      method: "POST",
      body: JSON.stringify({ force: Boolean(force) }),
    });
  }

  triggerAllDevicesUpdate({ force = false, platforms = [] } = {}) {
    const payload = { force: Boolean(force) };
    if (Array.isArray(platforms) && platforms.length) {
      payload.platforms = platforms;
    }
    return this.request("/api/v1/devices/update-all", {
      method: "POST",
      body: JSON.stringify(payload),
    });
  }

  // Local Agent zero-relay file proxy endpoints (data never transits controller)
  fsRoots(deviceId, options = {}) {
    const q = new URLSearchParams({ peer: deviceId });
    return this.request(
      `/local-api/fs/roots?${q}`,
      options?.signal ? { signal: options.signal } : {},
      { base: this.localAgentOrigin, includeAuth: true },
    );
  }

  fsShortcuts(deviceId, options = {}) {
    const q = new URLSearchParams({ peer: deviceId });
    return this.request(
      `/local-api/fs/shortcuts?${q}`,
      options?.signal ? { signal: options.signal } : {},
      { base: this.localAgentOrigin, includeAuth: true },
    );
  }

  fsList(deviceId, path) {
    const q = new URLSearchParams({ peer: deviceId, path });
    return this.request(`/local-api/fs/list?${q}`, {}, { base: this.localAgentOrigin, includeAuth: true });
  }

  fsMkdir(deviceId, path) {
    return this.request(
      "/local-api/fs/mkdir",
      {
        method: "POST",
        body: JSON.stringify({ peer: deviceId, path }),
      },
      { base: this.localAgentOrigin, includeAuth: true },
    );
  }

  fsRename(deviceId, from, to) {
    return this.request(
      "/local-api/fs/rename",
      {
        method: "POST",
        body: JSON.stringify({ peer: deviceId, from, to }),
      },
      { base: this.localAgentOrigin, includeAuth: true },
    );
  }

  fsDelete(deviceId, path, recursive = false) {
    return this.request(
      "/local-api/fs/delete",
      {
        method: "POST",
        body: JSON.stringify({ peer: deviceId, path, recursive }),
      },
      { base: this.localAgentOrigin, includeAuth: true },
    );
  }

  fsUpload(deviceId, path, bodyData) {
    const q = new URLSearchParams({ peer: deviceId, path });
    if (typeof bodyData === "string") {
      return this.request(
        `/local-api/fs/upload?${q}`,
        {
          method: "POST",
          body: JSON.stringify({
            data_b64: bodyData,
          }),
        },
        { base: this.localAgentOrigin, includeAuth: true },
      );
    }
    return this.request(
      `/local-api/fs/upload?${q}`,
      {
        method: "POST",
        headers: {
          "Content-Type": "application/octet-stream",
        },
        body: bodyData,
      },
      { base: this.localAgentOrigin, includeAuth: true },
    );
  }

  _uploadWithXhr(url, file, onProgress = null, { signal = null, authToken = "", networkErrorMsg = "网络中断", handleUnauthorized = false, onHttpError = null } = {}) {
    const totalFallback = Number(file?.size) || 0;

    return new Promise((resolve, reject) => {
      if (typeof XMLHttpRequest === "undefined") {
        reject(new ApiError("当前环境不支持 XMLHttpRequest 上传", 0));
        return;
      }

      const xhr = new XMLHttpRequest();
      const startedAt = Date.now();
      let lastTime = startedAt;
      let lastLoaded = 0;
      let smoothedSpeed = 0;
      let settled = false;

      const finish = (fn, value) => {
        if (settled) return;
        settled = true;
        if (signal) {
          signal.removeEventListener("abort", onAbort);
        }
        fn(value);
      };

      const onAbort = () => {
        xhr.abort();
        const abortErr = new ApiError("上传已取消", 0);
        abortErr.name = "AbortError";
        finish(reject, abortErr);
      };

      if (signal) {
        if (signal.aborted) {
          onAbort();
          return;
        }
        signal.addEventListener("abort", onAbort, { once: true });
      }

      xhr.open("POST", url, true);
      xhr.setRequestHeader("Content-Type", "application/octet-stream");
      if (authToken) {
        xhr.setRequestHeader("Authorization", `Bearer ${authToken}`);
      }

      if (xhr.upload && typeof onProgress === "function") {
        xhr.upload.onprogress = (evt) => {
          const loaded = Number(evt.loaded) || 0;
          const total = evt.lengthComputable && evt.total > 0 ? Number(evt.total) : totalFallback;
          const now = Date.now();
          const dt = (now - lastTime) / 1000;
          if (dt >= 0.08) {
            const instSpeed = Math.max(0, (loaded - lastLoaded) / dt);
            smoothedSpeed = smoothedSpeed > 0 ? smoothedSpeed * 0.65 + instSpeed * 0.35 : instSpeed;
            lastTime = now;
            lastLoaded = loaded;
          } else if (smoothedSpeed === 0 && now > startedAt) {
            smoothedSpeed = loaded / Math.max(0.05, (now - startedAt) / 1000);
          }
          const pct = total > 0 ? Math.min(100, Math.round((loaded / total) * 100)) : 0;
          onProgress({
            loaded,
            total,
            percent: pct,
            speedBytesPerSec: smoothedSpeed,
          });
        };
      }

      xhr.onload = () => {
        if (xhr.status === 401 && handleUnauthorized) {
          if (typeof this.onUnauthorized === "function") {
            this.onUnauthorized();
          }
          finish(reject, new ApiError("Master Token 未授权或已失效", 401));
          return;
        }

        const contentType = xhr.getResponseHeader("content-type") || "";
        const rawText = xhr.responseText || "";
        let payload = rawText;
        if (contentType.includes("application/json")) {
          try {
            payload = JSON.parse(rawText);
          } catch {
            payload = null;
          }
        }
        if (xhr.status >= 200 && xhr.status < 300) {
          if (typeof onProgress === "function") {
            const total = totalFallback || Number(payload?.size ?? payload?.bytes_written) || 0;
            const elapsed = Math.max(0.05, (Date.now() - startedAt) / 1000);
            onProgress({
              loaded: total,
              total,
              percent: 100,
              speedBytesPerSec: smoothedSpeed || total / elapsed,
            });
          }
          finish(resolve, payload);
        } else {
          if (typeof onHttpError === "function") {
            const customErr = onHttpError(xhr.status, payload);
            if (customErr) {
              finish(reject, customErr);
              return;
            }
          }
          const msg =
            (payload && typeof payload === "object" && (payload.message || payload.error)) ||
            (typeof payload === "string" && payload.trim()) ||
            `上传失败 (HTTP ${xhr.status})`;
          finish(reject, new ApiError(msg, xhr.status, payload));
        }
      };

      xhr.onerror = () => {
        finish(reject, new ApiError(networkErrorMsg, 0));
      };

      xhr.onabort = () => {
        const abortErr = new ApiError("上传已取消", 0);
        abortErr.name = "AbortError";
        finish(reject, abortErr);
      };

      xhr.send(file);
    });
  }

  uploadFileWithProgress(deviceId, path, file, onProgress = null, { signal = null } = {}) {
    const q = new URLSearchParams({ peer: deviceId, path });
    const url = `${this.localAgentOrigin}/local-api/fs/upload?${q}`;
    return this._uploadWithXhr(url, file, onProgress, {
      signal,
      authToken: this.token,
      networkErrorMsg: "无法连接本地 Agent 或网络中断",
      handleUnauthorized: false,
    });
  }

  fsDownloadUrl(deviceId, path, { inline = false } = {}) {
    const q = new URLSearchParams({ peer: deviceId, path });
    if (inline) {
      q.set("inline", "1");
    }
    if (this.token) {
      q.set("token", this.token);
    }
    return `${this.localAgentOrigin}/local-api/fs/download?${q}`;
  }

  fsThumbUrl(peerId, path, { maxDim = 160, version = "" } = {}) {
    const w = Number.isFinite(Number(maxDim)) && Number(maxDim) > 0
      ? Math.trunc(Number(maxDim))
      : 160;
    const q = new URLSearchParams({ peer: peerId, path, w: String(w) });
    const ver = String(version ?? "").trim();
    if (ver) {
      q.set("v", ver);
    }
    if (this.token) {
      q.set("token", this.token);
    }
    return `${this.localAgentOrigin}/local-api/fs/thumb?${q}`;
  }

  // Controller opt-in emergency file-only proxy endpoints (requires allow_file_proxy = true)
  proxyFsRoots(deviceId) {
    const q = new URLSearchParams({ device: deviceId });
    return this.request(`/api/v1/proxy-fs/roots?${q}`, {}, { base: this.baseUrl, includeAuth: true });
  }

  proxyFsShortcuts(deviceId) {
    const q = new URLSearchParams({ device: deviceId });
    return this.request(`/api/v1/proxy-fs/shortcuts?${q}`, {}, { base: this.baseUrl, includeAuth: true });
  }

  proxyFsList(deviceId, path) {
    const q = new URLSearchParams({ device: deviceId, path });
    return this.request(`/api/v1/proxy-fs/list?${q}`, {}, { base: this.baseUrl, includeAuth: true });
  }

  proxyFsMkdir(deviceId, path) {
    return this.request(
      "/api/v1/proxy-fs/mkdir",
      {
        method: "POST",
        body: JSON.stringify({ device: deviceId, path }),
      },
      { base: this.baseUrl, includeAuth: true },
    );
  }

  proxyFsRename(deviceId, from, to) {
    return this.request(
      "/api/v1/proxy-fs/rename",
      {
        method: "POST",
        body: JSON.stringify({ device: deviceId, from, to }),
      },
      { base: this.baseUrl, includeAuth: true },
    );
  }

  proxyFsDelete(deviceId, path, recursive = false) {
    return this.request(
      "/api/v1/proxy-fs/delete",
      {
        method: "POST",
        body: JSON.stringify({ device: deviceId, path, recursive }),
      },
      { base: this.baseUrl, includeAuth: true },
    );
  }

  _proxyFsUploadLegacy(deviceId, path, file, onProgress = null, { signal = null } = {}) {
    const q = new URLSearchParams({ device: deviceId, path });
    const url = `${this.baseUrl}/api/v1/proxy-fs/upload?${q}`;
    return this._uploadWithXhr(url, file, onProgress, {
      signal,
      authToken: this.token,
      networkErrorMsg: "无法连接控制中心应急文件代理或网络中断",
      handleUnauthorized: true,
      onHttpError: (status, payload) => {
        if (status === 413) {
          return new ApiError(
            "上传文件超过代理上限（HTTP 413）：Cloudflare Free 单次上传限制为 100 MB（控制中心上限 128 MiB），大文件请切换至本机直连 P2P 或改用直连域名（direct.*）",
            413,
            payload,
          );
        }
        return null;
      },
    });
  }

  proxyFsUploadInit(deviceId, path, totalSize, { signal = null } = {}) {
    return this.request(
      "/api/v1/proxy-fs/upload-init",
      {
        method: "POST",
        signal,
        body: JSON.stringify({
          device: deviceId,
          path,
          total_size: totalSize,
        }),
      },
      { base: this.baseUrl, includeAuth: true },
    );
  }

  proxyFsUploadFinish(deviceId, uploadId, { signal = null } = {}) {
    return this.request(
      "/api/v1/proxy-fs/upload-finish",
      {
        method: "POST",
        signal,
        timeoutMs: 120_000,
        body: JSON.stringify({
          device: deviceId,
          upload_id: uploadId,
        }),
      },
      { base: this.baseUrl, includeAuth: true },
    );
  }

  proxyFsUploadAbort(deviceId, uploadId) {
    return this.request(
      "/api/v1/proxy-fs/upload-abort",
      {
        method: "POST",
        timeoutMs: 8_000,
        body: JSON.stringify({
          device: deviceId,
          upload_id: uploadId,
        }),
      },
      { base: this.baseUrl, includeAuth: true },
    );
  }

  async proxyFsUploadWithProgress(deviceId, path, file, onProgress = null, { signal = null } = {}) {
    const fileSize = Number(file?.size) || 0;
    const canSlice = Boolean(file && typeof file.slice === "function");
    if (fileSize <= PROXY_CHUNKED_THRESHOLD_BYTES || !canSlice) {
      return this._proxyFsUploadLegacy(deviceId, path, file, onProgress, { signal });
    }

    if (signal?.aborted) {
      const abortErr = new ApiError("上传已取消", 0);
      abortErr.name = "AbortError";
      throw abortErr;
    }

    let initRes;
    try {
      initRes = await this.proxyFsUploadInit(deviceId, path, fileSize, { signal });
    } catch (err) {
      if (Number(err?.status) === 404) {
        return this._proxyFsUploadLegacy(deviceId, path, file, onProgress, { signal });
      }
      throw err;
    }

    const uploadId = String(initRes?.upload_id || "").trim();
    if (!uploadId) {
      throw new ApiError("分片上传初始化失败：缺少 upload_id", 500, initRes);
    }

    const serverChunk = Number(initRes?.chunk_size);
    const chunkSize =
      Number.isFinite(serverChunk) && serverChunk > 0
        ? Math.min(Math.trunc(serverChunk), 16 * 1024 * 1024)
        : PROXY_CHUNK_SIZE_BYTES;

    const startedAt = Date.now();
    let lastTime = startedAt;
    let lastLoaded = 0;
    let smoothedSpeed = 0;

    const emitOverallProgress = (overallLoaded, isFinal = false) => {
      if (typeof onProgress !== "function") return;
      const clampedLoaded = Math.min(fileSize, Math.max(0, Number(overallLoaded) || 0));
      const now = Date.now();
      const dt = (now - lastTime) / 1000;
      if (dt >= 0.08) {
        const instSpeed = Math.max(0, (clampedLoaded - lastLoaded) / dt);
        smoothedSpeed = smoothedSpeed > 0 ? smoothedSpeed * 0.65 + instSpeed * 0.35 : instSpeed;
        lastTime = now;
        lastLoaded = clampedLoaded;
      } else if (smoothedSpeed === 0 && now > startedAt) {
        smoothedSpeed = clampedLoaded / Math.max(0.05, (now - startedAt) / 1000);
      }
      const elapsed = Math.max(0.05, (now - startedAt) / 1000);
      const pct = isFinal
        ? 100
        : fileSize > 0
          ? Math.min(99, Math.round((clampedLoaded / fileSize) * 100))
          : 0;
      onProgress({
        loaded: isFinal ? fileSize : clampedLoaded,
        total: fileSize,
        percent: pct,
        speedBytesPerSec: smoothedSpeed || (isFinal ? fileSize / elapsed : 0),
      });
    };

    try {
      for (let offset = 0; offset < fileSize; offset += chunkSize) {
        if (signal?.aborted) {
          const abortErr = new ApiError("上传已取消", 0);
          abortErr.name = "AbortError";
          throw abortErr;
        }
        const end = Math.min(offset + chunkSize, fileSize);
        const chunk = file.slice(offset, end);
        const q = new URLSearchParams({
          device: deviceId,
          upload_id: uploadId,
          offset: String(offset),
        });
        const chunkPath = `/api/v1/proxy-fs/upload-chunk?${q}`;
        if (typeof XMLHttpRequest !== "undefined") {
          await this._uploadWithXhr(
            `${this.baseUrl}${chunkPath}`,
            chunk,
            (cp) => {
              const chunkLoaded = Math.min(end - offset, Math.max(0, Number(cp?.loaded) || 0));
              emitOverallProgress(offset + chunkLoaded, false);
            },
            {
              signal,
              authToken: this.token,
              networkErrorMsg: "无法连接控制中心应急文件代理或分片上传中断",
              handleUnauthorized: true,
            },
          );
        } else {
          await this.request(
            chunkPath,
            {
              method: "POST",
              signal,
              timeoutMs: 120_000,
              headers: {
                "Content-Type": "application/octet-stream",
              },
              body: chunk,
            },
            { base: this.baseUrl, includeAuth: true },
          );
        }
        emitOverallProgress(end, false);
      }

      if (signal?.aborted) {
        const abortErr = new ApiError("上传已取消", 0);
        abortErr.name = "AbortError";
        throw abortErr;
      }

      const finishRes = await this.proxyFsUploadFinish(deviceId, uploadId, { signal });
      emitOverallProgress(fileSize, true);
      return finishRes;
    } catch (err) {
      await this.proxyFsUploadAbort(deviceId, uploadId).catch(() => {});
      throw err;
    }
  }

  proxyFsDownloadUrl(deviceId, path, { inline = false } = {}) {
    const q = new URLSearchParams({ device: deviceId, path });
    if (inline) {
      q.set("inline", "1");
    }
    if (this.token) {
      q.set("token", this.token);
    }
    const relPath = `/api/v1/proxy-fs/download?${q}`;
    if (this.baseUrl) {
      return `${this.baseUrl}${relPath}`;
    }
    if (typeof window !== "undefined" && window.location?.origin) {
      return new URL(relPath, window.location.origin).toString();
    }
    return relPath;
  }

  proxyFsThumbUrl(deviceId, path, { maxDim = 160, version = "" } = {}) {
    const w = Number.isFinite(Number(maxDim)) && Number(maxDim) > 0
      ? Math.trunc(Number(maxDim))
      : 160;
    const q = new URLSearchParams({ device: deviceId, path, w: String(w) });
    const ver = String(version ?? "").trim();
    if (ver) {
      q.set("v", ver);
    }
    if (this.token) {
      q.set("token", this.token);
    }
    const relPath = `/api/v1/proxy-fs/thumb?${q}`;
    if (this.baseUrl) {
      return `${this.baseUrl}${relPath}`;
    }
    if (typeof window !== "undefined" && window.location?.origin) {
      return new URL(relPath, window.location.origin).toString();
    }
    return relPath;
  }
}

/**
 * Bounded pure-RAM LRU cache with both entry-count and byte-weight budgets plus optional TTL.
 */
export function createBoundedMemoryCache({
  maxEntries = 32,
  maxBytes = 8 * 1024 * 1024,
  ttlMs = 5 * 60_000,
  now = () => Date.now(),
} = {}) {
  const entryLimit = Number.isFinite(Number(maxEntries)) ? Math.max(0, Math.trunc(Number(maxEntries))) : 32;
  const byteLimit = Number.isFinite(Number(maxBytes)) ? Math.max(0, Math.trunc(Number(maxBytes))) : 0;
  const ttl = Number.isFinite(Number(ttlMs)) ? Math.max(0, Math.trunc(Number(ttlMs))) : 0;
  const clock = typeof now === "function" ? now : () => Date.now();

  const store = new Map();
  let totalBytes = 0;

  const isExpired = (rec, ts) => rec.expiresAt > 0 && rec.expiresAt <= ts;

  const pruneExpired = (ts) => {
    if (ttl <= 0 || store.size === 0) return;
    for (const [key, rec] of store.entries()) {
      if (isExpired(rec, ts)) {
        store.delete(key);
        totalBytes = Math.max(0, totalBytes - rec.bytes);
      }
    }
  };

  return {
    get(key) {
      const rec = store.get(key);
      if (!rec) return undefined;
      const ts = clock();
      if (isExpired(rec, ts)) {
        store.delete(key);
        totalBytes = Math.max(0, totalBytes - rec.bytes);
        return undefined;
      }
      store.delete(key);
      store.set(key, rec);
      return rec.value;
    },

    set(key, value, bytes = 0) {
      const weight = Number.isFinite(Number(bytes)) ? Math.max(0, Math.trunc(Number(bytes))) : 0;
      const existing = store.get(key);
      if (existing) {
        store.delete(key);
        totalBytes = Math.max(0, totalBytes - existing.bytes);
      }
      if (entryLimit <= 0 || (byteLimit > 0 && weight > byteLimit)) {
        return false;
      }
      const ts = clock();
      pruneExpired(ts);

      while (
        store.size > 0 &&
        (store.size >= entryLimit || (byteLimit > 0 && totalBytes + weight > byteLimit))
      ) {
        const oldestKey = store.keys().next().value;
        const oldestRec = store.get(oldestKey);
        store.delete(oldestKey);
        if (oldestRec) {
          totalBytes = Math.max(0, totalBytes - oldestRec.bytes);
        }
      }

      const expiresAt = ttl > 0 ? ts + ttl : 0;
      store.set(key, { value, bytes: weight, expiresAt });
      totalBytes += weight;
      return true;
    },

    delete(key) {
      const existing = store.get(key);
      if (!existing) return false;
      store.delete(key);
      totalBytes = Math.max(0, totalBytes - existing.bytes);
      return true;
    },

    clear() {
      store.clear();
      totalBytes = 0;
    },

    stats() {
      pruneExpired(clock());
      return {
        entries: store.size,
        bytes: totalBytes,
        maxEntries: entryLimit,
        maxBytes: byteLimit,
        ttlMs: ttl,
      };
    },
  };
}

const PREVIEW_VIDEO_EXTS = new Set([
  "mp4",
  "webm",
  "mkv",
  "mov",
  "avi",
  "m4v",
  "ogv",
  "flv",
  "f4v",
  "wmv",
  "asf",
  "rmvb",
  "rm",
  "vob",
  "mpg",
  "mpeg",
  "3gp",
  "3g2",
  "mxf",
  "ts",
  "m2ts",
  "mts",
]);

const PREVIEW_AUDIO_EXTS = new Set([
  "mp3",
  "wav",
  "flac",
  "aac",
  "m4a",
  "ogg",
  "opus",
  "wma",
  "amr",
  "aiff",
  "aif",
  "ape",
]);

const PREVIEW_IMAGE_EXTS = new Set([
  "png",
  "jpg",
  "jpeg",
  "gif",
  "webp",
  "bmp",
  "svg",
  "avif",
  "ico",
]);

const PREVIEW_TEXT_EXTS = new Set([
  "txt",
  "md",
  "markdown",
  "log",
  "json",
  "jsonl",
  "yaml",
  "yml",
  "toml",
  "ini",
  "cfg",
  "conf",
  "xml",
  "html",
  "htm",
  "css",
  "scss",
  "js",
  "mjs",
  "cjs",
  "tsx",
  "jsx",
  "py",
  "rs",
  "go",
  "c",
  "h",
  "cpp",
  "hpp",
  "cc",
  "java",
  "kt",
  "swift",
  "rb",
  "php",
  "sh",
  "bash",
  "zsh",
  "ps1",
  "bat",
  "cmd",
  "sql",
  "csv",
  "tsv",
  "env",
  "gitignore",
  "editorconfig",
  "diff",
  "patch",
  "properties",
  "lock",
  "srt",
  "vtt",
  "ass",
]);

const PREVIEW_TEXT_BASENAMES = new Set([
  "readme",
  "license",
  "changelog",
  "dockerfile",
  "makefile",
  "procfile",
  "gemfile",
  "rakefile",
  "jenkinsfile",
]);

export const OFFICE_PREVIEW_MAX_BYTES = 25 * 1024 * 1024;
export const OFFICE_XLSX_MAX_ROWS = 2000;
const ZIP_DEFAULT_MAX_ENTRIES = 2048;
const ZIP_DEFAULT_MAX_UNCOMPRESSED_BYTES = 64 * 1024 * 1024;

/**
 * Classifies a filename or path into a preview kind:
 * "video" | "audio" | "image" | "pdf" | "docx" | "xlsx" | "text" | "none".
 */
export function classifyPreviewKind(filename) {
  const raw = String(filename ?? "").trim();
  if (!raw) return "none";
  const base = raw.split(/[/\\]/).pop()?.trim().toLowerCase() || "";
  if (!base) return "none";
  if (PREVIEW_TEXT_BASENAMES.has(base)) return "text";

  const dotIdx = base.lastIndexOf(".");
  if (dotIdx < 0 || dotIdx === base.length - 1) return "none";
  const ext = base.slice(dotIdx + 1);
  if (PREVIEW_VIDEO_EXTS.has(ext)) return "video";
  if (PREVIEW_AUDIO_EXTS.has(ext)) return "audio";
  if (PREVIEW_IMAGE_EXTS.has(ext)) return "image";
  if (ext === "pdf") return "pdf";
  if (ext === "docx") return "docx";
  if (ext === "xlsx") return "xlsx";
  if (PREVIEW_TEXT_EXTS.has(ext)) return "text";
  return "none";
}

function createZipAbortError() {
  const err = new Error("ZIP 解压已取消");
  err.name = "AbortError";
  return err;
}

function throwIfZipAborted(signal) {
  if (signal?.aborted) {
    throw createZipAbortError();
  }
}

async function inflateDeflateRaw(compressed, maxBytes = ZIP_DEFAULT_MAX_UNCOMPRESSED_BYTES, signal = null) {
  throwIfZipAborted(signal);
  if (typeof DecompressionStream !== "function") {
    throw new Error("当前浏览器不支持 DecompressionStream(\"deflate-raw\")，无法在线解压预览 Office 文档，请下载后查看");
  }
  const ds = new DecompressionStream("deflate-raw");
  const writer = ds.writable.getWriter();
  const reader = ds.readable.getReader();
  const chunks = [];
  let total = 0;

  const onAbort = () => {
    const abortErr = createZipAbortError();
    try {
      reader.cancel(abortErr).catch(() => {});
    } catch {
      // Ignore cancel errors.
    }
    try {
      writer.abort(abortErr).catch(() => {});
    } catch {
      // Ignore abort errors.
    }
  };
  if (signal) {
    signal.addEventListener("abort", onAbort, { once: true });
  }

  let writeFailed = null;
  const writePromise = (async () => {
    try {
      await writer.write(compressed);
      await writer.close();
    } catch (err) {
      writeFailed = err;
      try {
        await writer.abort(err);
      } catch {
        // Ignore abort errors.
      }
    }
  })();

  try {
    while (true) {
      throwIfZipAborted(signal);
      const { done, value } = await reader.read();
      throwIfZipAborted(signal);
      if (done) break;
      if (value && value.byteLength > 0) {
        total += value.byteLength;
        if (total > maxBytes) {
          try {
            await reader.cancel();
          } catch {
            // Ignore cancel errors.
          }
          throw new Error("文档解压体积超过安全上限，请下载后在本地查看");
        }
        chunks.push(value);
      }
    }
  } finally {
    if (signal) {
      signal.removeEventListener("abort", onAbort);
    }
    await writePromise;
  }
  throwIfZipAborted(signal);
  if (writeFailed) {
    throw writeFailed;
  }

  const out = new Uint8Array(total);
  let offset = 0;
  for (const chunk of chunks) {
    out.set(chunk, offset);
    offset += chunk.byteLength;
  }
  return out;
}

/**
 * Lightweight zero-dependency ZIP reader using native DecompressionStream("deflate-raw").
 * Supports Stored (method 0) and Deflate (method 8) entries.
 * Returns a Map<string, Uint8Array> keyed by normalized POSIX entry paths.
 */
export async function parseZipEntries(arrayBuffer, options = {}) {
  const signal = options?.signal || null;
  throwIfZipAborted(signal);
  const bytes = arrayBuffer instanceof Uint8Array
    ? arrayBuffer
    : new Uint8Array(arrayBuffer);
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const len = bytes.byteLength;
  if (len < 22) {
    throw new Error("ZIP 文件过短或已损坏");
  }

  const minEocdOffset = Math.max(0, len - 22 - 65535);
  let eocdOffset = -1;
  for (let i = len - 22; i >= minEocdOffset; i -= 1) {
    if (view.getUint32(i, true) === 0x06054b50) {
      const commentLen = view.getUint16(i + 20, true);
      if (i + 22 + commentLen <= len) {
        eocdOffset = i;
        break;
      }
    }
  }
  if (eocdOffset < 0) {
    throw new Error("未找到有效的 ZIP 中央目录标识，文件可能不是标准 Office 文档");
  }

  const totalEntries = view.getUint16(eocdOffset + 10, true);
  const cdSize = view.getUint32(eocdOffset + 12, true);
  const cdOffset = view.getUint32(eocdOffset + 16, true);
  if (cdOffset + cdSize > len) {
    throw new Error("ZIP 中央目录偏移越界，文件可能已截断或损坏");
  }

  const maxEntries = Number.isFinite(options.maxEntries) ? options.maxEntries : ZIP_DEFAULT_MAX_ENTRIES;
  const maxTotalBytes = Number.isFinite(options.maxUncompressedBytes)
    ? options.maxUncompressedBytes
    : ZIP_DEFAULT_MAX_UNCOMPRESSED_BYTES;
  const filter = typeof options.filter === "function" ? options.filter : null;

  if (totalEntries > maxEntries) {
    throw new Error("文档内部条目数量过多，请下载后在本地查看");
  }

  const decoder = new TextDecoder("utf-8", { fatal: false });
  const entries = new Map();
  let totalDecompressed = 0;
  let pos = cdOffset;

  for (let idx = 0; idx < totalEntries && pos + 46 <= len; idx += 1) {
    throwIfZipAborted(signal);
    if (view.getUint32(pos, true) !== 0x02014b50) {
      throw new Error("ZIP 中央目录记录损坏");
    }
    const flags = view.getUint16(pos + 8, true);
    const method = view.getUint16(pos + 10, true);
    const compressedSize = view.getUint32(pos + 20, true);
    const uncompressedSize = view.getUint32(pos + 24, true);
    const nameLen = view.getUint16(pos + 28, true);
    const extraLen = view.getUint16(pos + 30, true);
    const commentLen = view.getUint16(pos + 32, true);
    const localHeaderOffset = view.getUint32(pos + 42, true);

    const nameStart = pos + 46;
    const nameEnd = nameStart + nameLen;
    if (nameEnd > len) {
      throw new Error("ZIP 条目文件名越界");
    }
    const rawName = decoder.decode(bytes.subarray(nameStart, nameEnd));
    const entryName = rawName.replace(/\\/g, "/");
    pos = nameEnd + extraLen + commentLen;

    if (!entryName || entryName.endsWith("/")) continue;
    if (filter && !filter(entryName)) continue;
    if ((flags & 0x01) !== 0) {
      throw new Error("暂不支持预览加密的 Office 文档，请下载后查看");
    }
    if (uncompressedSize === 0xffffffff || compressedSize === 0xffffffff) {
      throw new Error("暂不支持超大型 ZIP64 Office 文档预览，请下载后在本地查看");
    }
    if (uncompressedSize > maxTotalBytes - totalDecompressed) {
      throw new Error("文档解压体积超过安全上限，请下载后在本地查看");
    }
    if (localHeaderOffset + 30 > len || view.getUint32(localHeaderOffset, true) !== 0x04034b50) {
      throw new Error(`ZIP 本地文件头无效：${entryName}`);
    }

    const localNameLen = view.getUint16(localHeaderOffset + 26, true);
    const localExtraLen = view.getUint16(localHeaderOffset + 28, true);
    const dataStart = localHeaderOffset + 30 + localNameLen + localExtraLen;
    const dataEnd = dataStart + compressedSize;
    if (dataEnd > len) {
      throw new Error(`ZIP 条目数据越界：${entryName}`);
    }
    const compressed = bytes.subarray(dataStart, dataEnd);

    let data;
    if (method === 0) {
      if (compressed.byteLength > maxTotalBytes - totalDecompressed) {
        throw new Error("文档解压体积超过安全上限，请下载后在本地查看");
      }
      data = compressed.slice();
    } else if (method === 8) {
      data = await inflateDeflateRaw(compressed, maxTotalBytes - totalDecompressed, signal);
    } else {
      throw new Error(`不支持的 ZIP 压缩方式 (${method})：${entryName}`);
    }

    totalDecompressed += data.byteLength;
    entries.set(entryName, data);
  }

  return entries;
}

function xmlLocalName(node) {
  if (!node) return "";
  if (node.localName) return String(node.localName);
  const tag = String(node.tagName || node.nodeName || "");
  const colonIdx = tag.indexOf(":");
  return colonIdx >= 0 ? tag.slice(colonIdx + 1) : tag;
}

function xmlChildrenByLocalName(parent, localName) {
  if (!parent || !parent.childNodes) return [];
  const out = [];
  for (let i = 0; i < parent.childNodes.length; i += 1) {
    const child = parent.childNodes[i];
    if (child && child.nodeType === 1 && xmlLocalName(child) === localName) {
      out.push(child);
    }
  }
  return out;
}

function xmlFirstChild(parent, localName) {
  if (!parent || !parent.childNodes) return null;
  for (let i = 0; i < parent.childNodes.length; i += 1) {
    const child = parent.childNodes[i];
    if (child && child.nodeType === 1 && xmlLocalName(child) === localName) {
      return child;
    }
  }
  return null;
}

function xmlGetAttr(el, name) {
  if (!el) return "";
  if (typeof el.getAttribute === "function") {
    const direct = el.getAttribute(name);
    if (direct !== null && direct !== undefined && direct !== "") return String(direct);
  }
  const colonIdx = name.indexOf(":");
  const wantedLocal = colonIdx >= 0 ? name.slice(colonIdx + 1) : name;
  if (el.attributes) {
    for (let i = 0; i < el.attributes.length; i += 1) {
      const attr = el.attributes[i];
      if (!attr) continue;
      const attrName = String(attr.name || "");
      const attrLocal = attr.localName || (attrName.includes(":") ? attrName.split(":").pop() : attrName);
      if (attrName === name || (colonIdx >= 0 && attrLocal === wantedLocal)) {
        return String(attr.value ?? "");
      }
    }
  }
  return "";
}

function parseXmlDocument(xmlString, DOMParserImpl = globalThis.DOMParser) {
  if (typeof DOMParserImpl !== "function") {
    throw new Error("当前环境不支持 DOMParser，无法解析 Office XML 文档");
  }
  const parser = new DOMParserImpl();
  const doc = parser.parseFromString(String(xmlString ?? ""), "application/xml");
  if (!doc || !doc.documentElement) {
    throw new Error("XML 解析失败：文档结构为空");
  }
  if (xmlLocalName(doc.documentElement) === "parsererror") {
    throw new Error("XML 解析失败：文档格式不正确");
  }
  if (typeof doc.getElementsByTagName === "function") {
    const errs = doc.getElementsByTagName("parsererror");
    if (errs && errs.length > 0) {
      throw new Error("XML 解析失败：文档包含语法错误");
    }
  }
  return doc;
}

function extractDocxRunProps(runEl) {
  const rPr = xmlFirstChild(runEl, "rPr");
  if (!rPr) return { bold: false, italic: false, underline: false };
  const isFlagOn = (el) => {
    if (!el) return false;
    const val = xmlGetAttr(el, "w:val").toLowerCase();
    return val !== "0" && val !== "false" && val !== "off" && val !== "none";
  };
  return {
    bold: isFlagOn(xmlFirstChild(rPr, "b")),
    italic: isFlagOn(xmlFirstChild(rPr, "i")),
    underline: isFlagOn(xmlFirstChild(rPr, "u")),
  };
}

function extractDocxRuns(containerEl) {
  const runs = [];
  const walk = (parent) => {
    if (!parent || !parent.childNodes) return;
    for (let i = 0; i < parent.childNodes.length; i += 1) {
      const child = parent.childNodes[i];
      if (!child || child.nodeType !== 1) continue;
      const name = xmlLocalName(child);
      if (name === "r") {
        const props = extractDocxRunProps(child);
        let text = "";
        for (let j = 0; j < child.childNodes.length; j += 1) {
          const rc = child.childNodes[j];
          if (!rc || rc.nodeType !== 1) continue;
          const rName = xmlLocalName(rc);
          if (rName === "t") {
            text += String(rc.textContent ?? "");
          } else if (rName === "tab") {
            text += "\t";
          } else if (rName === "br" || rName === "cr") {
            text += "\n";
          }
        }
        if (text) {
          runs.push({ text, ...props });
        }
      } else if (name === "hyperlink" || name === "smartTag" || name === "ins" || name === "sdtContent" || name === "sdt") {
        walk(child);
      }
    }
  };
  walk(containerEl);
  return runs;
}

function parseDocxParagraph(pEl) {
  const pPr = xmlFirstChild(pEl, "pPr");
  let headingLevel = 0;
  let isListItem = false;
  if (pPr) {
    const pStyle = xmlFirstChild(pPr, "pStyle");
    const styleVal = xmlGetAttr(pStyle, "w:val").trim();
    if (/^title$/i.test(styleVal)) {
      headingLevel = 1;
    } else if (/^subtitle$/i.test(styleVal)) {
      headingLevel = 2;
    } else {
      const hMatch = styleVal.match(/^(?:heading|标题)\s*([1-6])$/i);
      if (hMatch) {
        headingLevel = Number(hMatch[1]);
      }
    }
    if (xmlFirstChild(pPr, "numPr")) {
      isListItem = true;
    }
  }
  const runs = extractDocxRuns(pEl);
  if (headingLevel > 0) {
    return { type: "heading", level: headingLevel, runs };
  }
  return { type: "paragraph", isListItem, runs };
}

/**
 * Parses Word `word/document.xml` into an XSS-safe structured block model
 * (headings, paragraphs, list items, and tables).
 */
export function parseDocxXml(xmlString, DOMParserImpl = globalThis.DOMParser) {
  const doc = parseXmlDocument(xmlString, DOMParserImpl);
  const body = xmlFirstChild(doc.documentElement, "body") || doc.documentElement;
  const blocks = [];

  for (let i = 0; i < body.childNodes.length; i += 1) {
    const child = body.childNodes[i];
    if (!child || child.nodeType !== 1) continue;
    const name = xmlLocalName(child);
    if (name === "p") {
      blocks.push(parseDocxParagraph(child));
    } else if (name === "tbl") {
      const rows = [];
      for (const tr of xmlChildrenByLocalName(child, "tr")) {
        const cells = [];
        for (const tc of xmlChildrenByLocalName(tr, "tc")) {
          const paragraphs = [];
          for (const p of xmlChildrenByLocalName(tc, "p")) {
            paragraphs.push(parseDocxParagraph(p));
          }
          cells.push({ paragraphs });
        }
        if (cells.length > 0) rows.push(cells);
      }
      if (rows.length > 0) {
        blocks.push({ type: "table", rows });
      }
    }
  }

  return { blocks };
}

/**
 * Converts an Excel column reference (e.g. "A", "Z", "AA", "B12") to a 0-based index.
 */
export function columnRefToIndex(ref) {
  const match = String(ref || "").trim().match(/^([A-Za-z]+)/);
  if (!match) return -1;
  const letters = match[1].toUpperCase();
  let idx = 0;
  for (let i = 0; i < letters.length; i += 1) {
    idx = idx * 26 + (letters.charCodeAt(i) - 64);
  }
  return idx - 1;
}

function normalizeZipPath(baseDir, target) {
  const raw = String(target || "").trim().replace(/\\/g, "/");
  if (!raw) return "";
  if (raw.startsWith("/")) return raw.replace(/^\/+/, "");
  const parts = `${baseDir}${raw}`.split("/");
  const stack = [];
  for (const part of parts) {
    if (!part || part === ".") continue;
    if (part === "..") {
      stack.pop();
    } else {
      stack.push(part);
    }
  }
  return stack.join("/");
}

function readZipEntryText(entriesMap, entryPath) {
  const bytes = entriesMap?.get?.(entryPath);
  if (!bytes) return null;
  if (typeof bytes === "string") return bytes;
  return new TextDecoder("utf-8", { fatal: false }).decode(bytes);
}

function extractSharedStrings(xmlString, DOMParserImpl) {
  if (!xmlString) return [];
  const doc = parseXmlDocument(xmlString, DOMParserImpl);
  const strings = [];
  for (const si of xmlChildrenByLocalName(doc.documentElement, "si")) {
    let text = "";
    for (let i = 0; i < si.childNodes.length; i += 1) {
      const child = si.childNodes[i];
      if (!child || child.nodeType !== 1) continue;
      const name = xmlLocalName(child);
      if (name === "t") {
        text += String(child.textContent ?? "");
      } else if (name === "r") {
        for (const t of xmlChildrenByLocalName(child, "t")) {
          text += String(t.textContent ?? "");
        }
      }
    }
    strings.push(text);
  }
  return strings;
}

function extractInlineStr(cellEl) {
  const isEl = xmlFirstChild(cellEl, "is");
  if (!isEl) return "";
  let text = "";
  for (let i = 0; i < isEl.childNodes.length; i += 1) {
    const child = isEl.childNodes[i];
    if (!child || child.nodeType !== 1) continue;
    const name = xmlLocalName(child);
    if (name === "t") {
      text += String(child.textContent ?? "");
    } else if (name === "r") {
      for (const t of xmlChildrenByLocalName(child, "t")) {
        text += String(t.textContent ?? "");
      }
    }
  }
  return text;
}

/**
 * Parses an XLSX ZIP entry map (`xl/sharedStrings.xml`, `xl/workbook.xml`,
 * `xl/_rels/workbook.xml.rels`, `xl/worksheets/sheet*.xml`) into structured sheet tables.
 */
export function parseXlsxPackage(entriesMap, DOMParserImpl = globalThis.DOMParser, options = {}) {
  const maxRows = Number.isFinite(options.maxRows) ? Math.max(1, Math.trunc(options.maxRows)) : OFFICE_XLSX_MAX_ROWS;
  const maxCols = Number.isFinite(options.maxCols) ? Math.max(1, Math.trunc(options.maxCols)) : 100;

  const sharedStringsXml = readZipEntryText(entriesMap, "xl/sharedStrings.xml");
  const sharedStrings = sharedStringsXml ? extractSharedStrings(sharedStringsXml, DOMParserImpl) : [];

  const relsMap = new Map();
  const relsXml = readZipEntryText(entriesMap, "xl/_rels/workbook.xml.rels");
  if (relsXml) {
    const relsDoc = parseXmlDocument(relsXml, DOMParserImpl);
    for (const rel of xmlChildrenByLocalName(relsDoc.documentElement, "Relationship")) {
      const id = xmlGetAttr(rel, "Id");
      const target = xmlGetAttr(rel, "Target");
      if (id && target) {
        relsMap.set(id, normalizeZipPath("xl/", target));
      }
    }
  }

  let sheetDefs = [];
  const workbookXml = readZipEntryText(entriesMap, "xl/workbook.xml");
  if (workbookXml) {
    const wbDoc = parseXmlDocument(workbookXml, DOMParserImpl);
    const sheetsEl = xmlFirstChild(wbDoc.documentElement, "sheets");
    if (sheetsEl) {
      for (const sheetEl of xmlChildrenByLocalName(sheetsEl, "sheet")) {
        const name = xmlGetAttr(sheetEl, "name") || `Sheet ${sheetDefs.length + 1}`;
        const rId = xmlGetAttr(sheetEl, "r:id");
        const resolved = rId ? relsMap.get(rId) : "";
        const fallbackPath = `xl/worksheets/sheet${sheetDefs.length + 1}.xml`;
        const path = resolved && entriesMap.has(resolved)
          ? resolved
          : entriesMap.has(fallbackPath)
            ? fallbackPath
            : "";
        if (path) {
          sheetDefs.push({ name, path });
        }
      }
    }
  }

  if (!sheetDefs.length && entriesMap && typeof entriesMap.keys === "function") {
    const paths = Array.from(entriesMap.keys())
      .filter((p) => /^xl\/worksheets\/sheet\d*\.xml$/i.test(p))
      .sort((a, b) => a.localeCompare(b, undefined, { numeric: true }));
    sheetDefs = paths.map((path, i) => ({ name: `Sheet ${i + 1}`, path }));
  }

  const sheets = [];
  for (const def of sheetDefs) {
    const sheetXml = readZipEntryText(entriesMap, def.path);
    if (!sheetXml) continue;
    const sheetDoc = parseXmlDocument(sheetXml, DOMParserImpl);
    const sheetData = xmlFirstChild(sheetDoc.documentElement, "sheetData");
    const rows = [];
    let totalRows = 0;
    let colCount = 0;
    let truncated = false;

    if (sheetData) {
      for (const rowEl of xmlChildrenByLocalName(sheetData, "row")) {
        const rowNumAttr = Number(xmlGetAttr(rowEl, "r"));
        const cells = xmlChildrenByLocalName(rowEl, "c");
        if (!cells.length) continue;

        const rowValues = [];
        let lastCol = -1;
        let hasContent = false;
        for (const c of cells) {
          const ref = xmlGetAttr(c, "r");
          let colIdx = columnRefToIndex(ref);
          if (colIdx < 0) colIdx = lastCol + 1;
          lastCol = colIdx;
          if (colIdx >= maxCols) continue;

          const type = xmlGetAttr(c, "t");
          const vEl = xmlFirstChild(c, "v");
          const rawV = vEl ? String(vEl.textContent ?? "") : "";
          let text = "";
          if (type === "s") {
            const sIdx = Number(rawV);
            text = Number.isInteger(sIdx) && sIdx >= 0 && sIdx < sharedStrings.length
              ? sharedStrings[sIdx]
              : rawV;
          } else if (type === "inlineStr") {
            text = extractInlineStr(c);
          } else if (type === "b") {
            text = rawV === "1" ? "TRUE" : rawV === "0" ? "FALSE" : rawV;
          } else {
            text = rawV;
          }

          if (text !== "") {
            hasContent = true;
          }
          while (rowValues.length < colIdx) rowValues.push("");
          rowValues[colIdx] = text;
        }

        if (!hasContent) continue;
        totalRows += 1;
        if (rows.length >= maxRows) {
          truncated = true;
          continue;
        }
        while (rowValues.length > 0 && rowValues[rowValues.length - 1] === "") {
          rowValues.pop();
        }
        if (rowValues.length > colCount) {
          colCount = rowValues.length;
        }
        rows.push({
          rowNum: Number.isInteger(rowNumAttr) && rowNumAttr > 0 ? rowNumAttr : totalRows,
          values: rowValues,
        });
      }
    }

    sheets.push({
      name: def.name,
      path: def.path,
      rows,
      colCount,
      totalRows,
      truncated,
    });
  }

  return { sheets };
}

/**
 * Computes contiguous buffered seconds ahead of `currentTime` from a TimeRanges-like object
 * or an array of [start, end] pairs.
 */
export function computeBufferedAhead(ranges, currentTime = 0) {
  const t = Number(currentTime);
  if (!Number.isFinite(t) || t < 0 || !ranges) return 0;

  let segments = [];
  if (Array.isArray(ranges)) {
    segments = ranges
      .filter((pair) => Array.isArray(pair) && pair.length >= 2)
      .map(([start, end]) => [Number(start), Number(end)]);
  } else if (typeof ranges.length === "number" && typeof ranges.start === "function" && typeof ranges.end === "function") {
    for (let i = 0; i < ranges.length; i += 1) {
      segments.push([Number(ranges.start(i)), Number(ranges.end(i))]);
    }
  } else {
    return 0;
  }

  let bestEnd = t;
  const eps = 0.25;
  for (const [start, end] of segments) {
    if (!Number.isFinite(start) || !Number.isFinite(end) || end <= start) continue;
    if (start <= t + eps && end >= t) {
      if (end > bestEnd) bestEnd = end;
    }
  }
  return Math.max(0, bestEnd - t);
}

const FILTER_DOC_EXTRA_EXTS = new Set([
  "doc",
  "xls",
  "ppt",
  "pptx",
  "rtf",
  "odt",
  "ods",
  "odp",
  "epub",
  "pages",
  "numbers",
  "key",
]);

function fileExtLower(filename) {
  const base = String(filename ?? "").split(/[/\\]/).pop()?.trim().toLowerCase() || "";
  const dotIdx = base.lastIndexOf(".");
  if (dotIdx < 0 || dotIdx === base.length - 1) return "";
  return base.slice(dotIdx + 1);
}

/**
 * Classifies a file entry into a filter bucket:
 * "dir" | "video" | "audio" | "image" | "doc" | "other".
 */
export function classifyFileFilterKind(entry) {
  if (!entry || typeof entry !== "object") return "other";
  if (entry.is_dir) return "dir";
  const preview = classifyPreviewKind(entry.name);
  if (preview === "video" || preview === "audio" || preview === "image") {
    return preview;
  }
  if (preview === "pdf" || preview === "docx" || preview === "xlsx" || preview === "text") {
    return "doc";
  }
  if (FILTER_DOC_EXTRA_EXTS.has(fileExtLower(entry.name))) {
    return "doc";
  }
  return "other";
}

/**
 * Sorts remote file entries while keeping directories cleanly grouped first.
 * sortBy: "name" | "modified" | "size" | "type"
 * sortDir: "asc" | "desc"
 */
export function sortFileEntries(entries, sortBy = "name", sortDir = "asc") {
  const list = Array.isArray(entries) ? [...entries] : [];
  const field = ["name", "modified", "size", "type"].includes(sortBy) ? sortBy : "name";
  const dir = sortDir === "desc" ? -1 : 1;

  const cmpName = (a, b) =>
    String(a?.name || "").localeCompare(String(b?.name || ""), undefined, {
      numeric: true,
      sensitivity: "base",
    });

  return list.sort((a, b) => {
    const dirDiff = Number(Boolean(b?.is_dir)) - Number(Boolean(a?.is_dir));
    if (dirDiff !== 0) return dirDiff;

    let cmp = 0;
    if (field === "modified") {
      cmp = (Number(a?.modified_unix) || 0) - (Number(b?.modified_unix) || 0);
    } else if (field === "size") {
      if (a?.is_dir && b?.is_dir) {
        cmp = cmpName(a, b);
      } else {
        cmp = (Number(a?.size) || 0) - (Number(b?.size) || 0);
      }
    } else if (field === "type") {
      const ta = a?.is_dir ? "" : (fileExtLower(a?.name) || classifyFileFilterKind(a));
      const tb = b?.is_dir ? "" : (fileExtLower(b?.name) || classifyFileFilterKind(b));
      cmp = ta.localeCompare(tb, undefined, { sensitivity: "base" });
    } else {
      cmp = cmpName(a, b);
    }

    if (cmp !== 0) return cmp * dir;
    return cmpName(a, b);
  });
}

/**
 * Filters remote file entries by kind ("all"|"dir"|"video"|"audio"|"image"|"doc"|"other")
 * and case-insensitive substring search query on filename.
 */
export function filterFileEntries(entries, filterKind = "all", query = "") {
  const list = Array.isArray(entries) ? entries : [];
  const kind = ["all", "dir", "video", "audio", "image", "doc", "other"].includes(filterKind)
    ? filterKind
    : "all";
  const q = String(query ?? "").trim().toLowerCase();

  return list.filter((entry) => {
    if (!entry || typeof entry !== "object") return false;
    if (kind !== "all" && classifyFileFilterKind(entry) !== kind) {
      return false;
    }
    if (q) {
      const name = String(entry.name || "").toLowerCase();
      if (!name.includes(q)) return false;
    }
    return true;
  });
}

function readJsonStorageMap(key) {
  try {
    const raw = globalThis.localStorage?.getItem(key);
    if (!raw) return {};
    const parsed = JSON.parse(raw);
    return parsed && typeof parsed === "object" && !Array.isArray(parsed) ? parsed : {};
  } catch {
    return {};
  }
}

function writeJsonStorageMap(key, map) {
  try {
    globalThis.localStorage?.setItem(key, JSON.stringify(map || {}));
  } catch {
    // Ignore storage errors (private mode, non-browser environments).
  }
}

export function loadHostHomeDirs() {
  const raw = readJsonStorageMap(HOST_HOME_DIRS_STORAGE_KEY);
  const out = {};
  for (const [k, v] of Object.entries(raw)) {
    const host = String(k || "").trim();
    const path = String(v || "").trim();
    if (host && path) out[host] = path;
  }
  return out;
}

export function getHostHomeDir(deviceId) {
  const id = String(deviceId || "").trim();
  if (!id) return "";
  return loadHostHomeDirs()[id] || "";
}

export function setHostHomeDir(deviceId, path) {
  const id = String(deviceId || "").trim();
  if (!id) return "";
  const map = loadHostHomeDirs();
  const cleanPath = String(path || "").trim();
  if (cleanPath) {
    map[id] = cleanPath;
  } else {
    delete map[id];
  }
  writeJsonStorageMap(HOST_HOME_DIRS_STORAGE_KEY, map);
  return cleanPath;
}

function defaultShortcutLabel(path) {
  const clean = String(path || "").trim();
  if (!clean) return "";
  if (clean === "/") return "/";
  const trimmed = clean.replace(/[/\\]+$/, "");
  if (/^[A-Za-z]:$/.test(trimmed)) return `${trimmed}\\`;
  const parts = trimmed.split(/[/\\]/).filter(Boolean);
  return parts[parts.length - 1] || clean;
}

export function loadHostCustomShortcuts() {
  const raw = readJsonStorageMap(HOST_CUSTOM_SHORTCUTS_STORAGE_KEY);
  const out = {};
  for (const [k, v] of Object.entries(raw)) {
    const host = String(k || "").trim();
    if (!host || !Array.isArray(v)) continue;
    const seen = new Set();
    const items = [];
    for (const item of v) {
      const path = String(item?.path || "").trim();
      if (!path || seen.has(path)) continue;
      seen.add(path);
      items.push({
        path,
        label: String(item?.label || "").trim() || defaultShortcutLabel(path),
        kind: "custom",
      });
    }
    if (items.length) out[host] = items;
  }
  return out;
}

export function getHostCustomShortcuts(deviceId) {
  const id = String(deviceId || "").trim();
  if (!id) return [];
  return loadHostCustomShortcuts()[id] || [];
}

export function addHostCustomShortcut(deviceId, path, label = "") {
  const id = String(deviceId || "").trim();
  const cleanPath = String(path || "").trim();
  if (!id || !cleanPath) return getHostCustomShortcuts(id);
  const map = loadHostCustomShortcuts();
  const list = Array.isArray(map[id]) ? [...map[id]] : [];
  if (!list.some((item) => item.path === cleanPath)) {
    list.push({
      path: cleanPath,
      label: String(label || "").trim() || defaultShortcutLabel(cleanPath),
      kind: "custom",
    });
    map[id] = list;
    writeJsonStorageMap(HOST_CUSTOM_SHORTCUTS_STORAGE_KEY, map);
  }
  return list;
}

export function removeHostCustomShortcut(deviceId, path) {
  const id = String(deviceId || "").trim();
  const cleanPath = String(path || "").trim();
  if (!id) return [];
  const map = loadHostCustomShortcuts();
  const list = (Array.isArray(map[id]) ? map[id] : []).filter((item) => item.path !== cleanPath);
  if (list.length) {
    map[id] = list;
  } else {
    delete map[id];
  }
  writeJsonStorageMap(HOST_CUSTOM_SHORTCUTS_STORAGE_KEY, map);
  return list;
}

// ---- Wave 29: Cross-platform OTA Update Helpers ----

export function compareSemver(a, b) {
  const parse = (v) => {
    const clean = String(v || "")
      .trim()
      .replace(/^[vV]/, "")
      .split("-")[0];
    const parts = clean.split(".").map((p) => Number.parseInt(p, 10));
    return [
      Number.isFinite(parts[0]) ? parts[0] : 0,
      Number.isFinite(parts[1]) ? parts[1] : 0,
      Number.isFinite(parts[2]) ? parts[2] : 0,
    ];
  };
  const pa = parse(a);
  const pb = parse(b);
  for (let i = 0; i < 3; i += 1) {
    if (pa[i] !== pb[i]) return pa[i] > pb[i] ? 1 : -1;
  }
  return 0;
}

export function normalizePlatformKey(os, arch) {
  const o = String(os || "").trim().toLowerCase();
  const a = String(arch || "").trim().toLowerCase();
  let normArch = a;
  if (a === "amd64" || a === "x86_64" || a === "x64") normArch = "x86_64";
  else if (a === "arm64" || a === "aarch64" || a === "arm64-v8a") normArch = "aarch64";
  else if (a === "arm" || a === "armv7" || a === "armv7l" || a === "armeabi-v7a") normArch = "armv7";
  else if (a === "x86" || a === "i686") normArch = "x86";

  if (o === "windows") return `windows-${normArch || "x86_64"}`;
  if (o === "linux") return `linux-${normArch || "x86_64"}`;
  if (o === "macos" || o === "darwin") return `macos-${normArch || "aarch64"}`;
  if (o === "android") return "android-apk";
  return o && normArch ? `${o}-${normArch}` : o || "unknown";
}

export function evaluateDeviceUpdate(device, manifest) {
  const currentVersion = String(device?.version || "").trim();
  const os = String(device?.os || "").trim().toLowerCase();
  const isAndroid = os === "android";
  const targetKey = normalizePlatformKey(device?.os, device?.arch);
  const targets = manifest && typeof manifest.targets === "object" ? manifest.targets : null;
  const target = targets ? targets[targetKey] : null;
  const targetVersion = String(target?.version || manifest?.latest_version || "").trim();

  let downloadUrl = "";
  const artifacts = target?.artifacts && typeof target.artifacts === "object" ? target.artifacts : null;
  if (isAndroid) {
    const a = String(device?.arch || "").trim().toLowerCase();
    const abi =
      a === "armv7" || a === "arm" || a === "armeabi-v7a"
        ? "armeabi-v7a"
        : a === "x86_64" || a === "amd64"
          ? "x86_64"
          : "arm64-v8a";
    const entry = artifacts?.[abi] || artifacts?.["arm64-v8a"] || target?.apks?.[abi] || target?.apks?.["arm64-v8a"] || target?.agent;
    downloadUrl = entry?.url || `/api/v1/releases/download/android-apk/${abi}`;
  } else if (artifacts?.agent || target?.agent) {
    const entry = artifacts?.agent || target?.agent;
    downloadUrl = entry.url || `/api/v1/releases/download/${targetKey}/agent`;
  }

  const hasTarget = Boolean(target && targetVersion);
  const hasUpdate =
    hasTarget && (!currentVersion || compareSemver(targetVersion, currentVersion) > 0);
  const otaCap = device?.capabilities?.ota_update;
  const canAutoUpdate = !isAndroid && Boolean(device?.online) && otaCap !== false;

  return {
    hasUpdate,
    hasTarget,
    targetKey,
    currentVersion,
    targetVersion,
    isAndroid,
    downloadUrl,
    canAutoUpdate,
  };
}

export function formatUpdateStage(job) {
  if (!job || typeof job !== "object") {
    return { label: "", pct: 0, tone: "info", active: false, terminal: false, detail: "" };
  }
  const stage = String(job.stage || "").toLowerCase();
  const pct = Number.isFinite(Number(job.progress_pct)) ? Math.max(0, Math.min(100, Number(job.progress_pct))) : 0;
  const ver = job.target_version ? `v${String(job.target_version).replace(/^v/i, "")}` : "";

  switch (stage) {
    case "queued":
      return { label: `排队中 ${ver}`.trim(), pct: Math.max(pct, 5), tone: "info", active: true, terminal: false, detail: job.message || "等待设备响应更新指令…" };
    case "downloading":
      return { label: `下载中 ${pct}%`, pct, tone: "info", active: true, terminal: false, detail: job.message || `正在从控制中心下载 ${ver}…` };
    case "verifying":
      return { label: "校验 SHA-256…", pct: Math.max(pct, 88), tone: "info", active: true, terminal: false, detail: job.message || "正在校验固件完整性与自检…" };
    case "installing":
      return { label: "替换安装中…", pct: Math.max(pct, 94), tone: "warn", active: true, terminal: false, detail: job.message || "正在原子替换程序文件…" };
    case "restarting":
      return { label: "重启并重连中…", pct: Math.max(pct, 98), tone: "warn", active: true, terminal: false, detail: job.message || "新版本已启动，等待设备重新上线…" };
    case "completed":
      return { label: `已更新至 ${ver || "最新版"}`, pct: 100, tone: "online", active: false, terminal: true, detail: job.message || "实时更新已完成" };
    case "failed":
      return { label: "更新失败", pct, tone: "danger", active: false, terminal: true, detail: job.error || job.message || "更新未完成" };
    default:
      return { label: stage || "处理中", pct, tone: "info", active: true, terminal: false, detail: job.message || "" };
  }
}

// ---- Wave D: Upload Conflict Naming, Video Resume, Editable Shortcuts & Plain Diagnostics ----

/**
 * Resolves a unique filename that does not collide (case-insensitively) with `existingNames`.
 * Examples:
 * - "photo.jpg" -> "photo (1).jpg" -> "photo (2).jpg"
 * - "README" -> "README (1)"
 * - ".gitignore" -> ".gitignore (1)"
 */
export function resolveUniqueFileName(existingNames, fileName) {
  const rawName = String(fileName ?? "").trim();
  if (!rawName) return "";
  const taken = new Set();
  if (existingNames) {
    for (const item of existingNames) {
      const n = String(item ?? "").trim();
      if (n) taken.add(n.toLowerCase());
    }
  }
  if (!taken.has(rawName.toLowerCase())) {
    return rawName;
  }

  const dotIdx = rawName.lastIndexOf(".");
  const hasExt = dotIdx > 0 && dotIdx < rawName.length - 1;
  const stem = hasExt ? rawName.slice(0, dotIdx) : rawName;
  const ext = hasExt ? rawName.slice(dotIdx) : "";

  for (let n = 1; n <= 10_000; n += 1) {
    const candidate = `${stem} (${n})${ext}`;
    if (!taken.has(candidate.toLowerCase())) {
      return candidate;
    }
  }
  return `${stem} (${Date.now()})${ext}`;
}

export function buildVideoResumeKey(deviceId, entry) {
  const id = String(deviceId || "").trim();
  const path = String(entry?.path || "").trim();
  if (!id || !path) return "";
  const size = Number.isFinite(Number(entry?.size)) ? Math.trunc(Number(entry.size)) : 0;
  const mtime = Number.isFinite(Number(entry?.modified_unix)) ? Math.trunc(Number(entry.modified_unix)) : 0;
  return `${id}|${path}|${size}|${mtime}`;
}

export function loadVideoResumeStore() {
  const raw = readJsonStorageMap(VIDEO_RESUME_STORAGE_KEY);
  const out = {};
  for (const [key, val] of Object.entries(raw)) {
    if (!key || !val || typeof val !== "object") continue;
    const pos = Number(val.pos);
    const updatedAt = Number(val.updatedAt) || 0;
    if (Number.isFinite(pos) && pos > 0) {
      out[key] = { pos, updatedAt };
    }
  }
  return out;
}

export function getVideoResumePosition(deviceId, entry) {
  const key = buildVideoResumeKey(deviceId, entry);
  if (!key) return 0;
  const store = loadVideoResumeStore();
  const rec = store[key];
  return rec && Number.isFinite(rec.pos) && rec.pos > 0 ? rec.pos : 0;
}

export function saveVideoResumePosition(deviceId, entry, positionSecs, durationSecs = 0, nowMs = Date.now()) {
  const key = buildVideoResumeKey(deviceId, entry);
  if (!key) return false;
  const pos = Number(positionSecs);
  const dur = Number(durationSecs);
  const store = loadVideoResumeStore();

  const nearEnd = Number.isFinite(dur) && dur > 0 && Number.isFinite(pos) && pos >= dur - 10;
  if (!Number.isFinite(pos) || pos <= 5 || nearEnd) {
    if (Object.prototype.hasOwnProperty.call(store, key)) {
      delete store[key];
      writeJsonStorageMap(VIDEO_RESUME_STORAGE_KEY, store);
    }
    return false;
  }

  store[key] = {
    pos: Math.floor(pos),
    updatedAt: Number.isFinite(Number(nowMs)) ? Number(nowMs) : Date.now(),
  };

  const keys = Object.keys(store);
  if (keys.length > VIDEO_RESUME_MAX_ENTRIES) {
    keys.sort((a, b) => (store[a]?.updatedAt || 0) - (store[b]?.updatedAt || 0));
    const excess = keys.length - VIDEO_RESUME_MAX_ENTRIES;
    for (let i = 0; i < excess; i += 1) {
      delete store[keys[i]];
    }
  }
  writeJsonStorageMap(VIDEO_RESUME_STORAGE_KEY, store);
  return true;
}

export function clearVideoResumePosition(deviceId, entry) {
  const key = buildVideoResumeKey(deviceId, entry);
  if (!key) return;
  const store = loadVideoResumeStore();
  if (Object.prototype.hasOwnProperty.call(store, key)) {
    delete store[key];
    writeJsonStorageMap(VIDEO_RESUME_STORAGE_KEY, store);
  }
}

export function normalizeShortcutPrefPath(rawPath) {
  const path = String(rawPath || "").trim();
  if (!path) return "";
  if (/^[A-Za-z]:/.test(path)) {
    const norm = path.replace(/\//g, "\\").replace(/\\+$/, "");
    return (/^[A-Za-z]:$/.test(norm) ? `${norm}\\` : norm).toLowerCase();
  }
  const norm = path.replace(/\/+$/, "");
  return norm || "/";
}

export function loadShortcutPrefsMap() {
  const raw = readJsonStorageMap(SHORTCUT_PREFS_STORAGE_KEY);
  const out = {};
  for (const [hostId, pref] of Object.entries(raw)) {
    const id = String(hostId || "").trim();
    if (!id || !pref || typeof pref !== "object") continue;
    const hiddenPaths = Array.isArray(pref.hiddenPaths)
      ? Array.from(new Set(pref.hiddenPaths.map(normalizeShortcutPrefPath).filter(Boolean)))
      : [];
    const orderedPaths = Array.isArray(pref.orderedPaths)
      ? Array.from(new Set(pref.orderedPaths.map(normalizeShortcutPrefPath).filter(Boolean)))
      : [];
    const labelOverrides = {};
    if (pref.labelOverrides && typeof pref.labelOverrides === "object" && !Array.isArray(pref.labelOverrides)) {
      for (const [k, v] of Object.entries(pref.labelOverrides)) {
        const nk = normalizeShortcutPrefPath(k);
        const nv = String(v ?? "").trim();
        if (nk && nv) labelOverrides[nk] = nv;
      }
    }
    out[id] = { hiddenPaths, labelOverrides, orderedPaths };
  }
  return out;
}

export function getHostShortcutPrefs(deviceId) {
  const id = String(deviceId || "").trim();
  if (!id) return { hiddenPaths: [], labelOverrides: {}, orderedPaths: [] };
  const map = loadShortcutPrefsMap();
  return map[id] || { hiddenPaths: [], labelOverrides: {}, orderedPaths: [] };
}

export function saveHostShortcutPrefs(deviceId, prefs) {
  const id = String(deviceId || "").trim();
  if (!id) return { hiddenPaths: [], labelOverrides: {}, orderedPaths: [] };
  const map = loadShortcutPrefsMap();
  const hiddenPaths = Array.isArray(prefs?.hiddenPaths)
    ? Array.from(new Set(prefs.hiddenPaths.map(normalizeShortcutPrefPath).filter(Boolean)))
    : [];
  const orderedPaths = Array.isArray(prefs?.orderedPaths)
    ? Array.from(new Set(prefs.orderedPaths.map(normalizeShortcutPrefPath).filter(Boolean)))
    : [];
  const labelOverrides = {};
  if (prefs?.labelOverrides && typeof prefs.labelOverrides === "object") {
    for (const [k, v] of Object.entries(prefs.labelOverrides)) {
      const nk = normalizeShortcutPrefPath(k);
      const nv = String(v ?? "").trim();
      if (nk && nv) labelOverrides[nk] = nv;
    }
  }
  const clean = { hiddenPaths, labelOverrides, orderedPaths };
  if (!hiddenPaths.length && !orderedPaths.length && !Object.keys(labelOverrides).length) {
    delete map[id];
  } else {
    map[id] = clean;
  }
  writeJsonStorageMap(SHORTCUT_PREFS_STORAGE_KEY, map);
  return clean;
}

export function resetHostShortcutPrefs(deviceId) {
  const id = String(deviceId || "").trim();
  if (!id) return;
  const map = loadShortcutPrefsMap();
  if (Object.prototype.hasOwnProperty.call(map, id)) {
    delete map[id];
    writeJsonStorageMap(SHORTCUT_PREFS_STORAGE_KEY, map);
  }
}

export function applyHostShortcutPrefs(shortcuts, prefs) {
  const list = Array.isArray(shortcuts) ? shortcuts : [];
  const hiddenSet = new Set((prefs?.hiddenPaths || []).map(normalizeShortcutPrefPath).filter(Boolean));
  const overrides = prefs?.labelOverrides || {};
  const orderIndex = new Map();
  (prefs?.orderedPaths || []).forEach((p, idx) => {
    const norm = normalizeShortcutPrefPath(p);
    if (norm && !orderIndex.has(norm)) orderIndex.set(norm, idx);
  });

  const visible = [];
  const hidden = [];
  list.forEach((item, origIdx) => {
    const normKey = normalizeShortcutPrefPath(item?.path);
    if (!normKey) return;
    const displayLabel = overrides[normKey] || item.label || item.path;
    const enriched = {
      ...item,
      normKey,
      originalLabel: item.label || item.path,
      label: displayLabel,
      _origIdx: origIdx,
    };
    if (!item.isCustom && hiddenSet.has(normKey)) {
      hidden.push(enriched);
    } else {
      visible.push(enriched);
    }
  });

  visible.sort((a, b) => {
    const ia = orderIndex.has(a.normKey) ? orderIndex.get(a.normKey) : Number.MAX_SAFE_INTEGER;
    const ib = orderIndex.has(b.normKey) ? orderIndex.get(b.normKey) : Number.MAX_SAFE_INTEGER;
    if (ia !== ib) return ia - ib;
    return a._origIdx - b._origIdx;
  });

  return {
    visible: visible.map(({ _origIdx, ...rest }) => rest),
    hidden: hidden.map(({ _origIdx, ...rest }) => rest),
  };
}

/**
 * Builds a plain-language, jargon-free 3-step connection diagnosis when an online
 * remote host has blocked, failed, pending, or degraded direct P2P connectivity.
 */
export function buildPlainConnectionDiagnosis({
  device = null,
  link = null,
  selfDeviceId = "",
  localAgentReachable = null,
  allowFileProxy = false,
  fileActiveChannel = "direct",
} = {}) {
  if (!device || !device.online || device.is_self) {
    return null;
  }
  if (selfDeviceId && device.device_id === selfDeviceId) {
    return null;
  }

  const phase = link ? formatLinkPhase(link) : null;
  const rttMs = Number(link?.rtt_ms);
  const lossPct = Number(link?.loss_pct);
  const isDegraded = Boolean(
    phase?.connected &&
      ((Number.isFinite(lossPct) && lossPct >= 5) || (Number.isFinite(rttMs) && rttMs >= 250)),
  );

  if (phase?.connected && !isDegraded) {
    return null;
  }

  const natKey = String(device.nat_type || "").trim().toLowerCase();
  const isSymmetric =
    natKey.includes("symmetric") || natKey.includes("symmeric");

  let step2Title = "② 点对点直连受阻";
  let step2Detail = "";
  let tone = "warn";

  if (isDegraded) {
    tone = "warn";
    step2Title = "② 点对点直连波动";
    const metrics = [];
    if (Number.isFinite(rttMs) && rttMs >= 0) metrics.push(`延迟 ${formatRtt(rttMs)}`);
    if (Number.isFinite(lossPct) && lossPct > 0) metrics.push(`丢包 ${lossPct.toFixed(1)}%`);
    step2Detail = `已连通但当前网络质量偏慢（${metrics.join(" · ") || "链路波动"}），建议尝试重连刷新直连路径。`;
  } else if (localAgentReachable === false) {
    tone = "info";
    step2Detail = "当前浏览器未检测到本机直连客户端（未安装或未启动，或正在手机浏览器访问），无法直接发起端到端连接。";
  } else if (phase?.isFailed) {
    tone = "danger";
    step2Detail = isSymmetric
      ? "当前网络防火墙策略较严格（对称型路由），暂时未能直接打通两台设备。"
      : "点对点直连尝试超时，可能是防火墙拦截或临时网络波动所致。";
  } else if (phase?.isActive) {
    tone = "warn";
    step2Title = "② 正在建立点对点直连";
    step2Detail = `设备已在线，正在自动协商直连通道（${phase.label}），若长时间未连通可点击立即重连。`;
  } else {
    tone = "warn";
    step2Detail = isSymmetric
      ? "两台设备均已在线，但当前网络限制较严尚未打通直连，可先尝试立即重连。"
      : "两台设备均已在线，但尚未建立直连隧道，可点击立即重连主动打通。";
  }

  const usingProxyNow = fileActiveChannel === "proxy";
  const step3Detail = allowFileProxy
    ? usingProxyNow
      ? "已启用应急文件通道，可直接浏览和传输文件；也可点击「立即重连」恢复高速直连。"
      : "可点击「立即重连」重试直连，或一键「切换应急文件通道」先完成文件浏览与收发。"
    : "可点击「立即重连」重试直连；如需应急传文件，可前往组网设置开启「应急文件通道」。";

  return {
    visible: true,
    tone,
    deviceId: device.device_id,
    deviceName: device.name || device.device_id,
    allowFileProxy: Boolean(allowFileProxy),
    usingProxyNow,
    step1Title: "① 控制中心已连通",
    step1Detail: `设备「${device.name || device.device_id}」在线，控制信令正常。`,
    step2Title,
    step2Detail,
    step3Title: "③ 可用操作",
    step3Detail,
  };
}
