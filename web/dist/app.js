// P2P Remote Unified Web Console SPA Controller (ES2022, zero dependencies)

import {
  ConsoleApi,
  DEFAULT_VIRTUAL_CIDR,
  DEFAULT_UDP_FEC_K,
  buildNetworkPayload,
  buildRdpPreset,
  buildSshPreset,
  buildSunshinePreset,
  formatBytes,
  formatDateTime,
  formatRelativeTime,
  formatRtt,
  joinRemotePath,
  parentRemotePath,
  splitBreadcrumbs,
} from "./api.js";
import { renderQrSvg } from "./qr.js";

const ROUTE_TITLES = {
  home: "首页",
  devices: "设备",
  network: "组网与映射",
  files: "文件管理",
  install: "安装与升级",
};

const state = {
  route: "home",
  devices: [],
  links: [],
  network: buildNetworkPayload({
    mode: "port_forward",
    virtual_cidr: DEFAULT_VIRTUAL_CIDR,
    transport_pref: "ipv6_first",
    udp_fec_k: DEFAULT_UDP_FEC_K,
    members: [],
    port_mappings: [],
  }),
  networkDirty: false,
  fileDeviceId: "",
  fileRoots: [],
  filePath: "",
  fileEntries: [],
  installPlatform: "windows",
  installCommand: "",
  installBindPayload: "",
  releases: [],
  powerCtx: null,
  powerTimer: null,
  promptCallback: null,
};

const api = new ConsoleApi({
  onUnauthorized: () => {
    setConnStatus("未授权", "pill-danger");
    openTokenModal({ allowCancel: false, error: "Master Token 未授权或已过期，请重新输入。" });
  },
});

// ---- DOM Helpers ----
const $ = (id) => document.getElementById(id);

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

function setConnStatus(label, cls = "pill-online") {
  const pill = $("connStatusPill");
  pill.textContent = label;
  pill.className = `pill ${cls}`;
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
  return found ? found.name : deviceId || "未指定";
}

function defaultPeerPair() {
  const online = state.devices.filter((d) => d.online);
  const pool = online.length >= 2 ? online : state.devices;
  const source = pool[0]?.device_id || "";
  const target = pool[1]?.device_id || pool[0]?.device_id || "";
  return [source, target];
}

function openModal(id) {
  $(id)?.classList.add("open");
}

function closeModal(id) {
  $(id)?.classList.remove("open");
}

