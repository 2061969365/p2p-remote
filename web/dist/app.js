// P2P Remote Unified Web Console SPA Controller — D1 Cloud Precision (ES2022, zero dependencies)

import {
  ConsoleApi,
  DEFAULT_VIRTUAL_CIDR,
  DEFAULT_UDP_FEC_K,
  FILE_VIEW_MODE_STORAGE_KEY,
  OFFICE_PREVIEW_MAX_BYTES,
  OFFICE_XLSX_MAX_ROWS,
  addHostCustomShortcut,
  applyHostShortcutPrefs,
  buildBindUri,
  buildNetworkPayload,
  buildPlainConnectionDiagnosis,
  buildRdpPreset,
  buildSshPreset,
  buildSunshinePreset,
  chooseVideoPlaybackStrategy,
  classifyPreviewKind,
  clearVideoResumePosition,
  compareSemver,
  computeBufferedAhead,
  createBoundedMemoryCache,
  evaluateDeviceUpdate,
  evaluateSunshineTarget,
  extractTokenFromInput,
  filterFileEntries,
  findActiveRoot,
  findMappingRuleConflicts,
  findOtherLinks,
  findSelfLink,
  formatBytes,
  formatDateTime,
  formatLinkPhase,
  formatNatBadge,
  formatRelayPolicyLabel,
  formatRelativeTime,
  formatRtt,
  formatSpeed,
  formatTopbarFleetSummary,
  formatUpdateStage,
  getHostCustomShortcuts,
  getHostHomeDir,
  getHostShortcutPrefs,
  getVideoResumePosition,
  humanizeError,
  isLocalAgentUnreachable,
  isSafeHttpUrl,
  joinRemotePath,
  normalizePlatformKey,
  normalizePortAddrInput,
  normalizeShortcutPrefPath,
  normalizeUdpFecK,
  parentRemotePath,
  parseDocxXml,
  parseXlsxPackage,
  parseZipEntries,
  peerDeviceIdForLink,
  reconcileMemberVirtualIps,
  removeHostCustomShortcut,
  resetHostShortcutPrefs,
  resolveUniqueFileName,
  saveHostShortcutPrefs,
  saveVideoResumePosition,
  setHostHomeDir,
  shouldAutoFallbackToProxy,
  shouldAutoSwitchToCompat,
  sortFileEntries,
  splitBreadcrumbs,
  summarizePresetRules,
  unwrapNetworkResponse,
  validateMappingAddr,
  validateSingleSegmentName,
} from "./api.js";
import { renderQrSvg } from "./qr.js";

const VALID_ROUTES = new Set(["home", "network", "files", "install"]);

const SUNSHINE_PORTS = new Set([47984, 47989, 47990, 48010, 47998, 47999, 48000, 48002]);
const THEME_MODE_STORAGE_KEY = "p2p_theme_mode";
const LOCAL_AGENT_PROBE_COOLDOWN_MS = 8_000;

function loadThemeMode() {
  try {
    const raw = localStorage.getItem(THEME_MODE_STORAGE_KEY);
    if (raw === "light" || raw === "dark" || raw === "system") return raw;
  } catch {
    // Ignore storage restriction.
  }
  return "system";
}

function loadFileViewMode() {
  try {
    const raw = localStorage.getItem(FILE_VIEW_MODE_STORAGE_KEY);
    if (raw === "grid" || raw === "list") return raw;
  } catch {
    // Ignore storage restriction.
  }
  return "list";
}

function saveFileViewMode(mode) {
  const clean = mode === "grid" ? "grid" : "list";
  try {
    localStorage.setItem(FILE_VIEW_MODE_STORAGE_KEY, clean);
  } catch {
    // Ignore storage restriction.
  }
  return clean;
}

function applyThemeMode(mode, { suppressTransition = true } = {}) {
  const normalized = mode === "light" || mode === "dark" ? mode : "system";
  const root = document.documentElement;
  if (suppressTransition && root) {
    root.classList.add("theme-switching");
  }
  if (root) {
    if (normalized === "system") {
      delete root.dataset.theme;
    } else {
      root.dataset.theme = normalized;
    }
  }
  try {
    localStorage.setItem(THEME_MODE_STORAGE_KEY, normalized);
  } catch {
    // Ignore storage restriction.
  }
  const switcher = document.getElementById("themeSwitcher");
  if (switcher) {
    switcher.querySelectorAll("[data-theme-mode]").forEach((btn) => {
      const active = btn.dataset.themeMode === normalized;
      btn.classList.toggle("active", active);
      btn.setAttribute("aria-pressed", active ? "true" : "false");
    });
  }
  if (suppressTransition && root) {
    requestAnimationFrame(() => {
      requestAnimationFrame(() => {
        root.classList.remove("theme-switching");
      });
    });
  }
}
const SSE_BACKOFF_MS = [1000, 2000, 5000];
const POLL_FAST_MS = 2000;
const POLL_SAFE_MS = 10000;
const LIVE_REFRESH_MIN_INTERVAL_MS = 1000;
const AUTO_BUFFER_RESUME_SECS = 1.2;
const TEXT_PREVIEW_MAX_BYTES = 512 * 1024;
const DOC_PREVIEW_CACHE_MAX_FILE_BYTES = 8 * 1024 * 1024;
const THUMB_MAX_DIM = 160;
const THUMB_FAILED_TTL_MS = 60_000;
const MAX_TRANSFER_HISTORY = 20;
const MAX_RETAINED_FAILED_UPLOADS = 10;
const VIDEO_PLAYBACK_RATES = [0.5, 0.75, 1, 1.25, 1.5, 2, 3];
const VIDEO_CODEC_FALLBACK_EXTS = new Set(["mkv", "ts", "m2ts", "mts", "flv", "f4v", "avi", "wmv", "asf", "rmvb", "rm", "vob", "mpg", "mpeg", "3gp", "3g2", "mxf"]);
const MPEGTS_EXTS = new Set(["ts", "m2ts", "mts"]);

const docPreviewMemCache = createBoundedMemoryCache({
  maxEntries: 8,
  maxBytes: 16 * 1024 * 1024,
  ttlMs: 5 * 60_000,
});

const thumbMemCache = createBoundedMemoryCache({
  maxEntries: 160,
  maxBytes: 3 * 1024 * 1024,
  ttlMs: 10 * 60_000,
});

const thumbFailedCache = createBoundedMemoryCache({
  maxEntries: 256,
  maxBytes: 64 * 1024,
  ttlMs: THUMB_FAILED_TTL_MS,
});

const thumbState = {
  epoch: 0,
  observer: null,
  queue: [],
  queuedKeys: new Set(),
  inFlight: new Map(),
  paused: false,
};

function clearRuntimePreviewCaches({ clearThumbs = true } = {}) {
  docPreviewMemCache.clear();
  if (clearThumbs) {
    thumbMemCache.clear();
    thumbFailedCache.clear();
  }
}

const state = {
  route: "home",
  devices: [],
  links: [],
  localDeviceId: "",
  selfDeviceId: "",
  localAgentReachable: null,
  localAgentCheckedAt: 0,
  localAgentCheckedOrigin: "",
  localFfmpegAvailable: false,
  localTunStatus: { tun_active: false, tun_ip: null, tun_error: null },
  editingRuleIndex: -1,
  selectedDeviceId: "",
  showHostDetails: false,
  network: buildNetworkPayload({
    mode: "port_forward",
    virtual_cidr: DEFAULT_VIRTUAL_CIDR,
    transport_pref: "ipv6_first",
    udp_fec_k: DEFAULT_UDP_FEC_K,
    members: [],
    port_mappings: [],
  }),
  savedAllowFileProxy: false,
  networkDirty: false,
  fileDeviceId: "",
  fileChannelMode: "auto",
  fileActiveChannel: "direct",
  fileChannelReason: "",
  fileRoots: [],
  fileShortcuts: [],
  filePath: "",
  fileEntries: [],
  fileSortBy: "name",
  fileSortDir: "asc",
  fileFilterKind: "all",
  fileSearchQuery: "",
  fileViewMode: loadFileViewMode(),
  shortcutEditMode: false,
  fileLoading: false,
  fileLoadingText: "",
  fileRequestSeq: 0,
  selectedFilePaths: new Set(),
  lastSelectedIndex: -1,
  batchDeleting: false,
  batchDeleteProgress: "",
  previewCtx: null,
  transfers: [],
  transferSeq: 0,
  uploadPendingQueue: [],
  uploadRunning: false,
  fileDragDepth: 0,
  confirmResolver: null,
  confirmOpener: null,
  uploadConflictResolver: null,
  uploadConflictOpener: null,
  installPlatform: "windows",
  installCommand: "",
  installBindPayload: "",
  installAndroidBindPayload: "",
  releases: [],
  releaseManifest: null,
  updateJobs: {},
  updateReconnectGraceUntil: {},
  powerCtx: null,
  powerTimer: null,
  promptCallback: null,
  promptValidator: null,
  unauthorizedHandled: false,
  sseSource: null,
  sseConnected: false,
  sseRetryAttempt: 0,
  sseReconnectTimer: null,
  sseDebounceTimer: null,
  pollTimer: null,
  liveRefreshInFlight: false,
  liveRefreshPending: false,
  liveDirty: { devices: false, network: false, links: false },
  lastLiveRefreshAt: 0,
  fileDeviceSig: "",
  presetCtx: null,
  powerModeByDevice: {},
};

function emptyNetworkState() {
  return buildNetworkPayload({
    mode: "port_forward",
    virtual_cidr: DEFAULT_VIRTUAL_CIDR,
    transport_pref: "ipv6_first",
    udp_fec_k: DEFAULT_UDP_FEC_K,
    members: [],
    port_mappings: [],
  });
}

function handleUnauthorized(message = "Master Token 未授权或已过期，请重新输入。") {
  if (state.unauthorizedHandled) return;
  state.unauthorizedHandled = true;
  disconnectEventStream();
  reschedulePolling();
  resetThumbEngine();
  clearRuntimePreviewCaches();
  state.devices = [];
  state.links = [];
  state.selectedDeviceId = "";
  state.network = emptyNetworkState();
  state.networkDirty = false;
  setConnStatus("未授权", "is-danger");
  renderHome();
  renderNetwork();
  syncFileDeviceSelect();
  openTokenModal({ allowCancel: false, error: message });
}

const api = new ConsoleApi({
  onUnauthorized: () => {
    handleUnauthorized();
  },
});

// ---- DOM, Busy Bar & SVG Helpers ----
const $ = (id) => document.getElementById(id);

let busyCount = 0;

function beginBusy() {
  busyCount += 1;
  $("globalProgressBar")?.classList.add("is-active");
}

function endBusy() {
  busyCount = Math.max(0, busyCount - 1);
  if (busyCount === 0) {
    $("globalProgressBar")?.classList.remove("is-active");
  }
}

async function withButtonLoading(btn, busyText, fn) {
  if (btn && btn.dataset.loading === "1") {
    return undefined;
  }
  const origDisabled = btn ? btn.disabled : false;
  let spinner = null;
  let loadingLabel = null;
  if (btn) {
    btn.dataset.loading = "1";
    btn.disabled = true;
    btn.classList.add("is-loading");
    btn.setAttribute("aria-busy", "true");
    spinner = document.createElement("span");
    spinner.className = "btn-spinner";
    spinner.dataset.injectedSpinner = "1";
    spinner.setAttribute("aria-hidden", "true");
    if (busyText) {
      loadingLabel = document.createElement("span");
      loadingLabel.className = "btn-loading-text";
      loadingLabel.textContent = busyText;
    }
    btn.appendChild(spinner);
    if (loadingLabel) btn.appendChild(loadingLabel);
  }
  beginBusy();
  try {
    return await fn();
  } finally {
    endBusy();
    if (btn) {
      delete btn.dataset.loading;
      btn.classList.remove("is-loading");
      btn.removeAttribute("aria-busy");
      spinner?.remove();
      loadingLabel?.remove();
      btn.disabled = origDisabled;
    }
  }
}

function escapeHtml(val) {
  return String(val ?? "")
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;")
    .replace(/'/g, "&#39;");
}

function toast(message, type = "success") {
  const el = document.createElement("div");
  el.className = `toast ${type}`;
  el.textContent = message;
  $("toastContainer").appendChild(el);
  setTimeout(() => el.remove(), 3600);
}

function setConnStatus(label, cls = "") {
  const pill = $("connStatusPill");
  const text = $("connStatusText");
  if (pill) pill.className = cls ? `status-pill ${cls}` : "status-pill";
  if (text) text.textContent = label;
}

function osIconSvg(os) {
  const key = String(os || "").toLowerCase();
  if (key === "windows") {
    return `<svg class="icon icon-sm" viewBox="0 0 24 24"><rect x="3" y="4" width="18" height="12" rx="2"/><path d="M8 20h8M12 16v4"/></svg>`;
  }
  if (key === "linux") {
    return `<svg class="icon icon-sm" viewBox="0 0 24 24"><rect x="4" y="5" width="16" height="6" rx="1.8"/><rect x="4" y="13" width="16" height="6" rx="1.8"/><path d="M8 8h.01M8 16h.01"/></svg>`;
  }
  if (key === "android") {
    return `<svg class="icon icon-sm" viewBox="0 0 24 24"><rect x="7" y="3" width="10" height="18" rx="2"/><path d="M11 18h2"/></svg>`;
  }
  if (key === "macos") {
    return `<svg class="icon icon-sm" viewBox="0 0 24 24"><rect x="4" y="5" width="16" height="11" rx="2"/><path d="M2 19h20"/></svg>`;
  }
  return `<svg class="icon icon-sm" viewBox="0 0 24 24"><rect x="3" y="4" width="18" height="12" rx="2"/><path d="M8 20h8M12 16v4"/></svg>`;
}

function osBadge(os) {
  const key = String(os || "").toLowerCase();
  if (key === "windows") return `<span class="os-badge win">Windows</span>`;
  if (key === "linux") return `<span class="os-badge lin">Linux</span>`;
  if (key === "android") return `<span class="os-badge and">Android</span>`;
  if (key === "macos") return `<span class="os-badge">macOS</span>`;
  return `<span class="os-badge">${escapeHtml(os || "未知")}</span>`;
}

function deviceLabel(deviceId) {
  const found = state.devices.find((d) => d.device_id === deviceId);
  return found ? found.name || found.device_id : deviceId || "未指定";
}

function deviceSupportsPower(dev) {
  if (!dev) return false;
  if (typeof dev.capabilities?.power_control === "boolean") {
    return dev.capabilities.power_control;
  }
  return String(dev.os || "").toLowerCase() === "windows";
}

function isSunshineRule(rule) {
  if (!rule) return false;
  if (String(rule.preset || "").toLowerCase() === "sunshine") return true;
  const port = Number(String(rule.target_addr || "").split(":").pop());
  return SUNSHINE_PORTS.has(port);
}

function activeSunshineTargetId() {
  const counts = new Map();
  for (const r of state.network.port_mappings || []) {
    if (!isSunshineRule(r) || r.enabled === false) continue;
    const target = String(r.target_device_id || "").trim();
    if (!target) continue;
    counts.set(target, (counts.get(target) || 0) + 1);
  }
  let best = "";
  let bestCount = 0;
  for (const [id, c] of counts.entries()) {
    if (c > bestCount) {
      best = id;
      bestCount = c;
    }
  }
  return best;
}

function deviceSelfLink(deviceId) {
  return findSelfLink(state.links, state.selfDeviceId, deviceId);
}

function deviceOtherLinks(deviceId) {
  return findOtherLinks(state.links, state.selfDeviceId, deviceId);
}

function countConnectedOtherPeers(otherLinks, deviceId) {
  const peers = new Set();
  for (const l of otherLinks) {
    if (formatLinkPhase(l).connected) {
      const peerId = peerDeviceIdForLink(l, deviceId);
      if (peerId) peers.add(peerId);
    }
  }
  return peers.size;
}

function formatAttemptText(link) {
  const n = Number(link?.attempt_count);
  return Number.isFinite(n) && n > 0 ? Math.trunc(n) : 1;
}

function ensureSelectedDevice() {
  if (!state.devices.length) {
    state.selectedDeviceId = "";
    return null;
  }
  const existing = state.devices.find((d) => d.device_id === state.selectedDeviceId);
  if (existing) return existing;

  const sunshineTarget = activeSunshineTargetId();
  if (sunshineTarget) {
    const targetDev = state.devices.find((d) => d.device_id === sunshineTarget);
    if (targetDev) {
      state.selectedDeviceId = targetDev.device_id;
      return targetDev;
    }
  }

  const preferred =
    state.devices.find((d) => d.online && String(d.os || "").toLowerCase() === "windows") ||
    state.devices.find((d) => d.online) ||
    state.devices[0];
  state.selectedDeviceId = preferred.device_id;
  return preferred;
}

function defaultPeerPair() {
  const online = state.devices.filter((d) => d.online);
  const pool = online.length >= 2 ? online : state.devices;
  if (pool.length < 2) {
    return ["", ""];
  }
  const roleOf = (d) => String(d.role_hint || d.role || "").toLowerCase();
  const guest = pool.find((d) => roleOf(d) === "guest");
  const host = pool.find((d) => roleOf(d) === "host" && d.device_id !== guest?.device_id);
  if (guest && host) {
    return [guest.device_id, host.device_id];
  }
  const selfDev = pool.find((d) => Boolean(d.is_self));
  const nonSelf = pool.find((d) => !d.is_self && d.device_id !== selfDev?.device_id);
  if (nonSelf && selfDev) {
    return [nonSelf.device_id, selfDev.device_id];
  }
  return [pool[0].device_id, pool[1].device_id];
}

function annotateSelfDevices(devices) {
  const annotated = (Array.isArray(devices) ? devices : []).map((d) => {
    const serverSelf = typeof d._server_is_self === "boolean" ? d._server_is_self : Boolean(d.is_self);
    return {
      ...d,
      _server_is_self: serverSelf,
      is_self: serverSelf || Boolean(state.localDeviceId && d.device_id === state.localDeviceId),
    };
  });
  const selfDev = annotated.find((d) => Boolean(d.is_self));
  state.selfDeviceId = selfDev ? selfDev.device_id : state.localDeviceId || "";
  return annotated;
}

function isLoopbackHost(hostname) {
  const h = String(hostname || "").trim().toLowerCase();
  return h === "127.0.0.1" || h === "localhost" || h === "::1" || h === "[::1]";
}

function recordLocalAgentProbe(reachable, deviceId = "", status = null) {
  state.localAgentReachable = reachable;
  state.localAgentCheckedAt = Date.now();
  state.localAgentCheckedOrigin = api.localAgentOrigin;
  state.localDeviceId = reachable ? String(deviceId || "").trim() : "";
  if (reachable && status && typeof status === "object") {
    state.localFfmpegAvailable = Boolean(status.ffmpeg_available);
    state.localTunStatus = {
      tun_active: Boolean(status.tun_active),
      tun_ip: status.tun_ip || null,
      tun_error: status.tun_error || null,
    };
  } else if (!reachable) {
    state.localFfmpegAvailable = false;
    state.localTunStatus = { tun_active: false, tun_ip: null, tun_error: null };
  }
  if (state.devices.length) {
    state.devices = annotateSelfDevices(state.devices);
  } else {
    state.selfDeviceId = state.localDeviceId;
  }
  renderNetworkTunStatus();
}

function invalidateLocalAgentProbe() {
  state.localAgentReachable = null;
  state.localAgentCheckedAt = 0;
  state.localAgentCheckedOrigin = "";
}

function shouldSkipAutoProbe() {
  return (
    state.fileChannelMode === "auto" &&
    state.localAgentReachable === false &&
    state.localAgentCheckedOrigin === api.localAgentOrigin &&
    Date.now() - state.localAgentCheckedAt < LOCAL_AGENT_PROBE_COOLDOWN_MS
  );
}

async function probeLocalAgentStatus() {
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), 1500);
  try {
    const status = await api.getLocalStatus({ signal: controller.signal });
    clearTimeout(timer);
    recordLocalAgentProbe(true, status?.device_id || "", status);
    return status;
  } catch (err) {
    clearTimeout(timer);
    if (isLocalAgentUnreachable(err)) {
      recordLocalAgentProbe(false, "", null);
    } else {
      // Agent responded (e.g. 401 before token configured), so it IS reachable.
      recordLocalAgentProbe(true, "", null);
    }
    return null;
  }
}

function pickSourceForTarget(targetId) {
  const others = state.devices.filter((d) => d.device_id !== targetId);
  const selfOther = others.find((d) => Boolean(d.is_self));
  if (selfOther) return selfOther.device_id;
  const onlineOther = others.find((d) => Boolean(d.online));
  if (onlineOther) return onlineOther.device_id;
  return others[0]?.device_id || "";
}

function addPresetPair(builder) {
  const [src, dst] = defaultPeerPair();
  if (!src || !dst) {
    toast("至少需要 2 台设备才能创建预设映射规则，请先接入节点", "warn");
    return false;
  }
  const rules = builder(src, dst);
  addMappingRules(Array.isArray(rules) ? rules : [rules]);
  return true;
}

function phaseTonePillClass(tone) {
  if (tone === "online") return "pill-online";
  if (tone === "info") return "pill-info";
  if (tone === "warn") return "pill-warn";
  if (tone === "danger") return "pill-danger";
  return "pill-offline";
}

function relayProxyEnabled() {
  return Boolean(state.savedAllowFileProxy || (state.network?.allow_file_proxy && !state.networkDirty));
}

function updateRelayScopeWording() {
  const proxyOn = relayProxyEnabled();
  const label = formatRelayPolicyLabel(proxyOn);
  const pill = $("connStatusPill");
  if (pill) {
    pill.title = proxyOn
      ? `${label}：隧道流量不经过控制中心；应急文件代理仅转发文件字节`
      : `${label}：隧道流量不经过控制中心，不中转任何数据`;
  }
  const transferPolicy = $("homeTransferPolicy");
  if (transferPolicy) {
    transferPolicy.textContent = proxyOn ? label : "直连隧道 · 零中转";
  }
  const linksPolicy = $("homeLinksPolicy");
  if (linksPolicy) {
    linksPolicy.textContent = `当前活跃的设备直连状态（${label}）`;
  }
  const networkPolicy = $("networkPolicySubtitle");
  if (networkPolicy) {
    networkPolicy.textContent = proxyOn
      ? "支持免网卡端口转发、虚拟网卡组网与混合模式；隧道严格禁止中继，已开启应急文件代理（仅文件字节可经控制中心）"
      : "支持免网卡端口转发、虚拟网卡组网与混合模式，严格禁止中继流量";
  }
}

function updateTopbarConnStatus() {
  if (!api.token || state.unauthorizedHandled) return;
  updateRelayScopeWording();
  const summary = formatTopbarFleetSummary(state.links);
  let label = summary.text;
  if (relayProxyEnabled() && label.includes("零中继")) {
    label = label.replace("零中继", "零中继（应急文件代理除外）");
  }
  setConnStatus(label, summary.cls);
}

function openModal(id) {
  $(id)?.classList.add("open");
}

function closeModal(id) {
  $(id)?.classList.remove("open");
  if (id === "presetModal") state.presetCtx = null;
  if (id === "tokenModal") setTokenInputVisible(false);
}

function settleConfirmModal(result) {
  const resolver = state.confirmResolver;
  state.confirmResolver = null;
  const opener = state.confirmOpener;
  state.confirmOpener = null;
  closeModal("confirmModal");
  if (typeof resolver === "function") {
    resolver(Boolean(result));
  }
  if (opener && typeof opener.focus === "function" && document.contains(opener)) {
    try {
      opener.focus({ preventScroll: true });
    } catch {
      opener.focus();
    }
  }
}

function openConfirmModal({
  title = "确认操作",
  message = "",
  confirmText = "确认",
  cancelText = "取消",
  danger = false,
} = {}) {
  if (typeof state.confirmResolver === "function") {
    settleConfirmModal(false);
  }
  const titleEl = $("confirmModalTitle");
  const msgEl = $("confirmModalMessage");
  const okBtn = $("btnConfirmOk");
  const cancelBtn = $("btnConfirmCancel");
  if (titleEl) titleEl.textContent = title;
  if (msgEl) msgEl.textContent = message;
  if (okBtn) {
    okBtn.textContent = confirmText;
    okBtn.className = danger ? "btn btn-danger-solid" : "btn btn-primary";
  }
  if (cancelBtn) {
    cancelBtn.textContent = cancelText;
  }
  state.confirmOpener = typeof document !== "undefined" ? document.activeElement || null : null;
  return new Promise((resolve) => {
    state.confirmResolver = resolve;
    openModal("confirmModal");
    const focusTarget = danger ? cancelBtn || okBtn : okBtn || cancelBtn;
    setTimeout(() => focusTarget?.focus(), 40);
  });
}

function settleUploadConflictModal(decision) {
  const resolver = state.uploadConflictResolver;
  state.uploadConflictResolver = null;
  const opener = state.uploadConflictOpener;
  state.uploadConflictOpener = null;
  closeModal("uploadConflictModal");
  if (typeof resolver === "function") {
    resolver(decision || "cancel");
  }
  if (opener && typeof opener.focus === "function" && document.contains(opener)) {
    try {
      opener.focus({ preventScroll: true });
    } catch {
      opener.focus();
    }
  }
}

function openUploadConflictModal({ fileName = "", suggestedName = "" } = {}) {
  if (typeof state.uploadConflictResolver === "function") {
    settleUploadConflictModal("cancel");
  }
  const msgEl = $("uploadConflictMessage");
  if (msgEl) {
    msgEl.textContent = `当前目录已存在「${fileName}」。\n可覆盖原文件，或保留两者并自动编号保存为「${suggestedName}」。`;
  }
  state.uploadConflictOpener = typeof document !== "undefined" ? document.activeElement || null : null;
  return new Promise((resolve) => {
    state.uploadConflictResolver = resolve;
    openModal("uploadConflictModal");
    setTimeout(() => $("btnConflictKeepBoth")?.focus(), 40);
  });
}

const FOCUS_KEY_ATTRS = [
  "data-select-device",
  "data-reconnect-device",
  "data-fs-open",
  "data-fs-preview",
  "data-fs-select",
  "data-fs-rename",
  "data-fs-delete",
  "data-root",
  "data-transfer-cancel",
  "data-transfer-retry",
  "data-transfer-dismiss",
];

function captureFocusSnapshot(root) {
  const active = typeof document !== "undefined" ? document.activeElement : null;
  if (!root || !active || !root.contains(active)) return null;
  for (const attr of FOCUS_KEY_ATTRS) {
    if (active.hasAttribute?.(attr)) {
      return { attr, value: active.getAttribute(attr) };
    }
  }
  if (active.id) return { id: active.id };
  return null;
}

function restoreFocusSnapshot(root, snapshot) {
  if (!root || !snapshot) return;
  let target = null;
  if (snapshot.attr) {
    target = Array.from(root.querySelectorAll(`[${snapshot.attr}]`)).find(
      (el) => el.getAttribute(snapshot.attr) === snapshot.value,
    );
  } else if (snapshot.id) {
    const byId = document.getElementById(snapshot.id);
    if (byId && root.contains(byId)) target = byId;
  }
  if (target && typeof target.focus === "function") {
    try {
      target.focus({ preventScroll: true });
    } catch {
      target.focus();
    }
  }
}

function setHtmlPreservingFocus(el, html) {
  if (!el) return;
  if (el.__lastRenderedHtml === html) return;
  const snapshot = captureFocusSnapshot(el);
  el.innerHTML = html;
  el.__lastRenderedHtml = html;
  restoreFocusSnapshot(el, snapshot);
}

