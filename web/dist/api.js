// FastP2P-style Unified Web Console API & Pure Helpers (ES2022, zero dependencies)

export const DEFAULT_VIRTUAL_CIDR = "10.3.2.0/24";
export const DEFAULT_UDP_FEC_K = 4;
export const DEFAULT_DENSE_LARGE_STEP_WINDOW = 256;
export const DEFAULT_LOCAL_AGENT_ORIGIN = "http://127.0.0.1:18800";

export const TOKEN_STORAGE_KEY = "p2p_remote_master_token";
export const LOCAL_AGENT_STORAGE_KEY = "p2p_remote_local_agent_origin";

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
 * Generates the 7 Sunshine/Moonlight streaming preset port mapping rules:
 * TCP 47984, 47989, 47990, 48010 and UDP 47998, 47999, 48000.
 */
export function buildSunshinePreset(sourceDeviceId = "", targetDeviceId = "") {
  const entries = [
    ["tcp", 47984, "Sunshine HTTPS"],
    ["tcp", 47989, "Sunshine HTTP"],
    ["tcp", 47990, "Sunshine Web UI"],
    ["tcp", 48010, "Sunshine RTSP"],
    ["udp", 47998, "Sunshine Video"],
    ["udp", 47999, "Sunshine Control"],
    ["udp", 48000, "Sunshine Audio"],
  ];

  return entries.map(([proto, port, label]) => ({
    id: `sunshine-${proto}-${port}`,
    name: label,
    preset: "sunshine",
    source_device_id: String(sourceDeviceId || ""),
    target_device_id: String(targetDeviceId || ""),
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

  const fecNum = Number(draft.udp_fec_k);
  const udpFecK = Number.isFinite(fecNum) && fecNum >= 0 ? Math.trunc(fecNum) : DEFAULT_UDP_FEC_K;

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

export function formatRtt(rttMs) {
  if (rttMs === null || rttMs === undefined || rttMs === "") return "—";
  const n = Number(rttMs);
  if (!Number.isFinite(n) || n < 0) return "—";
  if (n === 0) return "< 0.1 ms";
  return `${n.toFixed(n < 10 ? 1 : 0)} ms`;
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
  }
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
    const headers = new Headers(options.headers || {});
    if (includeAuth && this.token && !headers.has("Authorization")) {
      headers.set("Authorization", `Bearer ${this.token}`);
    }
    if (options.body && typeof options.body === "string" && !headers.has("Content-Type")) {
      headers.set("Content-Type", "application/json");
    }

    const res = await fetch(`${base}${path}`, {
      ...options,
      headers,
    });

    if (res.status === 401 && includeAuth) {
      if (typeof this.onUnauthorized === "function") {
        this.onUnauthorized();
      }
      throw new ApiError("Master Token 未授权或已失效", 401);
    }

    const contentType = res.headers.get("content-type") || "";
    const isJson = contentType.includes("application/json");
    const payload = isJson ? await res.json().catch(() => null) : await res.text().catch(() => "");

    if (!res.ok) {
      const msg =
        (payload && typeof payload === "object" && (payload.error || payload.message)) ||
        (typeof payload === "string" && payload.trim()) ||
        `请求失败 (HTTP ${res.status})`;
      throw new ApiError(msg, res.status, payload);
    }

    return payload;
  }

  // Control-plane endpoints
  getDevices() {
    return this.request("/api/v1/devices");
  }

  deleteDevice(deviceId) {
    return this.request(`/api/v1/devices/${encodeURIComponent(deviceId)}`, {
      method: "DELETE",
    });
  }

  sendPowerAction(deviceId, action, delaySecs = 5, confirmToken = "") {
    return this.request(
      "/local-api/power",
      {
        method: "POST",
        body: JSON.stringify({
          peer: deviceId,
          action,
          delay_secs: delaySecs,
          confirm_token: confirmToken || "web-console-confirm",
        }),
      },
      { base: this.localAgentOrigin, includeAuth: false },
    );
  }

  getNetwork() {
    return this.request("/api/v1/network");
  }

  saveNetwork(draft) {
    const payload = buildNetworkPayload(draft);
    return this.request("/api/v1/network", {
      method: "PUT",
      body: JSON.stringify(payload),
    });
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

  // Local Agent zero-relay file proxy endpoints (data never transits controller)
  fsRoots(deviceId) {
    const q = new URLSearchParams({ peer: deviceId });
    return this.request(`/local-api/fs/roots?${q}`, {}, { base: this.localAgentOrigin, includeAuth: false });
  }

  fsList(deviceId, path) {
    const q = new URLSearchParams({ peer: deviceId, path });
    return this.request(`/local-api/fs/list?${q}`, {}, { base: this.localAgentOrigin, includeAuth: false });
  }

  fsMkdir(deviceId, path) {
    return this.request(
      "/local-api/fs/mkdir",
      {
        method: "POST",
        body: JSON.stringify({ peer: deviceId, path }),
      },
      { base: this.localAgentOrigin, includeAuth: false },
    );
  }

  fsRename(deviceId, from, to) {
    return this.request(
      "/local-api/fs/rename",
      {
        method: "POST",
        body: JSON.stringify({ peer: deviceId, from, to }),
      },
      { base: this.localAgentOrigin, includeAuth: false },
    );
  }

  fsDelete(deviceId, path, recursive = false) {
    return this.request(
      "/local-api/fs/delete",
      {
        method: "POST",
        body: JSON.stringify({ peer: deviceId, path, recursive }),
      },
      { base: this.localAgentOrigin, includeAuth: false },
    );
  }

  fsUpload(deviceId, path, base64Data) {
    const q = new URLSearchParams({ peer: deviceId, path });
    return this.request(
      `/local-api/fs/upload?${q}`,
      {
        method: "POST",
        body: JSON.stringify({
          data_b64: base64Data,
        }),
      },
      { base: this.localAgentOrigin, includeAuth: false },
    );
  }

  fsDownloadUrl(deviceId, path) {
    const q = new URLSearchParams({ peer: deviceId, path });
    return `${this.localAgentOrigin}/local-api/fs/download?${q}`;
  }
}