// ---- Token Gate ----
function openTokenModal({ allowCancel = false, error = "" } = {}) {
  $("masterTokenInput").value = api.token || "";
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

// ---- Routing ----
function navigate(route) {
  const target = ROUTE_TITLES[route] ? route : "home";
  state.route = target;
  if (window.location.hash !== `#${target}`) {
    window.location.hash = `#${target}`;
  }
  $("pageTitle").textContent = ROUTE_TITLES[target];

  document.querySelectorAll(".nav-item").forEach((el) => {
    el.classList.toggle("active", el.dataset.route === target);
  });
  document.querySelectorAll(".page-view").forEach((el) => {
    el.classList.toggle("active", el.dataset.view === target);
  });

  // Close mobile sidebar drawer
  $("sidebar").classList.remove("open");
  $("sidebarBackdrop").classList.remove("open");

  if (target === "install") {
    loadInstallInfo(state.installPlatform);
    loadReleases();
  } else if (target === "files") {
    syncFileDeviceSelect();
  }
}

// ---- Data Loading ----
async function refreshAll() {
  if (!api.token) {
    openTokenModal({ allowCancel: false });
    return;
  }
  try {
    const [devRes, netRes, linkRes] = await Promise.allSettled([
      api.getDevices(),
      api.getNetwork(),
      api.getLinks(),
    ]);

    if (devRes.status === "fulfilled") {
      state.devices = Array.isArray(devRes.value)
        ? devRes.value
        : Array.isArray(devRes.value?.devices)
          ? devRes.value.devices
          : [];
    }
    if (netRes.status === "fulfilled" && netRes.value && typeof netRes.value === "object") {
      state.network = buildNetworkPayload(netRes.value);
      state.networkDirty = false;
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
      setConnStatus("已连接", "pill-online");
    } else {
      setConnStatus("控制中心不可达", "pill-warn");
    }

    renderHome();
    renderDevices();
    renderNetwork();
    syncFileDeviceSelect();
  } catch (err) {
    if (err.status !== 401) {
      setConnStatus("连接异常", "pill-danger");
      toast(err.message || "加载状态失败", "error");
    }
  }
}

async function refreshDevices() {
  try {
    const res = await api.getDevices();
    state.devices = Array.isArray(res) ? res : Array.isArray(res?.devices) ? res.devices : [];
    renderHome();
    renderDevices();
    syncFileDeviceSelect();
  } catch (err) {
    if (err.status !== 401) toast(err.message, "error");
  }
}

async function refreshLinks() {
  try {
    const res = await api.getLinks();
    state.links = Array.isArray(res) ? res : Array.isArray(res?.links) ? res.links : [];
    renderHome();
    renderLinksTable($("networkLinksBody"), false);
  } catch (err) {
    if (err.status !== 401) toast(err.message, "error");
  }
}

// ---- Render: Home ----
function renderHome() {
  const online = state.devices.filter((d) => d.online).length;
  const ipv6Count = state.links.filter((l) => l.path_kind === "direct_ipv6").length;
  const validRtts = state.links.map((l) => Number(l.rtt_ms)).filter((v) => Number.isFinite(v) && v >= 0);
  const avgRtt = validRtts.length ? validRtts.reduce((a, b) => a + b, 0) / validRtts.length : null;

  $("kpiOnlineDevices").textContent = String(online);
  $("kpiTotalDevicesHint").textContent = `共 ${state.devices.length} 台已注册设备`;
  $("kpiDirectTunnels").textContent = String(state.links.length);
  $("kpiIpv6Links").textContent = String(ipv6Count);
  $("kpiAvgRtt").textContent = avgRtt === null ? "—" : formatRtt(avgRtt);

  renderLinksTable($("homeLinksBody"), true);
}

function renderLinksTable(tbody, includeState) {
  const colSpan = includeState ? 7 : 6;
  if (!state.links.length) {
    tbody.innerHTML = `<tr><td colspan="${colSpan}" class="empty-state">暂无活跃直连链路</td></tr>`;
    return;
  }
  tbody.innerHTML = state.links
    .map((link) => {
      const pathBadge =
        link.path_kind === "direct_ipv6"
          ? `<span class="pill pill-online">IPv6 直连</span>`
          : `<span class="pill pill-info">IPv4 直连</span>`;
      const loss = Number.isFinite(Number(link.loss_pct)) ? `${Number(link.loss_pct).toFixed(2)}%` : "0.00%";
      const stateCell = includeState
        ? `<td><span class="pill pill-online">${escapeHtml(link.state || "直连中")}</span></td>`
        : "";
      return `
        <tr>
          <td><strong>${escapeHtml(deviceLabel(link.from_device_id))}</strong> ↔ <strong>${escapeHtml(deviceLabel(link.to_device_id))}</strong></td>
          ${stateCell}
          <td>${pathBadge}</td>
          <td class="mono">${escapeHtml(formatRtt(link.rtt_ms))}</td>
          <td class="mono">${escapeHtml(loss)}</td>
          <td class="mono">${escapeHtml(String(link.retransmits ?? 0))}</td>
          <td class="mono">${escapeHtml(String(link.udp_fec_recovered ?? 0))}</td>
        </tr>
      `;
    })
    .join("");
}

// ---- Render: Devices ----
function renderDevices() {
  const tbody = $("devicesTableBody");
  if (!state.devices.length) {
    tbody.innerHTML = `<tr><td colspan="8" class="empty-state">暂无设备，请前往「安装与升级」接入节点</td></tr>`;
    return;
  }

  tbody.innerHTML = state.devices
    .map((dev) => {
      const status = dev.online
        ? `<span class="pill pill-online">在线</span>`
        : `<span class="pill pill-offline">离线</span>`;
      const v4 = Array.isArray(dev.ipv4_candidates) ? dev.ipv4_candidates.slice(0, 2).join(", ") : "";
      const v6 = Array.isArray(dev.ipv6_candidates) ? dev.ipv6_candidates.slice(0, 1).join(", ") : "";
      const candHtml = [v4 && `<div>v4: ${escapeHtml(v4)}</div>`, v6 && `<div>v6: ${escapeHtml(v6)}</div>`]
        .filter(Boolean)
        .join("") || `<span class="muted">—</span>`;
      const powerSupported = dev.capabilities?.power_control !== false && String(dev.os).toLowerCase() === "windows";
      return `
        <tr>
          <td>
            <div><strong>${escapeHtml(dev.name || dev.device_id)}</strong></div>
            <div class="muted mono">${escapeHtml(dev.device_id)}</div>
          </td>
          <td>${osBadge(dev.os)}</td>
          <td>${status}</td>
          <td>${escapeHtml(dev.nat_type || "未知")}</td>
          <td class="mono" style="font-size:11.5px;">${candHtml}</td>
          <td class="mono">${escapeHtml(dev.virtual_ip || "—")}</td>
          <td>${escapeHtml(formatRelativeTime(dev.last_seen_unix))}</td>
          <td>
            <div class="btn-group">
              <button type="button" class="btn btn-sm" data-dev-action="files" data-id="${escapeHtml(dev.device_id)}">文件管理</button>
              <button type="button" class="btn btn-sm" data-dev-action="reboot" data-id="${escapeHtml(dev.device_id)}" ${powerSupported ? "" : "title=\"非 Windows 设备或未声明电源控制权限\""}>重启</button>
              <button type="button" class="btn btn-sm btn-danger" data-dev-action="shutdown" data-id="${escapeHtml(dev.device_id)}">关机</button>
              <button type="button" class="btn btn-sm btn-danger" data-dev-action="remove" data-id="${escapeHtml(dev.device_id)}">移除</button>
            </div>
          </td>
        </tr>
      `;
    })
    .join("");
}

// ---- Double-Confirm Power Action Modal with 5s Cancelable Countdown ----
function openPowerModal(deviceId, action) {
  clearPowerCountdown();
  const label = action === "reboot" ? "重启" : "关机";
  const keyword = action === "reboot" ? "REBOOT" : "SHUTDOWN";
  const name = deviceLabel(deviceId);

  state.powerCtx = { deviceId, action, keyword, countdown: 0 };
  $("powerModalTitle").textContent = `确认${label}：${name}`;
  $("powerModalDesc").textContent = `即将向设备「${name}」下发远程${label}指令。为防误触，请完成二次确认并等待 5 秒可取消倒计时。`;
  $("powerConfirmLabel").textContent = `请输入 ${keyword} 以确认`;
  $("powerConfirmInput").value = "";
  $("powerConfirmField").hidden = false;
  $("powerCountdownBox").hidden = true;
  $("powerErrorText").hidden = true;
  $("btnPowerProceed").disabled = false;
  $("btnPowerProceed").textContent = "开始 5 秒倒计时";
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

async function handlePowerProceed() {
  const ctx = state.powerCtx;
  if (!ctx || state.powerTimer) return;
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
  const box = $("powerCountdownBox");
  box.hidden = false;
  box.textContent = `${remaining} 秒后发送${ctx.action === "reboot" ? "重启" : "关机"}指令，可随时点击「立即取消」中止...`;

  state.powerTimer = setInterval(async () => {
    remaining -= 1;
    if (remaining > 0) {
      box.textContent = `${remaining} 秒后发送${ctx.action === "reboot" ? "重启" : "关机"}指令，可随时点击「立即取消」中止...`;
      return;
    }
    clearPowerCountdown();
    box.textContent = "正在下发指令...";
    try {
      await api.sendPowerAction(ctx.deviceId, ctx.action, 5, ctx.keyword);
      toast(`已向 ${deviceLabel(ctx.deviceId)} 发送${ctx.action === "reboot" ? "重启" : "关机"}指令`);
      closeModal("powerModal");
      state.powerCtx = null;
    } catch (err) {
      box.hidden = true;
      $("powerConfirmField").hidden = false;
      $("btnPowerProceed").disabled = false;
      $("powerErrorText").textContent = err.message || "电源指令下发失败";
      $("powerErrorText").hidden = false;
    }
  }, 1000);
}

// ---- Render: Network & Mappings ----
function markNetworkDirty(dirty = true) {
  state.networkDirty = dirty;
  $("networkDirtyHint").textContent = dirty
    ? "存在未保存的更改 · 点击「保存并下发」生效 · allow_relay = false"
    : "配置已同步 · allow_relay = false";
}

function renderNetwork() {
  $("netMode").value = state.network.mode;
  $("netCidr").value = state.network.virtual_cidr;
  $("netTransport").value = state.network.transport_pref;
  $("netFec").value = String(state.network.udp_fec_k > 0 ? 4 : 0);
  $("networkUpdatedAt").textContent = state.network.updated_at_unix
    ? `上次更新：${formatDateTime(state.network.updated_at_unix)}`
    : "";

  // Members table
  const membersBody = $("membersTableBody");
  if (!state.network.members.length) {
    membersBody.innerHTML = `<tr><td colspan="5" class="empty-state">暂无网络成员，点击「+ 添加设备」加入</td></tr>`;
  } else {
    membersBody.innerHTML = state.network.members
      .map(
        (m, idx) => `
        <tr>
          <td><strong>${escapeHtml(m.name || m.device_id)}</strong></td>
          <td class="mono">${escapeHtml(m.device_id)}</td>
          <td class="mono">${escapeHtml(m.virtual_ip || "自动分配")}</td>
          <td class="mono">${escapeHtml((m.shared_routes || []).join(", ") || "—")}</td>
          <td><button type="button" class="btn btn-sm btn-danger" data-member-remove="${idx}">移除</button></td>
        </tr>`,
      )
      .join("");
  }

  // Port mappings table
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
          <td class="mono">${escapeHtml(r.listen_addr)}</td>
          <td class="mono">${escapeHtml(r.target_addr)}</td>
          <td><button type="button" class="btn btn-sm btn-danger" data-rule-remove="${idx}">删除</button></td>
        </tr>`,
      )
      .join("");
  }

  renderLinksTable($("networkLinksBody"), false);
}

function addMappingRules(rules) {
  let added = 0;
  for (const rule of rules) {
    const exists = state.network.port_mappings.some(
      (r) => r.proto === rule.proto && r.listen_addr === rule.listen_addr && r.target_addr === rule.target_addr,
    );
    if (!exists) {
      state.network.port_mappings.push(rule);
      added += 1;
    }
  }
  if (added > 0) {
    markNetworkDirty(true);
    renderNetwork();
    toast(`已添加 ${added} 条端口映射规则`);
  } else {
    toast("相同规则已存在，无需重复添加", "warn");
  }
}

async function saveNetworkConfig() {
  state.network.mode = $("netMode").value;
  state.network.virtual_cidr = $("netCidr").value.trim() || DEFAULT_VIRTUAL_CIDR;
  state.network.transport_pref = $("netTransport").value;
  state.network.udp_fec_k = Number($("netFec").value);

  try {
    const btn = $("btnSaveNetwork");
    btn.disabled = true;
    const saved = await api.saveNetwork(state.network);
    state.network = buildNetworkPayload(saved && typeof saved === "object" ? saved : state.network);
    markNetworkDirty(false);
    renderNetwork();
    toast("组网与映射配置已保存并下发");
  } catch (err) {
    if (err.status !== 401) toast(`保存失败：${err.message}`, "error");
  } finally {
    $("btnSaveNetwork").disabled = false;
  }
}

// ---- Render: Files (Zero-Relay Local Agent Proxy) ----
function syncFileDeviceSelect() {
  const select = $("fileDeviceSelect");
  const prev = state.fileDeviceId || select.value;
  select.innerHTML =
    `<option value="">选择目标设备...</option>` +
    state.devices
      .map(
        (d) =>
          `<option value="${escapeHtml(d.device_id)}">${escapeHtml(d.name || d.device_id)} (${escapeHtml(d.online ? "在线" : "离线")})</option>`,
      )
      .join("");
  if (prev && state.devices.some((d) => d.device_id === prev)) {
    select.value = prev;
  }
  $("localAgentOriginInput").value = api.localAgentOrigin;
}

async function loadFileRoots(deviceId) {
  state.fileDeviceId = deviceId;
  if (!deviceId) {
    state.fileRoots = [];
    state.fileEntries = [];
    state.filePath = "";
    renderFiles();
    return;
  }
  try {
    const res = await api.fsRoots(deviceId);
    const roots = Array.isArray(res?.roots) ? res.roots : Array.isArray(res) ? res : ["/"];
    state.fileRoots = roots;
    const first = roots[0] || "/";
    await loadFileList(deviceId, first);
  } catch (err) {
    state.fileRoots = [];
    state.fileEntries = [];
    renderFiles(`无法连接本地 Agent (${api.localAgentOrigin})：${err.message}`);
  }
}

async function loadFileList(deviceId, path) {
  try {
    const res = await api.fsList(deviceId, path);
    state.filePath = path;
    state.fileEntries = Array.isArray(res?.entries) ? res.entries : Array.isArray(res) ? res : [];
    renderFiles();
  } catch (err) {
    state.filePath = path;
    state.fileEntries = [];
    renderFiles(`读取目录失败：${err.message}`);
  }
}

function renderFiles(errorMsg = "") {
  const rootsBar = $("fileRootsBar");
  rootsBar.innerHTML = state.fileRoots
    .map(
      (r) =>
        `<button type="button" class="root-pill ${state.filePath.startsWith(r) ? "active" : ""}" data-root="${escapeHtml(r)}">${escapeHtml(r)}</button>`,
    )
    .join("");

  const crumbsEl = $("fileBreadcrumbs");
  if (!state.fileDeviceId) {
    crumbsEl.innerHTML = `<span class="muted">请先选择目标设备</span>`;
  } else {
    const crumbs = splitBreadcrumbs(state.filePath || "/");
    crumbsEl.innerHTML =
      `<button type="button" class="crumb-btn" data-nav-up="1" title="返回上级">↑ 上级</button>` +
      crumbs
        .map((c, i) => `${i > 0 ? `<span class="muted">/</span>` : ""}<button type="button" class="crumb-btn" data-path="${escapeHtml(c.path)}">${escapeHtml(c.label)}</button>`)
        .join("");
  }

  const tbody = $("filesTableBody");
  if (errorMsg) {
    tbody.innerHTML = `<tr><td colspan="5" class="empty-state" style="color:var(--danger);">${escapeHtml(errorMsg)}</td></tr>`;
    return;
  }
  if (!state.fileDeviceId) {
    tbody.innerHTML = `<tr><td colspan="5" class="empty-state">选择目标设备后加载远端文件列表</td></tr>`;
    return;
  }
  if (!state.fileEntries.length) {
    tbody.innerHTML = `<tr><td colspan="5" class="empty-state">此目录为空</td></tr>`;
    return;
  }

  tbody.innerHTML = state.fileEntries
    .map((entry) => {
      const icon = entry.is_dir ? "📁" : "📄";
      const typeLabel = entry.is_dir ? "目录" : "文件";
      const sizeLabel = entry.is_dir ? "—" : formatBytes(entry.size);
      const downloadBtn = entry.is_dir
        ? `<button type="button" class="btn btn-sm" data-fs-open="${escapeHtml(entry.path)}">打开</button>`
        : `<button type="button" class="btn btn-sm" data-fs-download="${escapeHtml(entry.path)}" data-name="${escapeHtml(entry.name)}">下载</button>`;
      return `
        <tr>
          <td>
            ${
              entry.is_dir
                ? `<button type="button" class="crumb-btn" data-fs-open="${escapeHtml(entry.path)}" style="font-family:var(--font);font-size:13px;">${icon} ${escapeHtml(entry.name)}</button>`
                : `<span>${icon} ${escapeHtml(entry.name)}</span>`
            }
          </td>
          <td>${typeLabel}</td>
          <td class="mono">${escapeHtml(sizeLabel)}</td>
          <td class="mono">${escapeHtml(formatDateTime(entry.modified_unix))}</td>
          <td>
            <div class="btn-group">
              ${downloadBtn}
              <button type="button" class="btn btn-sm" data-fs-rename="${escapeHtml(entry.path)}" data-name="${escapeHtml(entry.name)}">重命名</button>
              <button type="button" class="btn btn-sm btn-danger" data-fs-delete="${escapeHtml(entry.path)}" data-dir="${entry.is_dir ? "1" : "0"}">删除</button>
            </div>
          </td>
        </tr>
      `;
    })
    .join("");
}

function openPromptModal(title, label, initialValue, onConfirm) {
  $("promptModalTitle").textContent = title;
  $("promptLabel").textContent = label;
  $("promptInput").value = initialValue || "";
  state.promptCallback = onConfirm;
  openModal("promptModal");
  setTimeout(() => $("promptInput").focus(), 40);
}

// ---- Render: Install & Releases ----
async function loadInstallInfo(platform) {
  state.installPlatform = platform;
  document.querySelectorAll(".tab-btn[data-platform]").forEach((el) => {
    el.classList.toggle("active", el.dataset.platform === platform);
  });
  const titles = {
    windows: "Windows 一键安装命令（PowerShell）",
    linux: "Linux 一键安装命令（systemd）",
    android: "Android 绑定参数与命令",
  };
  $("installCmdLabel").textContent = titles[platform] || "安装命令";

  let cmd = "";
  let bindPayload = "";
  try {
    const info = await api.getInstallInfo(platform);
    cmd = info?.command || info?.script_command || "";
    bindPayload = info?.bind_uri || info?.qr_payload || "";
  } catch {
    // Graceful offline preview when controller install endpoint is not yet running.
  }

  const origin = window.location.origin || "http://127.0.0.1:18080";
  if (!cmd) {
    if (platform === "windows") {
      cmd = `irm "${origin}/install/windows.ps1" | iex`;
    } else if (platform === "linux") {
      cmd = `curl -fsSL "${origin}/install/linux.sh" | sh`;
    } else {
      cmd = `p2p-remote://bind?controller=${encodeURIComponent(origin)}`;
    }
  }
  if (!bindPayload) {
    bindPayload = `p2p-remote://bind?controller=${encodeURIComponent(origin)}`;
  }

  state.installCommand = cmd;
  state.installBindPayload = bindPayload;
  $("installCmdBox").textContent = cmd;
  $("androidQrContainer").innerHTML = renderQrSvg(bindPayload, { size: 176 });
}