function isEditableFocus() {
  if (typeof document === "undefined") return false;
  const el = document.activeElement;
  if (!el) return false;
  const tag = String(el.tagName || "").toUpperCase();
  if (tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT") return true;
  return Boolean(el.isContentEditable);
}

async function copyText(text) {
  if (navigator.clipboard && typeof navigator.clipboard.writeText === "function") {
    await navigator.clipboard.writeText(text);
    return;
  }
  const ta = document.createElement("textarea");
  ta.value = text;
  ta.style.position = "fixed";
  ta.style.opacity = "0";
  document.body.appendChild(ta);
  ta.select();
  const ok = document.execCommand("copy");
  ta.remove();
  if (!ok) throw new Error("剪贴板复制失败");
}

// ---- Token Gate ----
function setTokenInputVisible(visible) {
  const input = $("masterTokenInput");
  const btn = $("btnToggleTokenVisibility");
  const show = Boolean(visible);
  if (input) {
    input.type = show ? "text" : "password";
  }
  if (btn) {
    btn.setAttribute("aria-pressed", show ? "true" : "false");
    btn.setAttribute("title", show ? "隐藏 Master Token" : "显示 Master Token");
    btn.setAttribute("aria-label", show ? "隐藏 Master Token" : "显示 Master Token");
    const showIcon = btn.querySelector(".eye-icon-show");
    const hideIcon = btn.querySelector(".eye-icon-hide");
    if (showIcon) showIcon.hidden = show;
    if (hideIcon) hideIcon.hidden = !show;
  }
}

function applyTokenPasteExtraction(rawValue, { notify = true } = {}) {
  const parsed = extractTokenFromInput(rawValue);
  if (!parsed.extractedFromUri || !parsed.token) return parsed;
  const input = $("masterTokenInput");
  if (input && input.value !== parsed.token) {
    input.value = parsed.token;
  }
  const errEl = $("tokenErrorText");
  if (errEl) errEl.hidden = true;
  if (notify) {
    toast("已从配对链接自动提取 Master Token", "success");
  }
  return parsed;
}

function openTokenModal({ allowCancel = false, error = "" } = {}) {
  $("masterTokenInput").value = api.token || "";
  setTokenInputVisible(false);
  $("btnCancelToken").hidden = !allowCancel;
  const errEl = $("tokenErrorText");
  if (error) {
    errEl.textContent = error;
    errEl.hidden = false;
  } else {
    errEl.hidden = true;
  }
  openModal("tokenModal");
  setTimeout(() => $("masterTokenInput").focus(), 40);
}

// ---- Routing (#devices redirects cleanly to #home) ----
function navigate(rawRoute) {
  const prevRoute = state.route;
  const normalized = rawRoute === "devices" ? "home" : rawRoute;
  const target = VALID_ROUTES.has(normalized) ? normalized : "home";
  state.route = target;
  if (prevRoute === "files" && target !== "files") {
    resetThumbEngine();
  }
  if (window.location.hash !== `#${target}`) {
    window.location.hash = `#${target}`;
  }

  document.querySelectorAll(".seg-item[data-route]").forEach((el) => {
    el.classList.toggle("active", el.dataset.route === target);
  });
  document.querySelectorAll(".page-view").forEach((el) => {
    el.classList.toggle("active", el.dataset.view === target);
  });

  if (target === "install") {
    loadInstallInfo(state.installPlatform);
    loadReleases();
  } else if (target === "files") {
    syncFileDeviceSelect();
    updateFileChannelUi();
    if (state.fileEntries.length > 0 && !state.fileLoading) {
      scheduleVisibleThumbnails();
    }
    if (state.localAgentReachable !== true && !shouldSkipAutoProbe()) {
      probeLocalAgentStatus().then(() => {
        syncFileDeviceSelect();
        updateFileChannelUi();
      });
    }
  }
}

// ---- Data Loading, SSE & Adaptive Polling ----
function disconnectEventStream() {
  if (state.sseReconnectTimer) {
    clearTimeout(state.sseReconnectTimer);
    state.sseReconnectTimer = null;
  }
  if (state.sseDebounceTimer) {
    clearTimeout(state.sseDebounceTimer);
    state.sseDebounceTimer = null;
  }
  if (state.sseSource) {
    try {
      state.sseSource.close();
    } catch {
      // Ignore close errors.
    }
    state.sseSource = null;
  }
  state.sseConnected = false;
}

function markLiveDirty(domains) {
  for (const domain of domains || []) {
    if (Object.prototype.hasOwnProperty.call(state.liveDirty, domain)) {
      state.liveDirty[domain] = true;
    }
  }
}

function markAllLiveDirty() {
  markLiveDirty(["devices", "network", "links"]);
}

function eventDomains(type) {
  switch (type) {
    case "devices":
    case "device_status":
      return ["devices"];
    case "network":
      return ["network"];
    case "links":
    case "link_status":
    case "punch":
      return ["links"];
    case "snapshot":
      return ["devices", "network", "links"];
    default:
      return ["devices", "links"];
  }
}

function scheduleLiveRefresh(delayMs = 200, domains = null) {
  if (!api.token || state.unauthorizedHandled) return;
  if (typeof document !== "undefined" && document.hidden) return;
  if (Array.isArray(domains)) {
    markLiveDirty(domains);
  } else {
    markAllLiveDirty();
  }
  if (state.sseDebounceTimer) {
    clearTimeout(state.sseDebounceTimer);
  }
  const sinceLast = Date.now() - state.lastLiveRefreshAt;
  const waitMs = Math.max(delayMs, Math.max(0, LIVE_REFRESH_MIN_INTERVAL_MS - sinceLast));
  state.sseDebounceTimer = setTimeout(() => {
    state.sseDebounceTimer = null;
    refreshLiveState();
  }, waitMs);
}

function reschedulePolling() {
  if (state.pollTimer) {
    clearInterval(state.pollTimer);
    state.pollTimer = null;
  }
  if (typeof document !== "undefined" && document.hidden) return;
  if (!api.token || state.unauthorizedHandled) return;

  const intervalMs = state.sseConnected ? POLL_SAFE_MS : POLL_FAST_MS;
  state.pollTimer = setInterval(() => {
    if (typeof document !== "undefined" && document.hidden) return;
    if (!api.token || state.unauthorizedHandled) return;
    scheduleLiveRefresh(0);
  }, intervalMs);
}

function connectEventStream() {
  if (typeof EventSource === "undefined") return;
  if (!api.token || state.unauthorizedHandled) return;
  if (typeof document !== "undefined" && document.hidden) return;

  disconnectEventStream();

  let es;
  try {
    es = new EventSource(api.eventsUrl());
  } catch {
    state.sseConnected = false;
    reschedulePolling();
    return;
  }
  state.sseSource = es;

  es.onopen = () => {
    if (state.sseSource !== es) return;
    state.sseConnected = true;
    state.sseRetryAttempt = 0;
    reschedulePolling();
  };

  const onEvent = (evt) => {
    if (state.sseSource !== es) return;
    if (evt && typeof evt.data === "string" && evt.data.startsWith("{")) {
      try {
        const parsed = JSON.parse(evt.data);
        if (parsed?.kind === "update_progress" && parsed.job) {
          handleIncomingUpdateJob(parsed.job);
          return;
        }
        if (parsed?.kind === "snapshot" && Array.isArray(parsed.updates)) {
          syncUpdateJobsList(parsed.updates);
          renderHome();
        }
      } catch {
        // Ignore non-JSON payloads.
      }
    }
    scheduleLiveRefresh(200, eventDomains(evt?.type || "message"));
  };
  es.onmessage = onEvent;
  for (const evtName of [
    "devices",
    "links",
    "network",
    "state",
    "update",
    "device_status",
    "link_status",
    "snapshot",
    "punch",
  ]) {
    es.addEventListener(evtName, onEvent);
  }

  es.onerror = () => {
    if (state.sseSource !== es) return;
    try {
      es.close();
    } catch {
      // Ignore close errors.
    }
    state.sseSource = null;
    state.sseConnected = false;
    reschedulePolling();

    if (!api.token || state.unauthorizedHandled) return;
    if (typeof document !== "undefined" && document.hidden) return;

    const backoff = SSE_BACKOFF_MS[Math.min(state.sseRetryAttempt, SSE_BACKOFF_MS.length - 1)];
    state.sseRetryAttempt += 1;
    state.sseReconnectTimer = setTimeout(() => {
      state.sseReconnectTimer = null;
      connectEventStream();
    }, backoff);
  };
}

async function refreshLiveState({ force = false, all = false } = {}) {
  if (!api.token || state.unauthorizedHandled) return;
  if (!force && typeof document !== "undefined" && document.hidden) return;
  if (all) markAllLiveDirty();
  if (state.liveRefreshInFlight) return;
  const wanted = Object.keys(state.liveDirty).filter((domain) => state.liveDirty[domain]);
  if (!wanted.length) return;
  for (const domain of wanted) state.liveDirty[domain] = false;
  state.liveRefreshInFlight = true;
  state.lastLiveRefreshAt = Date.now();
  try {
    // Deliberately skip probeLocalAgentStatus() during background SSE/poll refreshes.
    const labels = [];
    const tasks = [];
    if (wanted.includes("devices")) {
      labels.push("devices");
      tasks.push(api.getDevices());
    }
    if (wanted.includes("network")) {
      labels.push("network");
      tasks.push(api.getNetwork());
    }
    if (wanted.includes("links")) {
      labels.push("links");
      tasks.push(api.getLinks());
    }
    const settled = await Promise.allSettled(tasks);
    const results = {};
    labels.forEach((label, idx) => {
      results[label] = settled[idx];
    });
    const devRes = results.devices || { status: "skipped" };
    const netRes = results.network || { status: "skipped" };
    const linkRes = results.links || { status: "skipped" };

    const got401 = settled.some(
      (r) => r.status === "rejected" && r.reason?.status === 401,
    );
    if (got401) {
      handleUnauthorized();
      return;
    }

    if (devRes.status === "fulfilled") {
      const rawDevices = Array.isArray(devRes.value)
        ? devRes.value
        : Array.isArray(devRes.value?.devices)
          ? devRes.value.devices
          : [];
      state.devices = annotateSelfDevices(rawDevices);
    }
    // NEVER overwrite unsaved #network edits when state.networkDirty is true.
    if (netRes.status === "fulfilled" && !state.networkDirty) {
      const cfg = unwrapNetworkResponse(netRes.value);
      if (cfg) {
        state.network = buildNetworkPayload(cfg);
        state.savedAllowFileProxy = Boolean(state.network.allow_file_proxy);
      }
    }
    if (linkRes.status === "fulfilled") {
      state.links = Array.isArray(linkRes.value)
        ? linkRes.value
        : Array.isArray(linkRes.value?.links)
          ? linkRes.value.links
          : [];
    }

    const deviceChanged = devRes.status === "fulfilled";
    const networkChanged = netRes.status === "fulfilled" && !state.networkDirty;
    const linksChanged = linkRes.status === "fulfilled";
    const anyOk = settled.some((r) => r.status === "fulfilled");
    if (anyOk) {
      updateTopbarConnStatus();
    } else if (!state.unauthorizedHandled) {
      setConnStatus("控制中心不可达", "is-warn");
    }

    if (deviceChanged || networkChanged || linksChanged) {
      renderHome();
    }
    if (networkChanged) {
      renderNetwork();
    } else if (linksChanged) {
      renderLinksTable($("networkLinksBody"));
    }
    if (deviceChanged) syncFileDeviceSelect();
    if (deviceChanged || networkChanged) updateFileChannelUi();
  } catch (err) {
    if (err.status === 401) {
      handleUnauthorized();
    }
  } finally {
    state.liveRefreshInFlight = false;
    const pendingDomains = Object.keys(state.liveDirty).filter((domain) => state.liveDirty[domain]);
    if (pendingDomains.length && !(typeof document !== "undefined" && document.hidden)) {
      scheduleLiveRefresh(150, pendingDomains);
    }
  }
}

async function refreshAll({ confirmDiscard = false } = {}) {
  if (!api.token) {
    openTokenModal({ allowCancel: false });
    return;
  }
  if (confirmDiscard && state.networkDirty) {
    const ok = await openConfirmModal({
      title: "放弃未保存的更改？",
      message: "组网与映射存在未保存的更改，刷新将丢弃这些更改。是否继续？",
      confirmText: "放弃并刷新",
      cancelText: "取消",
      danger: true,
    });
    if (!ok) return;
  }

  state.unauthorizedHandled = false;
  beginBusy();
  try {
    const [devRes, netRes, linkRes, _probeRes, manifestRes, updatesRes] = await Promise.allSettled([
      api.getDevices(),
      api.getNetwork(),
      api.getLinks(),
      probeLocalAgentStatus(),
      api.getReleaseManifest().catch(() => null),
      api.getUpdateJobs().catch(() => null),
    ]);

    if (manifestRes?.status === "fulfilled" && manifestRes.value?.manifest) {
      state.releaseManifest = manifestRes.value.manifest;
    } else if (manifestRes?.status === "fulfilled" && manifestRes.value?.targets) {
      state.releaseManifest = manifestRes.value;
    }
    if (updatesRes?.status === "fulfilled" && Array.isArray(updatesRes.value?.updates)) {
      syncUpdateJobsList(updatesRes.value.updates);
    }

    const got401 = [devRes, netRes, linkRes].some(
      (r) => r.status === "rejected" && r.reason?.status === 401,
    );
    if (got401) {
      handleUnauthorized();
      return;
    }

    if (devRes.status === "fulfilled") {
      const rawDevices = Array.isArray(devRes.value)
        ? devRes.value
        : Array.isArray(devRes.value?.devices)
          ? devRes.value.devices
          : [];
      state.devices = annotateSelfDevices(rawDevices);
    }
    if (netRes.status === "fulfilled") {
      const cfg = unwrapNetworkResponse(netRes.value);
      if (cfg) {
        state.network = buildNetworkPayload(cfg);
        state.savedAllowFileProxy = Boolean(state.network.allow_file_proxy);
        state.networkDirty = false;
      }
    }
    if (linkRes.status === "fulfilled") {
      state.links = Array.isArray(linkRes.value)
        ? linkRes.value
        : Array.isArray(linkRes.value?.links)
          ? linkRes.value.links
          : [];
    }

    const anyOk = devRes.status === "fulfilled" || netRes.status === "fulfilled" || linkRes.status === "fulfilled";
    if (anyOk) {
      updateTopbarConnStatus();
    } else if (!state.unauthorizedHandled) {
      setConnStatus("控制中心不可达", "is-warn");
    }

    renderHome();
    renderNetwork();
    syncFileDeviceSelect();
    updateFileChannelUi();
  } catch (err) {
    if (err.status === 401) {
      handleUnauthorized();
    } else {
      setConnStatus("不可达", "is-danger");
      toast(humanizeError(err, "加载状态失败"), "error");
    }
  } finally {
    endBusy();
  }
}

async function refreshDevices() {
  try {
    const res = await api.getDevices();
    const rawDevices = Array.isArray(res) ? res : Array.isArray(res?.devices) ? res.devices : [];
    state.devices = annotateSelfDevices(rawDevices);
    renderHome();
    syncFileDeviceSelect();
  } catch (err) {
    if (err.status !== 401) toast(humanizeError(err, "刷新设备失败"), "error");
  }
}

async function refreshLinks() {
  try {
    const res = await api.getLinks();
    state.links = Array.isArray(res) ? res : Array.isArray(res?.links) ? res.links : [];
    updateTopbarConnStatus();
    renderHome();
    renderLinksTable($("networkLinksBody"));
  } catch (err) {
    if (err.status !== 401) toast(humanizeError(err, "刷新链路失败"), "error");
  }
}

async function refreshNetwork() {
  try {
    const res = await api.getNetwork();
    if (state.networkDirty) return;
    const cfg = unwrapNetworkResponse(res);
    if (!cfg) return;
    state.network = buildNetworkPayload(cfg);
    state.savedAllowFileProxy = Boolean(state.network.allow_file_proxy);
    renderHome();
    renderNetwork();
    updateFileChannelUi();
  } catch (err) {
    if (err.status !== 401) toast(humanizeError(err, "刷新组网失败"), "error");
  }
}

async function pruneOfflineDevices(triggerBtn = null) {
  const offline = state.devices.filter((d) => !d.online);
  if (!offline.length) {
    toast("当前没有离线设备可清除", "warn");
    return;
  }
  const offlineIds = offline.map((d) => d.device_id);
  const labels = offline.map((d) => d.name || d.device_id);
  const preview = `${labels.slice(0, 3).join("、")}${labels.length > 3 ? ` 等 ${labels.length} 台` : ""}`;
  const confirmed = await openConfirmModal({
    title: "清除离线设备",
    message: `确定清除 ${offline.length} 台离线设备吗？（${preview}）此操作不可撤销。`,
    confirmText: "确认清除",
    cancelText: "取消",
    danger: true,
  });
  if (!confirmed) return;

  await withButtonLoading(triggerBtn, "清除中…", async () => {
    try {
      const res = await api.pruneOfflineDevices(offlineIds);
      const deleted = Array.isArray(res?.deleted) ? res.deleted : [];
      const parsedCount = Number(res?.deleted_count);
      const deletedCount = Number.isFinite(parsedCount) ? Math.max(0, parsedCount) : deleted.length;
      const selectedBefore = state.selectedDeviceId;
      const selectedWasOffline = offlineIds.includes(selectedBefore);
      if (selectedWasOffline && (deleted.includes(selectedBefore) || deletedCount >= offline.length)) {
        state.selectedDeviceId = "";
      }
      toast(
        deletedCount > 0 ? `已清除 ${deletedCount} 台离线设备` : "未清除任何设备",
        deletedCount > 0 ? "success" : "warn",
      );
      await Promise.all([refreshDevices(), refreshLinks(), refreshNetwork()]);
    } catch (err) {
      if (err.status !== 401) toast(humanizeError(err, "清除离线设备失败"), "error");
    }
  });
}

async function reconnectDevices(deviceIds, triggerBtn = null) {
  const uniqueIds = Array.from(new Set((Array.isArray(deviceIds) ? deviceIds : [deviceIds]).filter(Boolean)));
  if (!uniqueIds.length) {
    toast("当前没有可重新探测的在线设备", "warn");
    return;
  }
  const busyText = triggerBtn && !triggerBtn.classList.contains("ghost-icon-btn") ? "探测中…" : "";
  await withButtonLoading(triggerBtn, busyText, async () => {
    const results = await Promise.allSettled(uniqueIds.map((id) => api.triggerReconnect(id)));
    const got401 = results.some((r) => r.status === "rejected" && r.reason?.status === 401);
    if (got401) {
      handleUnauthorized();
      return;
    }
    const okCount = results.filter((r) => r.status === "fulfilled").length;
    if (okCount > 0) {
      toast(
        uniqueIds.length === 1
          ? `已触发「${deviceLabel(uniqueIds[0])}」重新探测 / 重连`
          : `已向 ${okCount} 台设备下发重新探测 / 重连指令`,
      );
      scheduleLiveRefresh(350);
    } else {
      const firstErr = results.find((r) => r.status === "rejected")?.reason;
      toast(humanizeError(firstErr, "重新探测失败"), "error");
    }
  });
}

// ---- Wave 29: Real-time OTA Update State & Actions ----
function syncUpdateJobsList(jobs) {
  if (!Array.isArray(jobs)) return;
  for (const job of jobs) {
    if (!job || !job.device_id) continue;
    const prev = state.updateJobs[job.device_id];
    if (!prev || Number(job.updated_at_unix || 0) >= Number(prev.updated_at_unix || 0)) {
      state.updateJobs[job.device_id] = job;
      if (String(job.stage || "").toLowerCase() === "restarting") {
        state.updateReconnectGraceUntil[job.device_id] = Date.now() + 90_000;
      } else if (String(job.stage || "").toLowerCase() === "completed") {
        delete state.updateReconnectGraceUntil[job.device_id];
      }
    }
  }
}

function latestUpdateJobForDevice(deviceId) {
  return state.updateJobs[deviceId] || null;
}

function isInUpdateReconnectGrace(deviceId) {
  const until = state.updateReconnectGraceUntil[deviceId] || 0;
  return until > Date.now();
}

function handleIncomingUpdateJob(job) {
  if (!job || !job.device_id) return;
  const prev = state.updateJobs[job.device_id];
  const prevStage = String(prev?.stage || "").toLowerCase();
  const nextStage = String(job.stage || "").toLowerCase();
  state.updateJobs[job.device_id] = job;

  if (nextStage === "restarting") {
    state.updateReconnectGraceUntil[job.device_id] = Date.now() + 90_000;
  } else if (nextStage === "completed") {
    delete state.updateReconnectGraceUntil[job.device_id];
    if (prevStage !== "completed") {
      toast(`${deviceLabel(job.device_id)} 已实时更新至 v${String(job.target_version || "").replace(/^v/i, "")}`);
    }
    scheduleLiveRefresh(250, ["devices", "links"]);
  } else if (nextStage === "failed") {
    delete state.updateReconnectGraceUntil[job.device_id];
    if (prevStage !== "failed") {
      toast(`${deviceLabel(job.device_id)} 更新失败：${job.error || job.message || "未知错误"}`, "error");
    }
  }
  renderHome();
}

async function triggerUpdateForDevice(dev, { force = false, buttonEl = null } = {}) {
  if (!dev) return;
  const info = evaluateDeviceUpdate(dev, state.releaseManifest);
  if (info.isAndroid && info.downloadUrl) {
    // Open direct APK download for Android while also optionally notifying the device.
    const rawUrl = String(info.downloadUrl).trim();
    const url = isSafeHttpUrl(rawUrl)
      ? rawUrl
      : rawUrl.startsWith("/") && !rawUrl.startsWith("//")
        ? `${api.baseUrl}${rawUrl}`
        : "";
    if (!url) {
      toast("更新下载地址无效或不安全，已取消打开", "warn");
      return;
    }
    window.open(url, "_blank", "noopener,noreferrer");
    toast(`已打开 Android 新版 APK 下载（v${info.targetVersion || "最新"}）`);
    return;
  }
  if (!dev.online) {
    toast("设备离线，无法推送实时更新", "warn");
    return;
  }
  const run = async () => {
    try {
      const res = await api.triggerDeviceUpdate(dev.device_id, { force });
      if (res?.job) {
        handleIncomingUpdateJob(res.job);
      }
      toast(`已向「${dev.name || dev.device_id}」推送实时更新指令`);
    } catch (err) {
      if (err.status !== 401) {
        toast(humanizeError(err, "推送更新失败"), "error");
      }
    }
  };
  if (buttonEl) {
    await withButtonLoading(buttonEl, "推送中…", run);
  } else {
    await run();
  }
}

async function triggerUpdateAllOnlineDevices(buttonEl = null) {
  const run = async () => {
    try {
      const res = await api.triggerAllDevicesUpdate({ force: false });
      const jobsList = Array.isArray(res?.queued)
        ? res.queued
        : Array.isArray(res?.jobs)
          ? res.jobs
          : null;
      if (jobsList) {
        syncUpdateJobsList(jobsList);
      }
      const rawCount = res?.queued_count ?? res?.triggered_count;
      const parsedCount = Number(rawCount);
      const triggered = Number.isFinite(parsedCount)
        ? Math.max(0, parsedCount)
        : jobsList
          ? jobsList.length
          : 0;
      const skipped = Array.isArray(res?.skipped) ? res.skipped.length : 0;
      if (triggered > 0) {
        toast(`已向 ${triggered} 台在线设备推送实时更新${skipped ? `（跳过 ${skipped} 台）` : ""}`);
      } else {
        toast("所有在线设备均已是最新版本");
      }
      renderHome();
    } catch (err) {
      if (err.status !== 401) {
        toast(humanizeError(err, "批量推送更新失败"), "error");
      }
    }
  };
  if (buttonEl) {
    await withButtonLoading(buttonEl, "推送中…", run);
  } else {
    await run();
  }
}

// ---- Render: Unified Multi-Host Stage (#home) ----
function renderDeviceRail(selectedDev, sunshineTargetId) {
  const railEl = $("deviceRailList");
  if (!state.devices.length) {
    setHtmlPreservingFocus(railEl, `<div class="rail-empty">暂无已注册设备<br />点击右上角 + 接入节点</div>`);
    return;
  }

  const sortByName = (a, b) => String(a.name || a.device_id).localeCompare(String(b.name || b.device_id));
  const onlineList = state.devices.filter((d) => d.online).sort(sortByName);
  const offlineList = state.devices.filter((d) => !d.online).sort(sortByName);

  const renderItem = (dev) => {
    const isActive = selectedDev && dev.device_id === selectedDev.device_id;
    const isSunshine = sunshineTargetId && dev.device_id === sunshineTargetId;
    const nat = formatNatBadge(dev.nat_type, dev.online);
    const hasSelf = Boolean(state.selfDeviceId);
    const isSelfDev = hasSelf && dev.device_id === state.selfDeviceId;
    const updJob = latestUpdateJobForDevice(dev.device_id);
    const updFmt = updJob ? formatUpdateStage(updJob) : null;
    const updEval = evaluateDeviceUpdate(dev, state.releaseManifest);
    const inUpdateGrace = !dev.online && (updFmt?.active || isInUpdateReconnectGrace(dev.device_id));

    let dotCls = "offline";
    let subHtml = "";
    let extraMetaHtml = "";

    if (inUpdateGrace) {
      dotCls = "warn";
      subHtml = `<span>更新重启重连中…</span>`;
    } else if (!dev.online) {
      dotCls = "offline";
      subHtml = `<span>离线</span><span>·</span><span class="tabular">${escapeHtml(formatRelativeTime(dev.last_seen_unix))}</span>`;
    } else if (isSelfDev) {
      dotCls = "";
      subHtml = `<span>本机</span><span>·</span><span>就绪</span>`;
    } else if (hasSelf) {
      const selfLink = deviceSelfLink(dev.device_id);
      const otherLinks = deviceOtherLinks(dev.device_id);
      const otherConnectedCount = countConnectedOtherPeers(otherLinks, dev.device_id);
      const selfPhase = selfLink ? formatLinkPhase(selfLink) : null;

      if (selfLink && selfPhase && selfPhase.connected) {
        dotCls = selfPhase.tone === "online" ? "" : "ipv4";
        subHtml = `<span>直连 · ${escapeHtml(selfPhase.label)} ·</span><span class="device-rtt tabular">${escapeHtml(formatRtt(selfLink.rtt_ms))}</span>`;
      } else if (selfLink && selfPhase && selfPhase.isActive) {
        dotCls = "warn";
        subHtml = `<span>${escapeHtml(selfPhase.label)} (第 ${formatAttemptText(selfLink)} 次)…</span>`;
      } else if (selfLink && selfPhase && selfPhase.isFailed) {
        dotCls = "danger";
        subHtml = `<span>${escapeHtml(selfPhase.label)}</span>`;
        if (otherConnectedCount > 0) {
          extraMetaHtml = `<span class="device-other-meta">已与其他 ${otherConnectedCount} 台互联</span>`;
        }
      } else {
        dotCls = "offline";
        subHtml = `<span>本机未直连</span>`;
        if (otherConnectedCount > 0) {
          extraMetaHtml = `<span class="device-other-meta">已与其他 ${otherConnectedCount} 台互联</span>`;
        }
      }
    } else {
      // Agentless browser: explicitly label which peer pair each link belongs to.
      const otherLinks = deviceOtherLinks(dev.device_id);
      const primary = otherLinks[0] || null;
      const phase = primary ? formatLinkPhase(primary) : null;
      const peerId = primary ? peerDeviceIdForLink(primary, dev.device_id) : "";
      const peerName = peerId ? deviceLabel(peerId) : "未知对端";
      if (primary && phase && phase.connected) {
        dotCls = phase.tone === "online" ? "" : "ipv4";
        subHtml = `<span>↔ ${escapeHtml(peerName)} · ${escapeHtml(phase.label)} ·</span><span class="device-rtt tabular">${escapeHtml(formatRtt(primary.rtt_ms))}</span>`;
      } else if (primary && phase && phase.isActive) {
        dotCls = "warn";
        subHtml = `<span>↔ ${escapeHtml(peerName)} · ${escapeHtml(phase.label)} (第 ${formatAttemptText(primary)} 次)…</span>`;
      } else if (primary && phase && phase.isFailed) {
        dotCls = "danger";
        subHtml = `<span>↔ ${escapeHtml(peerName)} · ${escapeHtml(phase.label)}</span>`;
      } else {
        dotCls = "offline";
        subHtml = `<span>${escapeHtml(dev.os || "在线")}</span><span>·</span><span>待直连</span>`;
      }
    }

    const rightBadgeHtml = updFmt?.active
      ? `<span class="update-pill is-${escapeHtml(updFmt.tone)}">${escapeHtml(updFmt.label)}</span>`
      : updEval.hasUpdate && dev.online
        ? `<span class="update-pill">可更新</span>`
        : isSunshine
          ? `<span class="sunshine-chip">串流</span>`
          : `<span class="nat-pill is-${escapeHtml(nat.tone)}">${escapeHtml(nat.label)}</span>`;

    return `
      <button type="button" class="device-item ${isActive ? "active" : ""} ${dev.online || inUpdateGrace ? "" : "offline"}" data-select-device="${escapeHtml(dev.device_id)}">
        <span class="device-icon-wrap">${osIconSvg(dev.os)}</span>
        <span class="device-body">
          <span class="device-row-top">
            <span class="device-name">${escapeHtml(dev.name || dev.device_id)}</span>
            ${rightBadgeHtml}
          </span>
          <span class="device-sub">
            <span class="mini-dot ${dotCls}"></span>
            ${subHtml}
          </span>
          ${extraMetaHtml}
        </span>
      </button>
    `;
  };

  let html = "";
  if (onlineList.length) {
    html += `<div class="rail-group-label"><span>在线</span><span class="tabular">${onlineList.length}</span></div>`;
    html += `<div class="rail-list">${onlineList.map(renderItem).join("")}</div>`;
  }
  if (offlineList.length) {
    html += `<div class="rail-group-label rail-group-label--offline" style="margin-top:8px;"><span class="rail-group-caption"><span>离线</span><span class="tabular">${offlineList.length}</span></span><button type="button" class="rail-prune-btn" data-prune-offline title="清除全部离线设备">清除离线</button></div>`;
    html += `<div class="rail-list">${offlineList.map(renderItem).join("")}</div>`;
  }
  setHtmlPreservingFocus(railEl, html);

  const updateAllBtn = $("btnUpdateAllOnline");
  if (updateAllBtn) {
    const updatableCount = state.devices.filter((d) => {
      const ev = evaluateDeviceUpdate(d, state.releaseManifest);
      return ev.hasUpdate && ev.canAutoUpdate;
    }).length;
    updateAllBtn.hidden = updatableCount === 0;
    if (updatableCount > 0) {
      updateAllBtn.textContent = `一键更新 (${updatableCount})`;
    }
  }

  const selfDev = state.devices.find((d) => Boolean(d.is_self));
  const footer = $("railSelfFooter");
  const proxyOn = Boolean(state.network?.allow_file_proxy || state.savedAllowFileProxy);
  const proxySuffix = proxyOn ? "应急文件代理除外" : "仅直连";
  if (selfDev) {
    const shortId = selfDev.device_id.length > 18
      ? `${selfDev.device_id.slice(0, 10)}…${selfDev.device_id.slice(-4)}`
      : selfDev.device_id;
    const selfNat = formatNatBadge(selfDev.nat_type, selfDev.online);
    setHtmlPreservingFocus(footer, `
      <div class="rail-footer-head">
        <span>本机节点</span>
        <span class="rail-footer-tag">${selfDev.online ? "打洞就绪" : "本机"}</span>
      </div>
      <div class="rail-footer-meta"><span class="nat-pill is-${escapeHtml(selfNat.tone)}">${escapeHtml(selfNat.label)}</span> · ${escapeHtml(proxySuffix)}</div>
      <div class="rail-footer-id" title="${escapeHtml(selfDev.device_id)}">
        <span>${escapeHtml(shortId)}</span>
      </div>
    `);
  } else {
    setHtmlPreservingFocus(footer, `
      <div class="rail-footer-head">
        <span>${escapeHtml(formatRelayPolicyLabel(proxyOn))}</span>
        <span class="rail-footer-tag">${escapeHtml(proxySuffix)}</span>
      </div>
      <div class="rail-footer-meta">${proxyOn ? "端到端加密 · 隧道流量不经过控制中心；应急文件代理仅转发文件字节" : "端到端加密 · 流量不经过控制中心"}</div>
    `);
  }
}

function renderHostStage(dev, sunshineTargetId) {
  const detailsBtn = $("btnToggleHostDetails");
  const removeBtn = $("btnRemoveSelectedHost");
  const reconnectBtn = $("btnReconnectHost");
  const updateBtn = $("btnUpdateHost");
  const updateBtnLabel = $("btnUpdateHostLabel");
  const updateBanner = $("hostUpdateBanner");
  const natBadgeEl = $("stageHostNatBadge");
  const detailsCard = $("hostDetailsCard");
  const primaryBtn = $("btnHeroPrimary");
  const primaryLabel = $("heroPrimaryLabel");
  const secondaryLabel = $("heroSecondaryLabel");
  const primaryLoading = Boolean(primaryBtn && primaryBtn.dataset.loading === "1");

  if (!dev) {
    $("stageHostTitle").textContent = "未选择设备";
    $("stageHostSpec").textContent = "接入节点后即可管理串流、文件与电源";
    natBadgeEl.hidden = true;
    reconnectBtn.hidden = true;
    if (updateBtn) updateBtn.hidden = true;
    if (updateBanner) updateBanner.hidden = true;
    detailsBtn.hidden = true;
    removeBtn.hidden = true;
    detailsCard.hidden = true;

    $("heroLiveDot").className = "hero-live-dot is-offline";
    $("heroLiveText").textContent = "等待设备";
    $("heroStreamTag").textContent = "P2P 直连";
    if (primaryBtn && !primaryLoading) primaryBtn.disabled = false;
    if (primaryLabel) primaryLabel.textContent = "绑定第一台设备";
    if (secondaryLabel) secondaryLabel.textContent = "前往安装配对";

    $("toolFiles").disabled = true;
    $("toolReboot").disabled = true;
    $("toolShutdown").disabled = true;

    $("metricRtt").innerHTML = "—";
    $("metricRttDot").className = "metric-dot idle";
    $("metricLoss").innerHTML = "—";
    $("metricFec").innerHTML = "—";
    $("metricPath").innerHTML = "—";
    return;
  }

  const hasSelf = Boolean(state.selfDeviceId);
  const isSelfDev = hasSelf && dev.device_id === state.selfDeviceId;
  const selfLink = hasSelf && !isSelfDev ? deviceSelfLink(dev.device_id) : null;
  const otherLinks = deviceOtherLinks(dev.device_id);
  const otherConnectedCount = countConnectedOtherPeers(otherLinks, dev.device_id);
  const displayLink = hasSelf ? selfLink : otherLinks[0] || null;
  const phase = displayLink ? formatLinkPhase(displayLink) : null;
  const displayPeerName = !hasSelf && displayLink
    ? deviceLabel(peerDeviceIdForLink(displayLink, dev.device_id))
    : "";
  const nat = formatNatBadge(dev.nat_type, dev.online);
  const isSunshineActive = sunshineTargetId && dev.device_id === sunshineTargetId;
  const updJob = latestUpdateJobForDevice(dev.device_id);
  const updFmt = updJob ? formatUpdateStage(updJob) : null;
  const updEval = evaluateDeviceUpdate(dev, state.releaseManifest);
  const verLabel = dev.version ? `v${String(dev.version).replace(/^v/i, "")}` : null;
  const specParts = [
    String(dev.os || "").toUpperCase(),
    dev.arch || null,
    verLabel,
    dev.virtual_ip || null,
    isSelfDev ? "本机" : null,
    hasSelf && !isSelfDev && (!selfLink || !phase?.connected) && otherConnectedCount > 0
      ? `已与其他 ${otherConnectedCount} 台互联`
      : null,
  ].filter(Boolean);

  $("stageHostTitle").textContent = dev.name || dev.device_id;
  natBadgeEl.className = `nat-pill is-${nat.tone}`;
  natBadgeEl.textContent = nat.label;
  natBadgeEl.title = nat.raw ? `原始 NAT: ${nat.raw}` : "";
  natBadgeEl.hidden = false;
  $("stageHostSpec").textContent = specParts.join(" · ") || dev.device_id;
  reconnectBtn.hidden = !dev.online;
  detailsBtn.hidden = false;
  removeBtn.hidden = false;

  if (updateBtn && updateBtnLabel) {
    const showBtn = updEval.hasTarget && (dev.online || updEval.isAndroid);
    updateBtn.hidden = !showBtn;
    if (showBtn) {
      updateBtn.disabled = Boolean(updFmt?.active);
      if (updFmt?.active) {
        updateBtnLabel.textContent = updFmt.label;
      } else if (updEval.isAndroid) {
        updateBtnLabel.textContent = updEval.hasUpdate
          ? `下载 APK v${updEval.targetVersion}`
          : "下载最新 APK";
      } else if (updEval.hasUpdate) {
        updateBtnLabel.textContent = `立即更新 v${updEval.targetVersion}`;
      } else {
        updateBtnLabel.textContent = `重推更新 v${updEval.targetVersion}`;
      }
    }
  }

  if (updateBanner) {
    if (updJob && (updFmt.active || (updFmt.terminal && Date.now() / 1000 - Number(updJob.updated_at_unix || 0) < 120))) {
      updateBanner.hidden = false;
      updateBanner.className = `host-update-banner is-${updFmt.tone}`;
      const sizeMeta =
        updJob.downloaded_bytes && updJob.total_bytes
          ? `${formatBytes(updJob.downloaded_bytes)} / ${formatBytes(updJob.total_bytes)}`
          : updJob.target_version
            ? `目标版本 v${String(updJob.target_version).replace(/^v/i, "")}`
            : "";
      updateBanner.innerHTML = `
        <div class="host-update-banner-row">
          <strong>${escapeHtml(updFmt.label)}</strong>
          <span class="muted mono tabular">${escapeHtml(sizeMeta)}</span>
        </div>
        <div class="update-progress-track"><div class="update-progress-fill" style="width:${updFmt.pct}%"></div></div>
        <div class="host-update-banner-row">
          <span class="muted">${escapeHtml(updFmt.detail)}</span>
          ${updJob.stage === "failed" ? `<button type="button" class="btn btn-sm" data-retry-update="${escapeHtml(dev.device_id)}">重试更新</button>` : ""}
        </div>
      `;
    } else {
      updateBanner.hidden = true;
    }
  }

  // Hero status pill & tag
  if (!dev.online) {
    $("heroLiveDot").className = "hero-live-dot is-offline";
    $("heroLiveText").textContent = `离线 · 上次在线 ${formatRelativeTime(dev.last_seen_unix)}`;
  } else if (isSelfDev) {
    $("heroLiveDot").className = "hero-live-dot";
    $("heroLiveText").textContent = "在线 · 本机节点";
  } else if (hasSelf) {
    if (displayLink && phase) {
      const dotCls = phase.tone === "online"
        ? "hero-live-dot"
        : phase.tone === "info"
          ? "hero-live-dot is-ipv4"
          : phase.tone === "warn"
            ? "hero-live-dot is-warn"
            : phase.tone === "danger"
              ? "hero-live-dot is-danger"
              : "hero-live-dot is-offline";
      $("heroLiveDot").className = dotCls;
      if (phase.connected) {
        $("heroLiveText").textContent = `直连 · ${phase.label} · ${formatRtt(displayLink.rtt_ms)}`;
      } else if (phase.isActive) {
        $("heroLiveText").textContent = `${phase.label} (第 ${formatAttemptText(displayLink)} 次)…`;
      } else {
        $("heroLiveText").textContent = `本机未直连 · ${phase.label}`;
      }
    } else {
      $("heroLiveDot").className = "hero-live-dot is-offline";
      $("heroLiveText").textContent = otherConnectedCount > 0
        ? `本机未直连 · 已与其他 ${otherConnectedCount} 台互联`
        : "本机未直连";
    }
  } else if (displayLink && phase) {
    const dotCls = phase.tone === "online"
      ? "hero-live-dot"
      : phase.tone === "info"
        ? "hero-live-dot is-ipv4"
        : phase.tone === "warn"
          ? "hero-live-dot is-warn"
          : phase.tone === "danger"
            ? "hero-live-dot is-danger"
            : "hero-live-dot is-offline";
    $("heroLiveDot").className = dotCls;
    if (phase.connected) {
      $("heroLiveText").textContent = `↔ ${displayPeerName} · ${phase.label} · ${formatRtt(displayLink.rtt_ms)}`;
    } else if (phase.isActive) {
      $("heroLiveText").textContent = `↔ ${displayPeerName} · ${phase.label} (第 ${formatAttemptText(displayLink)} 次)…`;
    } else {
      $("heroLiveText").textContent = `↔ ${displayPeerName} · ${phase.label}`;
    }
  } else {
    $("heroLiveDot").className = "hero-live-dot is-offline";
    $("heroLiveText").textContent = "在线 · 等待直连";
  }

  let heroRightInfo = "就绪";
  if (isSelfDev) {
    heroRightInfo = "本机";
  } else if (displayLink && phase) {
    if (phase.connected) {
      heroRightInfo = hasSelf
        ? formatRtt(displayLink.rtt_ms)
        : `↔ ${displayPeerName} · ${formatRtt(displayLink.rtt_ms)}`;
    } else if (phase.isActive) {
      heroRightInfo = `${phase.label} (第 ${formatAttemptText(displayLink)} 次)…`;
    } else {
      heroRightInfo = hasSelf ? "本机未直连" : phase.label;
    }
  } else if (hasSelf && dev.online) {
    heroRightInfo = "本机未直连";
  }
  $("heroStreamTag").textContent = isSunshineActive
    ? "当前串流主机 · Sunshine"
    : `${dev.os || "P2P"} · ${heroRightInfo}`;

  // Hero primary CTA: switch Sunshine mapping target OR launch Moonlight info
  if (primaryBtn && !primaryLoading) primaryBtn.disabled = false;
  if (isSunshineActive) {
    if (primaryLabel) primaryLabel.textContent = "串流到此电脑";
  } else {
    if (primaryLabel) primaryLabel.textContent = "设为当前串流主机";
  }
  if (secondaryLabel) secondaryLabel.textContent = dev.online || dev.is_self ? "浏览文件" : "查看端口映射";

  // Quick tools state
  $("toolFiles").disabled = !(dev.online || dev.is_self);
  const canPower = deviceSupportsPower(dev);
  $("toolReboot").disabled = !canPower;
  $("toolReboot").title = canPower ? "远程重启" : "设备未声明电源控制能力";
  $("toolShutdown").disabled = !canPower;
  $("toolShutdown").title = canPower ? "远程关机" : "设备未声明电源控制能力";

  // Telemetry strip (single datum per slot; NEVER show another pair's or stale RTT)
  if (displayLink && phase) {
    if (phase.connected) {
      const rttNum = Number(displayLink.rtt_ms);
      if (Number.isFinite(rttNum) && rttNum >= 0) {
        $("metricRtt").innerHTML = rttNum === 0
          ? `<span>&lt;0.1</span><span class="metric-unit">ms</span>`
          : `<span>${escapeHtml(rttNum.toFixed(rttNum < 10 ? 1 : 0))}</span><span class="metric-unit">ms</span>`;
        $("metricRttDot").className = "metric-dot";
      } else {
        $("metricRtt").innerHTML = "—";
        $("metricRttDot").className = "metric-dot idle";
      }
      const lossVal = Number.isFinite(Number(displayLink.loss_pct)) ? Number(displayLink.loss_pct).toFixed(2) : "0.00";
      $("metricLoss").innerHTML = `<span>${escapeHtml(lossVal)}</span><span class="metric-unit">%</span>`;
      $("metricFec").innerHTML = `<span>${escapeHtml(String(displayLink.udp_fec_recovered ?? 0))}</span><span class="metric-unit">包</span>`;
    } else {
      $("metricRtt").innerHTML = "—";
      $("metricRttDot").className = phase.isFailed
        ? "metric-dot danger"
        : phase.isActive
          ? "metric-dot warn"
          : "metric-dot idle";
      $("metricLoss").innerHTML = "—";
      $("metricFec").innerHTML = "—";
    }
    const pathColor = phase.tone === "online"
      ? "var(--live-ink)"
      : phase.tone === "info"
        ? "var(--accent)"
        : phase.tone === "warn"
          ? "var(--warn)"
          : phase.tone === "danger"
            ? "var(--danger)"
            : "var(--ink-secondary)";
    const pathText = hasSelf
      ? (phase.connected ? phase.label : phase.isActive ? `${phase.label} (第 ${formatAttemptText(displayLink)} 次)` : `本机未直连`)
      : `↔ ${displayPeerName} · ${phase.label}`;
    $("metricPath").innerHTML = `<span style="color:${pathColor};">${escapeHtml(pathText)}</span>`;
  } else {
    $("metricRtt").innerHTML = "—";
    $("metricRttDot").className = "metric-dot idle";
    $("metricLoss").innerHTML = "—";
    $("metricFec").innerHTML = "—";
    $("metricPath").textContent = !dev.online ? "离线" : isSelfDev ? "本机" : hasSelf ? "本机未直连" : "待直连";
  }

  // Plain-language connection diagnostics card (Host Stage)
  renderHostConnDiag(dev, displayLink);

  // Collapsible details panel
  if (state.showHostDetails) {
    const v4 = Array.isArray(dev.ipv4_candidates) ? dev.ipv4_candidates.join(", ") : "";
    const v6 = Array.isArray(dev.ipv6_candidates) ? dev.ipv6_candidates.join(", ") : "";
    detailsCard.innerHTML = `
      <div class="detail-grid">
        <div class="detail-item">
          <span class="detail-label">设备 ID</span>
          <span class="detail-val mono">${escapeHtml(dev.device_id)}</span>
        </div>
        <div class="detail-item">
          <span class="detail-label">虚拟 IPv4 / NAT</span>
          <span class="detail-val">
            <span class="mono">${escapeHtml(dev.virtual_ip || "—")}</span>
            <span class="nat-pill is-${escapeHtml(nat.tone)}" style="margin-left:6px;">${escapeHtml(nat.label)}</span>
          </span>
        </div>
        <div class="detail-item">
          <span class="detail-label">IPv4 候选地址</span>
          <span class="detail-val mono">${escapeHtml(v4 || "—")}</span>
        </div>
        <div class="detail-item">
          <span class="detail-label">IPv6 候选地址</span>
          <span class="detail-val mono">${escapeHtml(v6 || "—")}</span>
        </div>
      </div>
    `;
    detailsCard.hidden = false;
  } else {
    detailsCard.hidden = true;
  }
}

function renderPlainConnectionDiagnosisCard(containerEl, diag) {
  if (!containerEl) return;
  if (!diag || !diag.visible) {
    containerEl.hidden = true;
    containerEl.innerHTML = "";
    return;
  }
  containerEl.hidden = false;
  containerEl.className = `conn-diag-card is-${diag.tone || "warn"}`;

  const secondaryActionHtml = diag.allowFileProxy
    ? diag.usingProxyNow
      ? `<span class="conn-diag-active-pill">当前已切换应急文件通道</span>`
      : `<button type="button" class="btn btn-sm btn-primary" data-diag-switch-proxy="${escapeHtml(diag.deviceId)}">切换应急文件通道</button>`
    : `<button type="button" class="btn btn-sm" data-goto-enable-proxy="1">开启应急文件通道</button>`;

  const html = `
    <div class="conn-diag-steps">
      <div class="conn-diag-step is-ok">
        <div class="conn-diag-step-title">${escapeHtml(diag.step1Title)}</div>
        <div class="conn-diag-step-desc">${escapeHtml(diag.step1Detail)}</div>
      </div>
      <div class="conn-diag-arrow" aria-hidden="true">→</div>
      <div class="conn-diag-step is-${escapeHtml(diag.tone || "warn")}">
        <div class="conn-diag-step-title">${escapeHtml(diag.step2Title)}</div>
        <div class="conn-diag-step-desc">${escapeHtml(diag.step2Detail)}</div>
      </div>
      <div class="conn-diag-arrow" aria-hidden="true">→</div>
      <div class="conn-diag-step is-action">
        <div class="conn-diag-step-title">${escapeHtml(diag.step3Title)}</div>
        <div class="conn-diag-step-desc">${escapeHtml(diag.step3Detail)}</div>
        <div class="conn-diag-actions">
          <button type="button" class="btn btn-sm" data-diag-reconnect="${escapeHtml(diag.deviceId)}">立即重连</button>
          ${secondaryActionHtml}
        </div>
      </div>
    </div>
  `;
  setHtmlPreservingFocus(containerEl, html);
}

function renderHostConnDiag(dev, displayLink) {
  const el = $("hostConnDiagCard");
  if (!el) return;
  const diag = buildPlainConnectionDiagnosis({
    device: dev,
    link: displayLink,
    selfDeviceId: state.selfDeviceId,
    localAgentReachable: state.localAgentReachable,
    allowFileProxy: relayProxyEnabled(),
    fileActiveChannel: activeFsChannel(),
  });
  renderPlainConnectionDiagnosisCard(el, diag);
}

function renderFilesConnDiag() {
  const el = $("filesConnDiagCard");
  if (!el) return;
  const dev = state.devices.find((d) => d.device_id === state.fileDeviceId) || null;
  if (!dev) {
    el.hidden = true;
    el.innerHTML = "";
    return;
  }
  const hasSelf = Boolean(state.selfDeviceId);
  const displayLink = hasSelf && dev.device_id !== state.selfDeviceId
    ? deviceSelfLink(dev.device_id)
    : deviceOtherLinks(dev.device_id)[0] || null;
  const diag = buildPlainConnectionDiagnosis({
    device: dev,
    link: displayLink,
    selfDeviceId: state.selfDeviceId,
    localAgentReachable: state.localAgentReachable,
    allowFileProxy: relayProxyEnabled(),
    fileActiveChannel: activeFsChannel(),
  });
  renderPlainConnectionDiagnosisCard(el, diag);
}

function renderHome() {
  const onlineCount = state.devices.filter((d) => d.online).length;
  const selectedDev = ensureSelectedDevice();
  const sunshineTargetId = activeSunshineTargetId();

  renderDeviceRail(selectedDev, sunshineTargetId);
  renderHostStage(selectedDev, sunshineTargetId);
  renderTransferQueues();

  const summaryBadge = $("homeSummaryBadge");
  if (summaryBadge) {
    summaryBadge.textContent = `${onlineCount} 在线 · ${state.links.length} 隧道`;
  }
  const diagSummary = $("homeDiagSummary");
  if (diagSummary) {
    const connectedLinks = state.links.filter((l) => formatLinkPhase(l).connected);
    const rtts = connectedLinks
      .map((l) => Number(l.rtt_ms))
      .filter((v) => Number.isFinite(v) && v >= 0);
    if (connectedLinks.length > 0) {
      const minRtt = rtts.length > 0 ? ` · 最低延迟 ${Math.round(Math.min(...rtts))} ms` : "";
      diagSummary.textContent = `${connectedLinks.length} 条直连正常${minRtt}`;
    } else if (onlineCount > 0) {
      diagSummary.textContent = `${onlineCount} 台设备在线 · 展开查看链路详情`;
    } else {
      diagSummary.textContent = "暂无活跃直连链路";
    }
  }
  renderLinksTable($("homeLinksBody"));
}

function renderLinksTable(tbody) {
  if (!tbody) return;
  if (!state.links.length) {
    setHtmlPreservingFocus(tbody, `<tr><td colspan="8" class="empty-state">暂无活跃直连链路</td></tr>`);
    return;
  }
  const html = state.links
    .map((link) => {
      const phase = formatLinkPhase(link);
      const pillCls = phaseTonePillClass(phase.tone);
      const phasePill = `<span class="pill ${pillCls}">${escapeHtml(phase.label)}</span>`;
      const pathBadge = phase.pathLabel === "—"
        ? `<span class="muted">—</span>`
        : `<span class="pill ${pillCls}">${escapeHtml(phase.pathLabel)}</span>`;
      // NEVER display stale ms when link is disconnected/failed/not connected.
      const rttText = phase.connected ? formatRtt(link.rtt_ms) : "—";
      const loss = Number.isFinite(Number(link.loss_pct)) ? `${Number(link.loss_pct).toFixed(2)}%` : "0.00%";
      const fecText = `${link.udp_fec_sent ?? 0} / ${link.udp_fec_recovered ?? 0}`;
      const attemptNum = Number(link.attempt_count);
      const attemptHtml = Number.isFinite(attemptNum) && attemptNum > 0
        ? `<span class="link-attempt-tag tabular">第 ${Math.trunc(attemptNum)} 次</span>`
        : "";
      const detailHtml = phase.detail
        ? `<div class="link-phase-detail">${escapeHtml(phase.detail)}</div>`
        : "";
      return `
        <tr>
          <td>
            <div><strong>${escapeHtml(deviceLabel(link.from_device_id))}</strong> → <strong>${escapeHtml(deviceLabel(link.to_device_id))}</strong>${attemptHtml}</div>
            ${detailHtml}
          </td>
          <td>${phasePill}</td>
          <td>${pathBadge}</td>
          <td class="mono tabular">${escapeHtml(rttText)}</td>
          <td class="mono tabular">${escapeHtml(loss)}</td>
          <td class="mono tabular">${escapeHtml(String(link.retransmits ?? 0))}</td>
          <td class="mono tabular">${escapeHtml(fecText)}</td>
          <td><button type="button" class="btn btn-sm" data-reconnect-device="${escapeHtml(link.from_device_id)}">重连</button></td>
        </tr>
      `;
    })
    .join("");
  setHtmlPreservingFocus(tbody, html);
}

// ---- Transfer Queue (Shared between #home and #files) ----
function trimTransferHistory() {
  if (state.transfers.length > MAX_TRANSFER_HISTORY) {
    const dropped = state.transfers.splice(MAX_TRANSFER_HISTORY);
    for (const item of dropped) {
      item.retryPayload = null;
      item.abortController = null;
    }
  }
  let retainedFailed = 0;
  for (const item of state.transfers) {
    if (item.status === "error" && item.retryPayload) {
      retainedFailed += 1;
      if (retainedFailed > MAX_RETAINED_FAILED_UPLOADS) {
        item.retryPayload = null;
      }
    }
  }
}

async function runSingleUpload(transfer, file, { deviceId, dirPath, channel }) {
  const abortController = new AbortController();
  const targetName = transfer.uploadName || transfer.name || file.name;
  transfer.name = targetName;
  transfer.status = "uploading";
  transfer.deviceId = deviceId;
  transfer.dirPath = dirPath;
  transfer.channel = channel;
  transfer.targetPath = joinRemotePath(dirPath, targetName);
  transfer.size = file.size || 0;
  transfer.loaded = 0;
  transfer.percent = 0;
  transfer.speedBytesPerSec = 0;
  transfer.shaVerified = null;
  transfer.error = "";
  transfer.abortController = abortController;
  transfer.retryPayload = null;
  renderTransferQueues();

  let lastRenderAt = 0;
  try {
    const onProgress = (progress) => {
      transfer.loaded = progress.loaded;
      transfer.size = progress.total || transfer.size;
      transfer.percent = progress.percent;
      transfer.speedBytesPerSec = progress.speedBytesPerSec;
      const now = Date.now();
      if (progress.percent >= 100 || now - lastRenderAt >= 80) {
        lastRenderAt = now;
        renderTransferQueues();
      }
    };
    const res = channel === "proxy"
      ? await api.proxyFsUploadWithProgress(deviceId, transfer.targetPath, file, onProgress, { signal: abortController.signal })
      : await api.uploadFileWithProgress(deviceId, transfer.targetPath, file, onProgress, { signal: abortController.signal });

    transfer.status = "done";
    transfer.percent = 100;
    transfer.size = Number(res?.size ?? res?.bytes_written ?? file.size) || transfer.size;
    transfer.loaded = transfer.size;
    transfer.shaVerified = typeof res?.sha256_verified === "boolean" ? res.sha256_verified : null;
    transfer.abortController = null;
    transfer.retryPayload = null;
    renderTransferQueues();

    const sizeText = formatBytes(transfer.size);
    const shaText = transfer.shaVerified === true
      ? "，SHA-256 已校验"
      : transfer.shaVerified === false
        ? "，SHA-256 校验未通过"
        : "";
    toast(
      `已上传：${targetName}（${sizeText}${shaText}）`,
      transfer.shaVerified === false ? "warn" : "success",
    );
    return { ok: true, aborted: false };
  } catch (err) {
    const aborted = err?.name === "AbortError";
    transfer.status = "error";
    transfer.abortController = null;
    transfer.retryPayload = { file, deviceId, dirPath, channel };
    transfer.error = aborted
      ? "已取消"
      : humanizeError(err, {
          fallback: "上传失败",
          context: channel === "proxy" ? "proxy-fs-upload" : "local-agent",
        });
    trimTransferHistory();
    renderTransferQueues();
    if (aborted) {
      toast(`已取消上传：${targetName}`, "warn");
    } else {
      toast(`上传失败：${transfer.error}`, "error");
    }
    return { ok: false, aborted };
  }
}

async function drainUploadQueue() {
  if (state.uploadRunning) return;
  state.uploadRunning = true;
  const refreshedDirs = new Map();
  try {
    while (state.uploadPendingQueue.length > 0) {
      const job = state.uploadPendingQueue.shift();
      if (!job || job.cancelled || job.transfer.status !== "queued") continue;
      const res = await runSingleUpload(job.transfer, job.file, {
        deviceId: job.deviceId,
        dirPath: job.dirPath,
        channel: job.channel,
      });
      if (res.ok) {
        refreshedDirs.set(`${job.deviceId}\0${job.dirPath}`, {
          deviceId: job.deviceId,
          dirPath: job.dirPath,
          channel: job.channel,
        });
      }
    }
  } finally {
    state.uploadRunning = false;
  }

  for (const target of refreshedDirs.values()) {
    if (state.fileDeviceId === target.deviceId && state.filePath === target.dirPath) {
      await loadFileList(target.deviceId, target.dirPath, ++state.fileRequestSeq, target.channel, { preserveView: true });
    }
  }
}

function enqueueFilesUpload(fileList, {
  deviceId = state.fileDeviceId,
  dirPath = state.filePath,
  channel = activeFsChannel(),
} = {}) {
  const files = Array.from(fileList || []).filter(Boolean);
  if (!files.length) return;
  if (!deviceId) {
    toast("请先选择目标设备", "warn");
    return;
  }
  if (!dirPath) {
    toast("当前无有效目录，请先加载设备根目录", "warn");
    return;
  }

  void (async () => {
    const plannedNames = new Set();
    if (deviceId === state.fileDeviceId && dirPath === state.filePath) {
      for (const entry of state.fileEntries) {
        if (entry?.name) plannedNames.add(entry.name);
      }
    }

    let queuedCount = 0;
    for (const file of files) {
      let uploadName = file.name;
      const lowerWanted = String(uploadName || "").toLowerCase();
      const collides = Array.from(plannedNames).some(
        (existing) => String(existing || "").toLowerCase() === lowerWanted,
      );
      if (collides) {
        const suggestedName = resolveUniqueFileName(plannedNames, uploadName);
        const decision = await openUploadConflictModal({
          fileName: uploadName,
          suggestedName,
        });
        if (decision === "cancel") {
          continue;
        }
        if (decision === "rename") {
          uploadName = suggestedName;
        }
      }

      plannedNames.add(uploadName);
      const targetPath = joinRemotePath(dirPath, uploadName);
      const transfer = {
        id: `tx-${++state.transferSeq}`,
        name: uploadName,
        uploadName,
        deviceId,
        dirPath,
        channel,
        targetPath,
        size: file.size || 0,
        loaded: 0,
        percent: 0,
        speedBytesPerSec: 0,
        status: "queued",
        shaVerified: null,
        error: "",
        abortController: null,
        retryPayload: { file, deviceId, dirPath, channel },
      };
      state.transfers.unshift(transfer);
      state.uploadPendingQueue.push({
        transfer,
        file,
        deviceId,
        dirPath,
        channel,
        cancelled: false,
      });
      queuedCount += 1;
    }

    if (!queuedCount) return;
    trimTransferHistory();
    renderTransferQueues();
    if (queuedCount > 1) {
      toast(`已将 ${queuedCount} 个文件加入上传队列`);
    }
    drainUploadQueue();
  })();
}

function retryTransferItem(transfer) {
  if (!transfer || transfer.status !== "error" || !transfer.retryPayload?.file) return;
  const { file, deviceId, dirPath, channel } = transfer.retryPayload;
  transfer.retryPayload = null;
  transfer.status = "queued";
  transfer.loaded = 0;
  transfer.percent = 0;
  transfer.speedBytesPerSec = 0;
  transfer.shaVerified = null;
  transfer.error = "";
  transfer.abortController = null;
  state.uploadPendingQueue.push({
    transfer,
    file,
    deviceId,
    dirPath,
    channel,
    cancelled: false,
  });
  renderTransferQueues();
  drainUploadQueue();
}

function renderTransferItemHtml(item) {
  const isUploading = item.status === "uploading";
  const isQueued = item.status === "queued";
  const isDone = item.status === "done";
  const isError = item.status === "error";
  const iconCls = isDone ? "done" : isError ? "error" : "";
  const iconSvg = isDone
    ? `<svg class="icon icon-sm" viewBox="0 0 24 24"><path d="M20 6L9 17l-5-5"/></svg>`
    : isError
      ? `<svg class="icon icon-sm" viewBox="0 0 24 24"><circle cx="12" cy="12" r="9"/><path d="M12 8v5M12 16h.01"/></svg>`
      : `<svg class="icon icon-sm" viewBox="0 0 24 24"><path d="M12 16V4m0 0l-4 4m4-4l4 4"/><path d="M4 17v2a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-2"/></svg>`;

  const subText = isUploading
    ? `${escapeHtml(formatBytes(item.loaded))} / ${escapeHtml(formatBytes(item.size))} · 上传至 ${escapeHtml(deviceLabel(item.deviceId))}`
    : isQueued
      ? `${escapeHtml(formatBytes(item.size))} · 等待上传至 ${escapeHtml(deviceLabel(item.deviceId))}`
      : isDone
        ? `${escapeHtml(formatBytes(item.size))} · ${escapeHtml(deviceLabel(item.deviceId))}`
        : `${escapeHtml(item.error || "传输失败")} · ${escapeHtml(deviceLabel(item.deviceId))}`;

  let rightHtml = "";
  if (isUploading) {
    rightHtml = `
      <span class="transfer-speed tabular">${escapeHtml(formatSpeed(item.speedBytesPerSec))}</span>
      <span class="transfer-pct tabular">${item.percent}%</span>
      <button type="button" class="btn btn-sm" data-transfer-cancel="${escapeHtml(item.id)}">取消</button>
    `;
  } else if (isQueued) {
    rightHtml = `
      <span class="queue-queued-status">排队中</span>
      <button type="button" class="btn btn-sm" data-transfer-cancel="${escapeHtml(item.id)}">取消</button>
    `;
  } else if (isDone) {
    const doneText = item.shaVerified === true
      ? "已完成 · SHA-256 已校验"
      : item.shaVerified === false
        ? "已完成 · 校验未通过"
        : "已完成";
    rightHtml = `
      <span class="${item.shaVerified === false ? "error-status" : "done-status"}">
        <svg class="icon icon-xs" viewBox="0 0 24 24"><path d="M20 6L9 17l-5-5"/></svg>
        <span>${doneText}</span>
      </span>
    `;
  } else {
    const retryBtn = item.retryPayload?.file
      ? `<button type="button" class="btn btn-sm" data-transfer-retry="${escapeHtml(item.id)}">重试</button>`
      : "";
    rightHtml = `
      <span class="error-status">失败</span>
      ${retryBtn}
      <button type="button" class="btn btn-sm queue-dismiss-btn" data-transfer-dismiss="${escapeHtml(item.id)}" title="移除记录" aria-label="移除记录">×</button>
    `;
  }

  const channelBadge = item.channel === "proxy"
    ? `<span class="channel-tag is-proxy">应急代理</span>`
    : item.channel === "direct"
      ? `<span class="channel-tag is-direct">直连</span>`
      : "";

  return `
    <div class="queue-item">
      <div class="queue-row">
        <div class="queue-file-info">
          <div class="file-icon-box ${iconCls}">${iconSvg}</div>
          <div class="file-meta">
            <div class="file-name-line">
              <span class="file-name" title="${escapeHtml(item.targetPath)}">${escapeHtml(item.name)}</span>
              ${channelBadge}
            </div>
            <span class="file-sub tabular">${subText}</span>
          </div>
        </div>
        <div class="queue-stats">${rightHtml}</div>
      </div>
      ${
        isUploading
          ? `<div class="progress-track" role="progressbar" aria-valuenow="${item.percent}" aria-valuemin="0" aria-valuemax="100"><div class="progress-fill" style="width:${item.percent}%;"></div></div>`
          : ""
      }
    </div>
  `;
}

function renderTransferQueues() {
  const activeCount = state.transfers.filter((t) => t.status === "uploading" || t.status === "queued").length;
  const countText = activeCount > 0 ? `${activeCount} 进行中` : state.transfers.length ? `${state.transfers.length} 条记录` : "空闲";
  const countCls = activeCount > 0 ? "count-pill tabular" : "count-pill idle tabular";

  const homeCount = $("homeTransferCount");
  const homeList = $("homeTransferQueue");
  if (homeCount && homeList) {
    homeCount.textContent = countText;
    homeCount.className = countCls;
    setHtmlPreservingFocus(homeList, state.transfers.length
      ? state.transfers.slice(0, 4).map(renderTransferItemHtml).join("")
      : `<div class="queue-empty">暂无进行中的文件传输 · 点击「文件传输」浏览远端目录或上传文件</div>`);
  }

  const filesCard = $("filesTransferCard");
  const filesCount = $("filesTransferCount");
  const filesList = $("filesTransferQueue");
  if (filesCard && filesCount && filesList) {
    filesCard.hidden = state.transfers.length === 0;
    filesCount.textContent = countText;
    filesCount.className = countCls;
    setHtmlPreservingFocus(filesList, state.transfers.map(renderTransferItemHtml).join(""));
  }
}

const PRESET_KINDS = {
  sunshine: {
    title: "确认应用 Sunshine 9 端口映射",
    build: (src, dst) => buildSunshinePreset(src, dst),
  },
  ssh: {
    title: "确认应用 SSH 端口映射",
    build: (src, dst) => [buildSshPreset(src, dst)],
  },
  rdp: {
    title: "确认应用 RDP 端口映射",
    build: (src, dst) => [buildRdpPreset(src, dst)],
  },
};

function suggestPresetPair() {
  const selected = ensureSelectedDevice();
  if (selected && !selected.is_self && state.devices.length >= 2) {
    const src = pickSourceForTarget(selected.device_id);
    if (src) return [src, selected.device_id];
  }
  const selfId = state.selfDeviceId || state.devices.find((d) => Boolean(d.is_self))?.device_id || "";
  if (selfId) {
    const target =
      state.devices.find((d) => d.device_id !== selfId && d.online) ||
      state.devices.find((d) => d.device_id !== selfId);
    if (target) return [selfId, target.device_id];
  }
  return defaultPeerPair();
}

function openPresetConfirm({ kind, targetId = "", replaceSunshine = false } = {}) {
  const meta = PRESET_KINDS[kind];
  if (!meta) return;
  if (state.devices.length < 2) {
    toast("至少需要 2 台设备才能创建预设映射规则，请先接入节点", "warn");
    return;
  }
  let srcId = "";
  let dstId = "";
  if (replaceSunshine) {
    dstId = targetId || ensureSelectedDevice()?.device_id || "";
    srcId = pickSourceForTarget(dstId);
  } else {
    [srcId, dstId] = suggestPresetPair();
  }
  if (!srcId || !dstId || srcId === dstId) {
    toast("至少需要 2 台不同设备才能创建预设映射规则，请先接入节点", "warn");
    return;
  }

  state.presetCtx = { kind, replaceSunshine, meta };
  const options = state.devices
    .map(
      (d) =>
        `<option value="${escapeHtml(d.device_id)}">${escapeHtml(d.name || d.device_id)}${d.is_self ? " [本机]" : ""}</option>`,
    )
    .join("");
  const srcSel = $("presetSource");
  const dstSel = $("presetTarget");
  srcSel.innerHTML = options;
  dstSel.innerHTML = options;
  srcSel.value = srcId;
  dstSel.value = dstId;
  dstSel.disabled = replaceSunshine;
  $("presetModalTitle").textContent = replaceSunshine
    ? `确认把「${deviceLabel(dstId)}」设为串流主机`
    : meta.title;
  $("presetConfirmBtn").textContent = replaceSunshine ? "确认并保存下发" : "确认添加";
  $("presetErrorText").hidden = true;
  $("presetErrorText").textContent = "";
  openModal("presetModal");
  refreshPresetModalPreview();
  setTimeout(() => srcSel.focus(), 40);
}

function refreshPresetModalPreview() {
  const ctx = state.presetCtx;
  if (!ctx) return;
  const srcId = $("presetSource").value;
  const dstId = $("presetTarget").value;
  const summaryEl = $("presetSummary");
  const confirmBtn = $("presetConfirmBtn");
  const errEl = $("presetErrorText");
  errEl.hidden = true;
  confirmBtn.disabled = false;
  if (!srcId || !dstId || srcId === dstId) {
    summaryEl.innerHTML = `<div class="preset-warning">请选择两台不同的设备：来源设备（监听端）与目标设备（服务所在端）。</div>`;
    confirmBtn.disabled = true;
    return;
  }
  const built = ctx.meta.build(srcId, dstId);
  const rules = Array.isArray(built) ? built : [built];
  const info = summarizePresetRules(rules);
  let note = "";
  if (ctx.replaceSunshine) {
    const targetDev = state.devices.find((d) => d.device_id === dstId) || { device_id: dstId, os: "" };
    const check = evaluateSunshineTarget(srcId, targetDev);
    if (!check.allowed) {
      summaryEl.innerHTML = `<div class="preset-warning">${escapeHtml(check.reason)}</div>`;
      confirmBtn.disabled = true;
      return;
    }
    const existingSunshine = state.network.port_mappings.filter((r) => isSunshineRule(r));
    const otherCount = state.network.port_mappings.length - existingSunshine.length;
    note = `将替换现有 ${existingSunshine.length} 条 Sunshine 规则，并保留其余 ${otherCount} 条规则；确认后会立即保存并下发。`;
    if (check.warnNonWindows) note += ` 注意：${check.reason}。`;
    if (state.networkDirty) note += " 当前还有未保存的组网修改，确认后会一并保存。";
  } else {
    const { accepted, conflicts } = findMappingRuleConflicts(state.network.port_mappings, rules);
    if (!accepted.length) {
      note = `${rules.length} 条规则都已存在（同一来源 + 协议 + 监听地址），无需重复添加。`;
      confirmBtn.disabled = true;
    } else if (conflicts.length) {
      note = `其中 ${conflicts.length} 条与现有规则冲突将被跳过，确认后添加 ${accepted.length} 条。`;
    } else {
      note = `将添加 ${accepted.length} 条规则到「组网与映射」，保存配置后生效。`;
    }
  }
  summaryEl.innerHTML = `
    <div class="preset-summary-row">
      <span>来源设备（监听端）</span>
      <strong>${escapeHtml(deviceLabel(srcId))}</strong>
    </div>
    <div class="preset-summary-row">
      <span>目标设备（服务所在端）</span>
      <strong>${escapeHtml(deviceLabel(dstId))}</strong>
    </div>
    <div class="preset-summary-row">
      <span>端口规则（${info.count} 条）</span>
      <div class="preset-port-lines">${info.portLines.map((line) => `<span>${escapeHtml(line)}</span>`).join("")}</div>
    </div>
    <details class="preset-details">
      <summary>查看逐条规则</summary>
      <pre>${escapeHtml(info.ruleLines.join("\n"))}</pre>
    </details>
    <div class="preset-note">${escapeHtml(note)}</div>
  `;
}

async function commitPresetConfirm() {
  const ctx = state.presetCtx;
  if (!ctx) return;
  const srcId = $("presetSource").value;
  const dstId = $("presetTarget").value;
  const errEl = $("presetErrorText");
  const fail = (message) => {
    errEl.textContent = message;
    errEl.hidden = false;
  };
  if (!srcId || !dstId || srcId === dstId) {
    fail("来源设备与目标设备必须是两台不同的设备。");
    return;
  }
  const built = ctx.meta.build(srcId, dstId);
  const rules = Array.isArray(built) ? built : [built];
  if (!rules.length) {
    fail("无法生成映射规则，请检查设备选择。");
    return;
  }

  if (ctx.replaceSunshine) {
    const targetDev = state.devices.find((d) => d.device_id === dstId) || { device_id: dstId, os: "" };
    const check = evaluateSunshineTarget(srcId, targetDev);
    if (!check.allowed) {
      fail(check.reason);
      return;
    }
    const existingNonSunshine = state.network.port_mappings.filter((r) => !isSunshineRule(r));
    const draft = buildNetworkPayload({
      ...state.network,
      port_mappings: [...existingNonSunshine, ...rules],
    });
    closeModal("presetModal");
    state.presetCtx = null;
    await withButtonLoading($("btnHeroPrimary"), "切换中…", async () => {
      try {
        const saved = await api.saveNetwork(draft);
        const cfg = unwrapNetworkResponse(saved) || draft;
        state.network = buildNetworkPayload(cfg);
        state.networkDirty = false;
        state.savedAllowFileProxy = Boolean(state.network.allow_file_proxy);
        renderHome();
        renderNetwork();
        updateFileChannelUi();
        const baseMsg =
          typeof saved?.pushed_to === "number"
            ? `已将「${deviceLabel(dstId)}」设为当前串流主机，并下发至 ${saved.pushed_to} 台设备`
            : `已将「${deviceLabel(dstId)}」设为当前串流主机`;
        if (check.warnNonWindows) {
          toast(`${baseMsg}（注意：${check.reason}）`, "warn");
        } else {
          toast(baseMsg);
        }
      } catch (err) {
        if (err.status !== 401) {
          toast(humanizeError(err, "切换串流主机失败"), "error");
        }
      }
    });
    renderHome();
    renderNetwork();
    return;
  }

  const { accepted, conflicts } = findMappingRuleConflicts(state.network.port_mappings, rules);
  if (!accepted.length) {
    fail(describeRuleConflict(conflicts[0] || rules[0]));
    return;
  }
  state.network.port_mappings.push(...accepted);
  markNetworkDirty(true);
  renderHome();
  renderNetwork();
  closeModal("presetModal");
  state.presetCtx = null;
  if (conflicts.length) {
    toast(`已添加 ${accepted.length} 条规则，跳过 ${conflicts.length} 条冲突规则`, "warn");
  } else {
    toast(`已添加 ${accepted.length} 条端口映射规则`);
  }
}

async function setSelectedAsSunshineHost(dev) {
  if (!dev) return;
  openPresetConfirm({ kind: "sunshine", targetId: dev.device_id, replaceSunshine: true });
}

// ---- Double-Confirm Power Action Modal with 5s Cancelable Countdown ----
function openPowerModal(deviceId, action) {
  clearPowerCountdown();
  const label = action === "reboot" ? "重启" : "关机";
  const keyword = action === "reboot" ? "REBOOT" : "SHUTDOWN";
  const name = deviceLabel(deviceId);
  const knownMode = state.powerModeByDevice[deviceId] || "";
  const modeBadge = $("powerModeBadge");
  if (modeBadge) {
    modeBadge.textContent =
      knownMode === "dry"
        ? "安全测试模式（不会实际关机或重启）"
        : knownMode === "real"
          ? "真实模式（将实际执行）"
          : "模式待回执确认（测试模式不会实际执行）";
    modeBadge.className = `power-mode-badge ${knownMode === "dry" ? "is-dry" : knownMode === "real" ? "is-real" : "is-unknown"}`;
  }

  state.powerCtx = {
    deviceId,
    action,
    keyword,
    cancelled: false,
    inFlight: false,
    abortController: null,
  };
  $("powerModalTitle").textContent = `确认${label}：${name}`;
  $("powerModalDesc").textContent = `即将向设备「${name}」下发远程${label}指令。5 秒倒计时内可点击「立即取消」撤销；发送后不可撤销。目标若处于安全测试模式，将仅返回模拟结果而不会实际执行。`;
  $("powerConfirmLabel").textContent = `请输入 ${keyword} 以确认`;
  $("powerConfirmInput").value = "";
  $("powerConfirmField").hidden = false;
  $("powerCountdownBox").hidden = true;
  $("powerErrorText").hidden = true;
  $("btnPowerProceed").disabled = false;
  $("btnPowerProceed").textContent = "开始 5 秒倒计时（可撤销）";
  $("btnPowerCancel").textContent = "取消";
  openModal("powerModal");
  setTimeout(() => $("powerConfirmInput").focus(), 40);
}

function clearPowerCountdown() {
  if (state.powerTimer) {
    clearInterval(state.powerTimer);
    state.powerTimer = null;
  }
}

function cancelPowerModal() {
  const ctx = state.powerCtx;
  const wasActive = Boolean(state.powerTimer || ctx?.inFlight);
  if (ctx) {
    ctx.cancelled = true;
    ctx.abortController?.abort();
  }
  clearPowerCountdown();
  state.powerCtx = null;
  $("btnPowerCancel").textContent = "取消";
  $("btnPowerProceed").disabled = false;
  closeModal("powerModal");
  if (wasActive) toast("已取消电源操作", "warn");
}

async function handlePowerProceed() {
  const ctx = state.powerCtx;
  if (!ctx || state.powerTimer || ctx.inFlight) return;
  const entered = $("powerConfirmInput").value.trim().toUpperCase();
  if (entered !== ctx.keyword) {
    $("powerErrorText").textContent = `请输入准确的确认词：${ctx.keyword}`;
    $("powerErrorText").hidden = false;
    return;
  }

  $("powerErrorText").hidden = true;
  $("powerConfirmField").hidden = true;
  $("btnPowerProceed").disabled = true;
  $("btnPowerCancel").textContent = "立即取消";

  let remaining = 5;
  const actionLabel = ctx.action === "reboot" ? "重启" : "关机";
  const box = $("powerCountdownBox");
  box.hidden = false;
  box.textContent = `可撤销倒计时 ${remaining} 秒：${remaining} 秒后发送${actionLabel}指令，点击「立即取消」可中止...`;

  state.powerTimer = setInterval(async () => {
    if (ctx.cancelled || state.powerCtx !== ctx) {
      clearPowerCountdown();
      return;
    }
    remaining -= 1;
    if (remaining > 0) {
      box.textContent = `可撤销倒计时 ${remaining} 秒：${remaining} 秒后发送${actionLabel}指令，点击「立即取消」可中止...`;
      return;
    }
    clearPowerCountdown();
    if (ctx.cancelled || state.powerCtx !== ctx) return;

    ctx.inFlight = true;
    ctx.abortController = new AbortController();
    box.textContent = "正在下发指令...";
    try {
      const res = await api.sendPowerAction(ctx.deviceId, ctx.action, 5, ctx.keyword, {
        signal: ctx.abortController.signal,
        preferController: state.localAgentReachable === false,
      });
      if (ctx.cancelled || state.powerCtx !== ctx) return;

      const result = res?.result && typeof res.result === "object" ? res.result : res;
      state.powerModeByDevice[ctx.deviceId] = result?.dry_run ? "dry" : "real";
      if (result?.dry_run) {
        const parts = [`演练模式：未实际执行「${deviceLabel(ctx.deviceId)}」的${actionLabel}`];
        if (result.executed_command) parts.push(`演练命令：${result.executed_command}`);
        if (result.message) parts.push(`设备说明：${result.message}`);
        toast(parts.join(" · "), "warn");
      } else if (result?.accepted === false) {
        const msg = humanizeError(
          { message: result.message || result.error || "", status: 400 },
          { fallback: "设备拒绝了电源指令" },
        );
        box.hidden = true;
        $("powerConfirmField").hidden = false;
        $("btnPowerProceed").disabled = false;
        $("btnPowerCancel").textContent = "取消";
        $("powerErrorText").textContent = msg;
        $("powerErrorText").hidden = false;
        ctx.inFlight = false;
        toast(`真实模式：${actionLabel}指令被拒绝 · ${msg}`, "error");
        return;
      } else {
        toast(`真实模式：已向 ${deviceLabel(ctx.deviceId)} 发送${actionLabel}指令`);
      }

      closeModal("powerModal");
      state.powerCtx = null;
      $("btnPowerCancel").textContent = "取消";
    } catch (err) {
      if (ctx.cancelled || state.powerCtx !== ctx || err?.name === "AbortError") {
        return;
      }
      ctx.inFlight = false;
      box.hidden = true;
      $("powerConfirmField").hidden = false;
      $("btnPowerProceed").disabled = false;
      $("btnPowerCancel").textContent = "取消";
      $("powerErrorText").textContent = humanizeError(err, {
        fallback: "电源指令下发失败",
        context: "local-agent",
      });
      $("powerErrorText").hidden = false;
    }
  }, 1000);
}

// ---- Render: Network & Mappings ----
function networkStatusHint(dirty) {
  const policy = formatRelayPolicyLabel(Boolean(state.network.allow_file_proxy));
  return dirty
    ? `存在未保存的更改 · 点击「保存并下发」生效 · ${policy}`
    : `配置已同步 · ${policy}`;
}

function markNetworkDirty(dirty = true) {
  state.networkDirty = dirty;
  $("networkDirtyHint").textContent = networkStatusHint(dirty);
}

function updateNetworkAccordionSummaries() {
  const transportEl = $("accTransportSummary");
  if (transportEl) {
    const tLabel = state.network.transport_pref === "ipv4_only" ? "仅 IPv4" : "IPv6 优先";
    const fecNum = normalizeUdpFecK(state.network.udp_fec_k, DEFAULT_UDP_FEC_K);
    transportEl.textContent = `${tLabel} · FEC k=${fecNum}`;
  }
  const proxyEl = $("accFileProxySummary");
  if (proxyEl) {
    proxyEl.textContent = state.network.allow_file_proxy ? "开启 · 支持 IDM" : "关闭 · 仅本机直连";
  }
}

let localTunRefreshTimers = [];

function scheduleLocalTunStatusRefresh() {
  for (const timer of localTunRefreshTimers) {
    clearTimeout(timer);
  }
  localTunRefreshTimers = [800, 2000].map((delayMs) =>
    setTimeout(() => {
      probeLocalAgentStatus();
    }, delayMs),
  );
}

function renderNetworkMembersTable() {
  const membersBody = $("membersTableBody");
  if (!membersBody) return;
  if (!state.network.members.length) {
    membersBody.innerHTML = `<tr><td colspan="5" class="empty-state">暂无网络成员，点击「+ 添加设备」加入</td></tr>`;
  } else {
    membersBody.innerHTML = state.network.members
      .map(
        (m, idx) => `
        <tr>
          <td><strong>${escapeHtml(m.name || m.device_id)}</strong></td>
          <td class="mono">${escapeHtml(m.device_id)}</td>
          <td class="mono tabular">${escapeHtml(m.virtual_ip || "自动分配")}</td>
          <td class="mono">${escapeHtml((m.shared_routes || []).join(", ") || "—")}</td>
          <td><button type="button" class="btn btn-sm btn-danger" data-member-remove="${idx}">移除</button></td>
        </tr>`,
      )
      .join("");
  }
}

function syncNetworkFormToState() {
  state.network.mode = $("netMode").value;
  state.network.virtual_cidr = $("netCidr").value;
  state.network.transport_pref = $("netTransport").value;
  state.network.udp_fec_k = normalizeUdpFecK($("netFec").value, DEFAULT_UDP_FEC_K);
  state.network.allow_file_proxy = $("netFileProxy").value === "true";
  if (state.network.members.length) {
    const reconciled = reconcileMemberVirtualIps(state.network.virtual_cidr, state.network.members);
    const changed = reconciled.some((m, i) => m.virtual_ip !== state.network.members[i]?.virtual_ip);
    if (changed) {
      state.network.members = reconciled;
      renderNetworkMembersTable();
    }
  }
  updateNetworkAccordionSummaries();
  markNetworkDirty(true);
}

function renderNetworkTunStatus() {
  const pill = $("networkTunStatusPill");
  const text = $("networkTunStatusText");
  if (!pill || !text) return;
  const tun = state.localTunStatus || { tun_active: false, tun_ip: null, tun_error: null };
  if (tun.tun_active) {
    pill.className = "pill pill-online";
    pill.textContent = "虚拟网卡已激活";
    text.textContent = `本机 TUN 接口运行中 · 虚拟 IP: ${tun.tun_ip || state.network.virtual_cidr}`;
  } else if (tun.tun_error) {
    pill.className = "pill pill-warn";
    pill.textContent = "虚拟网卡未就绪";
    text.textContent = tun.tun_error;
  } else if (state.network.mode === "port_forward") {
    pill.className = "pill pill-info";
    pill.textContent = "免网卡模式";
    text.textContent = "当前为端口转发模式，未创建虚拟网卡";
  } else {
    pill.className = "pill pill-info";
    pill.textContent = "等待虚拟网卡";
    text.textContent = state.localAgentReachable
      ? "保存并下发后将自动启用本机虚拟网卡"
      : "未检测到本机 Agent（端口映射与节点组网仍正常生效）";
  }
}

function renderNetwork() {
  $("netMode").value = state.network.mode;
  $("netCidr").value = state.network.virtual_cidr;
  $("netTransport").value = state.network.transport_pref;
  $("netFileProxy").value = state.network.allow_file_proxy ? "true" : "false";
  updateNetworkAccordionSummaries();
  renderNetworkTunStatus();

  const fecSelect = $("netFec");
  const fecNum = normalizeUdpFecK(state.network.udp_fec_k, DEFAULT_UDP_FEC_K);
  const fecStr = String(fecNum);
  Array.from(fecSelect.options).forEach((opt) => {
    if (opt.dataset.dynamic === "1" && opt.value !== fecStr) {
      opt.remove();
    }
  });
  if (!Array.from(fecSelect.options).some((opt) => opt.value === fecStr)) {
    const opt = document.createElement("option");
    opt.value = fecStr;
    opt.textContent = `k=${fecNum} (自定义)`;
    opt.dataset.dynamic = "1";
    fecSelect.appendChild(opt);
  }
  fecSelect.value = fecStr;

  $("networkUpdatedAt").textContent = state.network.updated_at_unix
    ? `上次更新：${formatDateTime(state.network.updated_at_unix)}`
    : "";
  $("networkDirtyHint").textContent = networkStatusHint(state.networkDirty);

  renderNetworkMembersTable();

  const mapBody = $("mappingsTableBody");
  if (!state.network.port_mappings.length) {
    mapBody.innerHTML = `<tr><td colspan="7" class="empty-state">暂无端口映射规则，可使用上方预设快速创建</td></tr>`;
  } else {
    mapBody.innerHTML = state.network.port_mappings
      .map(
        (r, idx) => `
        <tr>
          <td>
            <label class="switch">
              <input type="checkbox" data-rule-toggle="${idx}" ${r.enabled ? "checked" : ""} />
              <span class="slider"></span>
            </label>
          </td>
          <td>
            <strong>${escapeHtml(r.name)}</strong>
            ${r.preset ? `<span class="pill pill-info" style="margin-left:6px;">${escapeHtml(r.preset)}</span>` : ""}
          </td>
          <td><span class="pill ${r.proto === "udp" ? "pill-warn" : "pill-info"}">${escapeHtml(r.proto.toUpperCase())}</span></td>
          <td>${escapeHtml(deviceLabel(r.source_device_id))} → ${escapeHtml(deviceLabel(r.target_device_id))}</td>
          <td class="mono tabular">${escapeHtml(r.listen_addr)}</td>
          <td class="mono tabular">${escapeHtml(r.target_addr)}</td>
          <td>
            <div class="btn-group">
              <button type="button" class="btn btn-sm" data-rule-edit="${idx}">编辑</button>
              <button type="button" class="btn btn-sm btn-danger" data-rule-remove="${idx}">删除</button>
            </div>
          </td>
        </tr>`,
      )
      .join("");
  }

  renderLinksTable($("networkLinksBody"));
  updateRelayScopeWording();
}

function describeRuleConflict(rule) {
  return `同一来源设备已监听该端口：${deviceLabel(rule.source_device_id)} · ${String(rule.proto || "tcp").toUpperCase()} ${rule.listen_addr}。同一「来源 + 协议 + 监听地址」只能配置一条规则，请先修改或删除原规则。`;
}

function addMappingRules(rules, { silent = false } = {}) {
  const { accepted, conflicts } = findMappingRuleConflicts(state.network.port_mappings, rules);
  for (const rule of accepted) {
    state.network.port_mappings.push(rule);
  }
  const added = accepted.length;
  if (added > 0) {
    markNetworkDirty(true);
    renderHome();
    renderNetwork();
  }
  if (!silent) {
    if (added > 0 && !conflicts.length) {
      toast(`已添加 ${added} 条端口映射规则`);
    } else if (conflicts.length) {
      const conflictMsg = `${describeRuleConflict(conflicts[0])}${added > 0 ? ` 其余 ${added} 条已添加。` : ""}`;
      toast(conflictMsg, "warn");
    }
  }
  return { added, accepted, conflicts };
}

async function saveNetworkConfig() {
  state.network.mode = $("netMode").value;
  state.network.virtual_cidr = $("netCidr").value.trim() || DEFAULT_VIRTUAL_CIDR;
  state.network.transport_pref = $("netTransport").value;
  state.network.udp_fec_k = normalizeUdpFecK($("netFec").value, DEFAULT_UDP_FEC_K);
  state.network.allow_file_proxy = $("netFileProxy").value === "true";
  state.network.members = reconcileMemberVirtualIps(state.network.virtual_cidr, state.network.members);

  await withButtonLoading($("btnSaveNetwork"), "保存中…", async () => {
    try {
      const saved = await api.saveNetwork(state.network);
      const cfg = unwrapNetworkResponse(saved) || state.network;
      state.network = buildNetworkPayload(cfg);
      state.savedAllowFileProxy = Boolean(state.network.allow_file_proxy);
      markNetworkDirty(false);
      renderHome();
      renderNetwork();
      updateFileChannelUi();
      scheduleLocalTunStatusRefresh();
      if (typeof saved?.pushed_to === "number") {
        toast(`已保存并下发至 ${saved.pushed_to} 台在线设备`);
      } else {
        toast("组网与映射配置已保存并下发");
      }
    } catch (err) {
      if (err.status !== 401) toast(humanizeError(err, "保存失败"), "error");
    }
  });
}

// ---- Render: Files (Dual-Channel: Local Direct / Opt-in Controller Proxy, Native IDM Downloads, XHR Progress) ----
function activeFsChannel() {
  return state.fileActiveChannel === "proxy" ? "proxy" : "direct";
}

function updateFileChannelUi() {
  document.querySelectorAll("#fileChannelTabs [data-file-channel]").forEach((btn) => {
    btn.classList.toggle("active", btn.dataset.fileChannel === state.fileChannelMode);
  });

  const isProxy = activeFsChannel() === "proxy";
  const banner = $("fileChannelBanner");
  const pill = $("fileChannelPill");
  const desc = $("fileChannelDesc");
  const agentCtrl = $("localAgentControl");
  const tokenHint = $("fileProxyTokenHint");

  if (banner) {
    banner.classList.toggle("is-proxy", isProxy);
  }
  if (pill) {
    pill.className = isProxy ? "channel-pill is-proxy" : "channel-pill is-direct";
    pill.textContent = isProxy
      ? "应急文件代理 · 经控制中心 · 支持 IDM"
      : "本机直连 · 零中继";
  }
  if (desc) {
    if (isProxy) {
      const fallbackHint =
        typeof window !== "undefined" &&
        window.location?.protocol === "http:" &&
        !isLoopbackHost(window.location?.hostname)
          ? "（若本机 Agent 已运行，请检查浏览器「本地网络访问」权限或点右侧「应用」重连）"
          : "";
      const reasonText =
        state.fileChannelReason === "peer_502"
          ? "直连优先 · 零中继（应急文件代理除外）：本机未与该设备建立直连（502），已自动切换应急文件代理（仅限文件传输，隧道中继仍禁止）"
          : state.fileChannelReason === "peer_timeout"
            ? "直连优先 · 零中继（应急文件代理除外）：本机 Agent 在线，但与该设备的直连文件通道响应超时，已自动切换应急文件代理（仅限文件传输，隧道中继仍禁止）"
            : state.fileChannelReason === "fallback"
              ? `直连优先 · 零中继（应急文件代理除外）：未检测到本机 Agent，已自动切换应急文件代理（仅限文件传输，隧道中继仍禁止）${fallbackHint}`
              : "直连优先 · 零中继（应急文件代理除外）：当前经控制中心应急文件代理（仅限文件传输，隧道中继仍禁止）";
      const showLocalConsoleLink =
        state.fileChannelReason === "fallback" &&
        typeof window !== "undefined" &&
        window.location?.protocol === "http:" &&
        !isLoopbackHost(window.location?.hostname);
      const localUrl = `${String(api.localAgentOrigin || "").replace(/\/+$/, "")}/#files`;
      const localConsoleLinkHtml =
        showLocalConsoleLink && isSafeHttpUrl(localUrl)
          ? `<a href="${escapeHtml(localUrl)}" target="_blank" rel="noopener noreferrer" class="btn btn-sm btn-primary" style="margin-left:8px;">打开本机零中继控制台</a>`
          : "";
      desc.innerHTML = `<svg class="icon icon-sm" viewBox="0 0 24 24"><circle cx="12" cy="12" r="9"/><path d="M12 8v4M12 16h.01"/></svg><span>${escapeHtml(reasonText)}</span>${localConsoleLinkHtml}`;
    } else {
      desc.innerHTML = `<svg class="icon icon-sm" viewBox="0 0 24 24"><path d="M12 3l7 3v6c0 4.5-3 7.8-7 9-4-1.2-7-4.5-7-9V6l7-3Z"/><path d="M9.5 12l1.8 1.8 3.7-3.8"/></svg><span>零中继直连加密传输（字节不经过控制中心）</span>`;
    }
  }
  if (agentCtrl) {
    agentCtrl.hidden = state.fileChannelMode === "proxy";
  }
  if (tokenHint) {
    tokenHint.hidden = !isProxy;
  }
  updateRelayScopeWording();
  renderFilesConnDiag();
}

function proxyDisabledEmptyHtml(title, desc) {
  return `
    <div class="fs-empty-state">
      <div class="fs-empty-title">${escapeHtml(title)}</div>
      <div class="fs-empty-desc">${escapeHtml(desc)}</div>
      <button type="button" class="btn btn-primary btn-sm" data-goto-enable-proxy="1">去「组网与映射」开启应急文件代理</button>
    </div>
  `;
}

function shortcutDedupeKey(rawPath) {
  const path = String(rawPath || "").trim();
  if (/^[A-Za-z]:/.test(path)) {
    const norm = path.replace(/\//g, "\\").replace(/\\+$/, "");
    return (/^[A-Za-z]:$/.test(norm) ? `${norm}\\` : norm).toLowerCase();
  }
  const norm = path.replace(/\/+$/, "");
  return norm || "/";
}

function mergeShortcutsAndRoots(shortcuts, roots) {
  const merged = [];
  const seen = new Set();
  const rootItems = normalizeShortcuts({ roots });
  for (const item of [...shortcuts, ...rootItems]) {
    const key = shortcutDedupeKey(item.path);
    if (!seen.has(key)) {
      seen.add(key);
      merged.push(item);
    }
  }
  return merged;
}

async function fetchRootsAndShortcuts(deviceId, channel, reqSeq, { signal = null } = {}) {
  let shortcuts = [];
  let roots = [];
  const isProxy = channel === "proxy";
  try {
    const scRes = isProxy
      ? await api.proxyFsShortcuts(deviceId)
      : await api.fsShortcuts(deviceId, signal ? { signal } : {});
    if (reqSeq !== state.fileRequestSeq) return null;
    shortcuts = normalizeShortcuts(scRes);
    if (Array.isArray(scRes?.roots)) {
      roots = scRes.roots;
    }
  } catch (err) {
    if (!isProxy && isLocalAgentUnreachable(err)) {
      throw err;
    }
    if (isProxy && err?.status === 401) {
      throw err;
    }
    // Graceful fallback to roots endpoint when shortcuts endpoint is unavailable.
  }

  if (!roots.length) {
    const res = isProxy
      ? await api.proxyFsRoots(deviceId)
      : await api.fsRoots(deviceId, signal ? { signal } : {});
    if (reqSeq !== state.fileRequestSeq) return null;
    roots = Array.isArray(res?.roots) ? res.roots : Array.isArray(res) ? res : [];
  }

  return {
    roots,
    shortcuts: mergeShortcutsAndRoots(shortcuts, roots),
  };
}
function normalizeShortcuts(res) {
  const list = Array.isArray(res?.shortcuts)
    ? res.shortcuts
    : Array.isArray(res)
      ? res
      : Array.isArray(res?.roots)
        ? res.roots
        : [];
  return list
    .map((item) => {
      if (typeof item === "string") {
        const isDrive = /^[A-Za-z]:\\?$/.test(item.trim());
        const label = isDrive ? `磁盘 (${item.trim().slice(0, 2)})` : item.trim();
        return { label, path: item.trim(), kind: isDrive ? "drive" : "folder" };
      }
      if (item && typeof item === "object" && item.path) {
        const path = String(item.path).trim();
        const isDrive = item.kind === "drive" || /^[A-Za-z]:\\?$/.test(path);
        return {
          label: String(item.label || item.name || path).trim(),
          path,
          kind: isDrive ? "drive" : "folder",
        };
      }
      return null;
    })
    .filter(Boolean);
}

function syncFileDeviceSelect() {
  const select = $("fileDeviceSelect");
  const prev = state.fileDeviceId || select.value;
  const hadFocus = typeof document !== "undefined" && document.activeElement === select;
  const signature = state.devices
    .map((d) =>
      [
        d.device_id,
        d.name || "",
        d.online ? "1" : "0",
        d.is_self ? "1" : "0",
        d.capabilities?.file_manager === false ? "0" : "1",
      ].join("|"),
    )
    .join("\n");
  if (signature !== state.fileDeviceSig) {
    select.innerHTML =
      `<option value="">选择目标设备...</option>` +
      state.devices
        .map((d) => {
          const selectable = Boolean(d.online || d.is_self);
          const selfTag = d.is_self ? " [本机]" : "";
          const noFsTag = d.capabilities?.file_manager === false ? " [未开启文件共享]" : "";
          const statusTag = d.online ? "在线" : d.is_self ? "本机" : "离线";
          return `<option value="${escapeHtml(d.device_id)}" ${selectable ? "" : "disabled"}>${escapeHtml(d.name || d.device_id)}${selfTag}${noFsTag} (${statusTag})</option>`;
        })
        .join("");
    state.fileDeviceSig = signature;
  }
  const prevDev = state.devices.find((d) => d.device_id === prev);
  if (prevDev && (prevDev.online || prevDev.is_self)) {
    select.value = prev;
  } else {
    select.value = "";
    if (prev && prevDev && !prevDev.online && !prevDev.is_self) {
      state.fileDeviceId = "";
      state.fileRoots = [];
      state.fileShortcuts = [];
      state.filePath = "";
      state.fileEntries = [];
      state.fileLoading = false;
      state.fileLoadingText = "";
      state.selectedFilePaths.clear();
      state.lastSelectedIndex = -1;
      closePreviewModal();
      renderFiles("目标设备已离线，请切换至其他在线设备");
    }
  }
  if (hadFocus) select.focus({ preventScroll: true });
  const originInput = $("localAgentOriginInput");
  if (originInput && document.activeElement !== originInput) {
    originInput.value = api.localAgentOrigin;
  }
}

function setFileLoading(active, text = "", reqSeq = state.fileRequestSeq) {
  if (reqSeq !== state.fileRequestSeq) return;
  state.fileLoading = Boolean(active);
  state.fileLoadingText = active ? text : "";
}

function syncFilesHistory(deviceId, path, mode = "push") {
  if (mode === "none" || !deviceId || !path) return;
  if (typeof window === "undefined" || !window.history || typeof window.history.pushState !== "function") return;
  const cur = window.history.state;
  const nextState = { p2pView: "files", deviceId, path };
  if (cur?.p2pView === "files" && cur.deviceId === deviceId && cur.path === path) {
    return;
  }
  try {
    if (mode === "replace" || cur?.p2pView !== "files") {
      window.history.replaceState(nextState, "");
    } else {
      window.history.pushState(nextState, "");
    }
  } catch {
    // Ignore history API restrictions.
  }
}

async function loadFileRoots(deviceId) {
  const reqSeq = ++state.fileRequestSeq;
  const prevDeviceId = state.fileDeviceId;
  resetThumbEngine();
  if (prevDeviceId && prevDeviceId !== deviceId) {
    docPreviewMemCache.clear();
  }
  state.fileDeviceId = deviceId;
  state.shortcutEditMode = false;
  state.fileRoots = [];
  state.fileShortcuts = [];
  state.fileEntries = [];
  state.filePath = "";
  state.selectedFilePaths.clear();
  state.lastSelectedIndex = -1;
  closePreviewModal();

  if (!deviceId) {
    setFileLoading(false, "", reqSeq);
    if (state.fileChannelMode === "proxy") {
      state.fileActiveChannel = "proxy";
      state.fileChannelReason = "manual";
    } else {
      state.fileActiveChannel = "direct";
      state.fileChannelReason = "";
    }
    updateFileChannelUi();
    if (state.fileChannelMode === "proxy" && !state.savedAllowFileProxy) {
      renderFiles("", {
        emptyHtml: proxyDisabledEmptyHtml(
          "应急文件代理未开启",
          "当前未开启控制中心应急文件代理。开启后可在无客户端浏览器中通过控制中心传输文件（隧道中继仍严格禁止）。",
        ),
      });
      return;
    }
    renderFiles();
    return;
  }

  const applyAndLoad = async (channel, data) => {
    state.fileRoots = data.roots;
    state.fileShortcuts = data.shortcuts;
    const defaultHomeDir = getHostHomeDir(deviceId);
    const fallbackPath = data.shortcuts[0]?.path || data.roots[0] || "";
    const initialPath = defaultHomeDir || fallbackPath;
    if (!initialPath) {
      setFileLoading(false, "", reqSeq);
      state.filePath = "";
      state.fileEntries = [];
      renderFiles("该设备未返回任何可访问的根目录");
      return;
    }
    setFileLoading(true, "正在读取远端目录内容…", reqSeq);
    renderFiles();
    const initHistoryMode = prevDeviceId && prevDeviceId !== deviceId ? "push" : "replace";
    if (defaultHomeDir && fallbackPath && defaultHomeDir !== fallbackPath) {
      try {
        await loadFileList(deviceId, defaultHomeDir, reqSeq, channel, { rethrow: true }, initHistoryMode);
      } catch (homeErr) {
        if (reqSeq !== state.fileRequestSeq) return;
        if (homeErr?.status === 401) throw homeErr;
        toast(`自定义主目录暂不可访问，已回退默认目录`, "warn");
        await loadFileList(deviceId, fallbackPath, reqSeq, channel, { rethrow: true }, initHistoryMode);
      }
      return;
    }
    await loadFileList(deviceId, initialPath, reqSeq, channel, { rethrow: true }, initHistoryMode);
  };

  const fallbackFromUnreachable = async (reason = "fallback") => {
    if (state.savedAllowFileProxy === true) {
      state.fileActiveChannel = "proxy";
      state.fileChannelReason = reason;
      updateFileChannelUi();
      setFileLoading(true, "正在通过应急文件代理获取远端目录…", reqSeq);
      renderFiles();
      try {
        const proxyData = await fetchRootsAndShortcuts(deviceId, "proxy", reqSeq);
        if (!proxyData || reqSeq !== state.fileRequestSeq) return;
        await applyAndLoad("proxy", proxyData);
      } catch (proxyErr) {
        if (reqSeq !== state.fileRequestSeq) return;
        setFileLoading(false, "", reqSeq);
        if (proxyErr.status === 401) return;
        renderFiles(`已切换应急文件代理，但加载失败：${humanizeError(proxyErr, "加载远端目录失败")}`);
      }
      return;
    }

    setFileLoading(false, "", reqSeq);
    renderFiles("", {
      emptyHtml: proxyDisabledEmptyHtml(
        reason === "peer_502"
          ? "本机 Agent 尚未与该设备建立直连 (HTTP 502)"
          : reason === "peer_timeout"
            ? "本机 Agent 在线，但直连文件通道响应超时"
            : `无法连接本机 Agent (${api.localAgentOrigin})`,
        reason === "peer_502"
          ? "该设备当前未与本机建立直连，且「应急文件代理」处于关闭状态。可前往开启并保存应急文件代理，或在首页触发「重新探测 / 重连」。"
          : reason === "peer_timeout"
            ? "本机 Agent 可达，但与该设备的直连文件通道响应超时，且「应急文件代理」处于关闭状态。可前往开启并保存应急文件代理，或在首页触发「重新探测 / 重连」。"
            : "当前浏览器未检测到本地直连客户端，且「应急文件代理」处于关闭状态。如需无客户端直接传输文件（支持 IDM），可前往开启并保存应急文件代理（隧道中继仍禁止）。",
      ),
    });
  };

  beginBusy();
  try {
    if (state.fileChannelMode === "proxy") {
      state.fileActiveChannel = "proxy";
      state.fileChannelReason = "manual";
      updateFileChannelUi();
      if (!state.savedAllowFileProxy) {
        setFileLoading(false, "", reqSeq);
        renderFiles("", {
          emptyHtml: proxyDisabledEmptyHtml(
            "应急文件代理未开启",
            "无客户端浏览器需要开启并保存「应急文件代理」后才能经控制中心浏览与传输文件（隧道中继仍严格禁止）。",
          ),
        });
        return;
      }
      setFileLoading(true, "正在通过应急文件代理获取远端目录…", reqSeq);
      renderFiles();
      try {
        const data = await fetchRootsAndShortcuts(deviceId, "proxy", reqSeq);
        if (!data || reqSeq !== state.fileRequestSeq) return;
        await applyAndLoad("proxy", data);
      } catch (err) {
        if (reqSeq !== state.fileRequestSeq) return;
        setFileLoading(false, "", reqSeq);
        if (err.status === 401) return;
        if (err.status === 403) {
          const disabledMsg = humanizeError(err, "应急文件代理未开启");
          renderFiles("", {
            emptyHtml: proxyDisabledEmptyHtml(
              "控制中心未允许应急文件代理",
              `${disabledMsg} 请前往「组网与映射」确认已开启并保存下发应急文件代理。`,
            ),
          });
          return;
        }
        renderFiles(`应急文件代理连接失败：${humanizeError(err, "应急文件代理连接失败")}`);
      }
      return;
    }

    // In Auto mode, avoid repeatedly re-probing an unreachable local agent within cooldown.
    if (shouldSkipAutoProbe()) {
      await fallbackFromUnreachable("fallback");
      return;
    }

    // Direct or Auto mode: probe local agent first.
    state.fileActiveChannel = "direct";
    state.fileChannelReason = state.fileChannelMode === "direct" ? "manual" : "";
    updateFileChannelUi();
    setFileLoading(true, "正在探测本机 Agent 直连通道…", reqSeq);
    renderFiles();

    const isAuto = state.fileChannelMode === "auto";
    if (isAuto) {
      await probeLocalAgentStatus();
      if (reqSeq !== state.fileRequestSeq) return;
      if (state.localAgentReachable !== true) {
        if (state.savedAllowFileProxy === true) {
          toast("未检测到本机 Agent，已自动切换至应急文件代理", "warn");
        }
        await fallbackFromUnreachable("fallback");
        return;
      }
    }

    const probeController = isAuto ? new AbortController() : null;
    const probeTimer = probeController
      ? setTimeout(() => probeController.abort(), 10_000)
      : null;

    try {
      setFileLoading(true, "正在获取远端磁盘与快捷目录…", reqSeq);
      renderFiles();
      const data = await fetchRootsAndShortcuts(
        deviceId,
        "direct",
        reqSeq,
        probeController ? { signal: probeController.signal } : {},
      );
      if (probeTimer) clearTimeout(probeTimer);
      if (!data || reqSeq !== state.fileRequestSeq) return;
      state.localAgentReachable = true;
      state.localAgentCheckedAt = Date.now();
      state.localAgentCheckedOrigin = api.localAgentOrigin;
      await applyAndLoad("direct", data);
    } catch (err) {
      if (probeTimer) clearTimeout(probeTimer);
      if (reqSeq !== state.fileRequestSeq) return;

      const isPeer502 = Number(err?.status) === 502;
      const isTimeout = err?.name === "AbortError";
      const unreachable = isLocalAgentUnreachable(err) && !isTimeout;
      if (unreachable) {
        recordLocalAgentProbe(false, "");
      }

      if (isAuto && (unreachable || isPeer502 || isTimeout)) {
        const reason = isPeer502 ? "peer_502" : isTimeout ? "peer_timeout" : "fallback";
        if (shouldAutoFallbackToProxy(err, state.savedAllowFileProxy)) {
          toast(
            isPeer502
              ? "本机未与该设备建立直连（502），已自动切换至应急文件代理"
              : isTimeout
                ? "本机 Agent 在线，但直连文件通道响应超时，已自动切换至应急文件代理"
                : "未检测到本机 Agent，已自动切换至应急文件代理",
            "warn",
          );
        }
        await fallbackFromUnreachable(reason);
        return;
      }

      setFileLoading(false, "", reqSeq);
      state.fileRoots = [];
      state.fileShortcuts = [];
      state.filePath = "";
      state.fileEntries = [];
      renderFiles(`无法连接本地 Agent (${api.localAgentOrigin})：${humanizeError(err, { fallback: "无法连接本地 Agent", context: "local-agent" })}`);
    }
  } finally {
    endBusy();
  }
}

function getFilesTableWrap() {
  if (typeof document === "undefined") return null;
  return document.getElementById("filesTableWrap") || document.querySelector("#view-files .table-wrap");
}

function captureFilesScroll() {
  const wrap = getFilesTableWrap();
  return {
    winY: typeof window !== "undefined" ? window.scrollY || 0 : 0,
    wrapTop: wrap ? wrap.scrollTop || 0 : 0,
  };
}

function restoreFilesScroll(snapshot) {
  if (!snapshot) return;
  const apply = () => {
    const wrap = getFilesTableWrap();
    if (wrap) wrap.scrollTop = snapshot.wrapTop;
    if (typeof window !== "undefined" && typeof window.scrollTo === "function") {
      try {
        window.scrollTo({ top: snapshot.winY, behavior: "instant" });
      } catch {
        window.scrollTo(0, snapshot.winY);
      }
    }
  };
  apply();
  if (typeof requestAnimationFrame === "function") {
    requestAnimationFrame(apply);
  }
}

function pruneSelectedFilePaths() {
  const valid = new Set(state.fileEntries.map((e) => e.path));
  for (const p of Array.from(state.selectedFilePaths)) {
    if (!valid.has(p)) {
      state.selectedFilePaths.delete(p);
    }
  }
  if (state.lastSelectedIndex >= state.fileEntries.length) {
    state.lastSelectedIndex = state.fileEntries.length - 1;
  }
}

function getVisibleFileEntries() {
  const filtered = filterFileEntries(
    state.fileEntries,
    state.fileFilterKind,
    state.fileSearchQuery,
  );
  return sortFileEntries(filtered, state.fileSortBy, state.fileSortDir);
}

function syncSelectAllCheckbox() {
  const selectAll = $("fileSelectAll");
  if (!selectAll) return;
  const visible = getVisibleFileEntries();
  const total = visible.length;
  let selectedCount = 0;
  for (const e of visible) {
    if (state.selectedFilePaths.has(e.path)) selectedCount += 1;
  }
  selectAll.disabled = total === 0 || state.fileLoading || state.batchDeleting;
  selectAll.checked = total > 0 && selectedCount === total;
  selectAll.indeterminate = selectedCount > 0 && selectedCount < total;
}

function renderBatchBar() {
  syncSelectAllCheckbox();
  const bar = $("fileBatchBar");
  const summaryEl = $("fileBatchSummary");
  const progressEl = $("fileBatchProgress");
  const dlBtn = $("btnBatchDownload");
  const delBtn = $("btnBatchDelete");
  const allBtn = $("btnBatchSelectAll");
  const clearBtn = $("btnBatchClear");
  if (!bar) return;

  const selectedEntries = state.fileEntries.filter((e) => state.selectedFilePaths.has(e.path));
  const total = selectedEntries.length;
  const showBar = total > 0 || state.batchDeleting;
  bar.hidden = !showBar;
  if (!showBar) return;

  const folderCount = selectedEntries.filter((e) => e.is_dir).length;
  const fileCount = total - folderCount;
  const breakdown = [];
  if (fileCount > 0) breakdown.push(`${fileCount} 个文件`);
  if (folderCount > 0) breakdown.push(`${folderCount} 个目录`);
  if (summaryEl) {
    summaryEl.textContent = breakdown.length
      ? `已选 ${total} 项（${breakdown.join("，")}）`
      : `已选 ${total} 项`;
  }
  if (progressEl) {
    if (state.batchDeleting && state.batchDeleteProgress) {
      progressEl.textContent = state.batchDeleteProgress;
      progressEl.hidden = false;
    } else {
      progressEl.textContent = "";
      progressEl.hidden = true;
    }
  }
  const allSelected = state.fileEntries.length > 0 && total === state.fileEntries.length;
  if (allBtn) allBtn.disabled = state.batchDeleting || allSelected || state.fileEntries.length === 0;
  if (clearBtn) clearBtn.disabled = state.batchDeleting || total === 0;
  if (dlBtn) dlBtn.disabled = state.batchDeleting || fileCount === 0;
  if (delBtn) delBtn.disabled = state.batchDeleting || total === 0;
}

function clearFileSelection() {
  state.selectedFilePaths.clear();
  state.lastSelectedIndex = -1;
  renderFiles();
}

function selectAllCurrentFiles() {
  const visible = getVisibleFileEntries();
  state.selectedFilePaths = new Set(visible.map((e) => e.path));
  state.lastSelectedIndex = visible.length ? visible.length - 1 : -1;
  renderFiles();
}

function buildFsDownloadUrl(deviceId, path, channel = activeFsChannel(), { inline = false } = {}) {
  return channel === "proxy"
    ? api.proxyFsDownloadUrl(deviceId, path, { inline })
    : api.fsDownloadUrl(deviceId, path, { inline });
}

function buildEntryCacheKey(channel, deviceId, entry) {
  return `${channel}|${deviceId}|${entry?.path || ""}|${entry?.size ?? 0}|${entry?.modified_unix ?? 0}`;
}

function buildFsThumbUrl(entry, maxDim = THUMB_MAX_DIM, { deviceId = state.fileDeviceId, channel = activeFsChannel() } = {}) {
  if (!deviceId || !entry?.path) return "";
  const version = `${entry.size ?? 0}-${entry.modified_unix ?? 0}`;
  return channel === "proxy"
    ? api.proxyFsThumbUrl(deviceId, entry.path, { maxDim, version })
    : api.fsThumbUrl(deviceId, entry.path, { maxDim, version });
}

function arrayBufferToBase64(buffer) {
  const bytes = buffer instanceof Uint8Array ? buffer : new Uint8Array(buffer);
  const chunkSize = 0x8000;
  const parts = [];
  for (let i = 0; i < bytes.length; i += chunkSize) {
    const slice = bytes.subarray(i, Math.min(i + chunkSize, bytes.length));
    parts.push(String.fromCharCode.apply(null, slice));
  }
  return btoa(parts.join(""));
}

function disconnectThumbObserver() {
  if (thumbState.observer) {
    try {
      thumbState.observer.disconnect();
    } catch {
      // Ignore disconnect errors.
    }
    thumbState.observer = null;
  }
}

function cancelThumbLoads({ clearQueue = true } = {}) {
  thumbState.epoch += 1;
  if (clearQueue) {
    thumbState.queue.length = 0;
    thumbState.queuedKeys.clear();
  }
  for (const controller of thumbState.inFlight.keys()) {
    try {
      controller.abort();
    } catch {
      // Ignore abort errors.
    }
  }
  thumbState.inFlight.clear();
}

function resetThumbEngine() {
  disconnectThumbObserver();
  cancelThumbLoads({ clearQueue: true });
}

function pauseThumbLoads({ abortInFlight = false } = {}) {
  thumbState.paused = true;
  if (abortInFlight) {
    cancelThumbLoads({ clearQueue: true });
  }
}

function resumeThumbLoads() {
  thumbState.paused = false;
  if (state.route === "files" && !state.fileLoading) {
    scheduleVisibleThumbnails();
    pumpThumbQueue();
  }
}

function thumbMaxConcurrency() {
  return activeFsChannel() === "proxy" ? 2 : 3;
}

function applyThumbToSlot(slotEl, dataUrl) {
  if (!slotEl || !slotEl.isConnected || !dataUrl) return;
  delete slotEl.dataset.thumbPending;
  if (slotEl.querySelector(".file-thumb-img")) return;

  const img = document.createElement("img");
  img.className = "file-thumb-img";
  img.alt = "";
  img.decoding = "async";
  img.addEventListener("load", () => {
    if (!slotEl.isConnected) return;
    img.classList.add("is-loaded");
    slotEl.classList.add("has-thumb");
  });
  img.addEventListener("error", () => {
    img.remove();
    slotEl.classList.remove("has-thumb");
  });
  img.src = dataUrl;
  slotEl.appendChild(img);
}

async function fetchThumbJob(job) {
  const controller = new AbortController();
  thumbState.inFlight.set(controller, job.key);
  const epochAtStart = job.epoch;

  try {
    const res = await fetch(job.url, { signal: controller.signal });
    if (controller.signal.aborted || epochAtStart !== thumbState.epoch) return;

    if (res.status === 415 || res.status === 501 || res.status === 404) {
      thumbFailedCache.set(job.key, 1, 64);
      if (job.el.isConnected) {
        delete job.el.dataset.thumbPending;
      }
      return;
    }
    if (res.status === 503 || !res.ok) {
      return;
    }

    const buf = await res.arrayBuffer();
    if (controller.signal.aborted || epochAtStart !== thumbState.epoch) return;
    if (!buf || buf.byteLength === 0) return;

    const rawCt = (res.headers.get("content-type") || "").split(";")[0].trim().toLowerCase();
    const mime = /^image\/(jpeg|jpg|png|webp|gif)$/.test(rawCt)
      ? (rawCt === "image/jpg" ? "image/jpeg" : rawCt)
      : "image/jpeg";
    const dataUrl = `data:${mime};base64,${arrayBufferToBase64(buf)}`;
    thumbMemCache.set(job.key, dataUrl, dataUrl.length);
    if (job.el.isConnected) {
      applyThumbToSlot(job.el, dataUrl);
    }
  } catch {
    // AbortError or transient network error: keep SVG icon fallback cleanly.
  } finally {
    thumbState.inFlight.delete(controller);
    thumbState.queuedKeys.delete(job.key);
    pumpThumbQueue();
  }
}

function pumpThumbQueue() {
  if (thumbState.paused || state.previewCtx || state.route !== "files") return;
  const limit = thumbMaxConcurrency();
  while (thumbState.inFlight.size < limit && thumbState.queue.length > 0) {
    const job = thumbState.queue.shift();
    if (!job || job.epoch !== thumbState.epoch) continue;
    if (!job.el.isConnected || job.el.dataset.thumbPending !== "1") {
      thumbState.queuedKeys.delete(job.key);
      continue;
    }
    const cached = thumbMemCache.get(job.key);
    if (cached) {
      applyThumbToSlot(job.el, cached);
      thumbState.queuedKeys.delete(job.key);
      continue;
    }
    if (thumbFailedCache.get(job.key)) {
      delete job.el.dataset.thumbPending;
      thumbState.queuedKeys.delete(job.key);
      continue;
    }
    fetchThumbJob(job);
  }
}

function enqueueThumbElement(el) {
  if (!el || !el.isConnected || el.dataset.thumbPending !== "1") return;
  const key = el.dataset.thumbKey || "";
  const url = el.dataset.thumbUrl || "";
  if (!key || !url) return;

  const cached = thumbMemCache.get(key);
  if (cached) {
    applyThumbToSlot(el, cached);
    return;
  }
  if (thumbFailedCache.get(key)) {
    delete el.dataset.thumbPending;
    return;
  }
  if (thumbState.queuedKeys.has(key)) return;
  thumbState.queuedKeys.add(key);
  thumbState.queue.push({ el, key, url, epoch: thumbState.epoch });
  pumpThumbQueue();
}

function scheduleVisibleThumbnails() {
  disconnectThumbObserver();
  thumbState.queue.length = 0;
  thumbState.queuedKeys.clear();
  if (state.route !== "files" || typeof document === "undefined") return;
  const container = state.fileViewMode === "grid" ? $("filesGrid") : $("filesTableBody");
  if (!container) return;
  const nodes = container.querySelectorAll('[data-thumb-pending="1"]');
  if (!nodes.length) return;

  if (typeof IntersectionObserver === "function") {
    const wrap = getFilesTableWrap();
    let observerRoot = null;
    if (wrap && typeof window !== "undefined" && typeof window.getComputedStyle === "function") {
      const oy = window.getComputedStyle(wrap).overflowY;
      if (oy && oy !== "visible") {
        observerRoot = wrap;
      }
    }
    const observer = new IntersectionObserver(
      (entries) => {
        for (const item of entries) {
          if (!item.isIntersecting) continue;
          const el = item.target;
          observer.unobserve(el);
          enqueueThumbElement(el);
        }
      },
      { root: observerRoot, rootMargin: "160px 0px", threshold: 0.01 },
    );
    thumbState.observer = observer;
    nodes.forEach((node) => observer.observe(node));
  } else {
    Array.from(nodes).slice(0, 20).forEach((node) => enqueueThumbElement(node));
  }
}

function triggerStaggeredBatchDownload() {
  const selectedFiles = state.fileEntries.filter(
    (e) => state.selectedFilePaths.has(e.path) && !e.is_dir,
  );
  if (!selectedFiles.length) {
    toast("所选项目中没有可下载的文件", "warn");
    return;
  }
  const deviceId = state.fileDeviceId;
  const channel = activeFsChannel();
  selectedFiles.forEach((entry, idx) => {
    setTimeout(() => {
      const a = document.createElement("a");
      a.href = buildFsDownloadUrl(deviceId, entry.path, channel, { inline: false });
      a.download = entry.name;
      a.rel = "noopener";
      a.style.display = "none";
      document.body.appendChild(a);
      a.click();
      setTimeout(() => a.remove(), 250);
    }, idx * 260);
  });
  toast(`已依次发起 ${selectedFiles.length} 个文件下载`);
}

async function runBatchDelete() {
  if (state.batchDeleting) return;
  const targets = state.fileEntries.filter((e) => state.selectedFilePaths.has(e.path));
  if (!targets.length) return;

  const total = targets.length;
  const hasDir = targets.some((e) => e.is_dir);
  const sampleNames = targets.slice(0, 5).map((e) => e.name);
  const sampleText = `${sampleNames.join("、")}${total > 5 ? ` 等 ${total} 项` : ""}`;
  const confirmMsg = hasDir
    ? `确定批量删除选中的 ${total} 项吗？\n${sampleText}\n警告：其中包含目录，将递归删除且无法恢复。`
    : `确定批量删除选中的 ${total} 项吗？\n${sampleText}`;
  const confirmed = await openConfirmModal({
    title: "确认批量删除",
    message: confirmMsg,
    confirmText: "确认删除",
    cancelText: "取消",
    danger: true,
  });
  if (!confirmed) return;

  const deviceId = state.fileDeviceId;
  const dirPath = state.filePath;
  const channel = activeFsChannel();
  const scrollSnap = captureFilesScroll();

  state.batchDeleting = true;
  state.batchDeleteProgress = `正在删除 0/${total}…`;
  renderBatchBar();

  let okCount = 0;
  let failCount = 0;
  let firstErr = null;

  try {
    for (let i = 0; i < targets.length; i += 1) {
      const entry = targets[i];
      state.batchDeleteProgress = `正在删除 ${i + 1}/${total}…`;
      renderBatchBar();
      try {
        if (channel === "proxy") {
          await api.proxyFsDelete(deviceId, entry.path, Boolean(entry.is_dir));
        } else {
          await api.fsDelete(deviceId, entry.path, Boolean(entry.is_dir));
        }
        okCount += 1;
        state.fileEntries = state.fileEntries.filter((e) => e.path !== entry.path);
        state.selectedFilePaths.delete(entry.path);
        pruneSelectedFilePaths();
        if (state.previewCtx?.entry?.path === entry.path) {
          closePreviewModal();
        }
        renderFiles();
        restoreFilesScroll(scrollSnap);
      } catch (err) {
        failCount += 1;
        if (!firstErr) firstErr = err;
      }
    }
  } finally {
    state.batchDeleting = false;
    state.batchDeleteProgress = "";
    renderBatchBar();
  }

  if (failCount === 0) {
    toast(`已删除 ${okCount} 项`);
  } else {
    toast(
      `已删除 ${okCount} 项，${failCount} 项失败：${humanizeError(firstErr, "部分删除失败")}`,
      okCount > 0 ? "warn" : "error",
    );
  }

  if (state.fileDeviceId === deviceId && state.filePath === dirPath) {
    await loadFileList(deviceId, dirPath, ++state.fileRequestSeq, channel, { preserveView: true });
  }
}

async function loadFileList(
  deviceId,
  path,
  reqSeq = ++state.fileRequestSeq,
  channel = activeFsChannel(),
  { rethrow = false, preserveView = false } = {},
  historyMode = preserveView ? "none" : "push",
) {
  const scrollSnap = preserveView ? captureFilesScroll() : null;
  const switchingLocation = deviceId !== state.fileDeviceId || path !== state.filePath;
  if (switchingLocation) {
    resetThumbEngine();
  }
  if (!preserveView) {
    if (switchingLocation) {
      state.selectedFilePaths.clear();
      state.lastSelectedIndex = -1;
      state.fileSearchQuery = "";
      const searchInput = $("fileSearchInput");
      if (searchInput) searchInput.value = "";
    }
    setFileLoading(true, "正在读取远端目录内容…", reqSeq);
    renderFiles();
  }
  beginBusy();
  try {
    const res = channel === "proxy"
      ? await api.proxyFsList(deviceId, path)
      : await api.fsList(deviceId, path);
    if (reqSeq !== state.fileRequestSeq) return;
    if (preserveView && (state.fileDeviceId !== deviceId || state.filePath !== path)) return;
    if (!preserveView) {
      setFileLoading(false, "", reqSeq);
    }
    state.filePath = path;
    syncFilesHistory(deviceId, path, historyMode);
    const rawEntries = Array.isArray(res?.entries) ? res.entries : Array.isArray(res) ? res : [];
    state.fileEntries = [...rawEntries].sort((a, b) => {
      const dirDiff = Number(Boolean(b.is_dir)) - Number(Boolean(a.is_dir));
      if (dirDiff !== 0) return dirDiff;
      return String(a.name || "").localeCompare(String(b.name || ""));
    });
    pruneSelectedFilePaths();
    renderFiles();
    if (preserveView && scrollSnap) {
      restoreFilesScroll(scrollSnap);
    }
  } catch (err) {
    if (reqSeq !== state.fileRequestSeq) return;
    if (rethrow) {
      throw err;
    }
    if (preserveView) {
      if (channel === "proxy" && err.status === 401) return;
      toast(`刷新目录失败：${humanizeError(err, "读取目录失败")}`, "warn");
      return;
    }
    setFileLoading(false, "", reqSeq);
    if (channel === "proxy" && err.status === 401) return;
    state.fileEntries = [];
    pruneSelectedFilePaths();
    renderFiles(`读取目录失败：${humanizeError(err, "读取目录失败")}`);
  } finally {
    endBusy();
  }
}

function shortcutIconSvg(kind) {
  if (kind === "drive") {
    return `<svg class="icon icon-xs" viewBox="0 0 24 24"><rect x="3" y="6" width="18" height="12" rx="2"/><path d="M7 14h.01M11 14h6"/></svg>`;
  }
  return `<svg class="icon icon-xs" viewBox="0 0 24 24"><path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V7Z"/></svg>`;
}

function fileTypeChipHtml(entry) {
  if (entry.is_dir) {
    return `<span class="file-type-chip is-folder" aria-hidden="true"><svg class="icon" viewBox="0 0 24 24"><path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V7Z"/></svg></span>`;
  }
  const kind = classifyPreviewKind(entry.name);
  if (kind === "video" || kind === "image") {
    const fallbackChip = kind === "video"
      ? `<span class="file-type-chip is-video" aria-hidden="true"><svg class="icon" viewBox="0 0 24 24"><rect x="3" y="5" width="14" height="14" rx="2"/><path d="M17 10l4-2.5v9L17 14"/></svg></span>`
      : `<span class="file-type-chip is-image" aria-hidden="true"><svg class="icon" viewBox="0 0 24 24"><rect x="3" y="4" width="18" height="16" rx="2"/><circle cx="8.5" cy="9.5" r="1.5"/><path d="M21 16l-5-5-8 8"/></svg></span>`;
    const channel = activeFsChannel();
    const thumbKey = state.fileDeviceId ? buildEntryCacheKey(channel, state.fileDeviceId, entry) : "";
    const cachedUrl = thumbKey ? thumbMemCache.get(thumbKey) : undefined;
    const failed = thumbKey ? Boolean(thumbFailedCache.get(thumbKey)) : false;
    const thumbUrl = !cachedUrl && !failed && thumbKey ? buildFsThumbUrl(entry, THUMB_MAX_DIM, { deviceId: state.fileDeviceId, channel }) : "";
    const pendingAttrs = thumbUrl
      ? ` data-thumb-pending="1" data-thumb-key="${escapeHtml(thumbKey)}" data-thumb-url="${escapeHtml(thumbUrl)}"`
      : "";
    const cachedImgHtml = cachedUrl
      ? `<img class="file-thumb-img is-loaded" src="${escapeHtml(cachedUrl)}" alt="" decoding="async" />`
      : "";
    const playBadgeHtml = kind === "video"
      ? `<span class="file-thumb-play" aria-hidden="true"><svg viewBox="0 0 12 12"><path d="M3.2 2.2v7.6L9.6 6 3.2 2.2Z"/></svg></span>`
      : "";
    return `<span class="file-thumb-slot is-${kind}${cachedUrl ? " has-thumb" : ""}" aria-hidden="true"${pendingAttrs}>${fallbackChip}${cachedImgHtml}${playBadgeHtml}</span>`;
  }
  if (kind === "audio") {
    return `<span class="file-type-chip is-audio" aria-hidden="true"><svg class="icon" viewBox="0 0 24 24"><path d="M9 18V5l12-2v13"/><circle cx="6" cy="18" r="3"/><circle cx="18" cy="16" r="3"/></svg></span>`;
  }
  if (kind === "pdf") {
    return `<span class="file-type-chip is-pdf" aria-hidden="true"><svg class="icon" viewBox="0 0 24 24"><path d="M14 3H7a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V8l-5-5Z"/><path d="M14 3v5h5"/><path d="M8 14h8M8 17h5"/></svg></span>`;
  }
  if (kind === "docx") {
    return `<span class="file-type-chip is-docx" aria-hidden="true"><svg class="icon" viewBox="0 0 24 24"><path d="M14 3H7a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V8l-5-5Z"/><path d="M14 3v5h5"/><path d="M8 13h8M8 16.5h6M8 9.5h2"/></svg></span>`;
  }
  if (kind === "xlsx") {
    return `<span class="file-type-chip is-xlsx" aria-hidden="true"><svg class="icon" viewBox="0 0 24 24"><rect x="4" y="4" width="16" height="16" rx="2"/><path d="M4 10h16M4 15h16M10 4v16"/></svg></span>`;
  }
  if (kind === "text") {
    return `<span class="file-type-chip is-text" aria-hidden="true"><svg class="icon" viewBox="0 0 24 24"><path d="M14 3H7a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V8l-5-5Z"/><path d="M14 3v5h5"/><path d="M9 13h6M9 16.5h4"/></svg></span>`;
  }
  return `<span class="file-type-chip" aria-hidden="true"><svg class="icon" viewBox="0 0 24 24"><path d="M14 3H7a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V8l-5-5Z"/><path d="M14 3v5h5"/></svg></span>`;
}

function previewKindLabel(kind) {
  switch (kind) {
    case "video":
      return "视频";
    case "audio":
      return "音频";
    case "image":
      return "图片";
    case "pdf":
      return "PDF";
    case "docx":
      return "DOCX";
    case "xlsx":
      return "XLSX";
    case "text":
      return "文本";
    default:
      return "预览";
  }
}

function getPreviewableEntries() {
  return getVisibleFileEntries().filter(
    (entry) => !entry.is_dir && classifyPreviewKind(entry.name) !== "none",
  );
}

function teardownPreviewMedia() {
  const ctx = state.previewCtx;
  if (!ctx) return;
  if (ctx.bufferTimer) {
    clearInterval(ctx.bufferTimer);
    ctx.bufferTimer = null;
  }
  if (ctx.abortController) {
    try {
      ctx.abortController.abort();
    } catch {
      // Ignore abort errors.
    }
    ctx.abortController = null;
  }
  if (typeof ctx.videoCleanup === "function") {
    ctx.videoCleanup();
    ctx.videoCleanup = null;
  }
  const body = $("previewModalBody");
  if (body) {
    body.querySelectorAll("video, audio").forEach((media) => {
      try {
        media.pause();
        media.removeAttribute("src");
        media.load();
      } catch {
        // Ignore teardown errors.
      }
    });
    body.querySelectorAll("iframe").forEach((frame) => {
      try {
        frame.src = "about:blank";
      } catch {
        // Ignore teardown errors.
      }
    });
    body.querySelectorAll("img").forEach((img) => {
      try {
        img.src = "";
      } catch {
        // Ignore teardown errors.
      }
    });
    body.innerHTML = "";
  }
}

function closePreviewModal() {
  teardownPreviewMedia();
  state.previewCtx = null;
  closeModal("filePreviewModal");
  resumeThumbLoads();
}

function filenameExt(name) {
  const base = String(name || "").split(/[/\\]/).pop()?.trim().toLowerCase() || "";
  const dotIdx = base.lastIndexOf(".");
  if (dotIdx < 0 || dotIdx === base.length - 1) return "";
  return base.slice(dotIdx + 1);
}

function absoluteUrl(url) {
  if (!url) return "";
  if (typeof window !== "undefined" && window.location?.origin) {
    try {
      return new URL(url, window.location.origin).toString();
    } catch {
      return url;
    }
  }
  return url;
}

function excelColLabel(index) {
  let n = index + 1;
  let label = "";
  while (n > 0) {
    const rem = (n - 1) % 26;
    label = String.fromCharCode(65 + rem) + label;
    n = Math.floor((n - 1) / 26);
  }
  return label;
}

function renderVideoPreview(body, entry, inlineUrl, ctx) {
  const ext = filenameExt(entry.name);
  const isFallbackCandidate = VIDEO_CODEC_FALLBACK_EXTS.has(ext);
  const mpegtsSupported = Boolean(
    typeof window !== "undefined" &&
    window.mpegts &&
    typeof window.mpegts.isSupported === "function" &&
    window.mpegts.isSupported(),
  );
  const strategy = chooseVideoPlaybackStrategy({
    ext,
    channel: ctx.channel,
    localFfmpegAvailable: state.localFfmpegAvailable,
    mpegtsSupported,
  });
  const canUseMpegts = strategy === "mpegts";
  const rawUrl = ctx.rawUrl || buildFsDownloadUrl(ctx.deviceId, entry.path, ctx.channel, { inline: false });
  const remuxUrl = inlineUrl.includes("?") ? `${inlineUrl}&compat=remux` : `${inlineUrl}?compat=remux`;
  const compatUrl = inlineUrl.includes("?") ? `${inlineUrl}&compat=1` : `${inlineUrl}?compat=1`;
  const initialVideoSrc =
    strategy === "compat_remux"
      ? remuxUrl
      : strategy === "compat_transcode"
        ? compatUrl
        : inlineUrl;
  const ratesHtml = VIDEO_PLAYBACK_RATES.map(
    (r) => `<button type="button" class="vp-speed-item${r === 1 ? " active" : ""}" data-playback-rate="${r}">${r}x</button>`,
  ).join("");
  const pipEnabled = Boolean(typeof document !== "undefined" && document.pictureInPictureEnabled);

  const formatVideoTime = (secs) => {
    if (!Number.isFinite(secs) || secs < 0) return "00:00";
    const total = Math.floor(secs);
    const h = Math.floor(total / 3600);
    const m = Math.floor((total % 3600) / 60);
    const s = total % 60;
    const pad = (n) => String(n).padStart(2, "0");
    return h > 0 ? `${h}:${pad(m)}:${pad(s)}` : `${pad(m)}:${pad(s)}`;
  };

  body.innerHTML = `
    <div class="preview-video-wrap">
      <div class="preview-video-stage is-controls-visible" id="previewVideoStage">
        <video id="previewVideo" class="preview-video-el" playsinline preload="auto"${canUseMpegts ? "" : ` src="${escapeHtml(initialVideoSrc)}"`}></video>
        <div class="vp-resume-pill" id="vpResumePill" hidden>
          <span id="vpResumeText">已续播至 00:00</span>
          <button type="button" class="vp-resume-restart" id="vpRestartBtn">从头播放</button>
        </div>
        <div class="vp-seek-hud" id="vpSeekHud" hidden aria-live="polite"></div>
        <div class="preview-buffer-overlay" id="previewBufferOverlay" hidden>
          <div class="preview-buffer-pill">
            <span class="btn-spinner" aria-hidden="true"></span>
            <span id="previewBufferOverlayText">正在自动缓冲…</span>
          </div>
        </div>
        <div class="vp-controls" id="vpControls">
          <div class="vp-progress-wrap" id="vpProgressWrap" role="slider" aria-label="播放进度" aria-valuemin="0" aria-valuemax="100" aria-valuenow="0" tabindex="0">
            <div class="vp-progress-track">
              <div class="vp-progress-buffered" id="vpProgressBuffered"></div>
              <div class="vp-progress-played" id="vpProgressPlayed" style="width:0%;"></div>
              <div class="vp-progress-thumb" id="vpProgressThumb" style="left:0%;"></div>
            </div>
          </div>
          <div class="vp-controls-row">
            <div class="vp-controls-left">
              <button type="button" class="vp-btn" id="vpPlayBtn" aria-label="播放/暂停" title="播放/暂停 (Space)">
                <svg class="vp-icon" id="vpPlayIcon" viewBox="0 0 24 24"><path d="M8 5v14l11-7z" fill="currentColor" stroke="none"/></svg>
              </button>
              <span class="vp-time tabular" id="vpTimeLabel">00:00 / 00:00</span>
              <div class="vp-vol-group">
                <button type="button" class="vp-btn" id="vpMuteBtn" aria-label="静音" title="静音 (M)">
                  <svg class="vp-icon" id="vpVolIcon" viewBox="0 0 24 24"><path d="M11 5L6 9H2v6h4l5 4V5z"/><path d="M15.54 8.46a5 5 0 0 1 0 7.07"/><path d="M19.07 4.93a10 10 0 0 1 0 14.14"/></svg>
                </button>
                <input type="range" class="vp-volume" id="vpVolume" min="0" max="1" step="0.05" value="1" aria-label="音量" />
              </div>
            </div>
            <div class="vp-controls-right">
              <div class="vp-speed-wrap">
                <button type="button" class="vp-speed-btn tabular" id="vpSpeedBtn" aria-label="播放倍速" aria-expanded="false">1x</button>
                <div class="vp-speed-menu" id="vpSpeedMenu" role="menu" hidden>
                  ${ratesHtml}
                </div>
              </div>
              <button type="button" class="vp-btn vp-pip-btn" id="vpPipBtn" aria-label="画中画" title="画中画"${pipEnabled ? "" : " hidden"}>
                <svg class="vp-icon" viewBox="0 0 24 24"><rect x="3" y="5" width="18" height="14" rx="2"/><rect x="12" y="11" width="7" height="5" rx="1" fill="currentColor" stroke="none"/></svg>
                <span class="vp-pip-label">画中画</span>
              </button>
              <button type="button" class="vp-btn" id="vpFullscreenBtn" aria-label="全屏" title="全屏 (F)">
                <svg class="vp-icon" id="vpFsIcon" viewBox="0 0 24 24"><path d="M8 3H5a2 2 0 0 0-2 2v3m18 0V5a2 2 0 0 0-2-2h-3m0 18h3a2 2 0 0 0 2-2v-3M3 16v3a2 2 0 0 0 2 2h3"/></svg>
              </button>
            </div>
          </div>
        </div>
      </div>
      <div class="preview-codec-hint" id="previewCodecHint" hidden>
        <div class="preview-codec-hint-body">
          <div class="preview-codec-hint-title" id="previewCodecHintTitle">检测到视频无画面或编码不受支持</div>
          <div class="preview-codec-hint-desc" id="previewCodecHintDesc">
            4K HEVC (H.265)、.ts / .mkv 等高规格封装可能因浏览器解码限制出现仅有声音无画面。可切换兼容转码播放，或复制直链用本地播放器串流。
          </div>
        </div>
        <div class="btn-group">
          <button type="button" class="btn btn-sm btn-primary" id="btnPreviewCompatPlay">开启兼容转码播放 (修复无画面)</button>
          <button type="button" class="btn btn-sm preview-ghost-btn" id="btnPreviewCopyStreamUrl">复制直链 (VLC / PotPlayer)</button>
          <a href="${escapeHtml(rawUrl)}" download="${escapeHtml(entry.name)}" class="btn btn-sm preview-ghost-btn">下载文件</a>
        </div>
      </div>
    </div>
  `;

  const stage = $("previewVideoStage");
  const video = $("previewVideo");
  const overlay = $("previewBufferOverlay");
  const overlayText = $("previewBufferOverlayText");
  const progressWrap = $("vpProgressWrap");
  const progressBuffered = $("vpProgressBuffered");
  const progressPlayed = $("vpProgressPlayed");
  const progressThumb = $("vpProgressThumb");
  const playBtn = $("vpPlayBtn");
  const playIcon = $("vpPlayIcon");
  const timeLabel = $("vpTimeLabel");
  const muteBtn = $("vpMuteBtn");
  const volIcon = $("vpVolIcon");
  const volumeSlider = $("vpVolume");
  const speedBtn = $("vpSpeedBtn");
  const speedMenu = $("vpSpeedMenu");
  const pipBtn = $("vpPipBtn");
  const resumePill = $("vpResumePill");
  const resumeText = $("vpResumeText");
  const restartBtn = $("vpRestartBtn");
  const seekHud = $("vpSeekHud");
  const fullscreenBtn = $("vpFullscreenBtn");
  const fsIcon = $("vpFsIcon");
  const codecHint = $("previewCodecHint");
  const codecHintTitle = $("previewCodecHintTitle");
  const codecHintDesc = $("previewCodecHintDesc");
  const compatPlayBtn = $("btnPreviewCompatPlay");
  const copyStreamBtn = $("btnPreviewCopyStreamUrl");
  if (!video) return;

  let isAutoBuffering = false;
  let guardPaused = false;
  let shouldResume = false;
  let canPlayThroughSeen = false;
  let trackCheckTimer = null;
  let hideControlsTimer = null;
  let resumeFadeTimer = null;
  let seekHudTimer = null;
  let touchSingleTapTimer = null;
  let lastTouchTapTime = 0;
  let lastTouchTapSide = "";
  let lastResumeSavedAt = 0;
  let resumeApplied = false;
  let isScrubbing = false;
  let lastPointerType = "";
  let compatMode = strategy === "compat_transcode";
  let tsPlayer = null;

  const hideResumePill = () => {
    if (resumeFadeTimer) {
      clearTimeout(resumeFadeTimer);
      resumeFadeTimer = null;
    }
    if (resumePill) {
      resumePill.classList.remove("is-fading");
      resumePill.hidden = true;
    }
  };

  const showResumePill = (posSecs) => {
    if (!resumePill || !resumeText) return;
    resumeText.textContent = `已续播至 ${formatVideoTime(posSecs)}`;
    resumePill.classList.remove("is-fading");
    resumePill.hidden = false;
    if (resumeFadeTimer) clearTimeout(resumeFadeTimer);
    resumeFadeTimer = setTimeout(() => {
      if (!resumePill) return;
      resumePill.classList.add("is-fading");
      resumeFadeTimer = setTimeout(() => {
        resumeFadeTimer = null;
        if (resumePill) {
          resumePill.hidden = true;
          resumePill.classList.remove("is-fading");
        }
      }, 320);
    }, 5000);
  };

  const persistResumePosition = (force = false) => {
    const now = Date.now();
    if (!force && now - lastResumeSavedAt < 4000) return;
    const cur = Number(video.currentTime);
    const dur = Number(video.duration);
    if (!Number.isFinite(cur) || cur < 0) return;
    lastResumeSavedAt = now;
    saveVideoResumePosition(ctx.deviceId, entry, cur, Number.isFinite(dur) ? dur : 0, now);
  };

  const showSeekHud = (side, label) => {
    if (!seekHud) return;
    seekHud.textContent = label;
    seekHud.className = `vp-seek-hud is-${side}`;
    seekHud.hidden = false;
    if (seekHudTimer) clearTimeout(seekHudTimer);
    seekHudTimer = setTimeout(() => {
      seekHudTimer = null;
      if (seekHud) seekHud.hidden = true;
    }, 750);
  };

  const syncPipState = () => {
    if (!pipBtn) return;
    const active = Boolean(document.pictureInPictureElement && document.pictureInPictureElement === video);
    pipBtn.classList.toggle("active", active);
    pipBtn.setAttribute("aria-pressed", active ? "true" : "false");
  };

  const onPipClick = async (e) => {
    e?.stopPropagation?.();
    if (!document.pictureInPictureEnabled) return;
    try {
      if (document.pictureInPictureElement === video) {
        await document.exitPictureInPicture();
      } else if (typeof video.requestPictureInPicture === "function") {
        await video.requestPictureInPicture();
      }
    } catch {
      toast("当前视频暂不支持画中画模式", "warn");
    }
    syncPipState();
    bumpControls();
  };

  const onRestartFromBeginning = (e) => {
    e?.stopPropagation?.();
    video.currentTime = 0;
    clearVideoResumePosition(ctx.deviceId, entry);
    lastResumeSavedAt = Date.now();
    hideResumePill();
    updateBufferHud();
    if (video.paused) {
      video.play()?.catch(() => {});
    }
  };

  const setControlsVisible = (visible) => {
    if (!stage) return;
    stage.classList.toggle("is-controls-visible", visible);
  };

  const bumpControls = () => {
    setControlsVisible(true);
    if (hideControlsTimer) {
      clearTimeout(hideControlsTimer);
      hideControlsTimer = null;
    }
    if (!video.paused && (!speedMenu || speedMenu.hidden) && !isScrubbing) {
      hideControlsTimer = setTimeout(() => {
        if (!video.paused && (!speedMenu || speedMenu.hidden) && !isScrubbing) {
          setControlsVisible(false);
        }
      }, 3000);
    }
  };

  const syncPlayIcon = () => {
    if (!playIcon) return;
    playIcon.innerHTML = video.paused || video.ended
      ? '<path d="M8 5v14l11-7z" fill="currentColor" stroke="none"/>'
      : '<rect x="6" y="5" width="4" height="14" rx="1" fill="currentColor" stroke="none"/><rect x="14" y="5" width="4" height="14" rx="1" fill="currentColor" stroke="none"/>';
  };

  const syncVolumeUi = () => {
    const muted = video.muted || video.volume === 0;
    if (volumeSlider) volumeSlider.value = muted ? "0" : String(video.volume);
    if (volIcon) {
      volIcon.innerHTML = muted
        ? '<path d="M11 5L6 9H2v6h4l5 4V5z"/><line x1="23" y1="9" x2="17" y2="15"/><line x1="17" y1="9" x2="23" y2="15"/>'
        : '<path d="M11 5L6 9H2v6h4l5 4V5z"/><path d="M15.54 8.46a5 5 0 0 1 0 7.07"/><path d="M19.07 4.93a10 10 0 0 1 0 14.14"/>';
    }
  };

  const syncFullscreenIcon = () => {
    if (!fsIcon) return;
    const isFs = Boolean(document.fullscreenElement || document.webkitFullscreenElement);
    fsIcon.innerHTML = isFs
      ? '<path d="M8 3v3a2 2 0 0 1-2 2H3m18 0h-3a2 2 0 0 1-2-2V3m0 18v-3a2 2 0 0 1 2-2h3M3 16h3a2 2 0 0 1 2 2v3"/>'
      : '<path d="M8 3H5a2 2 0 0 0-2 2v3m18 0V5a2 2 0 0 0-2-2h-3m0 18h3a2 2 0 0 0 2-2v-3M3 16v3a2 2 0 0 0 2 2h3"/>';
  };

  const togglePlayPause = () => {
    if (video.ended) {
      video.currentTime = 0;
      video.play()?.catch(() => {});
    } else if (video.paused) {
      video.play()?.catch(() => {});
    } else {
      video.pause();
    }
    syncPlayIcon();
    bumpControls();
  };

  const toggleFullscreen = () => {
    const fsTarget = stage || video;
    if (document.fullscreenElement || document.webkitFullscreenElement) {
      (document.exitFullscreen || document.webkitExitFullscreen)?.call(document)?.catch?.(() => {});
    } else if (fsTarget.requestFullscreen) {
      fsTarget.requestFullscreen().catch(() => {
        video.webkitEnterFullscreen?.();
      });
    } else if (fsTarget.webkitRequestFullscreen) {
      fsTarget.webkitRequestFullscreen();
    } else if (video.webkitEnterFullscreen) {
      video.webkitEnterFullscreen();
    }
    bumpControls();
  };

  const destroyMpegtsPlayer = () => {
    if (!tsPlayer) return;
    try {
      tsPlayer.pause?.();
    } catch {
      // Ignore pause errors.
    }
    try {
      tsPlayer.unload();
    } catch {
      // Ignore unload errors.
    }
    try {
      tsPlayer.detachMediaElement();
    } catch {
      // Ignore detach errors.
    }
    try {
      tsPlayer.destroy();
    } catch {
      // Ignore destroy errors.
    }
    tsPlayer = null;
  };

  const showCodecHint = (title, desc) => {
    if (!codecHint) return;
    if (title && codecHintTitle) codecHintTitle.textContent = title;
    if (desc && codecHintDesc) codecHintDesc.textContent = desc;
    codecHint.hidden = false;
  };

  const hideCodecHint = () => {
    if (codecHint) codecHint.hidden = true;
  };

  const checkVideoTrackPresence = () => {
    if (video.videoWidth > 0 && video.videoHeight > 0) {
      hideCodecHint();
      return;
    }
    const explicitEmptyTracks = Boolean(
      video.videoTracks && typeof video.videoTracks.length === "number" && video.videoTracks.length === 0,
    );
    if (video.videoWidth === 0 && (explicitEmptyTracks || video.readyState >= 2)) {
      if (
        shouldAutoSwitchToCompat({
          channel: ctx.channel,
          localFfmpegAvailable: state.localFfmpegAvailable,
          compatMode,
        })
      ) {
        switchToCompatPlayback({ auto: true });
        return;
      }
      showCodecHint(
        compatMode
          ? "兼容转码模式仍未检测到视频画面"
          : isFallbackCandidate
            ? `检测到 .${ext} 视频轨为空或无法原生解码`
            : "检测到有声无画面（可能为 4K HEVC / H.265 编码）",
        compatMode
          ? "远端可能未安装转码组件或编码不受支持。可复制直链粘贴到 VLC / PotPlayer 无损串流，或直接下载。"
          : "浏览器未能解码出视频画面。点击「开启兼容转码播放 (修复无画面)」可切换兼容流，或复制直链用 VLC / PotPlayer 播放。",
      );
    }
  };

  const scheduleTrackCheck = (delayMs = 1500) => {
    if (trackCheckTimer) clearTimeout(trackCheckTimer);
    trackCheckTimer = setTimeout(() => {
      trackCheckTimer = null;
      if (state.previewCtx !== ctx) return;
      checkVideoTrackPresence();
    }, delayMs);
  };

  const switchToCompatPlayback = ({ auto = false } = {}) => {
    if (compatMode) return;
    compatMode = true;
    if (trackCheckTimer) {
      clearTimeout(trackCheckTimer);
      trackCheckTimer = null;
    }
    destroyMpegtsPlayer();
    hideCodecHint();
    if (compatPlayBtn) {
      compatPlayBtn.disabled = true;
      compatPlayBtn.textContent = auto ? "已自动启用兼容解码" : "已开启兼容转码";
    }
    if (auto) {
      toast("已自动启用本机兼容解码（4K/HEVC → H.264）", "info");
    }
    try {
      video.pause();
      video.removeAttribute("src");
      video.src = compatUrl;
      video.load();
      video.play()?.catch(() => {});
    } catch {
      // Ignore playback start errors.
    }
    if (!ctx.bufferTimer) {
      ctx.bufferTimer = setInterval(updateBufferHud, 250);
    }
    scheduleTrackCheck(1500);
  };

  if (canUseMpegts) {
    try {
      tsPlayer = window.mpegts.createPlayer(
        { type: "mpegts", isLive: false, url: inlineUrl },
        {
          enableWorker: false,
          enableStashBuffer: true,
          stashInitialSize: 64 * 1024,
          autoCleanupSourceBuffer: true,
          autoCleanupMaxBackwardDuration: 30,
          autoCleanupMinBackwardDuration: 15,
          fixAudioTimestampGap: true,
          lazyLoad: false,
        },
      );
      tsPlayer.attachMediaElement(video);
      if (window.mpegts.Events?.ERROR && typeof tsPlayer.on === "function") {
        tsPlayer.on(window.mpegts.Events.ERROR, () => {
          if (state.previewCtx !== ctx || compatMode) return;
          if (
            shouldAutoSwitchToCompat({
              channel: ctx.channel,
              localFfmpegAvailable: state.localFfmpegAvailable,
              compatMode,
            })
          ) {
            switchToCompatPlayback({ auto: true });
            return;
          }
          showCodecHint(
            `MPEG-TS 播放异常 (.${ext})`,
            "该 .ts / .m2ts 流可能包含 HEVC 或 AC-3 音视频轨。可尝试开启兼容转码播放，或复制直链用 VLC / PotPlayer 播放。",
          );
        });
      }
      tsPlayer.load();
    } catch {
      destroyMpegtsPlayer();
      video.src = inlineUrl;
    }
  }

  const updateBufferHud = () => {
    const current = Number(video.currentTime) || 0;
    const duration = Number(video.duration);
    const total = Number.isFinite(duration) && duration > 0 ? duration : 0;
    const ahead = computeBufferedAhead(video.buffered, current);

    if (overlayText && isAutoBuffering) {
      overlayText.textContent = `正在自动缓冲… (${ahead.toFixed(1)}s / ${AUTO_BUFFER_RESUME_SECS.toFixed(1)}s)`;
    }

    if (timeLabel) {
      timeLabel.textContent = `${formatVideoTime(current)} / ${total > 0 ? formatVideoTime(total) : "--:--"}`;
    }

    const playheadPct = total > 0 ? Math.min(100, Math.max(0, (current / total) * 100)) : 0;
    if (!isScrubbing) {
      if (progressPlayed) progressPlayed.style.width = `${playheadPct.toFixed(2)}%`;
      if (progressThumb) progressThumb.style.left = `${playheadPct.toFixed(2)}%`;
      if (progressWrap) progressWrap.setAttribute("aria-valuenow", String(Math.round(playheadPct)));
    }

    if (progressBuffered) {
      let rangeHtml = "";
      if (total > 0 && video.buffered) {
        for (let i = 0; i < video.buffered.length; i += 1) {
          const s = (video.buffered.start(i) / total) * 100;
          const e = (video.buffered.end(i) / total) * 100;
          rangeHtml += `<div class="vp-progress-range" style="left:${Math.max(0, s).toFixed(2)}%;width:${Math.max(0, e - s).toFixed(2)}%;"></div>`;
        }
      }
      progressBuffered.innerHTML = rangeHtml;
    }

    if (isAutoBuffering) {
      const nearEnd = total > 0 && current + ahead >= total - 0.5;
      if (ahead >= AUTO_BUFFER_RESUME_SECS || canPlayThroughSeen || nearEnd) {
        isAutoBuffering = false;
        if (overlay) overlay.hidden = true;
        if (shouldResume && video.paused) {
          shouldResume = false;
          guardPaused = false;
          video.play()?.catch(() => {});
        }
      }
    }
  };

  const seekFromClientX = (clientX) => {
    if (!progressWrap) return;
    const duration = Number(video.duration);
    if (!Number.isFinite(duration) || duration <= 0) return;
    const rect = progressWrap.getBoundingClientRect();
    if (rect.width <= 0) return;
    const frac = Math.min(1, Math.max(0, (clientX - rect.left) / rect.width));
    const pct = (frac * 100).toFixed(2);
    if (progressPlayed) progressPlayed.style.width = `${pct}%`;
    if (progressThumb) progressThumb.style.left = `${pct}%`;
    progressWrap.setAttribute("aria-valuenow", String(Math.round(frac * 100)));
    video.currentTime = frac * duration;
    if (timeLabel) timeLabel.textContent = `${formatVideoTime(frac * duration)} / ${formatVideoTime(duration)}`;
  };

  const onProgressPointerDown = (e) => {
    if (e.pointerType === "mouse" && e.button !== 0) return;
    e.preventDefault();
    isScrubbing = true;
    try {
      progressWrap?.setPointerCapture?.(e.pointerId);
    } catch {
      // Ignore synthetic or unsupported pointer capture errors.
    }
    seekFromClientX(e.clientX);
    bumpControls();
  };

  const onProgressPointerMove = (e) => {
    if (!isScrubbing) return;
    seekFromClientX(e.clientX);
  };

  const onProgressPointerUp = (e) => {
    if (!isScrubbing) return;
    isScrubbing = false;
    try {
      if (progressWrap?.hasPointerCapture?.(e.pointerId)) {
        progressWrap.releasePointerCapture(e.pointerId);
      }
    } catch {
      // Ignore pointer capture release errors.
    }
    seekFromClientX(e.clientX);
    bumpControls();
  };

  const onProgressPointerCancel = (e) => {
    if (!isScrubbing) return;
    isScrubbing = false;
    try {
      if (progressWrap?.hasPointerCapture?.(e.pointerId)) {
        progressWrap.releasePointerCapture(e.pointerId);
      }
    } catch {
      // Ignore pointer capture release errors.
    }
    updateBufferHud();
    bumpControls();
  };

  const onWaiting = () => {
    if (video.ended) return;
    // Do not hard-pause before the first frame has started playing; let the browser
    // render frame 0 immediately and keep buffering smoothly in the background.
    if (video.currentTime > 0) {
      isAutoBuffering = true;
      canPlayThroughSeen = false;
      if (!video.paused) {
        shouldResume = true;
        guardPaused = true;
        try {
          video.pause();
        } catch {
          guardPaused = false;
        }
      }
      if (overlay) overlay.hidden = false;
    } else if (video.readyState < 2) {
      if (overlay) overlay.hidden = false;
      if (overlayText) overlayText.textContent = "正在加载首帧…";
    }
    updateBufferHud();
  };

  const onPause = () => {
    syncPlayIcon();
    setControlsVisible(true);
    persistResumePosition(true);
    if (guardPaused) {
      guardPaused = false;
      return;
    }
    shouldResume = false;
  };

  const onTimeUpdate = () => {
    updateBufferHud();
    persistResumePosition(false);
  };

  const onPlaying = () => {
    isAutoBuffering = false;
    guardPaused = false;
    if (overlay) overlay.hidden = true;
    syncPlayIcon();
    bumpControls();
    if (video.videoWidth > 0 && video.videoHeight > 0) {
      hideCodecHint();
    } else if (video.videoWidth === 0) {
      checkVideoTrackPresence();
      scheduleTrackCheck(1500);
    }
    updateBufferHud();
  };

  const onLoadedMetadata = () => {
    if (!resumeApplied) {
      const dur = Number(video.duration);
      const savedPos = getVideoResumePosition(ctx.deviceId, entry);
      if (savedPos > 5 && Number.isFinite(dur) && dur > 0 && savedPos < dur - 10) {
        resumeApplied = true;
        try {
          video.currentTime = savedPos;
          showResumePill(savedPos);
        } catch {
          // Ignore seek errors on unseekable streams.
        }
      } else if (Number.isFinite(dur) && dur > 0) {
        resumeApplied = true;
      }
    }
    updateBufferHud();
    if (video.videoWidth > 0 && video.videoHeight > 0) {
      hideCodecHint();
    } else if (video.videoWidth === 0) {
      scheduleTrackCheck(isFallbackCandidate ? 650 : 1500);
    }
  };

  const onLoadedData = () => {
    if (video.currentTime === 0 && video.readyState >= 2) {
      isAutoBuffering = false;
      if (overlay) overlay.hidden = true;
    }
    updateBufferHud();
    if (video.videoWidth > 0 && video.videoHeight > 0) {
      hideCodecHint();
    } else if (video.videoWidth === 0) {
      scheduleTrackCheck(isFallbackCandidate ? 650 : 1200);
    }
  };

  const onCanPlay = () => {
    if (video.currentTime === 0) {
      isAutoBuffering = false;
      if (overlay) overlay.hidden = true;
    }
    onLoadedMetadata();
  };

  const onResize = () => {
    if (video.videoWidth > 0 && video.videoHeight > 0) {
      hideCodecHint();
    }
  };

  const onCanPlayThrough = () => {
    canPlayThroughSeen = true;
    updateBufferHud();
  };

  const onError = () => {
    if (
      shouldAutoSwitchToCompat({
        channel: ctx.channel,
        localFfmpegAvailable: state.localFfmpegAvailable,
        compatMode,
      })
    ) {
      switchToCompatPlayback({ auto: true });
      return;
    }
    isAutoBuffering = false;
    if (trackCheckTimer) {
      clearTimeout(trackCheckTimer);
      trackCheckTimer = null;
    }
    if (ctx.bufferTimer) {
      clearInterval(ctx.bufferTimer);
      ctx.bufferTimer = null;
    }
    if (overlay) overlay.hidden = true;
    showCodecHint(
      isFallbackCandidate
        ? `当前浏览器不支持在线解码 .${ext} 封装或编码格式`
        : "视频无法在浏览器内直接解码播放",
      "可尝试「开启兼容转码播放 (修复无画面)」，或复制直链粘贴到 VLC / PotPlayer 进行流媒体播放。",
    );
  };

  const onCopyStreamUrl = async () => {
    const streamUrl = absoluteUrl(inlineUrl);
    if (!streamUrl) return;
    try {
      await copyText(streamUrl);
      toast(
        ctx.channel === "proxy"
          ? "流媒体直链已复制（包含 Master Token，请勿外传）"
          : "流媒体直链已复制，可直接粘贴到 VLC / PotPlayer 播放",
        ctx.channel === "proxy" ? "warn" : "success",
      );
    } catch {
      toast("浏览器拒绝剪贴板访问，请右键下载按钮复制", "warn");
    }
  };

  const onSpeedToggle = (e) => {
    e.stopPropagation();
    if (!speedMenu) return;
    const willShow = speedMenu.hidden;
    speedMenu.hidden = !willShow;
    speedBtn?.setAttribute("aria-expanded", String(willShow));
    bumpControls();
  };

  const onRateClick = (e) => {
    const chip = e.target.closest("[data-playback-rate]");
    if (!chip) return;
    e.stopPropagation();
    const rate = Number(chip.dataset.playbackRate);
    if (!Number.isFinite(rate) || rate <= 0) return;
    video.playbackRate = rate;
    if (speedBtn) speedBtn.textContent = `${rate}x`;
    body.querySelectorAll("[data-playback-rate]").forEach((el) => {
      el.classList.toggle("active", el === chip);
    });
    if (speedMenu) speedMenu.hidden = true;
    speedBtn?.setAttribute("aria-expanded", "false");
    bumpControls();
  };

  const onMuteClick = () => {
    video.muted = !video.muted;
    if (!video.muted && video.volume === 0) video.volume = 0.8;
    syncVolumeUi();
    bumpControls();
  };

  const onVolumeInput = () => {
    if (!volumeSlider) return;
    const v = Number(volumeSlider.value);
    if (!Number.isFinite(v)) return;
    video.volume = Math.min(1, Math.max(0, v));
    video.muted = video.volume === 0;
    syncVolumeUi();
    bumpControls();
  };

  const onVideoPointerDown = (e) => {
    lastPointerType = e.pointerType || "";
  };

  const onVideoClick = (e) => {
    if (speedMenu && !speedMenu.hidden) {
      speedMenu.hidden = true;
      speedBtn?.setAttribute("aria-expanded", "false");
      return;
    }
    const ptrType = e.pointerType || lastPointerType;
    const isTouch = ptrType === "touch" || (!ptrType && Boolean(window.matchMedia?.("(pointer: coarse)")?.matches));
    if (isTouch) {
      const rect = (stage || video).getBoundingClientRect();
      const relX = rect.width > 0 ? (e.clientX - rect.left) / rect.width : 0.5;
      const side = relX <= 0.35 ? "left" : relX >= 0.65 ? "right" : "center";
      const now = Date.now();
      if (side !== "center" && lastTouchTapSide === side && now - lastTouchTapTime <= 320) {
        if (touchSingleTapTimer) {
          clearTimeout(touchSingleTapTimer);
          touchSingleTapTimer = null;
        }
        lastTouchTapTime = 0;
        lastTouchTapSide = "";
        const delta = side === "left" ? -10 : 10;
        const dur = Number.isFinite(video.duration) && video.duration > 0 ? video.duration : Infinity;
        video.currentTime = Math.max(0, Math.min(dur, (video.currentTime || 0) + delta));
        showSeekHud(side, side === "left" ? "-10 秒" : "+10 秒");
        updateBufferHud();
        return;
      }
      lastTouchTapTime = now;
      lastTouchTapSide = side;
      if (touchSingleTapTimer) clearTimeout(touchSingleTapTimer);
      const toggleTouchControls = () => {
        touchSingleTapTimer = null;
        const visible = stage?.classList.contains("is-controls-visible");
        if (visible && !video.paused) {
          setControlsVisible(false);
        } else {
          bumpControls();
        }
      };
      if (side === "center") {
        toggleTouchControls();
      } else {
        touchSingleTapTimer = setTimeout(toggleTouchControls, 220);
      }
      return;
    }
    togglePlayPause();
  };

  const onVideoDblClick = () => {
    if (lastPointerType === "touch") return;
    toggleFullscreen();
  };

  const onBodyOutsideClick = (e) => {
    if (speedMenu && !speedMenu.hidden && !e.target?.closest?.(".vp-speed-wrap")) {
      speedMenu.hidden = true;
      speedBtn?.setAttribute("aria-expanded", "false");
    }
  };

  const onCompatPlayClick = () => switchToCompatPlayback();

  const onStageMouseMove = () => bumpControls();
  const onStageMouseLeave = () => {
    if (!video.paused && (!speedMenu || speedMenu.hidden) && !isScrubbing) {
      setControlsVisible(false);
    }
  };

  const onVideoKeyDown = (e) => {
    if (state.previewCtx !== ctx) return;
    const tag = e.target?.tagName;
    if (tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT") return;
    if (e.key === "Escape" && speedMenu && !speedMenu.hidden) {
      e.preventDefault();
      e.stopPropagation();
      speedMenu.hidden = true;
      speedBtn?.setAttribute("aria-expanded", "false");
      return;
    }
    const inStage = Boolean(stage && e.target instanceof Node && stage.contains(e.target));
    const isFs = Boolean(document.fullscreenElement || document.webkitFullscreenElement);
    if (e.key === " " || e.key === "k" || e.key === "K") {
      if (e.key === " " && (tag === "BUTTON" || tag === "A") && !inStage) return;
      e.preventDefault();
      togglePlayPause();
    } else if (e.key === "f" || e.key === "F") {
      e.preventDefault();
      toggleFullscreen();
    } else if (e.key === "m" || e.key === "M") {
      e.preventDefault();
      onMuteClick();
    } else if (e.key === "ArrowLeft" && (isFs || e.target === progressWrap)) {
      e.preventDefault();
      e.stopPropagation();
      video.currentTime = Math.max(0, (video.currentTime || 0) - 5);
      bumpControls();
    } else if (e.key === "ArrowRight" && (isFs || e.target === progressWrap)) {
      e.preventDefault();
      e.stopPropagation();
      const dur = Number.isFinite(video.duration) ? video.duration : Infinity;
      video.currentTime = Math.min(dur, (video.currentTime || 0) + 5);
      bumpControls();
    } else if (e.key === "ArrowUp") {
      e.preventDefault();
      video.muted = false;
      video.volume = Math.min(1, Number((video.volume + 0.1).toFixed(2)));
      syncVolumeUi();
      bumpControls();
    } else if (e.key === "ArrowDown") {
      e.preventDefault();
      video.volume = Math.max(0, Number((video.volume - 0.1).toFixed(2)));
      video.muted = video.volume === 0;
      syncVolumeUi();
      bumpControls();
    }
  };

  video.addEventListener("waiting", onWaiting);
  video.addEventListener("pause", onPause);
  video.addEventListener("playing", onPlaying);
  video.addEventListener("ended", onPause);
  video.addEventListener("progress", updateBufferHud);
  video.addEventListener("timeupdate", onTimeUpdate);
  video.addEventListener("loadedmetadata", onLoadedMetadata);
  video.addEventListener("loadeddata", onLoadedData);
  video.addEventListener("canplay", onCanPlay);
  video.addEventListener("resize", onResize);
  video.addEventListener("canplaythrough", onCanPlayThrough);
  video.addEventListener("error", onError);
  video.addEventListener("pointerdown", onVideoPointerDown);
  video.addEventListener("click", onVideoClick);
  video.addEventListener("dblclick", onVideoDblClick);
  video.addEventListener("enterpictureinpicture", syncPipState);
  video.addEventListener("leavepictureinpicture", syncPipState);
  stage?.addEventListener("mousemove", onStageMouseMove);
  stage?.addEventListener("mouseleave", onStageMouseLeave);
  playBtn?.addEventListener("click", togglePlayPause);
  muteBtn?.addEventListener("click", onMuteClick);
  volumeSlider?.addEventListener("input", onVolumeInput);
  speedBtn?.addEventListener("click", onSpeedToggle);
  pipBtn?.addEventListener("click", onPipClick);
  restartBtn?.addEventListener("click", onRestartFromBeginning);
  fullscreenBtn?.addEventListener("click", toggleFullscreen);
  progressWrap?.addEventListener("pointerdown", onProgressPointerDown);
  progressWrap?.addEventListener("pointermove", onProgressPointerMove);
  progressWrap?.addEventListener("pointerup", onProgressPointerUp);
  progressWrap?.addEventListener("pointercancel", onProgressPointerCancel);
  document.addEventListener("fullscreenchange", syncFullscreenIcon);
  document.addEventListener("webkitfullscreenchange", syncFullscreenIcon);
  document.addEventListener("keydown", onVideoKeyDown);
  body.addEventListener("click", onRateClick);
  body.addEventListener("click", onBodyOutsideClick);
  compatPlayBtn?.addEventListener("click", onCompatPlayClick);
  copyStreamBtn?.addEventListener("click", onCopyStreamUrl);

  ctx.bufferTimer = setInterval(updateBufferHud, 250);
  ctx.videoCleanup = () => {
    persistResumePosition(true);
    if (trackCheckTimer) {
      clearTimeout(trackCheckTimer);
      trackCheckTimer = null;
    }
    if (hideControlsTimer) {
      clearTimeout(hideControlsTimer);
      hideControlsTimer = null;
    }
    if (resumeFadeTimer) {
      clearTimeout(resumeFadeTimer);
      resumeFadeTimer = null;
    }
    if (seekHudTimer) {
      clearTimeout(seekHudTimer);
      seekHudTimer = null;
    }
    if (touchSingleTapTimer) {
      clearTimeout(touchSingleTapTimer);
      touchSingleTapTimer = null;
    }
    destroyMpegtsPlayer();
    video.removeEventListener("waiting", onWaiting);
    video.removeEventListener("pause", onPause);
    video.removeEventListener("playing", onPlaying);
    video.removeEventListener("ended", onPause);
    video.removeEventListener("progress", updateBufferHud);
    video.removeEventListener("timeupdate", onTimeUpdate);
    video.removeEventListener("loadedmetadata", onLoadedMetadata);
    video.removeEventListener("loadeddata", onLoadedData);
    video.removeEventListener("canplay", onCanPlay);
    video.removeEventListener("resize", onResize);
    video.removeEventListener("canplaythrough", onCanPlayThrough);
    video.removeEventListener("error", onError);
    video.removeEventListener("pointerdown", onVideoPointerDown);
    video.removeEventListener("click", onVideoClick);
    video.removeEventListener("dblclick", onVideoDblClick);
    video.removeEventListener("enterpictureinpicture", syncPipState);
    video.removeEventListener("leavepictureinpicture", syncPipState);
    stage?.removeEventListener("mousemove", onStageMouseMove);
    stage?.removeEventListener("mouseleave", onStageMouseLeave);
    playBtn?.removeEventListener("click", togglePlayPause);
    muteBtn?.removeEventListener("click", onMuteClick);
    volumeSlider?.removeEventListener("input", onVolumeInput);
    speedBtn?.removeEventListener("click", onSpeedToggle);
    pipBtn?.removeEventListener("click", onPipClick);
    restartBtn?.removeEventListener("click", onRestartFromBeginning);
    fullscreenBtn?.removeEventListener("click", toggleFullscreen);
    progressWrap?.removeEventListener("pointerdown", onProgressPointerDown);
    progressWrap?.removeEventListener("pointermove", onProgressPointerMove);
    progressWrap?.removeEventListener("pointerup", onProgressPointerUp);
    progressWrap?.removeEventListener("pointercancel", onProgressPointerCancel);
    document.removeEventListener("fullscreenchange", syncFullscreenIcon);
    document.removeEventListener("webkitfullscreenchange", syncFullscreenIcon);
    document.removeEventListener("keydown", onVideoKeyDown);
    body.removeEventListener("click", onRateClick);
    body.removeEventListener("click", onBodyOutsideClick);
    compatPlayBtn?.removeEventListener("click", onCompatPlayClick);
    copyStreamBtn?.removeEventListener("click", onCopyStreamUrl);
  };
  syncPlayIcon();
  syncVolumeUi();
  syncPipState();
  syncFullscreenIcon();
  updateBufferHud();
}

function renderAudioPreview(body, entry, inlineUrl, ctx) {
  const ext = filenameExt(entry.name);
  const rawUrl = ctx?.rawUrl || buildFsDownloadUrl(ctx.deviceId, entry.path, ctx.channel, { inline: false });
  const ratesHtml = VIDEO_PLAYBACK_RATES.map(
    (r) => `<button type="button" class="preview-rate-chip${r === 1 ? " active" : ""}" data-playback-rate="${r}">${r}x</button>`,
  ).join("");

  body.innerHTML = `
    <div class="preview-audio-card">
      <div class="preview-audio-icon" aria-hidden="true">
        <svg class="icon" style="width:28px;height:28px;" viewBox="0 0 24 24"><path d="M9 18V5l12-2v13"/><circle cx="6" cy="18" r="3"/><circle cx="18" cy="16" r="3"/></svg>
      </div>
      <div class="preview-audio-title">${escapeHtml(entry.name)}</div>
      <div class="preview-audio-meta tabular">${escapeHtml(formatBytes(entry.size))} · ${escapeHtml(formatDateTime(entry.modified_unix))}</div>
      <audio id="previewAudio" class="preview-audio-el" controls preload="auto" src="${escapeHtml(inlineUrl)}"></audio>
      <div class="preview-audio-hud">
        <div class="preview-hud-row">
          <div class="preview-hud-status">
            <span class="preview-buffer-badge tabular" id="previewAudioBufferBadge">已缓冲 0.0s (0%)</span>
          </div>
          <div class="preview-rate-chips" role="group" aria-label="倍速">
            ${ratesHtml}
          </div>
        </div>
        <div class="preview-buffer-bar" id="previewAudioBufferBar" aria-hidden="true">
          <div class="preview-buffer-playhead" id="previewAudioBufferPlayhead" style="width:0%;"></div>
        </div>
      </div>
      <div class="preview-codec-hint preview-audio-codec-hint" id="previewAudioCodecHint" hidden>
        <div class="preview-codec-hint-body">
          <div class="preview-codec-hint-title" id="previewAudioCodecHintTitle">当前浏览器可能不支持在线解码 .${escapeHtml(ext || "audio")} 音频</div>
          <div class="preview-codec-hint-desc">
            .wma / .ape / .amr 等编码受浏览器内置解码器限制可能无法直接播放。可复制音频直链用 VLC / PotPlayer / Foobar2000 播放，或下载到本地。
          </div>
        </div>
        <div class="btn-group">
          <button type="button" class="btn btn-sm btn-primary" id="btnPreviewCopyAudioUrl">复制音频直链</button>
          <a href="${escapeHtml(rawUrl)}" download="${escapeHtml(entry.name)}" class="btn btn-sm preview-ghost-btn">下载文件</a>
        </div>
      </div>
    </div>
  `;

  const audio = $("previewAudio");
  const badge = $("previewAudioBufferBadge");
  const bar = $("previewAudioBufferBar");
  const codecHint = $("previewAudioCodecHint");
  const copyAudioBtn = $("btnPreviewCopyAudioUrl");
  if (!audio) return;

  let canPlayThroughSeen = false;

  const updateAudioHud = () => {
    const current = Number(audio.currentTime) || 0;
    const duration = Number(audio.duration);
    const total = Number.isFinite(duration) && duration > 0 ? duration : 0;
    const ahead = computeBufferedAhead(audio.buffered, current);
    let maxBufferedEnd = 0;
    if (total > 0 && audio.buffered) {
      for (let i = 0; i < audio.buffered.length; i += 1) {
        const end = audio.buffered.end(i);
        if (end > maxBufferedEnd) maxBufferedEnd = end;
      }
    }
    const bufferedPct = total > 0 ? Math.min(100, Math.round((maxBufferedEnd / total) * 100)) : 0;

    if (badge) {
      badge.textContent = total > 0
        ? `已缓冲 ${ahead.toFixed(1)}s (${bufferedPct}%)`
        : `已缓冲 ${ahead.toFixed(1)}s`;
      badge.className = ahead >= AUTO_BUFFER_RESUME_SECS || canPlayThroughSeen
        ? "preview-buffer-badge is-healthy tabular"
        : "preview-buffer-badge tabular";
    }

    if (bar) {
      const playheadPct = total > 0 ? Math.min(100, (current / total) * 100) : 0;
      let rangeHtml = "";
      if (total > 0 && audio.buffered) {
        for (let i = 0; i < audio.buffered.length; i += 1) {
          const s = (audio.buffered.start(i) / total) * 100;
          const e = (audio.buffered.end(i) / total) * 100;
          rangeHtml += `<div class="preview-buffer-range" style="left:${Math.max(0, s).toFixed(2)}%;width:${Math.max(0, e - s).toFixed(2)}%;"></div>`;
        }
      }
      bar.innerHTML = `${rangeHtml}<div class="preview-buffer-playhead" style="width:${playheadPct.toFixed(2)}%;"></div>`;
    }
  };

  const onCanPlayThrough = () => {
    canPlayThroughSeen = true;
    updateAudioHud();
  };

  const onError = () => {
    if (ctx?.bufferTimer) {
      clearInterval(ctx.bufferTimer);
      ctx.bufferTimer = null;
    }
    if (badge) {
      badge.textContent = "解码受限";
      badge.className = "preview-buffer-badge is-buffering tabular";
    }
    if (codecHint) {
      codecHint.hidden = false;
    }
  };

  const onRateClick = (e) => {
    const chip = e.target.closest("[data-playback-rate]");
    if (!chip) return;
    const rate = Number(chip.dataset.playbackRate);
    if (!Number.isFinite(rate) || rate <= 0) return;
    audio.playbackRate = rate;
    body.querySelectorAll("[data-playback-rate]").forEach((el) => {
      el.classList.toggle("active", el === chip);
    });
  };

  const onCopyAudioUrl = async () => {
    const streamUrl = absoluteUrl(inlineUrl);
    if (!streamUrl) return;
    try {
      await copyText(streamUrl);
      toast(
        ctx?.channel === "proxy"
          ? "音频直链已复制（包含 Master Token，请勿外传）"
          : "音频直链已复制，可直接粘贴到 VLC / PotPlayer 播放",
        ctx?.channel === "proxy" ? "warn" : "success",
      );
    } catch {
      toast("浏览器拒绝剪贴板访问，请右键下载按钮复制", "warn");
    }
  };

  audio.addEventListener("progress", updateAudioHud);
  audio.addEventListener("timeupdate", updateAudioHud);
  audio.addEventListener("loadedmetadata", updateAudioHud);
  audio.addEventListener("canplay", updateAudioHud);
  audio.addEventListener("canplaythrough", onCanPlayThrough);
  audio.addEventListener("error", onError);
  body.addEventListener("click", onRateClick);
  copyAudioBtn?.addEventListener("click", onCopyAudioUrl);

  if (ctx) {
    ctx.bufferTimer = setInterval(updateAudioHud, 250);
    ctx.videoCleanup = () => {
      audio.removeEventListener("progress", updateAudioHud);
      audio.removeEventListener("timeupdate", updateAudioHud);
      audio.removeEventListener("loadedmetadata", updateAudioHud);
      audio.removeEventListener("canplay", updateAudioHud);
      audio.removeEventListener("canplaythrough", onCanPlayThrough);
      audio.removeEventListener("error", onError);
      body.removeEventListener("click", onRateClick);
      copyAudioBtn?.removeEventListener("click", onCopyAudioUrl);
    };
  }
  updateAudioHud();
}

function renderImagePreview(body, entry, inlineUrl) {
  body.innerHTML = `
    <div class="preview-image-wrap">
      <img class="preview-image-el" id="previewImage" src="${escapeHtml(inlineUrl)}" alt="${escapeHtml(entry.name)}" title="点击切换 1:1 / 适应窗口" />
    </div>
  `;
  const img = $("previewImage");
  if (!img) return;
  img.addEventListener("click", () => {
    img.classList.toggle("is-zoomed");
  });
  img.addEventListener("load", () => {
    const metaEl = $("previewModalMeta");
    if (metaEl && state.previewCtx?.entry?.path === entry.path) {
      metaEl.textContent = `${formatBytes(entry.size)} · ${img.naturalWidth} × ${img.naturalHeight} · ${formatDateTime(entry.modified_unix)}`;
    }
  });
  img.addEventListener("error", () => {
    body.innerHTML = `<div class="preview-status-box">图片加载失败，请尝试刷新或下载后查看。</div>`;
  });
}

function renderPdfPreview(body, entry, inlineUrl) {
  body.innerHTML = `<iframe class="preview-pdf-frame" src="${escapeHtml(inlineUrl)}" title="${escapeHtml(entry.name)}"></iframe>`;
}

function renderOfficeFallbackBox(body, entry, rawUrl, message) {
  const wrap = document.createElement("div");
  wrap.className = "preview-status-box";

  const msgEl = document.createElement("div");
  msgEl.textContent = message;
  wrap.appendChild(msgEl);

  const nameEl = document.createElement("div");
  nameEl.className = "muted";
  nameEl.textContent = `${entry.name} · ${formatBytes(entry.size)}`;
  wrap.appendChild(nameEl);

  const btnGroup = document.createElement("div");
  btnGroup.className = "btn-group";
  const dlLink = document.createElement("a");
  dlLink.href = rawUrl;
  dlLink.setAttribute("download", entry.name);
  dlLink.className = "btn btn-sm btn-primary";
  dlLink.textContent = "下载文件";
  btnGroup.appendChild(dlLink);
  wrap.appendChild(btnGroup);

  body.replaceChildren(wrap);
}

async function fetchOfficeArrayBuffer(body, entry, inlineUrl, ctx, label) {
  const rawUrl = ctx.rawUrl || buildFsDownloadUrl(ctx.deviceId, entry.path, ctx.channel, { inline: false });

  if (typeof DecompressionStream !== "function") {
    renderOfficeFallbackBox(
      body,
      entry,
      rawUrl,
      "当前浏览器不支持原生 DecompressionStream(\"deflate-raw\")，无法在线解压预览 Office 文档，请升级浏览器或下载后查看。",
    );
    return null;
  }

  if (Number(entry.size) > OFFICE_PREVIEW_MAX_BYTES) {
    renderOfficeFallbackBox(
      body,
      entry,
      rawUrl,
      `文件超过在线预览上限（25 MiB），当前大小 ${formatBytes(entry.size)}，请下载后在本地打开。`,
    );
    return null;
  }

  const progressBox = document.createElement("div");
  progressBox.className = "preview-status-box preview-office-loading";
  const loadingRow = document.createElement("div");
  loadingRow.className = "file-loading-state";
  const spinner = document.createElement("span");
  spinner.className = "btn-spinner";
  spinner.setAttribute("aria-hidden", "true");
  const statusText = document.createElement("span");
  statusText.textContent = `正在加载 ${label} 文档…`;
  loadingRow.append(spinner, statusText);

  const progTrack = document.createElement("div");
  progTrack.className = "preview-office-progress";
  const progBar = document.createElement("div");
  progBar.className = "preview-office-progress-bar";
  progTrack.appendChild(progBar);

  const progMeta = document.createElement("div");
  progMeta.className = "muted tabular";
  progMeta.textContent = `0 B / ${formatBytes(entry.size || 0)}（上限 25 MiB）`;

  const dlLink = document.createElement("a");
  dlLink.href = rawUrl;
  dlLink.setAttribute("download", entry.name);
  dlLink.className = "btn btn-sm preview-ghost-btn";
  dlLink.textContent = "直接下载";

  progressBox.append(loadingRow, progTrack, progMeta, dlLink);
  body.replaceChildren(progressBox);

  const controller = new AbortController();
  ctx.abortController = controller;

  const res = await fetch(inlineUrl, { signal: controller.signal });
  if (!res.ok) {
    throw new Error(`HTTP ${res.status}`);
  }
  const headerTotal = Number(res.headers.get("content-length")) || 0;
  const totalExpected = headerTotal > 0 ? headerTotal : Number(entry.size) || 0;
  if (headerTotal > OFFICE_PREVIEW_MAX_BYTES) {
    controller.abort();
    renderOfficeFallbackBox(
      body,
      entry,
      rawUrl,
      `文件超过在线预览上限（25 MiB），响应大小 ${formatBytes(headerTotal)}，请下载后在本地打开。`,
    );
    return null;
  }

  let received = 0;
  let resultBytes;
  if (res.body && typeof res.body.getReader === "function") {
    const reader = res.body.getReader();
    const chunks = [];
    while (true) {
      const { done, value } = await reader.read();
      if (done) break;
      if (!value || value.byteLength === 0) continue;
      received += value.byteLength;
      if (received > OFFICE_PREVIEW_MAX_BYTES) {
        try {
          await reader.cancel();
        } catch {
          // Ignore cancel errors.
        }
        renderOfficeFallbackBox(
          body,
          entry,
          rawUrl,
          "文件实际大小超过在线预览上限（25 MiB），已停止加载，请下载后在本地打开。",
        );
        return null;
      }
      chunks.push(value);
      const pct = totalExpected > 0 ? Math.min(100, Math.round((received / totalExpected) * 100)) : 0;
      progBar.style.width = totalExpected > 0 ? `${pct}%` : "40%";
      progMeta.textContent = totalExpected > 0
        ? `${formatBytes(received)} / ${formatBytes(totalExpected)} (${pct}%)`
        : `${formatBytes(received)}（上限 25 MiB）`;
    }
    resultBytes = new Uint8Array(received);
    let offset = 0;
    for (const chunk of chunks) {
      resultBytes.set(chunk, offset);
      offset += chunk.byteLength;
    }
  } else {
    const buf = await res.arrayBuffer();
    if (buf.byteLength > OFFICE_PREVIEW_MAX_BYTES) {
      renderOfficeFallbackBox(
        body,
        entry,
        rawUrl,
        "文件实际大小超过在线预览上限（25 MiB），请下载后在本地打开。",
      );
      return null;
    }
    resultBytes = new Uint8Array(buf);
  }

  if (state.previewCtx !== ctx || controller.signal.aborted) return null;
  statusText.textContent = `正在解析 ${label} 内容…`;
  return resultBytes.buffer;
}

function appendDocxRuns(parentEl, runs) {
  if (!Array.isArray(runs) || !runs.length) return;
  for (const run of runs) {
    const rawText = String(run?.text ?? "");
    if (!rawText) continue;
    let node;
    if (run.bold && run.italic) {
      const strong = document.createElement("strong");
      const em = document.createElement("em");
      strong.appendChild(em);
      node = strong;
      appendMultilineText(em, rawText);
    } else if (run.bold) {
      node = document.createElement("strong");
      appendMultilineText(node, rawText);
    } else if (run.italic) {
      node = document.createElement("em");
      appendMultilineText(node, rawText);
    } else {
      node = document.createDocumentFragment();
      appendMultilineText(node, rawText);
    }
    if (run.underline) {
      const u = document.createElement("u");
      u.appendChild(node);
      parentEl.appendChild(u);
    } else {
      parentEl.appendChild(node);
    }
  }
}

function appendMultilineText(parentEl, text) {
  const parts = String(text ?? "").split("\n");
  parts.forEach((part, idx) => {
    if (idx > 0) {
      parentEl.appendChild(document.createElement("br"));
    }
    if (part) {
      parentEl.appendChild(document.createTextNode(part));
    }
  });
}

function estimateDocxCacheBytes(blocks, fallbackBytes = 0) {
  let bytes = 0;
  const countRuns = (runs) => {
    if (!Array.isArray(runs)) return;
    for (const r of runs) {
      bytes += String(r?.text ?? "").length * 2 + 32;
    }
  };
  for (const block of Array.isArray(blocks) ? blocks : []) {
    bytes += 48;
    if (block.type === "table") {
      for (const row of Array.isArray(block.rows) ? block.rows : []) {
        for (const cell of Array.isArray(row) ? row : []) {
          for (const p of Array.isArray(cell.paragraphs) ? cell.paragraphs : []) {
            countRuns(p.runs);
          }
        }
      }
    } else {
      countRuns(block.runs);
    }
  }
  return Math.max(1024, bytes, Math.min(Number(fallbackBytes) || 0, DOC_PREVIEW_CACHE_MAX_FILE_BYTES));
}

function mountDocxBlocks(body, entry, rawUrl, blocks) {
  const wrap = document.createElement("div");
  wrap.className = "preview-office-wrap";

  const toolbar = document.createElement("div");
  toolbar.className = "preview-office-toolbar";
  const info = document.createElement("span");
  info.className = "muted tabular";
  info.textContent = `DOCX 纯前端只读预览 · ${blocks.length} 个段落/表格（仅文本与基础表格）`;
  const dlLink = document.createElement("a");
  dlLink.href = rawUrl;
  dlLink.setAttribute("download", entry.name);
  dlLink.className = "btn btn-sm preview-ghost-btn";
  dlLink.textContent = "下载原文件";
  toolbar.append(info, dlLink);
  wrap.appendChild(toolbar);

  const paper = document.createElement("article");
  paper.className = "preview-docx-paper";

  if (!blocks.length) {
    const emptyP = document.createElement("p");
    emptyP.className = "preview-docx-empty";
    emptyP.textContent = "文档内容为空。";
    paper.appendChild(emptyP);
  } else {
    for (const block of blocks) {
      if (block.type === "heading") {
        const level = Math.min(6, Math.max(1, Number(block.level) || 1));
        const h = document.createElement(`h${level}`);
        h.className = `preview-docx-heading is-h${level}`;
        appendDocxRuns(h, block.runs);
        paper.appendChild(h);
      } else if (block.type === "table") {
        const tblWrap = document.createElement("div");
        tblWrap.className = "preview-docx-table-wrap";
        const tbl = document.createElement("table");
        tbl.className = "preview-docx-table";
        const tbody = document.createElement("tbody");
        block.rows.forEach((rowCells, rowIdx) => {
          const tr = document.createElement("tr");
          rowCells.forEach((cell) => {
            const td = document.createElement(rowIdx === 0 ? "th" : "td");
            const paras = Array.isArray(cell.paragraphs) ? cell.paragraphs : [];
            paras.forEach((p, pIdx) => {
              if (pIdx > 0 || paras.length > 1) {
                const cp = document.createElement("p");
                cp.className = "preview-docx-cell-p";
                appendDocxRuns(cp, p.runs);
                td.appendChild(cp);
              } else {
                appendDocxRuns(td, p.runs);
              }
            });
            tr.appendChild(td);
          });
          tbody.appendChild(tr);
        });
        tbl.appendChild(tbody);
        tblWrap.appendChild(tbl);
        paper.appendChild(tblWrap);
      } else {
        const hasText = Array.isArray(block.runs) && block.runs.some((r) => String(r.text || "").length > 0);
        if (!hasText) {
          const spacer = document.createElement("p");
          spacer.className = "preview-docx-spacer";
          paper.appendChild(spacer);
        } else {
          const p = document.createElement("p");
          p.className = block.isListItem ? "preview-docx-p is-list-item" : "preview-docx-p";
          if (block.isListItem) {
            const bullet = document.createElement("span");
            bullet.className = "preview-docx-bullet";
            bullet.textContent = "• ";
            p.appendChild(bullet);
          }
          appendDocxRuns(p, block.runs);
          paper.appendChild(p);
        }
      }
    }
  }

  wrap.appendChild(paper);
  body.replaceChildren(wrap);
}

async function renderDocxPreview(body, entry, inlineUrl, ctx) {
  const rawUrl = ctx.rawUrl || buildFsDownloadUrl(ctx.deviceId, entry.path, ctx.channel, { inline: false });
  const canCache = Number(entry.size) <= DOC_PREVIEW_CACHE_MAX_FILE_BYTES;
  const cacheKey = canCache ? buildEntryCacheKey(ctx.channel, ctx.deviceId, entry) : "";
  if (cacheKey) {
    const cached = docPreviewMemCache.get(cacheKey);
    if (cached && Array.isArray(cached.blocks)) {
      mountDocxBlocks(body, entry, rawUrl, cached.blocks);
      return;
    }
  }

  try {
    const arrayBuffer = await fetchOfficeArrayBuffer(body, entry, inlineUrl, ctx, "DOCX");
    if (!arrayBuffer || state.previewCtx !== ctx) return;

    const entries = await parseZipEntries(arrayBuffer, {
      filter: (path) => path === "word/document.xml",
      signal: ctx.abortController?.signal,
    });
    if (state.previewCtx !== ctx) return;

    const docBytes = entries.get("word/document.xml");
    if (!docBytes) {
      renderOfficeFallbackBox(body, entry, rawUrl, "未在 DOCX 文件中找到 word/document.xml，文件可能不是有效的 Word 文档。");
      return;
    }

    const xmlText = new TextDecoder("utf-8", { fatal: false }).decode(docBytes);
    const { blocks } = parseDocxXml(xmlText);
    if (cacheKey && arrayBuffer.byteLength <= DOC_PREVIEW_CACHE_MAX_FILE_BYTES) {
      docPreviewMemCache.set(cacheKey, { blocks }, estimateDocxCacheBytes(blocks, arrayBuffer.byteLength));
    }
    mountDocxBlocks(body, entry, rawUrl, blocks);
  } catch (err) {
    if (err?.name === "AbortError" || state.previewCtx !== ctx) return;
    renderOfficeFallbackBox(body, entry, rawUrl, `DOCX 预览失败：${humanizeError(err, "无法解析该文档")}`);
  }
}

function buildXlsxTableElement(sheet) {
  const frag = document.createDocumentFragment();
  if (sheet.truncated) {
    const trunc = document.createElement("div");
    trunc.className = "preview-xlsx-trunc";
    trunc.textContent = `已截断：当前工作表共 ${sheet.totalRows} 行，仅显示前 ${OFFICE_XLSX_MAX_ROWS} 行，请下载文件查看完整数据。`;
    frag.appendChild(trunc);
  }

  const scroller = document.createElement("div");
  scroller.className = "preview-xlsx-table-wrap";

  if (!sheet.rows.length) {
    const empty = document.createElement("div");
    empty.className = "preview-xlsx-empty";
    empty.textContent = "此工作表无可见数据。";
    scroller.appendChild(empty);
    frag.appendChild(scroller);
    return frag;
  }

  const colCount = Math.max(1, sheet.colCount || 1);
  const table = document.createElement("table");
  table.className = "preview-xlsx-table";

  const thead = document.createElement("thead");
  const headRow = document.createElement("tr");
  const cornerTh = document.createElement("th");
  cornerTh.className = "preview-xlsx-rownum";
  cornerTh.textContent = "#";
  headRow.appendChild(cornerTh);
  for (let c = 0; c < colCount; c += 1) {
    const th = document.createElement("th");
    th.textContent = excelColLabel(c);
    headRow.appendChild(th);
  }
  thead.appendChild(headRow);
  table.appendChild(thead);

  const tbody = document.createElement("tbody");
  for (const row of sheet.rows) {
    const tr = document.createElement("tr");
    const numTd = document.createElement("th");
    numTd.className = "preview-xlsx-rownum tabular";
    numTd.textContent = String(row.rowNum);
    tr.appendChild(numTd);
    for (let c = 0; c < colCount; c += 1) {
      const td = document.createElement("td");
      td.textContent = row.values[c] ?? "";
      tr.appendChild(td);
    }
    tbody.appendChild(tr);
  }
  table.appendChild(tbody);
  scroller.appendChild(table);
  frag.appendChild(scroller);
  return frag;
}

function estimateXlsxCacheBytes(sheets, fallbackBytes = 0) {
  let bytes = 0;
  for (const sheet of Array.isArray(sheets) ? sheets : []) {
    bytes += 128;
    for (const row of Array.isArray(sheet.rows) ? sheet.rows : []) {
      bytes += 32;
      for (const val of Array.isArray(row.values) ? row.values : []) {
        bytes += String(val ?? "").length * 2 + 16;
      }
    }
  }
  return Math.max(1024, bytes, Math.min(Number(fallbackBytes) || 0, DOC_PREVIEW_CACHE_MAX_FILE_BYTES));
}

function mountXlsxSheets(body, entry, rawUrl, sheets) {
  const wrap = document.createElement("div");
  wrap.className = "preview-office-wrap preview-xlsx-wrap";

  const toolbar = document.createElement("div");
  toolbar.className = "preview-office-toolbar";
  const info = document.createElement("span");
  info.className = "muted tabular";
  info.textContent = `XLSX 纯前端预览 · ${sheets.length} 个工作表（单表上限 ${OFFICE_XLSX_MAX_ROWS} 行）`;
  const dlLink = document.createElement("a");
  dlLink.href = rawUrl;
  dlLink.setAttribute("download", entry.name);
  dlLink.className = "btn btn-sm preview-ghost-btn";
  dlLink.textContent = "下载原文件";
  toolbar.append(info, dlLink);
  wrap.appendChild(toolbar);

  const tabsBar = document.createElement("div");
  tabsBar.className = "preview-xlsx-tabs";
  tabsBar.setAttribute("role", "tablist");
  const sheetHost = document.createElement("div");
  sheetHost.className = "preview-xlsx-sheet-host";

  const selectSheet = (sheetIdx) => {
    tabsBar.querySelectorAll(".preview-xlsx-tab").forEach((btn, i) => {
      const active = i === sheetIdx;
      btn.classList.toggle("active", active);
      btn.setAttribute("aria-selected", active ? "true" : "false");
    });
    sheetHost.replaceChildren(buildXlsxTableElement(sheets[sheetIdx]));
  };

  sheets.forEach((sheet, idx) => {
    const btn = document.createElement("button");
    btn.type = "button";
    btn.className = "preview-xlsx-tab";
    btn.setAttribute("role", "tab");
    btn.textContent = sheet.truncated
      ? `${sheet.name} (${OFFICE_XLSX_MAX_ROWS}/${sheet.totalRows})`
      : `${sheet.name} (${sheet.totalRows})`;
    btn.addEventListener("click", () => selectSheet(idx));
    tabsBar.appendChild(btn);
  });

  wrap.append(tabsBar, sheetHost);
  selectSheet(0);
  body.replaceChildren(wrap);
}

async function renderXlsxPreview(body, entry, inlineUrl, ctx) {
  const rawUrl = ctx.rawUrl || buildFsDownloadUrl(ctx.deviceId, entry.path, ctx.channel, { inline: false });
  const canCache = Number(entry.size) <= DOC_PREVIEW_CACHE_MAX_FILE_BYTES;
  const cacheKey = canCache ? buildEntryCacheKey(ctx.channel, ctx.deviceId, entry) : "";
  if (cacheKey) {
    const cached = docPreviewMemCache.get(cacheKey);
    if (cached && Array.isArray(cached.sheets) && cached.sheets.length > 0) {
      mountXlsxSheets(body, entry, rawUrl, cached.sheets);
      return;
    }
  }

  try {
    const arrayBuffer = await fetchOfficeArrayBuffer(body, entry, inlineUrl, ctx, "XLSX");
    if (!arrayBuffer || state.previewCtx !== ctx) return;

    const entries = await parseZipEntries(arrayBuffer, {
      filter: (path) =>
        path === "xl/sharedStrings.xml" ||
        path === "xl/workbook.xml" ||
        path === "xl/_rels/workbook.xml.rels" ||
        /^xl\/worksheets\/sheet\d*\.xml$/i.test(path),
      signal: ctx.abortController?.signal,
    });
    if (state.previewCtx !== ctx) return;

    const { sheets } = parseXlsxPackage(entries, globalThis.DOMParser, {
      maxRows: OFFICE_XLSX_MAX_ROWS,
    });
    if (!sheets.length) {
      renderOfficeFallbackBox(body, entry, rawUrl, "未在 XLSX 文件中找到可解析的工作表，文件可能已损坏或格式不受支持。");
      return;
    }

    if (cacheKey && arrayBuffer.byteLength <= DOC_PREVIEW_CACHE_MAX_FILE_BYTES) {
      docPreviewMemCache.set(cacheKey, { sheets }, estimateXlsxCacheBytes(sheets, arrayBuffer.byteLength));
    }
    mountXlsxSheets(body, entry, rawUrl, sheets);
  } catch (err) {
    if (err?.name === "AbortError" || state.previewCtx !== ctx) return;
    renderOfficeFallbackBox(body, entry, rawUrl, `XLSX 预览失败：${humanizeError(err, "无法解析该表格")}`);
  }
}

async function renderTextPreview(body, entry, inlineUrl, ctx) {
  const mountText = (text, { truncated, byteCount }) => {
    ctx.textContent = text;
    body.innerHTML = `
      <div class="preview-text-wrap">
        <div class="preview-text-toolbar">
          <div class="btn-group">
            ${truncated ? `<span class="preview-trunc-badge">已截断：仅显示前 512 KiB 内容</span>` : `<span class="muted tabular">${escapeHtml(formatBytes(byteCount))} 文本预览</span>`}
          </div>
          <button type="button" class="btn btn-sm preview-ghost-btn" id="btnPreviewCopyText">复制文本</button>
        </div>
        <pre class="preview-text-pre" id="previewTextPre"></pre>
      </div>
    `;
    const pre = $("previewTextPre");
    if (pre) pre.textContent = text;
    $("btnPreviewCopyText")?.addEventListener("click", async (evt) => {
      try {
        await copyText(text);
        const btn = evt.currentTarget;
        const orig = btn.textContent;
        btn.textContent = "已复制";
        setTimeout(() => {
          btn.textContent = orig;
        }, 1600);
        toast("已复制文本内容");
      } catch {
        toast("浏览器拒绝剪贴板访问", "warn");
      }
    });
  };

  const canCache = Number(entry.size) <= TEXT_PREVIEW_MAX_BYTES;
  const cacheKey = canCache ? buildEntryCacheKey(ctx.channel, ctx.deviceId, entry) : "";
  if (cacheKey) {
    const cached = docPreviewMemCache.get(cacheKey);
    if (cached && typeof cached.text === "string") {
      mountText(cached.text, cached);
      return;
    }
  }

  body.innerHTML = `<div class="preview-status-box"><span class="file-loading-state"><span class="btn-spinner" aria-hidden="true"></span><span>正在加载文本内容…</span></span></div>`;
  const controller = new AbortController();
  ctx.abortController = controller;

  try {
    let res = await fetch(inlineUrl, {
      signal: controller.signal,
      headers: { Range: `bytes=0-${TEXT_PREVIEW_MAX_BYTES - 1}` },
    });
    if (res.status === 416) {
      res = await fetch(inlineUrl, { signal: controller.signal });
    }
    if (!res.ok && res.status !== 206) {
      throw new Error(`HTTP ${res.status}`);
    }

    const contentRange = res.headers.get("content-range") || "";
    const totalMatch = contentRange.match(/\/(\d+)$/);
    const totalFromRange = totalMatch ? Number(totalMatch[1]) : 0;
    const contentLength = Number(res.headers.get("content-length")) || 0;
    let truncated =
      res.status === 206 ||
      totalFromRange > TEXT_PREVIEW_MAX_BYTES ||
      contentLength > TEXT_PREVIEW_MAX_BYTES ||
      Number(entry.size) > TEXT_PREVIEW_MAX_BYTES;

    let text = "";
    let byteCount = 0;
    if (res.body && typeof res.body.getReader === "function") {
      const reader = res.body.getReader();
      const chunks = [];
      let received = 0;
      while (received < TEXT_PREVIEW_MAX_BYTES) {
        const { done, value } = await reader.read();
        if (done) break;
        const remaining = TEXT_PREVIEW_MAX_BYTES - received;
        if (value.byteLength > remaining) {
          chunks.push(value.subarray(0, remaining));
          received += remaining;
          truncated = true;
          try {
            await reader.cancel();
          } catch {
            // Ignore cancel error.
          }
          break;
        }
        chunks.push(value);
        received += value.byteLength;
      }
      const merged = new Uint8Array(received);
      let offset = 0;
      for (const c of chunks) {
        merged.set(c, offset);
        offset += c.byteLength;
      }
      byteCount = received;
      text = new TextDecoder("utf-8", { fatal: false }).decode(merged);
    } else {
      const buf = new Uint8Array(await res.arrayBuffer());
      if (buf.byteLength > TEXT_PREVIEW_MAX_BYTES) {
        truncated = true;
        byteCount = TEXT_PREVIEW_MAX_BYTES;
        text = new TextDecoder("utf-8", { fatal: false }).decode(buf.subarray(0, TEXT_PREVIEW_MAX_BYTES));
      } else {
        byteCount = buf.byteLength;
        text = new TextDecoder("utf-8", { fatal: false }).decode(buf);
      }
    }

    if (state.previewCtx !== ctx || controller.signal.aborted) return;
    if (cacheKey && byteCount <= TEXT_PREVIEW_MAX_BYTES) {
      docPreviewMemCache.set(cacheKey, { text, truncated, byteCount }, Math.max(byteCount, text.length * 2));
    }
    mountText(text, { truncated, byteCount });
  } catch (err) {
    if (err?.name === "AbortError" || state.previewCtx !== ctx) return;
    body.innerHTML = `<div class="preview-status-box">文本读取失败：${escapeHtml(humanizeError(err, "加载预览失败"))}</div>`;
  }
}

function openFilePreview(entryOrPath) {
  const path = typeof entryOrPath === "string" ? entryOrPath : entryOrPath?.path;
  if (!path) return;
  const list = getPreviewableEntries();
  const idx = list.findIndex((e) => e.path === path);
  if (idx < 0) return;

  teardownPreviewMedia();
  const entry = list[idx];
  const kind = classifyPreviewKind(entry.name);
  pauseThumbLoads({ abortInFlight: kind === "video" });
  const deviceId = state.fileDeviceId;
  const channel = activeFsChannel();
  const inlineUrl = buildFsDownloadUrl(deviceId, entry.path, channel, { inline: true });
  const rawUrl = buildFsDownloadUrl(deviceId, entry.path, channel, { inline: false });

  const ctx = {
    entry,
    kind,
    index: idx,
    list,
    deviceId,
    channel,
    rawUrl,
    inlineUrl,
    abortController: null,
    bufferTimer: null,
    videoCleanup: null,
    textContent: "",
  };
  state.previewCtx = ctx;

  const chip = $("previewKindChip");
  if (chip) {
    chip.textContent = previewKindLabel(kind);
    chip.className = `preview-kind-chip is-${kind}`;
  }
  const titleEl = $("previewModalTitle");
  if (titleEl) {
    titleEl.textContent = entry.name;
    titleEl.title = entry.name;
  }
  const metaEl = $("previewModalMeta");
  if (metaEl) {
    metaEl.textContent = `${formatBytes(entry.size)} · ${formatDateTime(entry.modified_unix)}`;
  }
  const counterEl = $("previewCounter");
  if (counterEl) {
    counterEl.textContent = `${idx + 1} / ${list.length}`;
  }
  const prevBtn = $("btnPreviewPrev");
  const nextBtn = $("btnPreviewNext");
  if (prevBtn) prevBtn.disabled = idx <= 0;
  if (nextBtn) nextBtn.disabled = idx >= list.length - 1;

  const dlBtn = $("btnPreviewDownload");
  if (dlBtn) {
    dlBtn.href = rawUrl;
    dlBtn.setAttribute("download", entry.name);
  }

  openModal("filePreviewModal");
  const body = $("previewModalBody");
  if (!body) return;

  if (kind === "video") {
    renderVideoPreview(body, entry, inlineUrl, ctx);
  } else if (kind === "audio") {
    renderAudioPreview(body, entry, inlineUrl, ctx);
  } else if (kind === "image") {
    renderImagePreview(body, entry, inlineUrl);
  } else if (kind === "pdf") {
    renderPdfPreview(body, entry, inlineUrl);
  } else if (kind === "docx") {
    renderDocxPreview(body, entry, inlineUrl, ctx);
  } else if (kind === "xlsx") {
    renderXlsxPreview(body, entry, inlineUrl, ctx);
  } else if (kind === "text") {
    renderTextPreview(body, entry, inlineUrl, ctx);
  }
}

function navigatePreview(delta) {
  const ctx = state.previewCtx;
  if (!ctx || !Array.isArray(ctx.list) || !ctx.list.length) return;
  const nextIdx = ctx.index + delta;
  if (nextIdx < 0 || nextIdx >= ctx.list.length) return;
  openFilePreview(ctx.list[nextIdx]);
}

function getResolvedHostShortcuts(deviceId) {
  const discovered = Array.isArray(state.fileShortcuts) ? state.fileShortcuts : [];
  const custom = deviceId ? getHostCustomShortcuts(deviceId) : [];
  const merged = [];
  const seen = new Set();
  for (const sc of discovered) {
    const key = normalizeShortcutPrefPath(sc.path);
    if (!key || seen.has(key)) continue;
    seen.add(key);
    merged.push({ ...sc, isCustom: false });
  }
  for (const sc of custom) {
    const key = normalizeShortcutPrefPath(sc.path);
    if (!key || seen.has(key)) continue;
    seen.add(key);
    merged.push({ ...sc, kind: "folder", isCustom: true });
  }
  const prefs = deviceId ? getHostShortcutPrefs(deviceId) : { hiddenPaths: [], labelOverrides: {}, orderedPaths: [] };
  return { prefs, ...applyHostShortcutPrefs(merged, prefs) };
}

function renderFiles(errorMsg = "", { emptyHtml = "" } = {}) {
  const shortcutsBar = $("fileShortcutsBar");
  const customShortcuts = state.fileDeviceId ? getHostCustomShortcuts(state.fileDeviceId) : [];
  const defaultHomeDir = state.fileDeviceId ? getHostHomeDir(state.fileDeviceId) : "";
  const rootPaths = state.fileRoots.length
    ? state.fileRoots
    : state.fileShortcuts.map((s) => s.path);
  const activeRoot = findActiveRoot(rootPaths, state.filePath);
  const { visible: visibleShortcuts, hidden: hiddenShortcuts } = getResolvedHostShortcuts(state.fileDeviceId);
  const hasAnyShortcut = visibleShortcuts.length > 0 || hiddenShortcuts.length > 0;

  if (shortcutsBar) {
    shortcutsBar.classList.toggle("is-editing", Boolean(state.shortcutEditMode && state.fileDeviceId));
    if (!state.fileDeviceId || !hasAnyShortcut) {
      shortcutsBar.innerHTML = "";
    } else if (state.shortcutEditMode) {
      const editChipsHtml = visibleShortcuts
        .map((sc, idx) => {
          const isFirst = idx === 0;
          const isLast = idx === visibleShortcuts.length - 1;
          const removeAttr = sc.isCustom
            ? `data-remove-custom-shortcut="${escapeHtml(sc.path)}" title="移除收藏目录"`
            : `data-shortcut-hide="${escapeHtml(sc.path)}" title="隐藏快捷目录"`;
          return `
            <span class="shortcut-edit-chip" data-shortcut-key="${escapeHtml(sc.normKey)}">
              <button type="button" class="shortcut-edit-btn" data-shortcut-move="left" data-shortcut-path="${escapeHtml(sc.path)}" ${isFirst ? "disabled" : ""} title="向左移动" aria-label="向左移动 ${escapeHtml(sc.label)}">←</button>
              <button type="button" class="shortcut-edit-label" data-shortcut-rename="${escapeHtml(sc.path)}" data-current-label="${escapeHtml(sc.label)}" title="点击重命名 (${escapeHtml(sc.path)})">
                ${shortcutIconSvg(sc.kind)}
                <span>${sc.isCustom ? "★ " : ""}${escapeHtml(sc.label)}</span>
              </button>
              <button type="button" class="shortcut-edit-btn" data-shortcut-move="right" data-shortcut-path="${escapeHtml(sc.path)}" ${isLast ? "disabled" : ""} title="向右移动" aria-label="向右移动 ${escapeHtml(sc.label)}">→</button>
              <button type="button" class="shortcut-edit-btn is-danger" ${removeAttr} aria-label="${sc.isCustom ? "移除" : "隐藏"} ${escapeHtml(sc.label)}">×</button>
            </span>
          `;
        })
        .join("");

      const hiddenRowHtml = hiddenShortcuts.length
        ? `<div class="shortcuts-hidden-row"><span class="shortcuts-hidden-label">已隐藏：</span>${hiddenShortcuts
            .map(
              (sc) =>
                `<button type="button" class="shortcut-restore-pill" data-shortcut-restore="${escapeHtml(sc.path)}" title="恢复显示 ${escapeHtml(sc.path)}">+ ${escapeHtml(sc.label)}</button>`,
            )
            .join("")}</div>`
        : "";

      shortcutsBar.innerHTML = `
        <div class="shortcuts-main-row">
          ${editChipsHtml || `<span class="muted" style="font-size:12px;">全部快捷目录已隐藏，可在下方恢复</span>`}
          <span class="shortcuts-edit-actions">
            <button type="button" class="btn btn-sm shortcut-action-btn" data-shortcut-reset="1">恢复默认</button>
            <button type="button" class="btn btn-sm btn-primary shortcut-action-btn" data-toggle-shortcut-edit="1">完成</button>
          </span>
        </div>
        ${hiddenRowHtml}
      `;
    } else {
      const chipsHtml = visibleShortcuts
        .map((sc) => {
          const isExact = sc.path === state.filePath;
          const isMatchedRoot =
            !sc.isCustom &&
            sc.path === activeRoot &&
            !visibleShortcuts.some((o) => o !== sc && o.path === state.filePath);
          const isActive = isExact || isMatchedRoot;
          const isHome = Boolean(defaultHomeDir && defaultHomeDir === sc.path);
          if (sc.isCustom) {
            return `
              <span class="shortcut-chip-wrap ${isActive ? "active" : ""}" data-custom-shortcut="1">
                <button type="button" class="shortcut-pill ${isActive ? "active" : ""}" data-root="${escapeHtml(sc.path)}" title="${escapeHtml(sc.path)}">
                  ${shortcutIconSvg("folder")}
                  <span>★ ${escapeHtml(sc.label)}</span>
                </button>
                <button type="button" class="shortcut-remove-btn" data-remove-custom-shortcut="${escapeHtml(sc.path)}" title="移除收藏目录" aria-label="移除收藏 ${escapeHtml(sc.label)}">×</button>
              </span>
            `;
          }
          return `
            <button type="button" class="shortcut-pill ${isActive ? "active" : ""}" data-root="${escapeHtml(sc.path)}" title="${escapeHtml(sc.path)}">
              ${shortcutIconSvg(sc.kind)}
              <span>${isHome ? "★ " : ""}${escapeHtml(sc.label)}</span>
            </button>
          `;
        })
        .join("");

      shortcutsBar.innerHTML = `${chipsHtml}<button type="button" class="shortcut-edit-toggle" data-toggle-shortcut-edit="1" title="自定义快捷目录显示、排序与名称">编辑</button>`;
    }
  }

  // Update per-host home dir & bookmark buttons
  const setHomeBtn = $("btnSetHomeDir");
  const resetHomeBtn = $("btnResetHomeDir");
  const bookmarkBtn = $("btnToggleBookmarkDir");
  const hasLocation = Boolean(state.fileDeviceId && state.filePath);
  const isCurrentHome = Boolean(hasLocation && defaultHomeDir && defaultHomeDir === state.filePath);
  const isCurrentBookmarked = Boolean(
    hasLocation && customShortcuts.some((sc) => sc.path === state.filePath),
  );
  if (setHomeBtn) {
    setHomeBtn.disabled = !hasLocation;
    setHomeBtn.textContent = isCurrentHome ? "★ 当前主目录" : "设为主目录";
    setHomeBtn.classList.toggle("is-active", isCurrentHome);
    setHomeBtn.title = isCurrentHome
      ? "当前目录已是该设备的默认主目录（点击可重置）"
      : "将当前目录设为该设备的默认主目录";
  }
  if (resetHomeBtn) {
    resetHomeBtn.hidden = !defaultHomeDir;
  }
  if (bookmarkBtn) {
    bookmarkBtn.disabled = !hasLocation;
    bookmarkBtn.textContent = isCurrentBookmarked ? "★ 已收藏" : "★ 收藏目录";
    bookmarkBtn.classList.toggle("is-active", isCurrentBookmarked);
  }

  // Sync filter, sort, view mode & search toolbar UI
  document.querySelectorAll("#fileFilterPills [data-file-filter]").forEach((btn) => {
    btn.classList.toggle("active", btn.dataset.fileFilter === state.fileFilterKind);
  });
  document.querySelectorAll("#fileViewToggle [data-file-view]").forEach((btn) => {
    const active = btn.dataset.fileView === state.fileViewMode;
    btn.classList.toggle("active", active);
    btn.setAttribute("aria-pressed", active ? "true" : "false");
  });
  const sortSelect = $("fileSortSelect");
  if (sortSelect && sortSelect.value !== state.fileSortBy) {
    sortSelect.value = state.fileSortBy;
  }
  const sortDirBtn = $("btnFileSortDir");
  if (sortDirBtn) {
    sortDirBtn.textContent = state.fileSortDir === "desc" ? "↓ 降序" : "↑ 升序";
  }
  const searchClearBtn = $("btnFileSearchClear");
  if (searchClearBtn) {
    searchClearBtn.hidden = !state.fileSearchQuery;
  }

  const crumbsEl = $("fileBreadcrumbs");
  if (!state.fileDeviceId) {
    crumbsEl.innerHTML = `<span class="muted">请先选择目标设备</span>`;
  } else if (!state.filePath) {
    crumbsEl.innerHTML = `<span class="muted">暂无可用路径</span>`;
  } else {
    const crumbs = splitBreadcrumbs(state.filePath);
    crumbsEl.innerHTML =
      `<button type="button" class="crumb-btn" data-nav-up="1" title="返回上级"><svg class="icon icon-xs" viewBox="0 0 24 24"><path d="M12 19V5m0 0l-6 6m6-6l6 6"/></svg><span>上级</span></button>` +
      crumbs
        .map((c, i) => `${i > 0 ? `<span class="muted">/</span>` : ""}<button type="button" class="crumb-btn" data-path="${escapeHtml(c.path)}">${escapeHtml(c.label)}</button>`)
        .join("");
  }

  const isGrid = state.fileViewMode === "grid";
  const wrapEl = $("filesTableWrap");
  const tableEl = wrapEl?.querySelector(".files-table");
  const tbody = $("filesTableBody");
  const gridEl = $("filesGrid");
  if (wrapEl) wrapEl.classList.toggle("is-grid-mode", isGrid);
  if (tableEl) tableEl.hidden = isGrid;
  if (gridEl) gridEl.hidden = !isGrid;

  const setEmptyState = (contentHtml, { isDanger = false } = {}) => {
    const styleAttr = isDanger ? ' style="color:var(--danger);"' : "";
    if (tbody) {
      tbody.innerHTML = `<tr><td colspan="6" class="empty-state"${styleAttr}>${contentHtml}</td></tr>`;
    }
    if (gridEl) {
      gridEl.innerHTML = `<div class="files-grid-empty"${styleAttr}>${contentHtml}</div>`;
    }
    renderBatchBar();
    renderFilesConnDiag();
  };

  disconnectThumbObserver();
  if (state.fileLoading) {
    setEmptyState(
      `<span class="file-loading-state"><span class="btn-spinner" aria-hidden="true"></span><span>${escapeHtml(state.fileLoadingText || "正在加载远端目录…")}</span></span>`,
    );
    return;
  }
  if (emptyHtml) {
    setEmptyState(emptyHtml);
    return;
  }
  if (errorMsg) {
    setEmptyState(escapeHtml(errorMsg), { isDanger: true });
    return;
  }
  if (!state.fileDeviceId) {
    setEmptyState("选择目标设备后加载远端文件列表");
    return;
  }
  if (!state.fileEntries.length) {
    setEmptyState("此目录为空");
    return;
  }

  const visibleEntries = getVisibleFileEntries();
  if (!visibleEntries.length) {
    setEmptyState(
      `没有匹配当前筛选或搜索条件的项目 <button type="button" class="btn btn-sm" data-reset-file-filters="1" style="margin-left:8px;">重置筛选</button>`,
    );
    return;
  }

  const isProxy = activeFsChannel() === "proxy";

  if (isGrid && gridEl) {
    gridEl.innerHTML = visibleEntries
      .map((entry, idx) => {
        const isSelected = state.selectedFilePaths.has(entry.path);
        const previewKind = entry.is_dir ? "none" : classifyPreviewKind(entry.name);
        const canPreview = previewKind !== "none";
        const typeLabel = entry.is_dir ? "目录" : canPreview ? previewKindLabel(previewKind) : "文件";
        const sizeLabel = entry.is_dir ? "目录" : formatBytes(entry.size);
        const dlUrl = entry.is_dir
          ? ""
          : buildFsDownloadUrl(state.fileDeviceId, entry.path, isProxy ? "proxy" : "direct", { inline: false });

        const thumbInner = fileTypeChipHtml(entry);
        const thumbTriggerHtml = entry.is_dir
          ? `<button type="button" class="file-grid-thumb-btn" data-fs-open="${escapeHtml(entry.path)}" title="打开 ${escapeHtml(entry.name)}">${thumbInner}</button>`
          : canPreview
            ? `<button type="button" class="file-grid-thumb-btn" data-fs-preview="${escapeHtml(entry.path)}" title="预览 ${escapeHtml(entry.name)}">${thumbInner}</button>`
            : `<div class="file-grid-thumb-static" title="${escapeHtml(entry.name)}">${thumbInner}</div>`;

        const quickActionsHtml = entry.is_dir
          ? `
            <button type="button" class="grid-icon-btn" data-fs-open="${escapeHtml(entry.path)}" title="打开目录" aria-label="打开 ${escapeHtml(entry.name)}">
              <svg class="icon icon-xs" viewBox="0 0 24 24"><path d="M5 12h14m-6-6 6 6-6 6"/></svg>
            </button>
          `
          : `
            ${
              canPreview
                ? `<button type="button" class="grid-icon-btn is-primary" data-fs-preview="${escapeHtml(entry.path)}" title="${previewKind === "video" || previewKind === "audio" ? "播放" : "预览"}" aria-label="预览 ${escapeHtml(entry.name)}">
                    <svg class="icon icon-xs" viewBox="0 0 24 24">${previewKind === "video" || previewKind === "audio" ? '<path d="M8 5v14l11-7z" fill="currentColor" stroke="none"/>' : '<path d="M2 12s3.5-7 10-7 10 7 10 7-3.5 7-10 7S2 12 2 12Z"/><circle cx="12" cy="12" r="3"/>'}</svg>
                  </button>`
                : ""
            }
            <a href="${escapeHtml(dlUrl)}" download="${escapeHtml(entry.name)}" class="grid-icon-btn" title="下载" aria-label="下载 ${escapeHtml(entry.name)}">
              <svg class="icon icon-xs" viewBox="0 0 24 24"><path d="M12 4v12m0 0-4-4m4 4 4-4"/><path d="M4 17v2a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-2"/></svg>
            </a>
            <button type="button" class="grid-icon-btn" data-fs-copy-link="${escapeHtml(dlUrl)}" title="复制直链" aria-label="复制直链 ${escapeHtml(entry.name)}">
              <svg class="icon icon-xs" viewBox="0 0 24 24"><path d="M10 13a5 5 0 0 0 7.07 0l2.12-2.12a5 5 0 1 0-7.07-7.07L10.9 5"/><path d="M14 11a5 5 0 0 0-7.07 0L4.8 13.12a5 5 0 1 0 7.07 7.07L13.1 19"/></svg>
            </button>
          `;

        return `
          <div class="file-grid-card${isSelected ? " is-selected" : ""}" data-row-index="${idx}">
            <label class="file-grid-check-wrap" title="选择">
              <input type="checkbox" class="file-row-check file-grid-check" data-fs-select="${escapeHtml(entry.path)}" data-row-index="${idx}" ${isSelected ? "checked" : ""} aria-label="选择 ${escapeHtml(entry.name)}" />
            </label>
            <div class="file-grid-thumb">
              ${thumbTriggerHtml}
              <span class="file-grid-badge">${escapeHtml(typeLabel)}</span>
            </div>
            <div class="file-grid-body">
              <div class="file-grid-name" title="${escapeHtml(entry.name)}">${escapeHtml(entry.name)}</div>
              <div class="file-grid-meta tabular">
                <span>${escapeHtml(sizeLabel)}</span>
              </div>
            </div>
            <div class="file-grid-actions">
              ${quickActionsHtml}
              <button type="button" class="grid-icon-btn" data-fs-rename="${escapeHtml(entry.path)}" data-name="${escapeHtml(entry.name)}" title="重命名" aria-label="重命名 ${escapeHtml(entry.name)}">
                <svg class="icon icon-xs" viewBox="0 0 24 24"><path d="M12 20h9"/><path d="M16.5 3.5a2.12 2.12 0 1 1 3 3L7 19l-4 1 1-4Z"/></svg>
              </button>
              <button type="button" class="grid-icon-btn is-danger" data-fs-delete="${escapeHtml(entry.path)}" data-dir="${entry.is_dir ? "1" : "0"}" title="删除" aria-label="删除 ${escapeHtml(entry.name)}">
                <svg class="icon icon-xs" viewBox="0 0 24 24"><path d="M3 6h18"/><path d="M8 6V4a1 1 0 0 1 1-1h6a1 1 0 0 1 1 1v2"/><path d="M19 6l-1 14a2 2 0 0 1-2 2H8a2 2 0 0 1-2-2L5 6"/></svg>
              </button>
            </div>
          </div>
        `;
      })
      .join("");
  } else if (tbody) {
    tbody.innerHTML = visibleEntries
      .map((entry, idx) => {
        const isSelected = state.selectedFilePaths.has(entry.path);
        const previewKind = entry.is_dir ? "none" : classifyPreviewKind(entry.name);
        const canPreview = previewKind !== "none";
        const typeLabel = entry.is_dir ? "目录" : canPreview ? previewKindLabel(previewKind) : "文件";
        const sizeLabel = entry.is_dir ? "—" : formatBytes(entry.size);
        const dlUrl = entry.is_dir
          ? ""
          : buildFsDownloadUrl(state.fileDeviceId, entry.path, isProxy ? "proxy" : "direct", { inline: false });
        const previewBtnLabel = previewKind === "video" || previewKind === "audio" ? "播放" : "预览";
        const primaryActions = entry.is_dir
          ? `<button type="button" class="btn btn-sm" data-fs-open="${escapeHtml(entry.path)}">打开</button>`
          : `${canPreview ? `<button type="button" class="btn btn-sm btn-primary" data-fs-preview="${escapeHtml(entry.path)}">${previewBtnLabel}</button>` : ""}<a href="${escapeHtml(dlUrl)}" download="${escapeHtml(entry.name)}" class="btn btn-sm">下载</a><button type="button" class="btn btn-sm" data-fs-copy-link="${escapeHtml(dlUrl)}">复制直链</button>`;

        const nameCellHtml = entry.is_dir
          ? `<button type="button" class="fs-dir-btn" data-fs-open="${escapeHtml(entry.path)}" title="${escapeHtml(entry.name)}">${fileTypeChipHtml(entry)}<span>${escapeHtml(entry.name)}</span></button>`
          : canPreview
            ? `<button type="button" class="fs-preview-btn" data-fs-preview="${escapeHtml(entry.path)}" title="${escapeHtml(entry.name)}">${fileTypeChipHtml(entry)}<span>${escapeHtml(entry.name)}</span></button>`
            : `<span class="fs-entry-name" title="${escapeHtml(entry.name)}">${fileTypeChipHtml(entry)}<span>${escapeHtml(entry.name)}</span></span>`;

        return `
          <tr class="file-row${isSelected ? " is-selected" : ""}" data-row-index="${idx}">
            <td class="col-check">
              <input type="checkbox" class="file-row-check" data-fs-select="${escapeHtml(entry.path)}" data-row-index="${idx}" ${isSelected ? "checked" : ""} aria-label="选择 ${escapeHtml(entry.name)}" />
            </td>
            <td class="col-name">${nameCellHtml}</td>
            <td class="col-type">${typeLabel}</td>
            <td class="col-size mono tabular">${escapeHtml(sizeLabel)}</td>
            <td class="col-mtime mono tabular">${escapeHtml(formatDateTime(entry.modified_unix))}</td>
            <td class="col-actions">
              <div class="btn-group">
                ${primaryActions}
                <button type="button" class="btn btn-sm" data-fs-rename="${escapeHtml(entry.path)}" data-name="${escapeHtml(entry.name)}">重命名</button>
                <button type="button" class="btn btn-sm btn-danger" data-fs-delete="${escapeHtml(entry.path)}" data-dir="${entry.is_dir ? "1" : "0"}">删除</button>
              </div>
            </td>
          </tr>
        `;
      })
      .join("");
  }
  renderBatchBar();
  renderFilesConnDiag();
  scheduleVisibleThumbnails();
}

function openPromptModal(title, label, initialValue, onConfirm, validator = null) {
  $("promptModalTitle").textContent = title;
  $("promptLabel").textContent = label;
  $("promptInput").value = initialValue || "";
  $("promptErrorText").hidden = true;
  $("promptErrorText").textContent = "";
  state.promptSeq = (state.promptSeq || 0) + 1;
  state.promptCallback = onConfirm;
  state.promptValidator = validator;
  openModal("promptModal");
  setTimeout(() => $("promptInput").focus(), 40);
}

// ---- Render: Install & Releases ----
async function loadInstallInfo(platform, { forceRefreshAndroid = false } = {}) {
  state.installPlatform = platform;
  document.querySelectorAll(".seg-tab[data-platform]").forEach((el) => {
    el.classList.toggle("active", el.dataset.platform === platform);
  });
  const titles = {
    windows: "Windows 一键安装命令（PowerShell）",
    linux: "Linux 一键安装命令（systemd）",
    android: "Android 绑定参数与命令",
  };
  $("installCmdLabel").textContent = titles[platform] || "安装命令";

  let info = null;
  let cmd = "";
  let bindPayload = "";
  let fetchError = "";
  try {
    info = await api.getInstallInfo(platform);
    cmd = info?.command || info?.script_command || "";
    bindPayload = info?.bind_uri || info?.qr_payload || "";
  } catch (err) {
    if (err.status === 401) return;
    fetchError = humanizeError(err, "无法获取安装信息");
    toast(`获取 ${platform} 安装信息失败：${fetchError}`, "error");
  }

  const base = info?.controller_url || window.location.origin || "http://127.0.0.1:18080";
  const fallbackControllerUrl = String(info?.fallback_controller_url || "").trim();
  if (!bindPayload && info?.token) {
    bindPayload = buildBindUri(base, info.token, fallbackControllerUrl);
  }
  if (bindPayload) {
    state.installAndroidBindPayload = bindPayload;
  } else if (platform !== "android" && (forceRefreshAndroid || !state.installAndroidBindPayload)) {
    try {
      const androidInfo = await api.getInstallInfo("android");
      const aBase = androidInfo?.controller_url || base;
      const aFallback = String(androidInfo?.fallback_controller_url || fallbackControllerUrl).trim();
      const aBind =
        androidInfo?.bind_uri ||
        androidInfo?.qr_payload ||
        (androidInfo?.token ? buildBindUri(aBase, androidInfo.token, aFallback) : "");
      if (aBind) {
        state.installAndroidBindPayload = aBind;
      }
    } catch {
      // Keep existing payload or fall back below.
    }
  }

  if (!bindPayload) {
    bindPayload =
      state.installAndroidBindPayload ||
      buildBindUri(base, api.token || "", fallbackControllerUrl);
  }

  if (!cmd) {
    if (platform === "windows") {
      cmd = `irm "${base}/install/windows.ps1" | iex`;
    } else if (platform === "linux") {
      cmd = `curl -fsSL "${base}/install/linux.sh" | sh`;
    } else {
      cmd = bindPayload;
    }
  }

  state.installCommand = cmd;
  state.installBindPayload = bindPayload;
  $("installCmdBox").textContent = cmd;
  const noteEl = $("installNote");
  if (fetchError) {
    noteEl.textContent = `获取后端安装信息失败（${fetchError}），当前显示本地回退示例。注意：真实命令与二维码包含你的 Master Token，请妥善保管。`;
    noteEl.style.color = "var(--danger)";
  } else {
    noteEl.textContent = "注意：一键安装命令与绑定二维码会携带你的 Master Token，请妥善保管，仅在受信任的设备上运行或扫码。";
    noteEl.style.color = "";
  }

  const fallbackEl = $("installFallbackHint");
  if (fallbackEl) {
    if (fallbackControllerUrl && isSafeHttpUrl(fallbackControllerUrl)) {
      fallbackEl.hidden = false;
      fallbackEl.innerHTML = `
        <span>双通道直连备用地址：<code>${escapeHtml(fallbackControllerUrl)}</code>（大文件上传或 CDN 不可达时可直连）</span>
        <a class="btn btn-sm" href="${escapeHtml(fallbackControllerUrl)}" target="_blank" rel="noopener noreferrer">打开直连域</a>
      `;
    } else {
      fallbackEl.hidden = true;
      fallbackEl.textContent = "";
    }
  }

  const qrBox = $("androidQrContainer");
  try {
    qrBox.innerHTML = renderQrSvg(bindPayload, { size: 176, darkColor: "#111318" });
  } catch (err) {
    qrBox.innerHTML = `<div class="muted" style="padding:12px;max-width:190px;text-align:left;line-height:1.5;">二维码无法生成（${escapeHtml(err.message || "内容过长")}），请直接复制绑定地址。</div>`;
  }
}

async function loadReleases() {
  const tbody = $("releasesTableBody");
  try {
    const res = await api.getReleases();
    state.releases = Array.isArray(res) ? res : Array.isArray(res?.releases) ? res.releases : [];
  } catch (err) {
    state.releases = [];
    if (err.status === 401) return;
    const releaseError = humanizeError(err, "加载发布版本失败");
    toast(releaseError, "error");
    tbody.innerHTML = `<tr><td colspan="6" class="empty-state" style="color:var(--danger);">${escapeHtml(releaseError)}</td></tr>`;
    return;
  }
  if (!state.releases.length) {
    tbody.innerHTML = `<tr><td colspan="6" class="empty-state">暂无发布制品记录</td></tr>`;
    return;
  }
  tbody.innerHTML = state.releases
    .map((r) => {
      const dlHtml = isSafeHttpUrl(r.download_url)
        ? `<a class="btn btn-sm" href="${escapeHtml(r.download_url)}" target="_blank" rel="noopener noreferrer">下载</a>`
        : `<span class="muted">不可用</span>`;
      return `
      <tr>
        <td>${osBadge(r.platform)} <span class="muted mono">${escapeHtml(r.arch || "")}</span></td>
        <td class="mono tabular">${escapeHtml(r.version)}</td>
        <td class="mono">${escapeHtml(r.filename)}</td>
        <td class="mono tabular">${escapeHtml(formatBytes(r.size_bytes))}</td>
        <td class="mono" style="max-width:260px;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;" title="${escapeHtml(r.sha256)}">${escapeHtml(r.sha256)}</td>
        <td>${dlHtml}</td>
      </tr>`;
    })
    .join("");
}

// ---- Event Bindings ----
function bindEvents() {
  // Navigation
  window.addEventListener("hashchange", () => {
    const h = window.location.hash.replace(/^#/, "");
    navigate(h || "home");
  });

  // Browser Back / Forward folder navigation inside #files
  window.addEventListener("popstate", (e) => {
    const st = e.state;
    if (!st || st.p2pView !== "files" || !st.deviceId || !st.path) return;
    if (state.route !== "files") {
      navigate("files");
    }
    if (state.fileDeviceId === st.deviceId) {
      if (state.filePath !== st.path) {
        loadFileList(st.deviceId, st.path, ++state.fileRequestSeq, activeFsChannel(), {}, "none");
      }
      return;
    }
    const dev = state.devices.find((d) => d.device_id === st.deviceId);
    if (dev && (dev.online || dev.is_self)) {
      state.fileDeviceId = st.deviceId;
      syncFileDeviceSelect();
      loadFileList(st.deviceId, st.path, ++state.fileRequestSeq, activeFsChannel(), {}, "none");
    }
  });

  document.querySelectorAll("[data-route]").forEach((el) => {
    el.addEventListener("click", (e) => {
      e.preventDefault();
      navigate(el.dataset.route);
    });
  });

  document.querySelectorAll("[data-nav]").forEach((el) => {
    el.addEventListener("click", () => navigate(el.dataset.nav));
  });

  // Topbar
  $("btnRefreshAll").addEventListener("click", () =>
    withButtonLoading($("btnRefreshAll"), "", () => refreshAll({ confirmDiscard: true })),
  );
  $("btnOpenToken").addEventListener("click", () => openTokenModal({ allowCancel: Boolean(api.token) }));

  // Device Rail selection
  $("deviceRailList").addEventListener("click", (e) => {
    const pruneBtn = e.target.closest("[data-prune-offline]");
    if (pruneBtn) {
      e.preventDefault();
      e.stopPropagation();
      pruneOfflineDevices(pruneBtn);
      return;
    }
    const btn = e.target.closest("[data-select-device]");
    if (!btn) return;
    state.selectedDeviceId = btn.dataset.selectDevice;
    renderHome();
  });

  // Host Stage actions
  $("btnUpdateHost")?.addEventListener("click", () => {
    const dev = ensureSelectedDevice();
    if (!dev) return;
    const updEval = evaluateDeviceUpdate(dev, state.releaseManifest);
    triggerUpdateForDevice(dev, { force: !updEval.hasUpdate, buttonEl: $("btnUpdateHost") });
  });

  $("btnUpdateAllOnline")?.addEventListener("click", () => {
    triggerUpdateAllOnlineDevices($("btnUpdateAllOnline"));
  });

  $("btnUpdateAllReleases")?.addEventListener("click", () => {
    triggerUpdateAllOnlineDevices($("btnUpdateAllReleases"));
  });

  $("btnRefreshManifest")?.addEventListener("click", () =>
    withButtonLoading($("btnRefreshManifest"), "扫描中…", async () => {
      try {
        const res = await api.refreshReleaseManifest();
        if (res?.manifest) state.releaseManifest = res.manifest;
        await loadReleases();
        renderHome();
        toast("已刷新在线更新源");
      } catch (err) {
        if (err.status !== 401) toast(humanizeError(err, "重扫清单失败"), "error");
      }
    }),
  );

  $("hostUpdateBanner")?.addEventListener("click", (e) => {
    const retryBtn = e.target.closest("[data-retry-update]");
    if (!retryBtn) return;
    const dev = state.devices.find((d) => d.device_id === retryBtn.dataset.retryUpdate);
    if (dev) triggerUpdateForDevice(dev, { force: true, buttonEl: retryBtn });
  });

  $("btnReconnectHost").addEventListener("click", () => {
    const dev = ensureSelectedDevice();
    if (!dev) return;
    reconnectDevices([dev.device_id], $("btnReconnectHost"));
  });

  $("btnReconnectAll").addEventListener("click", () => {
    const onlineIds = state.devices.filter((d) => d.online).map((d) => d.device_id);
    reconnectDevices(onlineIds, $("btnReconnectAll"));
  });

  $("btnReconnectNetworkLinks").addEventListener("click", () => {
    const onlineIds = state.devices.filter((d) => d.online).map((d) => d.device_id);
    reconnectDevices(onlineIds, $("btnReconnectNetworkLinks"));
  });

  const handleLinkTableReconnect = (e) => {
    const btn = e.target.closest("[data-reconnect-device]");
    if (!btn) return;
    reconnectDevices([btn.dataset.reconnectDevice], btn);
  };
  $("homeLinksBody").addEventListener("click", handleLinkTableReconnect);
  $("networkLinksBody").addEventListener("click", handleLinkTableReconnect);

  $("btnToggleHostDetails").addEventListener("click", () => {
    state.showHostDetails = !state.showHostDetails;
    renderHome();
  });

  $("btnRemoveSelectedHost").addEventListener("click", async () => {
    const dev = ensureSelectedDevice();
    if (!dev) return;
    const confirmed = await openConfirmModal({
      title: "移除设备",
      message: `确定移除设备「${dev.name || dev.device_id}」吗？此操作将从控制中心删除该设备记录。`,
      confirmText: "确认移除",
      cancelText: "取消",
      danger: true,
    });
    if (!confirmed) return;
    await withButtonLoading($("btnRemoveSelectedHost"), "", async () => {
      try {
        await api.deleteDevice(dev.device_id);
        toast("设备已移除");
        state.selectedDeviceId = "";
        await Promise.all([refreshDevices(), refreshLinks(), refreshNetwork()]);
      } catch (err) {
        if (err.status !== 401) toast(humanizeError(err, "移除设备失败"), "error");
      }
    });
  });

  $("btnHeroPrimary").addEventListener("click", async () => {
    const dev = ensureSelectedDevice();
    if (!dev) {
      navigate("install");
      return;
    }
    const sunshineTargetId = activeSunshineTargetId();
    if (sunshineTargetId && dev.device_id === sunshineTargetId) {
      const endpoint = "127.0.0.1:47989";
      const hintEl = $("streamGuideHostHint");
      if (hintEl) {
        hintEl.textContent = `当前串流通道已指向「${dev.name || dev.device_id}」。请在本地打开 Moonlight 客户端并连接到下方地址：`;
      }
      const inputEl = $("streamEndpointInput");
      if (inputEl) inputEl.value = endpoint;
      const feedbackEl = $("streamCopyFeedback");
      openModal("streamGuideModal");
      try {
        await copyText(endpoint);
        if (feedbackEl) {
          feedbackEl.textContent = `已自动复制 ${endpoint} 到剪贴板，可直接粘贴到 Moonlight。`;
        }
      } catch {
        if (feedbackEl) {
          feedbackEl.textContent = "自动复制未获浏览器授权，请手动选中上方地址按 Ctrl+C / Cmd+C 复制。";
        }
      }
      return;
    }
    await setSelectedAsSunshineHost(dev);
  });

  $("btnCopyStreamEndpoint")?.addEventListener("click", async () => {
    const endpoint = $("streamEndpointInput")?.value || "127.0.0.1:47989";
    const feedbackEl = $("streamCopyFeedback");
    try {
      await copyText(endpoint);
      if (feedbackEl) feedbackEl.textContent = `已复制 ${endpoint} 到剪贴板。`;
      toast(`已复制串流地址 ${endpoint}`);
    } catch {
      if (feedbackEl) {
        feedbackEl.textContent = "浏览器拒绝剪贴板访问，请手动选中上方地址复制。";
      }
      $("streamEndpointInput")?.select?.();
    }
  });

  $("btnHeroSecondary").addEventListener("click", async () => {
    const dev = ensureSelectedDevice();
    if (!dev) {
      navigate("install");
      return;
    }
    if (dev.online || dev.is_self) {
      state.fileDeviceId = dev.device_id;
      navigate("files");
      await loadFileRoots(dev.device_id);
    } else {
      navigate("network");
    }
  });

  $("toolFiles").addEventListener("click", async () => {
    const dev = ensureSelectedDevice();
    if (!dev || !(dev.online || dev.is_self)) return;
    state.fileDeviceId = dev.device_id;
    navigate("files");
    await loadFileRoots(dev.device_id);
  });
  $("toolMappings").addEventListener("click", () => navigate("network"));
  const closeToolMoreMenu = () => {
    const menu = $("toolMoreMenu");
    const btn = $("btnToolMore");
    if (menu) menu.hidden = true;
    if (btn) btn.setAttribute("aria-expanded", "false");
  };
  $("btnToolMore")?.addEventListener("click", (e) => {
    e.stopPropagation();
    const menu = $("toolMoreMenu");
    const btn = $("btnToolMore");
    if (!menu) return;
    const nextOpen = menu.hidden;
    menu.hidden = !nextOpen;
    if (btn) btn.setAttribute("aria-expanded", nextOpen ? "true" : "false");
  });
  document.addEventListener("click", (e) => {
    const menu = $("toolMoreMenu");
    if (!menu || menu.hidden) return;
    if (!e.target.closest(".tool-more-wrap")) closeToolMoreMenu();
  });
  document.addEventListener("keydown", (e) => {
    if (e.key === "Escape") closeToolMoreMenu();
  });
  $("themeSwitcher")?.addEventListener("click", (e) => {
    const btn = e.target.closest("[data-theme-mode]");
    if (!btn) return;
    applyThemeMode(btn.dataset.themeMode, { suppressTransition: true });
  });
  $("toolReboot").addEventListener("click", () => {
    closeToolMoreMenu();
    const dev = ensureSelectedDevice();
    if (dev && deviceSupportsPower(dev)) openPowerModal(dev.device_id, "reboot");
  });
  $("toolShutdown").addEventListener("click", () => {
    closeToolMoreMenu();
    const dev = ensureSelectedDevice();
    if (dev && deviceSupportsPower(dev)) openPowerModal(dev.device_id, "shutdown");
  });

  // Transfer queue cancel / retry / dismiss / clear delegation
  const handleQueueClick = (e) => {
    const cancelBtn = e.target.closest("[data-transfer-cancel]");
    if (cancelBtn) {
      const item = state.transfers.find((t) => t.id === cancelBtn.dataset.transferCancel);
      if (!item) return;
      if (item.status === "uploading") {
        item.abortController?.abort();
      } else if (item.status === "queued") {
        const pendingJob = state.uploadPendingQueue.find((j) => j.transfer === item);
        if (pendingJob) pendingJob.cancelled = true;
        item.status = "error";
        item.error = "已取消";
        trimTransferHistory();
        renderTransferQueues();
        toast(`已取消上传：${item.name}`, "warn");
      }
      return;
    }
    const retryBtn = e.target.closest("[data-transfer-retry]");
    if (retryBtn) {
      const item = state.transfers.find((t) => t.id === retryBtn.dataset.transferRetry);
      if (item) retryTransferItem(item);
      return;
    }
    const dismissBtn = e.target.closest("[data-transfer-dismiss]");
    if (dismissBtn) {
      const id = dismissBtn.dataset.transferDismiss;
      const idx = state.transfers.findIndex((t) => t.id === id);
      if (idx >= 0) {
        state.transfers[idx].retryPayload = null;
        state.transfers[idx].abortController = null;
        state.transfers.splice(idx, 1);
        renderTransferQueues();
      }
    }
  };
  $("homeTransferQueue").addEventListener("click", handleQueueClick);
  $("filesTransferQueue").addEventListener("click", handleQueueClick);
  $("btnClearFinishedTransfers").addEventListener("click", () => {
    state.transfers = state.transfers.filter((t) => {
      const keep = t.status === "uploading" || t.status === "queued";
      if (!keep) {
        t.retryPayload = null;
        t.abortController = null;
      }
      return keep;
    });
    renderTransferQueues();
  });

  // Token Modal (eye toggle + auto-extract token from pasted p2p-remote://bind?... URI)
  $("btnToggleTokenVisibility")?.addEventListener("click", () => {
    const input = $("masterTokenInput");
    if (!input) return;
    setTokenInputVisible(input.type === "password");
    input.focus();
  });
  $("masterTokenInput")?.addEventListener("paste", (e) => {
    const pasted = e.clipboardData?.getData?.("text") || "";
    const parsed = extractTokenFromInput(pasted);
    if (parsed.extractedFromUri && parsed.token) {
      e.preventDefault();
      applyTokenPasteExtraction(pasted, { notify: true });
    }
  });
  $("masterTokenInput")?.addEventListener("input", (e) => {
    const val = String(e.target?.value || "");
    if (/^["'`\s]*p2p-remote:\/\/bind\b/i.test(val)) {
      applyTokenPasteExtraction(val, { notify: true });
    }
  });
  $("tokenForm").addEventListener("submit", async (e) => {
    e.preventDefault();
    const extracted = applyTokenPasteExtraction($("masterTokenInput").value, { notify: false });
    const token = extracted.token || $("masterTokenInput").value.trim();
    const errEl = $("tokenErrorText");
    const submitBtn = e.currentTarget.querySelector('button[type="submit"]');
    if (!token) {
      errEl.textContent = "请输入 Master Token";
      errEl.hidden = false;
      return;
    }
    errEl.hidden = true;
    const origText = submitBtn.textContent;
    submitBtn.disabled = true;
    submitBtn.textContent = "验证中...";
    try {
      await api.verifyToken(token);
      api.setToken(token);
      disconnectEventStream();
      resetThumbEngine();
      clearRuntimePreviewCaches();
      state.unauthorizedHandled = false;
      closeModal("tokenModal");
      await refreshAll();
      connectEventStream();
      reschedulePolling();
    } catch (err) {
      errEl.textContent = humanizeError(err, "Master Token 验证失败");
      errEl.hidden = false;
    } finally {
      submitBtn.disabled = false;
      submitBtn.textContent = origText;
    }
  });
  $("btnCancelToken").addEventListener("click", () => closeModal("tokenModal"));

  // Reusable D1 Confirm Modal
  $("btnConfirmOk")?.addEventListener("click", () => settleConfirmModal(true));
  $("btnConfirmCancel")?.addEventListener("click", () => settleConfirmModal(false));

  // Upload Overwrite Conflict 3-Button Modal
  $("btnConflictOverwrite")?.addEventListener("click", () => settleUploadConflictModal("overwrite"));
  $("btnConflictKeepBoth")?.addEventListener("click", () => settleUploadConflictModal("rename"));
  $("btnConflictCancel")?.addEventListener("click", () => settleUploadConflictModal("cancel"));

  // Plain-Language Connection Diagnostics Card 1-Click Actions
  const openNetworkProxySetting = () => {
    navigate("network");
    setTimeout(() => {
      const acc = $("accFileProxySettings");
      if (acc) acc.open = true;
      const el = $("netFileProxy");
      el?.scrollIntoView?.({ behavior: "smooth", block: "center" });
      el?.focus?.();
    }, 60);
  };
  const handleConnDiagClick = (e) => {
    const reconnectBtn = e.target.closest("[data-diag-reconnect]");
    if (reconnectBtn) {
      const deviceId = reconnectBtn.dataset.diagReconnect;
      if (deviceId) {
        invalidateLocalAgentProbe();
        reconnectDevices([deviceId], reconnectBtn);
      }
      return;
    }
    const switchProxyBtn = e.target.closest("[data-diag-switch-proxy]");
    if (switchProxyBtn) {
      const deviceId = switchProxyBtn.dataset.diagSwitchProxy || state.fileDeviceId || state.selectedDeviceId;
      state.fileChannelMode = "proxy";
      if (deviceId) {
        state.fileDeviceId = deviceId;
      }
      if (state.route !== "files") {
        navigate("files");
      }
      if (deviceId) {
        loadFileRoots(deviceId);
      } else {
        updateFileChannelUi();
      }
      toast("已切换至应急文件通道");
      return;
    }
    if (e.target.closest("[data-goto-enable-proxy]")) {
      openNetworkProxySetting();
    }
  };
  $("hostConnDiagCard")?.addEventListener("click", handleConnDiagClick);
  $("filesConnDiagCard")?.addEventListener("click", handleConnDiagClick);

  // Close buttons for generic modals
  document.querySelectorAll("[data-close-modal]").forEach((btn) => {
    btn.addEventListener("click", () => closeModal(btn.dataset.closeModal));
  });

  // Backdrop click & Escape / Arrow navigation for modals
  document.querySelectorAll(".modal-overlay").forEach((overlay) => {
    overlay.addEventListener("click", (e) => {
      if (e.target !== overlay) return;
      if (overlay.id === "tokenModal" && $("btnCancelToken").hidden) return;
      if (overlay.id === "confirmModal") {
        settleConfirmModal(false);
        return;
      }
      if (overlay.id === "uploadConflictModal") {
        settleUploadConflictModal("cancel");
        return;
      }
      if (overlay.id === "powerModal") {
        cancelPowerModal();
        return;
      }
      if (overlay.id === "filePreviewModal") {
        closePreviewModal();
        return;
      }
      closeModal(overlay.id);
    });
  });

  document.addEventListener("keydown", (e) => {
    const previewOpen = $("filePreviewModal")?.classList.contains("open");
    if (previewOpen && (e.key === "ArrowLeft" || e.key === "ArrowRight")) {
      const tag = String(e.target?.tagName || "").toUpperCase();
      if (tag !== "INPUT" && tag !== "TEXTAREA" && tag !== "SELECT" && tag !== "VIDEO" && tag !== "AUDIO") {
        e.preventDefault();
        navigatePreview(e.key === "ArrowLeft" ? -1 : 1);
      }
      return;
    }
    if (e.key !== "Escape") return;
    const openOverlays = Array.from(document.querySelectorAll(".modal-overlay.open"));
    if (!openOverlays.length) return;
    const top = openOverlays[openOverlays.length - 1];
    if (top.id === "tokenModal" && $("btnCancelToken").hidden) return;
    if (top.id === "confirmModal") {
      settleConfirmModal(false);
      return;
    }
    if (top.id === "uploadConflictModal") {
      settleUploadConflictModal("cancel");
      return;
    }
    if (top.id === "powerModal") {
      cancelPowerModal();
      return;
    }
    if (top.id === "filePreviewModal") {
      closePreviewModal();
      return;
    }
    closeModal(top.id);
  });

  $("btnPreviewClose")?.addEventListener("click", closePreviewModal);
  $("btnPreviewPrev")?.addEventListener("click", () => navigatePreview(-1));
  $("btnPreviewNext")?.addEventListener("click", () => navigatePreview(1));
  $("btnPreviewCopyLink")?.addEventListener("click", async () => {
    const ctx = state.previewCtx;
    if (!ctx?.rawUrl) return;
    const url = typeof window !== "undefined" && window.location?.origin
      ? new URL(ctx.rawUrl, window.location.origin).toString()
      : ctx.rawUrl;
    const isProxy = ctx.channel === "proxy";
    try {
      await copyText(url);
      toast(
        isProxy
          ? "IDM 直链已复制（包含 Master Token，请勿外传）"
          : "IDM 直链已复制到剪贴板",
        isProxy ? "warn" : "success",
      );
    } catch {
      toast("浏览器拒绝剪贴板访问，请右键下载按钮复制", "warn");
    }
  });

  // Power Modal
  $("btnPowerProceed").addEventListener("click", handlePowerProceed);
  $("btnPowerCancel").addEventListener("click", cancelPowerModal);

  // Network Controls
  ["netMode", "netCidr", "netTransport", "netFec", "netFileProxy"].forEach((id) => {
    $(id).addEventListener("change", syncNetworkFormToState);
    $(id).addEventListener("input", syncNetworkFormToState);
  });
  $("btnSaveNetwork").addEventListener("click", saveNetworkConfig);
  $("btnRefreshLinks").addEventListener("click", () =>
    withButtonLoading($("btnRefreshLinks"), "刷新中…", refreshLinks),
  );

  // Network Presets
  $("btnAddSunshine").addEventListener("click", () => {
    openPresetConfirm({ kind: "sunshine" });
  });
  $("btnAddSsh").addEventListener("click", () => {
    openPresetConfirm({ kind: "ssh" });
  });
  $("btnAddRdp").addEventListener("click", () => {
    openPresetConfirm({ kind: "rdp" });
  });
  $("presetSource").addEventListener("change", refreshPresetModalPreview);
  $("presetTarget").addEventListener("change", refreshPresetModalPreview);
  $("presetConfirmBtn").addEventListener("click", commitPresetConfirm);

  // Members
  $("btnAddMember").addEventListener("click", () => {
    const sel = $("memberDeviceSelect");
    sel.innerHTML = state.devices
      .map((d) => `<option value="${escapeHtml(d.device_id)}">${escapeHtml(d.name || d.device_id)}</option>`)
      .join("");
    if (!state.devices.length) {
      toast("暂无可添加的设备", "warn");
      return;
    }
    $("memberVirtualIp").value = "";
    $("memberRoutes").value = "";
    openModal("memberModal");
  });
  $("memberForm").addEventListener("submit", (e) => {
    e.preventDefault();
    const deviceId = $("memberDeviceSelect").value;
    if (!deviceId) return;
    if (state.network.members.some((m) => m.device_id === deviceId)) {
      toast("该设备已在网络成员列表中", "warn");
      return;
    }
    const routes = $("memberRoutes")
      .value.split(",")
      .map((s) => s.trim())
      .filter(Boolean);
    state.network.members.push({
      device_id: deviceId,
      name: deviceLabel(deviceId),
      virtual_ip: $("memberVirtualIp").value.trim() || null,
      shared_routes: routes,
      role_hint: null,
    });
    markNetworkDirty(true);
    renderNetwork();
    closeModal("memberModal");
  });
  $("membersTableBody").addEventListener("click", (e) => {
    const btn = e.target.closest("[data-member-remove]");
    if (!btn) return;
    state.network.members.splice(Number(btn.dataset.memberRemove), 1);
    markNetworkDirty(true);
    renderNetwork();
  });

  // Custom Mapping Rule (Add + Edit + Immediate Save & Push)
  const openRuleModal = (editIndex = -1) => {
    const opts = state.devices.length
      ? state.devices.map((d) => `<option value="${escapeHtml(d.device_id)}">${escapeHtml(d.name || d.device_id)}</option>`).join("")
      : `<option value="">未绑定设备</option>`;
    $("ruleSource").innerHTML = opts;
    $("ruleTarget").innerHTML = opts;
    state.editingRuleIndex = editIndex;
    const existing = editIndex >= 0 ? state.network.port_mappings[editIndex] : null;
    if (existing) {
      $("ruleModalTitle").textContent = "编辑端口映射规则";
      if ($("btnRuleSubmit")) $("btnRuleSubmit").textContent = "保存并下发";
      $("ruleName").value = existing.name || "";
      $("ruleProto").value = existing.proto === "udp" ? "udp" : "tcp";
      if (existing.source_device_id) $("ruleSource").value = existing.source_device_id;
      if (existing.target_device_id) $("ruleTarget").value = existing.target_device_id;
      $("ruleListen").value = existing.listen_addr || "";
      $("ruleTargetAddr").value = existing.target_addr || "";
    } else {
      $("ruleModalTitle").textContent = "自定义端口映射规则";
      if ($("btnRuleSubmit")) $("btnRuleSubmit").textContent = "添加并下发";
      const [src, dst] = suggestPresetPair();
      if (src) $("ruleSource").value = src;
      if (dst) $("ruleTarget").value = dst;
      $("ruleName").value = "";
      $("ruleProto").value = "tcp";
      $("ruleListen").value = "";
      $("ruleTargetAddr").value = "";
    }
    $("ruleErrorText").hidden = true;
    $("ruleErrorText").textContent = "";
    openModal("ruleModal");
  };

  $("btnAddCustomRule").addEventListener("click", () => {
    openRuleModal(-1);
  });
  $("ruleForm").addEventListener("submit", async (e) => {
    e.preventDefault();
    const srcId = $("ruleSource").value;
    const dstId = $("ruleTarget").value;
    const listenAddr = normalizePortAddrInput($("ruleListen").value);
    const targetAddr = normalizePortAddrInput($("ruleTargetAddr").value);
    const errEl = $("ruleErrorText");
    if (srcId && dstId && srcId === dstId) {
      errEl.textContent = "源设备与目标设备不能相同";
      errEl.hidden = false;
      return;
    }
    if (!validateMappingAddr(listenAddr)) {
      errEl.textContent = "本地监听地址格式无效：请输入端口号（如 8080）或 IPv4/[IPv6]:端口（如 127.0.0.1:8080）";
      errEl.hidden = false;
      return;
    }
    if (!validateMappingAddr(targetAddr)) {
      errEl.textContent = "目标地址格式无效：请输入端口号（如 8080）或 IPv4/[IPv6]:端口（如 127.0.0.1:8080）";
      errEl.hidden = false;
      return;
    }
    errEl.hidden = true;
    const editIdx = state.editingRuleIndex;
    if (editIdx >= 0 && state.network.port_mappings[editIdx]) {
      const prev = state.network.port_mappings[editIdx];
      const updated = {
        ...prev,
        name: $("ruleName").value.trim() || prev.name,
        source_device_id: srcId,
        target_device_id: dstId,
        proto: $("ruleProto").value,
        listen_addr: listenAddr,
        target_addr: targetAddr,
      };
      const others = state.network.port_mappings.filter((_, i) => i !== editIdx);
      const { conflicts } = findMappingRuleConflicts(others, [updated]);
      if (conflicts.length) {
        errEl.textContent = describeRuleConflict(conflicts[0]);
        errEl.hidden = false;
        return;
      }
      state.network.port_mappings[editIdx] = updated;
      state.editingRuleIndex = -1;
      markNetworkDirty(true);
      renderHome();
      renderNetwork();
      closeModal("ruleModal");
      await saveNetworkConfig();
      return;
    }

    const result = addMappingRules([
      {
        id: `custom-${Date.now()}`,
        name: $("ruleName").value.trim(),
        preset: null,
        source_device_id: srcId,
        target_device_id: dstId,
        proto: $("ruleProto").value,
        listen_addr: listenAddr,
        target_addr: targetAddr,
        enabled: true,
      },
    ], { silent: true });
    if (result.conflicts.length) {
      errEl.textContent = describeRuleConflict(result.conflicts[0]);
      errEl.hidden = false;
      return;
    }
    closeModal("ruleModal");
    await saveNetworkConfig();
  });
  $("mappingsTableBody").addEventListener("change", (e) => {
    const toggle = e.target.closest("[data-rule-toggle]");
    if (!toggle) return;
    const idx = Number(toggle.dataset.ruleToggle);
    if (state.network.port_mappings[idx]) {
      state.network.port_mappings[idx].enabled = toggle.checked;
      markNetworkDirty(true);
      renderHome();
    }
  });
  $("mappingsTableBody").addEventListener("click", (e) => {
    const editBtn = e.target.closest("[data-rule-edit]");
    if (editBtn) {
      openRuleModal(Number(editBtn.dataset.ruleEdit));
      return;
    }
    const btn = e.target.closest("[data-rule-remove]");
    if (!btn) return;
    state.network.port_mappings.splice(Number(btn.dataset.ruleRemove), 1);
    markNetworkDirty(true);
    renderHome();
    renderNetwork();
  });

  // Files
  $("fileChannelTabs").addEventListener("click", (e) => {
    const btn = e.target.closest("[data-file-channel]");
    if (!btn) return;
    const mode = btn.dataset.fileChannel;
    if (!["auto", "direct", "proxy"].includes(mode)) return;
    state.fileChannelMode = mode;
    if (mode === "direct") {
      invalidateLocalAgentProbe();
    }
    if (state.fileDeviceId) {
      loadFileRoots(state.fileDeviceId);
    } else {
      resetThumbEngine();
      state.fileActiveChannel = mode === "proxy" ? "proxy" : "direct";
      state.fileChannelReason = mode === "auto" ? "" : "manual";
      updateFileChannelUi();
      if (mode === "proxy" && !state.savedAllowFileProxy) {
        renderFiles("", {
          emptyHtml: proxyDisabledEmptyHtml(
            "应急文件代理未开启",
            "当前未开启控制中心应急文件代理。开启后可在无客户端浏览器中通过控制中心传输文件（隧道中继仍严格禁止）。",
          ),
        });
      } else {
        renderFiles();
      }
    }
  });
  $("btnSaveLocalAgent").addEventListener("click", () =>
    withButtonLoading($("btnSaveLocalAgent"), "应用中…", async () => {
      const saved = api.setLocalAgentOrigin($("localAgentOriginInput").value);
      $("localAgentOriginInput").value = saved;
      invalidateLocalAgentProbe();
      await probeLocalAgentStatus();
      renderHome();
      syncFileDeviceSelect();
      toast(`本地 Agent 地址已更新：${saved}`);
      if (state.fileDeviceId && state.fileChannelMode !== "proxy") {
        await loadFileRoots(state.fileDeviceId);
      }
    }),
  );
  $("fileDeviceSelect").addEventListener("change", (e) => loadFileRoots(e.target.value));
  $("btnFileRefresh").addEventListener("click", () => {
    if (!state.fileDeviceId) return;
    withButtonLoading($("btnFileRefresh"), "刷新中…", async () => {
      if (state.fileChannelMode === "auto" && state.fileActiveChannel === "proxy") {
        invalidateLocalAgentProbe();
        await loadFileRoots(state.fileDeviceId);
        return;
      }
      if (state.filePath) {
        await loadFileList(state.fileDeviceId, state.filePath);
      } else {
        invalidateLocalAgentProbe();
        await loadFileRoots(state.fileDeviceId);
      }
    });
  });
  $("fileShortcutsBar").addEventListener("click", (e) => {
    if (!state.fileDeviceId) return;
    if (e.target.closest("[data-toggle-shortcut-edit]")) {
      state.shortcutEditMode = !state.shortcutEditMode;
      renderFiles();
      return;
    }
    if (e.target.closest("[data-shortcut-reset]")) {
      resetHostShortcutPrefs(state.fileDeviceId);
      toast("已恢复默认快捷目录");
      renderFiles();
      return;
    }
    const hideBtn = e.target.closest("[data-shortcut-hide]");
    if (hideBtn) {
      const normKey = normalizeShortcutPrefPath(hideBtn.dataset.shortcutHide);
      if (normKey) {
        const prefs = getHostShortcutPrefs(state.fileDeviceId);
        if (!prefs.hiddenPaths.includes(normKey)) {
          prefs.hiddenPaths.push(normKey);
          saveHostShortcutPrefs(state.fileDeviceId, prefs);
        }
        renderFiles();
      }
      return;
    }
    const restoreBtn = e.target.closest("[data-shortcut-restore]");
    if (restoreBtn) {
      const normKey = normalizeShortcutPrefPath(restoreBtn.dataset.shortcutRestore);
      if (normKey) {
        const prefs = getHostShortcutPrefs(state.fileDeviceId);
        prefs.hiddenPaths = prefs.hiddenPaths.filter((p) => p !== normKey);
        saveHostShortcutPrefs(state.fileDeviceId, prefs);
        renderFiles();
      }
      return;
    }
    const moveBtn = e.target.closest("[data-shortcut-move]");
    if (moveBtn) {
      const dir = moveBtn.dataset.shortcutMove;
      const targetKey = normalizeShortcutPrefPath(moveBtn.dataset.shortcutPath);
      const { visible, prefs } = getResolvedHostShortcuts(state.fileDeviceId);
      const order = visible.map((item) => item.normKey);
      const idx = order.indexOf(targetKey);
      const swapIdx = dir === "left" ? idx - 1 : idx + 1;
      if (idx >= 0 && swapIdx >= 0 && swapIdx < order.length) {
        const tmp = order[idx];
        order[idx] = order[swapIdx];
        order[swapIdx] = tmp;
        prefs.orderedPaths = order;
        saveHostShortcutPrefs(state.fileDeviceId, prefs);
        renderFiles();
      }
      return;
    }
    const renameBtn = e.target.closest("[data-shortcut-rename]");
    if (renameBtn) {
      const rawPath = renameBtn.dataset.shortcutRename;
      const normKey = normalizeShortcutPrefPath(rawPath);
      const currentLabel = renameBtn.dataset.currentLabel || rawPath;
      const deviceId = state.fileDeviceId;
      openPromptModal(
        "重命名快捷目录",
        "显示名称",
        currentLabel,
        (newLabel) => {
          const prefs = getHostShortcutPrefs(deviceId);
          prefs.labelOverrides[normKey] = newLabel;
          saveHostShortcutPrefs(deviceId, prefs);
          toast("快捷目录名称已更新");
          renderFiles();
        },
        (val) => {
          const clean = String(val ?? "").trim();
          if (!clean) return { ok: false, error: "显示名称不能为空" };
          if (clean.length > 40) return { ok: false, error: "显示名称不能超过 40 个字符" };
          return { ok: true, value: clean };
        },
      );
      return;
    }
    const removeBtn = e.target.closest("[data-remove-custom-shortcut]");
    if (removeBtn) {
      e.preventDefault();
      e.stopPropagation();
      removeHostCustomShortcut(state.fileDeviceId, removeBtn.dataset.removeCustomShortcut);
      toast("已移除收藏目录");
      renderFiles();
      return;
    }
    const btn = e.target.closest("[data-root]");
    if (btn) loadFileList(state.fileDeviceId, btn.dataset.root);
  });
  $("fileViewToggle")?.addEventListener("click", (e) => {
    const btn = e.target.closest("[data-file-view]");
    if (!btn) return;
    const mode = btn.dataset.fileView === "grid" ? "grid" : "list";
    if (state.fileViewMode === mode) return;
    state.fileViewMode = saveFileViewMode(mode);
    renderFiles();
  });
  $("btnSetHomeDir")?.addEventListener("click", () => {
    if (!state.fileDeviceId || !state.filePath) return;
    const currentHome = getHostHomeDir(state.fileDeviceId);
    if (currentHome === state.filePath) {
      setHostHomeDir(state.fileDeviceId, "");
      toast("已取消该设备的自定义主目录");
    } else {
      setHostHomeDir(state.fileDeviceId, state.filePath);
      toast(`已设为默认主目录：${state.filePath}`);
    }
    renderFiles();
  });
  $("btnResetHomeDir")?.addEventListener("click", () => {
    if (!state.fileDeviceId) return;
    setHostHomeDir(state.fileDeviceId, "");
    toast("已重置为设备默认主目录");
    renderFiles();
  });
  $("btnToggleBookmarkDir")?.addEventListener("click", () => {
    if (!state.fileDeviceId || !state.filePath) return;
    const list = getHostCustomShortcuts(state.fileDeviceId);
    if (list.some((item) => item.path === state.filePath)) {
      removeHostCustomShortcut(state.fileDeviceId, state.filePath);
      toast("已取消收藏当前目录");
    } else {
      addHostCustomShortcut(state.fileDeviceId, state.filePath);
      toast(`已收藏目录：${state.filePath}`);
    }
    renderFiles();
  });
  $("fileFilterPills")?.addEventListener("click", (e) => {
    const btn = e.target.closest("[data-file-filter]");
    if (!btn) return;
    state.fileFilterKind = btn.dataset.fileFilter || "all";
    renderFiles();
  });
  $("fileSortSelect")?.addEventListener("change", (e) => {
    state.fileSortBy = e.target.value || "name";
    renderFiles();
  });
  $("btnFileSortDir")?.addEventListener("click", () => {
    state.fileSortDir = state.fileSortDir === "asc" ? "desc" : "asc";
    renderFiles();
  });
  $("fileSearchInput")?.addEventListener("input", (e) => {
    state.fileSearchQuery = e.target.value || "";
    renderFiles();
  });
  $("btnFileSearchClear")?.addEventListener("click", () => {
    state.fileSearchQuery = "";
    const input = $("fileSearchInput");
    if (input) {
      input.value = "";
      input.focus();
    }
    renderFiles();
  });
  $("fileBreadcrumbs").addEventListener("click", (e) => {
    const up = e.target.closest("[data-nav-up]");
    if (up && state.fileDeviceId && state.filePath) {
      loadFileList(state.fileDeviceId, parentRemotePath(state.filePath));
      return;
    }
    const crumb = e.target.closest("[data-path]");
    if (crumb && state.fileDeviceId) loadFileList(state.fileDeviceId, crumb.dataset.path);
  });
  $("fileSelectAll")?.addEventListener("change", (e) => {
    if (e.target.checked) {
      selectAllCurrentFiles();
    } else {
      clearFileSelection();
    }
  });
  $("btnBatchSelectAll")?.addEventListener("click", selectAllCurrentFiles);
  $("btnBatchClear")?.addEventListener("click", clearFileSelection);
  $("btnBatchDownload")?.addEventListener("click", triggerStaggeredBatchDownload);
  $("btnBatchDelete")?.addEventListener("click", runBatchDelete);

  $("btnFileMkdir").addEventListener("click", () => {
    if (!state.fileDeviceId) return toast("请先选择目标设备", "warn");
    if (!state.filePath) return toast("当前无有效目录，请先加载设备根目录", "warn");
    const channel = activeFsChannel();
    const deviceId = state.fileDeviceId;
    const dirPath = state.filePath;
    openPromptModal(
      "新建目录",
      "目录名称",
      "",
      async (name) => {
        const target = joinRemotePath(dirPath, name);
        if (channel === "proxy") {
          await api.proxyFsMkdir(deviceId, target);
        } else {
          await api.fsMkdir(deviceId, target);
        }
        toast("目录已创建");
        await loadFileList(deviceId, dirPath, ++state.fileRequestSeq, channel, { preserveView: true });
      },
      validateSingleSegmentName,
    );
  });
  $("btnFileUpload").addEventListener("click", () => {
    if (!state.fileDeviceId) return toast("请先选择目标设备", "warn");
    if (!state.filePath) return toast("当前无有效目录，请先加载设备根目录", "warn");
    $("fileUploadInput").click();
  });
  $("fileUploadInput").addEventListener("change", (e) => {
    const files = Array.from(e.target.files || []);
    e.target.value = "";
    if (!files.length) return;
    enqueueFilesUpload(files);
  });

  // Drag-and-drop file upload onto #filesTableWrap with depth counter
  const filesDropZone = $("filesTableWrap");
  if (filesDropZone) {
    const hasDraggedFiles = (e) => {
      const types = e.dataTransfer?.types;
      return Boolean(types && Array.from(types).includes("Files"));
    };
    const clearDropActive = () => {
      state.fileDragDepth = 0;
      filesDropZone.classList.remove("is-drop-active");
    };
    filesDropZone.addEventListener("dragenter", (e) => {
      if (!hasDraggedFiles(e)) return;
      e.preventDefault();
      state.fileDragDepth += 1;
      filesDropZone.classList.add("is-drop-active");
    });
    filesDropZone.addEventListener("dragover", (e) => {
      if (!hasDraggedFiles(e)) return;
      e.preventDefault();
      if (e.dataTransfer) e.dataTransfer.dropEffect = "copy";
      filesDropZone.classList.add("is-drop-active");
    });
    filesDropZone.addEventListener("dragleave", () => {
      if (state.fileDragDepth <= 0) return;
      state.fileDragDepth -= 1;
      if (state.fileDragDepth === 0) {
        filesDropZone.classList.remove("is-drop-active");
      }
    });
    filesDropZone.addEventListener("drop", (e) => {
      e.preventDefault();
      clearDropActive();
      const files = Array.from(e.dataTransfer?.files || []);
      if (!files.length) return;
      enqueueFilesUpload(files);
    });
    window.addEventListener("dragend", clearDropActive);
    window.addEventListener("blur", clearDropActive);
  }
  const handleFilesItemClick = async (e) => {
    const resetFiltersBtn = e.target.closest("[data-reset-file-filters]");
    if (resetFiltersBtn) {
      state.fileFilterKind = "all";
      state.fileSearchQuery = "";
      const input = $("fileSearchInput");
      if (input) input.value = "";
      renderFiles();
      return;
    }
    const check = e.target.closest(".file-row-check[data-fs-select]");
    if (check) {
      const visible = getVisibleFileEntries();
      const idx = Number(check.dataset.rowIndex);
      const checked = Boolean(check.checked);
      if (
        e.shiftKey &&
        state.lastSelectedIndex >= 0 &&
        state.lastSelectedIndex < visible.length &&
        Number.isInteger(idx) &&
        idx >= 0 &&
        idx < visible.length
      ) {
        const start = Math.min(state.lastSelectedIndex, idx);
        const end = Math.max(state.lastSelectedIndex, idx);
        for (let i = start; i <= end; i += 1) {
          const itemPath = visible[i].path;
          if (checked) {
            state.selectedFilePaths.add(itemPath);
          } else {
            state.selectedFilePaths.delete(itemPath);
          }
        }
        state.lastSelectedIndex = idx;
        renderFiles();
      } else {
        const path = check.dataset.fsSelect;
        if (checked) {
          state.selectedFilePaths.add(path);
        } else {
          state.selectedFilePaths.delete(path);
        }
        if (Number.isInteger(idx) && idx >= 0) {
          state.lastSelectedIndex = idx;
        }
        const row = check.closest("tr.file-row, .file-grid-card");
        row?.classList.toggle("is-selected", checked);
        renderBatchBar();
      }
      return;
    }
    const gotoProxyBtn = e.target.closest("[data-goto-enable-proxy]");
    if (gotoProxyBtn) {
      openNetworkProxySetting();
      return;
    }
    const previewBtn = e.target.closest("[data-fs-preview]");
    if (previewBtn) {
      openFilePreview(previewBtn.dataset.fsPreview);
      return;
    }
    const openBtn = e.target.closest("[data-fs-open]");
    if (openBtn) {
      await withButtonLoading(openBtn.classList.contains("btn") ? openBtn : null, "打开中…", () =>
        loadFileList(state.fileDeviceId, openBtn.dataset.fsOpen),
      );
      return;
    }
    const copyBtn = e.target.closest("[data-fs-copy-link]");
    if (copyBtn) {
      const rawUrl = copyBtn.dataset.fsCopyLink;
      const url = typeof window !== "undefined" && window.location?.origin
        ? new URL(rawUrl, window.location.origin).toString()
        : rawUrl;
      const isProxy = activeFsChannel() === "proxy";
      try {
        await copyText(url);
        const isIconOnly = copyBtn.classList.contains("grid-icon-btn");
        const orig = isIconOnly ? null : copyBtn.textContent;
        if (!isIconOnly) copyBtn.textContent = "已复制";
        copyBtn.classList.add("btn-copied");
        setTimeout(() => {
          if (!isIconOnly && orig !== null) copyBtn.textContent = orig;
          copyBtn.classList.remove("btn-copied");
        }, 1800);
        toast(
          isProxy
            ? "IDM 直链已复制（包含 Master Token，请勿外传）"
            : "IDM 直链已复制到剪贴板",
          isProxy ? "warn" : "success",
        );
      } catch {
        toast("浏览器拒绝剪贴板访问，请右键下载链接复制", "warn");
      }
      return;
    }
    const renameBtn = e.target.closest("[data-fs-rename]");
    if (renameBtn) {
      const oldPath = renameBtn.dataset.fsRename;
      const oldName = renameBtn.dataset.name;
      const channel = activeFsChannel();
      const deviceId = state.fileDeviceId;
      const dirPath = state.filePath;
      openPromptModal(
        "重命名",
        "新名称",
        oldName,
        async (newName) => {
          const newPath = joinRemotePath(parentRemotePath(oldPath), newName);
          if (channel === "proxy") {
            await api.proxyFsRename(deviceId, oldPath, newPath);
          } else {
            await api.fsRename(deviceId, oldPath, newPath);
          }
          if (state.selectedFilePaths.has(oldPath)) {
            state.selectedFilePaths.delete(oldPath);
            state.selectedFilePaths.add(newPath);
          }
          toast("重命名成功");
          await loadFileList(deviceId, dirPath, ++state.fileRequestSeq, channel, { preserveView: true });
        },
        validateSingleSegmentName,
      );
      return;
    }
    const delBtn = e.target.closest("[data-fs-delete]");
    if (delBtn) {
      const path = delBtn.dataset.fsDelete;
      const isDir = delBtn.dataset.dir === "1";
      const channel = activeFsChannel();
      const deviceId = state.fileDeviceId;
      const dirPath = state.filePath;
      const confirmMsg = isDir
        ? `确定删除目录 ${path} 吗？\n警告：将递归删除目录及其全部内容，且无法恢复。`
        : `确定删除文件 ${path} 吗？`;
      const confirmed = await openConfirmModal({
        title: isDir ? "确认删除目录" : "确认删除文件",
        message: confirmMsg,
        confirmText: "确认删除",
        cancelText: "取消",
        danger: true,
      });
      if (!confirmed) return;
      const scrollSnap = captureFilesScroll();
      const busyLabel = delBtn.classList.contains("grid-icon-btn") ? "" : "删除中…";
      await withButtonLoading(delBtn, busyLabel, async () => {
        try {
          if (channel === "proxy") {
            await api.proxyFsDelete(deviceId, path, isDir);
          } else {
            await api.fsDelete(deviceId, path, isDir);
          }
          // Optimistically remove deleted item and preserve exact folder & scroll position.
          state.fileEntries = state.fileEntries.filter((item) => item.path !== path);
          state.selectedFilePaths.delete(path);
          pruneSelectedFilePaths();
          if (state.previewCtx?.entry?.path === path) {
            closePreviewModal();
          }
          renderFiles();
          restoreFilesScroll(scrollSnap);
          toast("已删除");
          await loadFileList(deviceId, dirPath, ++state.fileRequestSeq, channel, { preserveView: true });
        } catch (err) {
          toast(humanizeError(err, "删除失败"), "error");
        }
      });
    }
  };
  $("filesTableBody").addEventListener("click", handleFilesItemClick);
  $("filesGrid")?.addEventListener("click", handleFilesItemClick);

  // Generic prompt modal
  $("promptForm").addEventListener("submit", async (e) => {
    e.preventDefault();
    if (!state.promptCallback) return;
    const rawVal = $("promptInput").value;
    const errEl = $("promptErrorText");
    let finalVal = rawVal.trim();
    if (typeof state.promptValidator === "function") {
      const check = state.promptValidator(rawVal);
      if (!check.ok) {
        errEl.textContent = check.error || "输入不合法";
        errEl.hidden = false;
        return;
      }
      finalVal = check.value;
    } else if (!finalVal) {
      errEl.textContent = "名称不能为空";
      errEl.hidden = false;
      return;
    }
    errEl.hidden = true;
    const seq = state.promptSeq || 0;
    const cb = state.promptCallback;
    const validator = state.promptValidator;
    state.promptCallback = null;
    state.promptValidator = null;
    const submitBtn = e.currentTarget?.querySelector?.('button[type="submit"]') || null;
    await withButtonLoading(submitBtn, "提交中…", async () => {
      try {
        await cb(finalVal);
        if (seq === state.promptSeq && $("promptModal")?.classList.contains("open")) {
          closeModal("promptModal");
        }
      } catch (err) {
        if (seq === state.promptSeq && $("promptModal")?.classList.contains("open")) {
          state.promptCallback = cb;
          state.promptValidator = validator;
        }
        toast(humanizeError(err, "操作失败"), "error");
      }
    });
  });

  // Install & Releases
  document.querySelectorAll(".seg-tab[data-platform]").forEach((btn) => {
    btn.addEventListener("click", () => loadInstallInfo(btn.dataset.platform));
  });
  $("btnReloadInstall").addEventListener("click", () =>
    withButtonLoading($("btnReloadInstall"), "获取中…", () =>
      loadInstallInfo(state.installPlatform, { forceRefreshAndroid: true }),
    ),
  );
  $("btnCopyInstallCmd").addEventListener("click", async () => {
    try {
      await copyText(state.installCommand);
      toast("安装命令已复制到剪贴板");
    } catch {
      toast("浏览器拒绝剪贴板访问，请手动复制", "warn");
    }
  });
  $("btnRefreshReleases").addEventListener("click", () =>
    withButtonLoading($("btnRefreshReleases"), "刷新中…", loadReleases),
  );

  // Release pure-RAM preview & thumbnail caches cleanly on unload/pagehide
  if (typeof window !== "undefined") {
    const releaseCaches = () => {
      resetThumbEngine();
      clearRuntimePreviewCaches();
    };
    window.addEventListener("pagehide", releaseCaches);
    window.addEventListener("beforeunload", releaseCaches);
  }

  // Page Visibility pause / immediate resume for SSE + polling
  if (typeof document !== "undefined") {
    document.addEventListener("visibilitychange", () => {
      if (document.hidden) {
        disconnectEventStream();
        reschedulePolling();
      } else if (api.token && !state.unauthorizedHandled) {
        refreshLiveState({ force: true, all: true });
        if (!state.sseConnected) {
          connectEventStream();
        }
        reschedulePolling();
      }
    });
  }
}

// ---- Boot ----
function init() {
  if (
    typeof window !== "undefined" &&
    isLoopbackHost(window.location?.hostname) &&
    window.location?.origin &&
    window.location?.port === "18800"
  ) {
    api.localAgentOrigin = window.location.origin;
  }
  applyThemeMode(loadThemeMode(), { suppressTransition: false });
  bindEvents();
  const initialRoute = window.location.hash.replace(/^#/, "") || "home";
  navigate(initialRoute);
  if (!api.token) {
    openTokenModal({ allowCancel: false });
  } else {
    refreshAll();
    connectEventStream();
    reschedulePolling();
  }
}

init();