async function loadReleases() {
  const tbody = $("releasesTableBody");
  try {
    const res = await api.getReleases();
    state.releases = Array.isArray(res) ? res : Array.isArray(res?.releases) ? res.releases : [];
  } catch {
    state.releases = [];
  }
  if (!state.releases.length) {
    tbody.innerHTML = `<tr><td colspan="6" class="empty-state">暂无发布制品记录</td></tr>`;
    return;
  }
  tbody.innerHTML = state.releases
    .map(
      (r) => `
      <tr>
        <td>${osBadge(r.platform)} <span class="muted mono">${escapeHtml(r.arch || "")}</span></td>
        <td class="mono">${escapeHtml(r.version)}</td>
        <td class="mono">${escapeHtml(r.filename)}</td>
        <td class="mono">${escapeHtml(formatBytes(r.size_bytes))}</td>
        <td class="mono" style="max-width:260px;overflow:hidden;text-overflow:ellipsis;" title="${escapeHtml(r.sha256)}">${escapeHtml(r.sha256)}</td>
        <td><a class="btn btn-sm" href="${escapeHtml(r.download_url)}" target="_blank" rel="noopener">下载</a></td>
      </tr>`,
    )
    .join("");
}

// ---- Event Bindings ----
function bindEvents() {
  // Navigation
  window.addEventListener("hashchange", () => {
    const h = window.location.hash.replace(/^#/, "");
    navigate(h || "home");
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

  $("mobileMenuBtn").addEventListener("click", () => {
    $("sidebar").classList.add("open");
    $("sidebarBackdrop").classList.add("open");
  });
  $("sidebarBackdrop").addEventListener("click", () => {
    $("sidebar").classList.remove("open");
    $("sidebarBackdrop").classList.remove("open");
  });

  // Topbar
  $("btnRefreshAll").addEventListener("click", refreshAll);
  $("btnOpenToken").addEventListener("click", () => openTokenModal({ allowCancel: Boolean(api.token) }));

  // Token Modal
  $("tokenForm").addEventListener("submit", async (e) => {
    e.preventDefault();
    const token = $("masterTokenInput").value.trim();
    if (!token) {
      $("tokenErrorText").textContent = "请输入 Master Token";
      $("tokenErrorText").hidden = false;
      return;
    }
    api.setToken(token);
    closeModal("tokenModal");
    await refreshAll();
  });
  $("btnCancelToken").addEventListener("click", () => closeModal("tokenModal"));

  // Close buttons for generic modals
  document.querySelectorAll("[data-close-modal]").forEach((btn) => {
    btn.addEventListener("click", () => closeModal(btn.dataset.closeModal));
  });

  // Home quick action
  $("quickAddSunshine").addEventListener("click", () => {
    const [src, dst] = defaultPeerPair();
    addMappingRules(buildSunshinePreset(src, dst));
    navigate("network");
  });

  // Devices
  $("btnRefreshDevices").addEventListener("click", refreshDevices);
  $("devicesTableBody").addEventListener("click", async (e) => {
    const btn = e.target.closest("[data-dev-action]");
    if (!btn) return;
    const action = btn.dataset.devAction;
    const id = btn.dataset.id;
    if (action === "files") {
      state.fileDeviceId = id;
      navigate("files");
      await loadFileRoots(id);
    } else if (action === "reboot" || action === "shutdown") {
      openPowerModal(id, action);
    } else if (action === "remove") {
      if (!window.confirm(`确定移除设备「${deviceLabel(id)}」吗？`)) return;
      try {
        await api.deleteDevice(id);
        toast("设备已移除");
        await refreshDevices();
      } catch (err) {
        if (err.status !== 401) toast(err.message, "error");
      }
    }
  });

  // Power Modal
  $("btnPowerProceed").addEventListener("click", handlePowerProceed);
  $("btnPowerCancel").addEventListener("click", () => {
    const wasRunning = Boolean(state.powerTimer);
    clearPowerCountdown();
    closeModal("powerModal");
    state.powerCtx = null;
    if (wasRunning) toast("已取消电源操作", "warn");
  });

  // Network Controls
  ["netMode", "netCidr", "netTransport", "netFec"].forEach((id) => {
    $(id).addEventListener("change", () => markNetworkDirty(true));
    $(id).addEventListener("input", () => markNetworkDirty(true));
  });
  $("btnSaveNetwork").addEventListener("click", saveNetworkConfig);
  $("btnRefreshLinks").addEventListener("click", refreshLinks);

  // Network Presets
  $("btnAddSunshine").addEventListener("click", () => {
    const [src, dst] = defaultPeerPair();
    addMappingRules(buildSunshinePreset(src, dst));
  });
  $("btnAddSsh").addEventListener("click", () => {
    const [src, dst] = defaultPeerPair();
    addMappingRules([buildSshPreset(src, dst)]);
  });
  $("btnAddRdp").addEventListener("click", () => {
    const [src, dst] = defaultPeerPair();
    addMappingRules([buildRdpPreset(src, dst)]);
  });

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

  // Custom Mapping Rule
  $("btnAddCustomRule").addEventListener("click", () => {
    const opts = state.devices.length
      ? state.devices.map((d) => `<option value="${escapeHtml(d.device_id)}">${escapeHtml(d.name || d.device_id)}</option>`).join("")
      : `<option value="">未绑定设备</option>`;
    $("ruleSource").innerHTML = opts;
    $("ruleTarget").innerHTML = opts;
    $("ruleName").value = "";
    $("ruleProto").value = "tcp";
    $("ruleListen").value = "127.0.0.1:";
    $("ruleTargetAddr").value = "127.0.0.1:";
    openModal("ruleModal");
  });
  $("ruleForm").addEventListener("submit", (e) => {
    e.preventDefault();
    addMappingRules([
      {
        id: `custom-${Date.now()}`,
        name: $("ruleName").value.trim(),
        preset: null,
        source_device_id: $("ruleSource").value,
        target_device_id: $("ruleTarget").value,
        proto: $("ruleProto").value,
        listen_addr: $("ruleListen").value.trim(),
        target_addr: $("ruleTargetAddr").value.trim(),
        enabled: true,
      },
    ]);
    closeModal("ruleModal");
  });
  $("mappingsTableBody").addEventListener("change", (e) => {
    const toggle = e.target.closest("[data-rule-toggle]");
    if (!toggle) return;
    const idx = Number(toggle.dataset.ruleToggle);
    if (state.network.port_mappings[idx]) {
      state.network.port_mappings[idx].enabled = toggle.checked;
      markNetworkDirty(true);
    }
  });
  $("mappingsTableBody").addEventListener("click", (e) => {
    const btn = e.target.closest("[data-rule-remove]");
    if (!btn) return;
    state.network.port_mappings.splice(Number(btn.dataset.ruleRemove), 1);
    markNetworkDirty(true);
    renderNetwork();
  });

  // Files
  $("btnSaveLocalAgent").addEventListener("click", () => {
    const saved = api.setLocalAgentOrigin($("localAgentOriginInput").value);
    $("localAgentOriginInput").value = saved;
    toast(`本地 Agent 地址已更新：${saved}`);
    if (state.fileDeviceId) loadFileRoots(state.fileDeviceId);
  });
  $("fileDeviceSelect").addEventListener("change", (e) => loadFileRoots(e.target.value));
  $("btnFileRefresh").addEventListener("click", () => {
    if (state.fileDeviceId) loadFileList(state.fileDeviceId, state.filePath || "/");
  });
  $("fileRootsBar").addEventListener("click", (e) => {
    const btn = e.target.closest("[data-root]");
    if (btn && state.fileDeviceId) loadFileList(state.fileDeviceId, btn.dataset.root);
  });
  $("fileBreadcrumbs").addEventListener("click", (e) => {
    const up = e.target.closest("[data-nav-up]");
    if (up && state.fileDeviceId) {
      loadFileList(state.fileDeviceId, parentRemotePath(state.filePath));
      return;
    }
    const crumb = e.target.closest("[data-path]");
    if (crumb && state.fileDeviceId) loadFileList(state.fileDeviceId, crumb.dataset.path);
  });
  $("btnFileMkdir").addEventListener("click", () => {
    if (!state.fileDeviceId) return toast("请先选择目标设备", "warn");
    openPromptModal("新建目录", "目录名称", "", async (name) => {
      const target = joinRemotePath(state.filePath || "/", name);
      await api.fsMkdir(state.fileDeviceId, target);
      toast("目录已创建");
      await loadFileList(state.fileDeviceId, state.filePath || "/");
    });
  });
  $("btnFileUpload").addEventListener("click", () => {
    if (!state.fileDeviceId) return toast("请先选择目标设备", "warn");
    $("fileUploadInput").click();
  });
  $("fileUploadInput").addEventListener("change", async (e) => {
    const file = e.target.files?.[0];
    e.target.value = "";
    if (!file || !state.fileDeviceId) return;
    try {
      const buf = await file.arrayBuffer();
      let binary = "";
      const bytes = new Uint8Array(buf);
      for (let i = 0; i < bytes.length; i += 0x8000) {
        binary += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
      }
      const b64 = btoa(binary);
      const targetPath = joinRemotePath(state.filePath || "/", file.name);
      await api.fsUpload(state.fileDeviceId, targetPath, b64);
      toast(`已上传：${file.name}`);
      await loadFileList(state.fileDeviceId, state.filePath || "/");
    } catch (err) {
      toast(`上传失败：${err.message}`, "error");
    }
  });
  $("filesTableBody").addEventListener("click", async (e) => {
    const openBtn = e.target.closest("[data-fs-open]");
    if (openBtn) {
      await loadFileList(state.fileDeviceId, openBtn.dataset.fsOpen);
      return;
    }
    const dlBtn = e.target.closest("[data-fs-download]");
    if (dlBtn) {
      const path = dlBtn.dataset.fsDownload;
      const name = dlBtn.dataset.name || "download";
      try {
        const res = await fetch(api.fsDownloadUrl(state.fileDeviceId, path));
        if (!res.ok) {
          const contentType = res.headers.get("content-type") || "";
          let msg = `HTTP ${res.status}`;
          if (contentType.includes("application/json")) {
            const payload = await res.json().catch(() => null);
            msg = (payload && (payload.error || payload.message)) || msg;
          } else {
            const text = await res.text().catch(() => "");
            if (text.trim()) msg = text.trim();
          }
          throw new Error(msg);
        }
        const blob = await res.blob();
        const url = URL.createObjectURL(blob);
        const a = document.createElement("a");
        a.href = url;
        a.download = name;
        document.body.appendChild(a);
        try {
          a.click();
        } finally {
          a.remove();
          setTimeout(() => URL.revokeObjectURL(url), 1000);
        }
      } catch (err) {
        toast(`下载失败：${err.message}`, "error");
      }
      return;
    }
    const renameBtn = e.target.closest("[data-fs-rename]");
    if (renameBtn) {
      const oldPath = renameBtn.dataset.fsRename;
      const oldName = renameBtn.dataset.name;
      openPromptModal("重命名", "新名称", oldName, async (newName) => {
        const newPath = joinRemotePath(parentRemotePath(oldPath), newName);
        await api.fsRename(state.fileDeviceId, oldPath, newPath);
        toast("重命名成功");
        await loadFileList(state.fileDeviceId, state.filePath || "/");
      });
      return;
    }
    const delBtn = e.target.closest("[data-fs-delete]");
    if (delBtn) {
      const path = delBtn.dataset.fsDelete;
      const isDir = delBtn.dataset.dir === "1";
      if (!window.confirm(`确定删除 ${path} 吗？`)) return;
      try {
        await api.fsDelete(state.fileDeviceId, path, isDir);
        toast("已删除");
        await loadFileList(state.fileDeviceId, state.filePath || "/");
      } catch (err) {
        toast(`删除失败：${err.message}`, "error");
      }
    }
  });

  // Generic prompt modal
  $("promptForm").addEventListener("submit", async (e) => {
    e.preventDefault();
    const val = $("promptInput").value.trim();
    if (!val || !state.promptCallback) return;
    const cb = state.promptCallback;
    state.promptCallback = null;
    closeModal("promptModal");
    try {
      await cb(val);
    } catch (err) {
      toast(err.message || "操作失败", "error");
    }
  });

  // Install & Releases
  document.querySelectorAll(".tab-btn[data-platform]").forEach((btn) => {
    btn.addEventListener("click", () => loadInstallInfo(btn.dataset.platform));
  });
  $("btnReloadInstall").addEventListener("click", () => loadInstallInfo(state.installPlatform));
  $("btnCopyInstallCmd").addEventListener("click", async () => {
    try {
      await navigator.clipboard.writeText(state.installCommand);
      toast("安装命令已复制到剪贴板");
    } catch {
      toast("浏览器拒绝剪贴板访问，请手动复制", "warn");
    }
  });
  $("btnRefreshReleases").addEventListener("click", loadReleases);
}

// ---- Boot ----
function init() {
  bindEvents();
  const initialRoute = window.location.hash.replace(/^#/, "") || "home";
  navigate(initialRoute);
  if (!api.token) {
    openTokenModal({ allowCancel: false });
  } else {
    refreshAll();
  }
}

init();
