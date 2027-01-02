import test from "node:test";
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { resolve, dirname } from "node:path";
import { fileURLToPath } from "node:url";
import { deflateRawSync } from "node:zlib";

import {
  ConsoleApi,
  DEFAULT_VIRTUAL_CIDR,
  DEFAULT_UDP_FEC_K,
  FILE_VIEW_MODE_STORAGE_KEY,
  OFFICE_PREVIEW_MAX_BYTES,
  OFFICE_XLSX_MAX_ROWS,
  HOST_CUSTOM_SHORTCUTS_STORAGE_KEY,
  HOST_HOME_DIRS_STORAGE_KEY,
  PROXY_CHUNKED_THRESHOLD_BYTES,
  PROXY_CHUNK_SIZE_BYTES,
  SHORTCUT_PREFS_STORAGE_KEY,
  UDP_FEC_MAX,
  UDP_FEC_MIN,
  VIDEO_RESUME_MAX_ENTRIES,
  VIDEO_RESUME_STORAGE_KEY,
  addHostCustomShortcut,
  applyHostShortcutPrefs,
  buildBindUri,
  buildPlainConnectionDiagnosis,
  buildSunshinePreset,
  buildSshPreset,
  buildRdpPreset,
  buildNetworkPayload,
  buildVideoResumeKey,
  chooseVideoPlaybackStrategy,
  classifyFileFilterKind,
  classifyPreviewKind,
  clearVideoResumePosition,
  columnRefToIndex,
  compareSemver,
  computeBufferedAhead,
  createBoundedMemoryCache,
  evaluateDeviceUpdate,
  evaluateSunshineTarget,
  explainError,
  extractTokenFromInput,
  filterFileEntries,
  findActiveRoot,
  findMappingRuleConflicts,
  findOtherLinks,
  findSelfLink,
  formatBytes,
  formatLinkPhase,
  formatNatBadge,
  formatRelayPolicyLabel,
  formatRtt,
  formatSpeed,
  formatTopbarFleetSummary,
  formatUpdateStage,
  getHostCustomShortcuts,
  getHostHomeDir,
  getHostShortcutPrefs,
  getVideoResumePosition,
  humanizeError,
  normalizePlatformKey,
  isLocalAgentUnreachable,
  isRootActive,
  isSafeHttpUrl,
  joinRemotePath,
  loadHostCustomShortcuts,
  loadHostHomeDirs,
  loadVideoResumeStore,
  mappingRuleDedupeKey,
  normalizeMappingAddr,
  normalizePortAddrInput,
  normalizeShortcutPrefPath,
  normalizeUdpFecK,
  parseDocxXml,
  parseMappingAddr,
  parseXlsxPackage,
  parseZipEntries,
  parentRemotePath,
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
} from "../dist/api.js";
import { encodeQrMatrix, renderQrSvg } from "../dist/qr.js";

const __dirname = dirname(fileURLToPath(import.meta.url));
const DIST_DIR = resolve(__dirname, "../dist");

test("buildSunshinePreset returns 9 matching TCP/UDP rules with source_device_id-scoped IDs", () => {
  const rules = buildSunshinePreset("laptop-01", "desktop-01");
  assert.equal(rules.length, 9);

  const summary = rules.map((r) => `${r.proto}:${r.listen_addr.split(":")[1]}`);
  assert.deepEqual(summary, [
    "tcp:47984",
    "tcp:47989",
    "tcp:47990",
    "tcp:48010",
    "udp:47998",
    "udp:47999",
    "udp:48000",
    "udp:48002",
    "udp:48010",
  ]);
  for (const r of rules) {
    assert.equal(r.preset, "sunshine");
    assert.equal(r.source_device_id, "laptop-01");
    assert.equal(r.target_device_id, "desktop-01");
    assert.equal(r.enabled, true);
    assert.ok(r.id.startsWith("sunshine-laptop-01-"), `Expected source-scoped ID, got ${r.id}`);
  }

  const otherSource = buildSunshinePreset("phone-02", "desktop-01");
  assert.notEqual(rules[0].id, otherSource[0].id);
});

test("buildSshPreset and buildRdpPreset generate valid TCP forwarding rules", () => {
  const ssh = buildSshPreset("src", "dst", 2222, 22);
  assert.equal(ssh.proto, "tcp");
  assert.equal(ssh.listen_addr, "127.0.0.1:2222");
  assert.equal(ssh.target_addr, "127.0.0.1:22");
  assert.equal(ssh.preset, "ssh");

  const rdp = buildRdpPreset("src", "dst", 13389, 3389);
  assert.equal(rdp.proto, "tcp");
  assert.equal(rdp.listen_addr, "127.0.0.1:13389");
  assert.equal(rdp.target_addr, "127.0.0.1:3389");
  assert.equal(rdp.preset, "rdp");
});

test("buildNetworkPayload strictly enforces allow_relay: false and defaults", () => {
  const payload = buildNetworkPayload({
    mode: "hybrid",
    allow_relay: true,
    members: [{ device_id: "dev-a", name: "Workstation", virtual_ip: "10.3.2.10", shared_routes: [" 192.168.1.0/24 "] }],
    port_mappings: buildSunshinePreset("dev-b", "dev-a"),
  });

  assert.equal(payload.allow_relay, false);
  assert.equal(payload.mode, "hybrid");
  assert.equal(payload.virtual_cidr, DEFAULT_VIRTUAL_CIDR);
  assert.equal(payload.udp_fec_k, DEFAULT_UDP_FEC_K);
  assert.equal(payload.transport_pref, "ipv6_first");
  assert.equal(payload.members.length, 1);
  assert.deepEqual(payload.members[0].shared_routes, ["192.168.1.0/24"]);
  assert.equal(payload.port_mappings.length, 9);
});

test("formatBytes, formatSpeed, and formatRtt format values accurately", () => {
  assert.equal(formatBytes(0), "0 B");
  assert.equal(formatBytes(512), "512 B");
  assert.equal(formatBytes(2048), "2.0 KB");
  assert.equal(formatBytes(5 * 1024 * 1024), "5.0 MB");

  assert.equal(formatSpeed(0), "0 B/s");
  assert.equal(formatSpeed(-10), "0 B/s");
  assert.equal(formatSpeed(512), "512 B/s");
  assert.equal(formatSpeed(1536), "1.5 KB/s");
  assert.equal(formatSpeed(256 * 1024), "256 KB/s");
  assert.equal(formatSpeed(38.4 * 1024 * 1024), "38.4 MB/s");
  assert.equal(formatSpeed(150 * 1024 * 1024), "150 MB/s");
  assert.equal(formatSpeed(1.25 * 1024 * 1024 * 1024), "1.25 GB/s");

  assert.equal(formatRtt(null), "—");
  assert.equal(formatRtt(-1), "—");
  assert.equal(formatRtt(0), "< 0.1 ms");
  assert.equal(formatRtt(4.26), "4.3 ms");
  assert.equal(formatRtt(28.7), "29 ms");
});

test("path helpers handle POSIX and Windows paths", () => {
  assert.equal(joinRemotePath("/home/user", "file.txt"), "/home/user/file.txt");
  assert.equal(joinRemotePath("C:\\", "Users"), "C:\\Users");
  assert.equal(parentRemotePath("/home/user/file.txt"), "/home/user");
  assert.equal(parentRemotePath("C:\\Users\\Alice"), "C:\\Users");
  assert.equal(splitBreadcrumbs("/a/b").length, 3);
  assert.equal(splitBreadcrumbs("C:\\Users\\Alice").length, 3);
});

test("qr.js renders deterministic valid SVG for binding payloads", () => {
  const payload = "p2p-remote://bind?controller=http%3A%2F%2F127.0.0.1%3A18080";
  const m1 = encodeQrMatrix(payload);
  const m2 = encodeQrMatrix(payload);
  assert.ok(m1.size >= 21);
  assert.deepEqual(m1.modules, m2.modules);

  const svg = renderQrSvg(payload, { size: 180 });
  assert.ok(svg.startsWith("<svg "));
  assert.ok(svg.endsWith("</svg>"));
  assert.ok(svg.includes('xmlns="http://www.w3.org/2000/svg"'));
  assert.ok(svg.includes("<rect "));
});

test("D1 top bar capsule nav, CSS tokens, zero-relay banners, and zero secrets", async () => {
  const html = await readFile(resolve(DIST_DIR, "index.html"), "utf8");
  const css = await readFile(resolve(DIST_DIR, "styles.css"), "utf8");
  const app = await readFile(resolve(DIST_DIR, "app.js"), "utf8");

  for (const route of ["home", "network", "files", "install"]) {
    assert.ok(html.includes(`href="#${route}"`), `Missing nav link #${route}`);
    assert.ok(html.includes(`id="view-${route}"`), `Missing view container #view-${route}`);
  }
  assert.ok(html.includes('class="seg-nav"'), "Missing capsule segmented navigation");
  assert.ok(html.includes('id="deviceRailList"'), "Missing multi-host device rail");
  assert.ok(html.includes('id="homeTransferQueue"'), "Missing home transfer queue");
  assert.ok(html.includes('id="fileShortcutsBar"'), "Missing file shortcuts bar");
  assert.equal(html.includes('class="sidebar"'), false, "Heavy dark sidebar should be removed");
  assert.ok(app.includes('rawRoute === "devices" ? "home" : rawRoute'), "Missing #devices -> #home redirect");

  // Apple macOS / Google Workspace Precision CSS tokens
  assert.ok(css.includes("--canvas: #F5F5F7;"));
  assert.ok(css.includes("--surface: #FFFFFF;"));
  assert.ok(css.includes("--ink: #111318;"));
  assert.ok(css.includes("--accent: #0071E3;"));
  assert.ok(css.includes("--live: #16A34A;"));

  assert.ok(html.includes("仅直连 · 零中继"));
  assert.ok(html.includes("禁止中继 · 仅直连"));
  assert.ok(html.includes("零中继直连加密传输（字节不经过控制中心）"));
  assert.ok(html.includes("Master Token"));
  assert.equal(html.includes("命令中不包含硬编码凭据"), false);
  assert.ok(html.includes("FEC 发送 / 恢复"));

  // Native IDM-ready download & no Blob URL trap
  assert.equal(app.includes("URL.createObjectURL"), false, "app.js must not use Blob URL downloads");
  assert.ok(app.includes("download=\"${escapeHtml(entry.name)}\""), "app.js must use native <a download>");
  assert.ok(app.includes("data-fs-copy-link"), "app.js must provide copy direct link action");

  // Unified in-video player & mobile viewport adaptation
  assert.equal(app.includes("preview-video-hud"), false, "External preview-video-hud must be removed");
  assert.equal(app.includes("缓冲充足"), false, "Redundant external buffer status text must be removed");
  assert.ok(html.includes("viewport-fit=cover"), "index.html must include viewport-fit=cover");
  assert.ok(css.includes("100dvh"), "styles.css must use dynamic viewport height 100dvh");
  assert.ok(css.includes("env(safe-area-inset-top)"), "styles.css must respect safe-area insets");
  assert.ok(css.includes("font-size: 16px;"), "styles.css must keep mobile inputs at 16px to prevent iOS zoom");

  // No emojis in D1 UI files
  const emojiRe = /[\u{1F300}-\u{1FAFF}]/u;
  assert.equal(emojiRe.test(html), false, "index.html must not contain emoji");
  assert.equal(emojiRe.test(css), false, "styles.css must not contain emoji");
  assert.equal(emojiRe.test(app), false, "app.js must not contain emoji");

  const forbidden = [
    /BEGIN[A-Z0-9 ]*PRIVATE KEY/,
    /ghp_[A-Za-z0-9]{20,}/,
    new RegExp("github" + "_pat_"),
    /password\s*[:=]\s*["'][^"']{4,}["']/i,
    /api[_-]?key\s*[:=]\s*["'][^"']{8,}["']/i,
  ];

  for (const file of ["index.html", "styles.css", "api.js", "qr.js", "app.js"]) {
    const content = await readFile(resolve(DIST_DIR, file), "utf8");
    for (const pat of forbidden) {
      assert.equal(pat.test(content), false, `Forbidden pattern ${pat} found in ${file}`);
    }
  }
});

test("ConsoleApi fsShortcuts calls GET /local-api/fs/shortcuts?peer=... with Bearer Authorization", async () => {
  const origFetch = globalThis.fetch;
  const calls = [];
  globalThis.fetch = async (url, init = {}) => {
    calls.push({ url: String(url), init });
    return new Response(
      JSON.stringify({ shortcuts: [{ label: "下载目录", path: "C:\\Users\\Demo\\Downloads", kind: "folder" }] }),
      { status: 200, headers: { "content-type": "application/json" } },
    );
  };

  try {
    const api = new ConsoleApi({ baseUrl: "http://controller.example" });
    api.localAgentOrigin = "http://127.0.0.1:18800";
    api.setToken("secret-token");

    const res = await api.fsShortcuts("win-host-01");
    assert.equal(calls.length, 1);
    assert.equal(calls[0].url, "http://127.0.0.1:18800/local-api/fs/shortcuts?peer=win-host-01");
    assert.equal(new Headers(calls[0].init.headers).get("Authorization"), "Bearer secret-token");
    assert.equal(res.shortcuts[0].label, "下载目录");
  } finally {
    globalThis.fetch = origFetch;
  }
});

test("ConsoleApi uploadFileWithProgress uses XMLHttpRequest octet-stream with Bearer Authorization", async () => {
  const origXhr = globalThis.XMLHttpRequest;
  let captured = null;

  class MockXHR {
    constructor() {
      this.headers = {};
      this.upload = {};
      this.status = 200;
      this.responseText = JSON.stringify({ ok: true, size: 100, sha256_verified: true });
      captured = this;
    }
    open(method, url, isAsync) {
      this.method = method;
      this.url = url;
      this.isAsync = isAsync;
    }
    setRequestHeader(k, v) {
      this.headers[k] = v;
    }
    getResponseHeader(k) {
      return k.toLowerCase() === "content-type" ? "application/json" : null;
    }
    send(body) {
      this.body = body;
      if (typeof this.upload.onprogress === "function") {
        this.upload.onprogress({ lengthComputable: true, loaded: 50, total: 100 });
      }
      if (typeof this.onload === "function") {
        this.onload();
      }
    }
    abort() {
      this.aborted = true;
      if (typeof this.onabort === "function") this.onabort();
    }
  }

  globalThis.XMLHttpRequest = MockXHR;
  try {
    const api = new ConsoleApi({ baseUrl: "http://controller.example" });
    api.localAgentOrigin = "http://127.0.0.1:18800";
    api.setToken("secret-token");

    const file = new Blob([new Uint8Array(100)], { type: "application/octet-stream" });
    const events = [];
    const res = await api.uploadFileWithProgress(
      "peer-x",
      "/tmp/demo.bin",
      file,
      (p) => events.push(p),
    );

    assert.equal(captured.method, "POST");
    assert.equal(captured.url, "http://127.0.0.1:18800/local-api/fs/upload?peer=peer-x&path=%2Ftmp%2Fdemo.bin");
    assert.equal(captured.headers["Content-Type"], "application/octet-stream");
    assert.equal(captured.headers["Authorization"], "Bearer secret-token");
    assert.equal(captured.body, file);
    assert.equal(res.sha256_verified, true);
    assert.ok(events.some((e) => e.percent === 50));
    assert.equal(events[events.length - 1].percent, 100);
  } finally {
    globalThis.XMLHttpRequest = origXhr;
  }
});

test("ConsoleApi fsDownloadUrl uses peer query param instead of device_id", () => {
  const api = new ConsoleApi();
  api.localAgentOrigin = "http://127.0.0.1:18800";
  const url = api.fsDownloadUrl("onecloud-armv7", "/tmp/hello world.txt");
  assert.ok(url.startsWith("http://127.0.0.1:18800/local-api/fs/download?"));
  assert.ok(url.includes("peer=onecloud-armv7"));
  assert.equal(url.includes("device_id="), false);
});

test("ConsoleApi local-api file and power calls target localAgentOrigin with peer and Bearer Authorization", async () => {
  const origFetch = globalThis.fetch;
  const calls = [];
  globalThis.fetch = async (url, init = {}) => {
    calls.push({ url: String(url), init });
    return new Response(JSON.stringify({ ok: true }), {
      status: 200,
      headers: { "content-type": "application/json" },
    });
  };

  try {
    const api = new ConsoleApi({ baseUrl: "http://controller.example" });
    api.localAgentOrigin = "http://127.0.0.1:18800";
    api.setToken("test-master-token");

    await api.fsRoots("peer-a");
    await api.fsList("peer-a", "/var/log");
    await api.fsUpload("peer-a", "/tmp/test.bin", "YWJj");
    await api.fsMkdir("peer-a", "/tmp/newdir");
    await api.fsRename("peer-a", "/tmp/a", "/tmp/b");
    await api.fsDelete("peer-a", "/tmp/b", true);
    await api.sendPowerAction("peer-a", "reboot", 5, "");
    await api.sendPowerAction("peer-a", "shutdown", 10, "SHUTDOWN");

    assert.equal(calls.length, 8);
    for (const c of calls) {
      assert.ok(c.url.startsWith("http://127.0.0.1:18800/local-api/"), `Unexpected URL: ${c.url}`);
      const headers = new Headers(c.init.headers);
      assert.equal(headers.get("Authorization"), "Bearer test-master-token", `Expected Bearer Authorization header on ${c.url}`);
      assert.equal(c.url.includes("device_id="), false, `Unexpected device_id query param on ${c.url}`);
      if (c.init.body) {
        assert.equal(c.init.body.includes("device_id"), false, `Unexpected device_id in body of ${c.url}`);
      }
    }

    assert.equal(calls[0].url, "http://127.0.0.1:18800/local-api/fs/roots?peer=peer-a");
    assert.equal(calls[1].url, "http://127.0.0.1:18800/local-api/fs/list?peer=peer-a&path=%2Fvar%2Flog");
    assert.equal(calls[2].url, "http://127.0.0.1:18800/local-api/fs/upload?peer=peer-a&path=%2Ftmp%2Ftest.bin");
    assert.equal(calls[2].init.method, "POST");
    assert.deepEqual(JSON.parse(calls[2].init.body), { data_b64: "YWJj" });

    assert.equal(calls[3].url, "http://127.0.0.1:18800/local-api/fs/mkdir");
    assert.deepEqual(JSON.parse(calls[3].init.body), { peer: "peer-a", path: "/tmp/newdir" });

    assert.equal(calls[4].url, "http://127.0.0.1:18800/local-api/fs/rename");
    assert.deepEqual(JSON.parse(calls[4].init.body), { peer: "peer-a", from: "/tmp/a", to: "/tmp/b" });

    assert.equal(calls[5].url, "http://127.0.0.1:18800/local-api/fs/delete");
    assert.deepEqual(JSON.parse(calls[5].init.body), { peer: "peer-a", path: "/tmp/b", recursive: true });

    assert.equal(calls[6].url, "http://127.0.0.1:18800/local-api/power");
    assert.deepEqual(JSON.parse(calls[6].init.body), {
      peer: "peer-a",
      action: "reboot",
      delay_secs: 5,
      confirm_token: "web-console-confirm",
    });

    assert.equal(calls[7].url, "http://127.0.0.1:18800/local-api/power");
    assert.deepEqual(JSON.parse(calls[7].init.body), {
      peer: "peer-a",
      action: "shutdown",
      delay_secs: 10,
      confirm_token: "SHUTDOWN",
    });
  } finally {
    globalThis.fetch = origFetch;
  }
});

test("unwrapNetworkResponse unwraps { config, pushed_to } and preserves members & port_mappings", () => {
  const inner = {
    mode: "hybrid",
    virtual_cidr: "10.3.2.0/24",
    transport_pref: "ipv6_first",
    udp_fec_k: 6,
    allow_relay: true,
    members: [{ device_id: "dev-a", name: "Host A", virtual_ip: "10.3.2.1", shared_routes: ["192.168.10.0/24"] }],
    port_mappings: buildSunshinePreset("dev-b", "dev-a"),
  };
  const wrapped = { config: inner, pushed_to: 2 };
  const unwrapped = unwrapNetworkResponse(wrapped);
  const payload = buildNetworkPayload(unwrapped);

  assert.equal(payload.allow_relay, false);
  assert.equal(payload.udp_fec_k, 6);
  assert.equal(payload.members.length, 1);
  assert.equal(payload.members[0].device_id, "dev-a");
  assert.equal(payload.port_mappings.length, 9);
  assert.deepEqual(unwrapNetworkResponse(inner), inner);
  assert.equal(unwrapNetworkResponse(null), null);
});

test("fsUpload sends raw binary octet-stream for Uint8Array/Blob and JSON for base64 string", async () => {
  const origFetch = globalThis.fetch;
  const calls = [];
  globalThis.fetch = async (url, init = {}) => {
    calls.push({ url: String(url), init });
    return new Response(JSON.stringify({ ok: true, bytes_written: 4 }), {
      status: 200,
      headers: { "content-type": "application/json" },
    });
  };

  try {
    const api = new ConsoleApi({ baseUrl: "http://controller.example" });
    api.localAgentOrigin = "http://127.0.0.1:18800";
    api.setToken("secret-token");

    const rawBytes = new Uint8Array([1, 2, 3, 4]);
    await api.fsUpload("peer-bin", "/tmp/a.bin", rawBytes);

    const blob = new Blob([rawBytes], { type: "application/octet-stream" });
    await api.fsUpload("peer-bin", "/tmp/b.bin", blob);

    await api.fsUpload("peer-bin", "/tmp/c.bin", "AQIDBA==");

    assert.equal(calls.length, 3);

    const h0 = new Headers(calls[0].init.headers);
    assert.equal(h0.get("content-type"), "application/octet-stream");
    assert.equal(h0.get("Authorization"), "Bearer secret-token");
    assert.equal(calls[0].init.body, rawBytes);

    const h1 = new Headers(calls[1].init.headers);
    assert.equal(h1.get("content-type"), "application/octet-stream");
    assert.equal(h1.get("Authorization"), "Bearer secret-token");
    assert.equal(calls[1].init.body, blob);

    const h2 = new Headers(calls[2].init.headers);
    assert.equal(h2.get("content-type"), "application/json");
    assert.equal(h2.get("Authorization"), "Bearer secret-token");
    assert.deepEqual(JSON.parse(calls[2].init.body), { data_b64: "AQIDBA==" });
  } finally {
    globalThis.fetch = origFetch;
  }
});

test("buildBindUri includes both controller and token", () => {
  const withToken = buildBindUri("https://ctrl.example.com/", "tok+abc=123");
  assert.equal(
    withToken,
    "p2p-remote://bind?controller=https%3A%2F%2Fctrl.example.com&token=tok%2Babc%3D123",
  );

  const withoutToken = buildBindUri("http://127.0.0.1:18080", "");
  assert.equal(withoutToken, "p2p-remote://bind?controller=http%3A%2F%2F127.0.0.1%3A18080");
});

test("findActiveRoot and isRootActive pick the single longest separator-boundary match", () => {
  const posixRoots = ["/", "/home", "/etc"];
  assert.equal(findActiveRoot(posixRoots, "/"), "/");
  assert.equal(findActiveRoot(posixRoots, "/home"), "/home");
  assert.equal(findActiveRoot(posixRoots, "/home/alice/docs"), "/home");
  assert.equal(findActiveRoot(posixRoots, "/etc/hosts"), "/etc");
  assert.equal(findActiveRoot(posixRoots, "/home2"), "/");

  assert.equal(isRootActive("/", "/home", posixRoots), false);
  assert.equal(isRootActive("/home", "/home/alice", posixRoots), true);
  assert.equal(isRootActive("/", "/home"), false);
  assert.equal(isRootActive("/", "/"), true);
  assert.equal(isRootActive("/home", "/home2"), false);

  const winRoots = ["C:\\", "C:\\Users", "D:\\"];
  assert.equal(findActiveRoot(winRoots, "C:\\Users\\Alice"), "C:\\Users");
  assert.equal(isRootActive("C:\\", "C:\\Users\\Alice", winRoots), false);
  assert.equal(isRootActive("C:\\Users", "C:\\Users2", winRoots), false);
  assert.equal(findActiveRoot(winRoots, "D:\\Games"), "D:\\");
});

test("validateSingleSegmentName rejects traversal and separators", () => {
  assert.equal(validateSingleSegmentName("report.pdf").ok, true);
  assert.equal(validateSingleSegmentName("  notes  ").value, "notes");
  assert.equal(validateSingleSegmentName("").ok, false);
  assert.equal(validateSingleSegmentName("   ").ok, false);
  assert.equal(validateSingleSegmentName(".").ok, false);
  assert.equal(validateSingleSegmentName("..").ok, false);
  assert.equal(validateSingleSegmentName("a/b").ok, false);
  assert.equal(validateSingleSegmentName("a\\b").ok, false);
  assert.equal(validateSingleSegmentName("bad\0name").ok, false);
});

test("validateMappingAddr and isSafeHttpUrl validate user inputs", () => {
  assert.equal(validateMappingAddr("127.0.0.1:8080"), true);
  assert.equal(validateMappingAddr("[::1]:47984"), true);
  assert.equal(validateMappingAddr("127.0.0.1:"), false);
  assert.equal(validateMappingAddr(":8080"), false);
  assert.equal(validateMappingAddr("127.0.0.1:0"), false);
  assert.equal(validateMappingAddr("127.0.0.1:70000"), false);
  assert.equal(validateMappingAddr("localhost"), false);

  assert.equal(isSafeHttpUrl("https://example.com/file.zip"), true);
  assert.equal(isSafeHttpUrl("http://127.0.0.1:18080/dl"), true);
  assert.equal(isSafeHttpUrl("javascript:alert(1)"), false);
  assert.equal(isSafeHttpUrl("data:text/html,<script>"), false);
});

test("verifyToken calls POST /api/v1/auth/verify with candidate Bearer token", async () => {
  const origFetch = globalThis.fetch;
  const calls = [];
  globalThis.fetch = async (url, init = {}) => {
    calls.push({ url: String(url), init });
    const auth = new Headers(init.headers).get("Authorization");
    if (auth === "Bearer valid-tok") {
      return new Response(JSON.stringify({ ok: true }), {
        status: 200,
        headers: { "content-type": "application/json" },
      });
    }
    return new Response(JSON.stringify({ error: "unauthorized" }), {
      status: 401,
      headers: { "content-type": "application/json" },
    });
  };

  try {
    let onUnauthCalled = false;
    const api = new ConsoleApi({
      baseUrl: "http://controller.example",
      onUnauthorized: () => {
        onUnauthCalled = true;
      },
    });
    api.setToken("old-token");

    const okRes = await api.verifyToken("valid-tok");
    assert.deepEqual(okRes, { ok: true });
    assert.equal(calls[0].url, "http://controller.example/api/v1/auth/verify");
    assert.equal(calls[0].init.method, "POST");
    assert.equal(new Headers(calls[0].init.headers).get("Authorization"), "Bearer valid-tok");
    assert.equal(api.token, "old-token");

    await assert.rejects(
      () => api.verifyToken("bad-tok"),
      (err) => err.status === 401,
    );
    assert.equal(onUnauthCalled, false);
    assert.equal(api.token, "old-token");
  } finally {
    globalThis.fetch = origFetch;
  }
});

test("buildNetworkPayload defaults allow_file_proxy: false, preserves true, and always enforces allow_relay: false", () => {
  const def = buildNetworkPayload({});
  assert.equal(def.allow_file_proxy, false);
  assert.equal(def.allow_relay, false);

  const enabled = buildNetworkPayload({ allow_file_proxy: true, allow_relay: true });
  assert.equal(enabled.allow_file_proxy, true);
  assert.equal(enabled.allow_relay, false);

  const disabled = buildNetworkPayload({ allow_file_proxy: false, allow_relay: true });
  assert.equal(disabled.allow_file_proxy, false);
  assert.equal(disabled.allow_relay, false);
});

test("ConsoleApi proxyFsDownloadUrl contains device, path, and token query params", () => {
  const api = new ConsoleApi({ baseUrl: "https://ctrl.example.com/" });
  api.setToken("master+tok=123");
  const url = api.proxyFsDownloadUrl("win-host-01", "C:\\Users\\Alice\\demo file.zip");
  assert.ok(url.startsWith("https://ctrl.example.com/api/v1/proxy-fs/download?"));
  const parsed = new URL(url);
  assert.equal(parsed.searchParams.get("device"), "win-host-01");
  assert.equal(parsed.searchParams.get("path"), "C:\\Users\\Alice\\demo file.zip");
  assert.equal(parsed.searchParams.get("token"), "master+tok=123");
  assert.equal(url.includes("device="), true);
  assert.equal(url.includes("path="), true);
  assert.equal(url.includes("token="), true);
});

test("ConsoleApi proxyFs endpoints send Authorization Bearer header and target /api/v1/proxy-fs/*", async () => {
  const origFetch = globalThis.fetch;
  const calls = [];
  globalThis.fetch = async (url, init = {}) => {
    calls.push({ url: String(url), init });
    return new Response(JSON.stringify({ ok: true }), {
      status: 200,
      headers: { "content-type": "application/json" },
    });
  };

  try {
    const api = new ConsoleApi({ baseUrl: "http://controller.example" });
    api.setToken("proxy-secret-token");

    await api.proxyFsRoots("dev-01");
    await api.proxyFsShortcuts("dev-01");
    await api.proxyFsList("dev-01", "/srv/data");
    await api.proxyFsMkdir("dev-01", "/srv/data/new");
    await api.proxyFsRename("dev-01", "/srv/data/a", "/srv/data/b");
    await api.proxyFsDelete("dev-01", "/srv/data/b", true);

    assert.equal(calls.length, 6);
    for (const c of calls) {
      assert.ok(c.url.startsWith("http://controller.example/api/v1/proxy-fs/"), `Unexpected URL: ${c.url}`);
      assert.equal(new Headers(c.init.headers).get("Authorization"), "Bearer proxy-secret-token");
    }

    assert.equal(calls[0].url, "http://controller.example/api/v1/proxy-fs/roots?device=dev-01");
    assert.equal(calls[1].url, "http://controller.example/api/v1/proxy-fs/shortcuts?device=dev-01");
    assert.equal(calls[2].url, "http://controller.example/api/v1/proxy-fs/list?device=dev-01&path=%2Fsrv%2Fdata");
    assert.equal(calls[3].url, "http://controller.example/api/v1/proxy-fs/mkdir");
    assert.deepEqual(JSON.parse(calls[3].init.body), { device: "dev-01", path: "/srv/data/new" });
    assert.equal(calls[4].url, "http://controller.example/api/v1/proxy-fs/rename");
    assert.deepEqual(JSON.parse(calls[4].init.body), { device: "dev-01", from: "/srv/data/a", to: "/srv/data/b" });
    assert.equal(calls[5].url, "http://controller.example/api/v1/proxy-fs/delete");
    assert.deepEqual(JSON.parse(calls[5].init.body), { device: "dev-01", path: "/srv/data/b", recursive: true });
  } finally {
    globalThis.fetch = origFetch;
  }
});

test("ConsoleApi proxyFsUploadWithProgress sends Authorization Bearer and octet-stream to /api/v1/proxy-fs/upload", async () => {
  const origXhr = globalThis.XMLHttpRequest;
  let captured = null;

  class MockXHR {
    constructor() {
      this.headers = {};
      this.upload = {};
      this.status = 200;
      this.responseText = JSON.stringify({ ok: true, size: 64, sha256_verified: true });
      captured = this;
    }
    open(method, url, isAsync) {
      this.method = method;
      this.url = url;
      this.isAsync = isAsync;
    }
    setRequestHeader(k, v) {
      this.headers[k] = v;
    }
    getResponseHeader(k) {
      return k.toLowerCase() === "content-type" ? "application/json" : null;
    }
    send(body) {
      this.body = body;
      if (typeof this.upload.onprogress === "function") {
        this.upload.onprogress({ lengthComputable: true, loaded: 32, total: 64 });
      }
      if (typeof this.onload === "function") {
        this.onload();
      }
    }
    abort() {
      this.aborted = true;
      if (typeof this.onabort === "function") this.onabort();
    }
  }

  globalThis.XMLHttpRequest = MockXHR;
  try {
    const api = new ConsoleApi({ baseUrl: "http://controller.example" });
    api.setToken("proxy-master-tok");

    const file = new Blob([new Uint8Array(64)], { type: "application/octet-stream" });
    const events = [];
    const res = await api.proxyFsUploadWithProgress(
      "win-02",
      "/tmp/upload.bin",
      file,
      (p) => events.push(p),
    );

    assert.equal(captured.method, "POST");
    assert.equal(captured.url, "http://controller.example/api/v1/proxy-fs/upload?device=win-02&path=%2Ftmp%2Fupload.bin");
    assert.equal(captured.headers["Content-Type"], "application/octet-stream");
    assert.equal(captured.headers["Authorization"], "Bearer proxy-master-tok");
    assert.equal(captured.body, file);
    assert.equal(res.sha256_verified, true);
    assert.ok(events.some((e) => e.percent === 50));
    assert.equal(events[events.length - 1].percent, 100);
  } finally {
    globalThis.XMLHttpRequest = origXhr;
  }
});

test("D1 dual-channel file proxy UI controls are present", async () => {
  const html = await readFile(resolve(DIST_DIR, "index.html"), "utf8");
  const app = await readFile(resolve(DIST_DIR, "app.js"), "utf8");

  assert.ok(html.includes('id="netFileProxy"'));
  assert.ok(html.includes("应急文件代理（无客户端浏览器）"));
  assert.ok(html.includes("关闭（仅本机直连）"));
  assert.ok(html.includes("开启（仅限文件传输，支持 IDM）"));
  assert.ok(html.includes('data-file-channel="auto"'));
  assert.ok(html.includes('data-file-channel="direct"'));
  assert.ok(html.includes('data-file-channel="proxy"'));
  assert.ok(html.includes('id="fileChannelPill"'));
  assert.ok(html.includes('id="fileProxyTokenHint"'));
  assert.ok(app.includes("去「组网与映射」开启应急文件代理"));
  assert.ok(app.includes("本机直连 · 零中继"));
  assert.ok(app.includes("应急文件代理 · 经控制中心 · 支持 IDM"));
});

test("formatNatBadge maps raw NAT strings including legacy typos into crisp Chinese pills", () => {
  assert.equal(formatNatBadge("none", true).label, "公网直连");
  assert.equal(formatNatBadge("none", true).tone, "online");

  assert.equal(formatNatBadge("Cone", true).label, "Cone NAT");
  assert.equal(formatNatBadge("full_cone", true).label, "Cone NAT");
  assert.equal(formatNatBadge("Cone", true).tone, "info");

  assert.equal(formatNatBadge("LinearSymmeric", true).label, "线性对称 NAT");
  assert.equal(formatNatBadge("linear_symmetric", true).label, "线性对称 NAT");
  assert.equal(formatNatBadge("LinearSymmeric", true).tone, "warn");

  assert.equal(formatNatBadge("RandomSymmeric", true).label, "随机对称 NAT");
  assert.equal(formatNatBadge("symmetric", true).label, "随机对称 NAT");
  assert.equal(formatNatBadge("RandomSymmeric", true).tone, "warn");

  assert.equal(formatNatBadge("", true).label, "NAT 探测中…");
  assert.equal(formatNatBadge("unclassified", true).label, "NAT 探测中…");
  assert.equal(formatNatBadge("unknown", false).tone, "offline");
});

test("formatLinkPhase maps all connection & punching phases and gates RTT on connected", () => {
  const lan = formatLinkPhase({ state: "connected", path_kind: "direct_lan", rtt_ms: 0.8 });
  assert.equal(lan.label, "局域网直连");
  assert.equal(lan.connected, true);

  const v6 = formatLinkPhase({ state: "connected", path_kind: "direct_ipv6", rtt_ms: 12 });
  assert.equal(v6.label, "IPv6 直连");
  assert.equal(v6.connected, true);

  const punchV4 = formatLinkPhase({ state: "connected", path_kind: "punch_ipv4", rtt_ms: 25 });
  assert.equal(punchV4.label, "IPv4 打洞直连");
  assert.equal(punchV4.connected, true);

  const directV4 = formatLinkPhase({ state: "connected", path_kind: "direct_ipv4", rtt_ms: 18 });
  assert.equal(directV4.label, "IPv4 直连");
  assert.equal(directV4.connected, true);

  assert.equal(formatLinkPhase({ state: "probing" }).label, "NAT/路径探测中");
  assert.equal(formatLinkPhase({ state: "discovering" }).label, "NAT/路径探测中");
  assert.equal(formatLinkPhase({ state: "punching_ipv6" }).label, "IPv6 探测中");
  assert.equal(formatLinkPhase({ state: "punching_ipv4" }).label, "IPv4 打洞中");
  assert.equal(formatLinkPhase({ state: "punching" }).label, "IPv4 打洞中");
  assert.equal(formatLinkPhase({ state: "handshaking" }).label, "加密握手中");

  const failed = formatLinkPhase({ state: "failed", rtt_ms: 42, phase_detail: "punch timeout" });
  assert.equal(failed.label, "打洞失败");
  assert.equal(failed.connected, false);
  assert.equal(failed.detail, "punch timeout");

  const disc = formatLinkPhase({ state: "disconnected", rtt_ms: 15 });
  assert.equal(disc.label, "已断开");
  assert.equal(disc.connected, false);
});

test("ConsoleApi eventsUrl and triggerReconnect hit expected endpoints", async () => {
  const origFetch = globalThis.fetch;
  const calls = [];
  globalThis.fetch = async (url, init = {}) => {
    calls.push({ url: String(url), init });
    return new Response(JSON.stringify({ ok: true }), {
      status: 200,
      headers: { "content-type": "application/json" },
    });
  };

  try {
    const api = new ConsoleApi({ baseUrl: "http://controller.example" });
    api.setToken("tok+123");

    assert.equal(api.eventsUrl(), "http://controller.example/api/v1/events?token=tok%2B123");
    const relApi = new ConsoleApi({ baseUrl: "" });
    relApi.setToken("abc");
    assert.equal(relApi.eventsUrl(), "/api/v1/events?token=abc");

    await api.triggerReconnect("win-01");
    assert.equal(calls.length, 1);
    assert.equal(calls[0].url, "http://controller.example/api/v1/devices/win-01/reconnect");
    assert.equal(calls[0].init.method, "POST");
    assert.equal(new Headers(calls[0].init.headers).get("Authorization"), "Bearer tok+123");
  } finally {
    globalThis.fetch = origFetch;
  }
});

test("ConsoleApi pruneOfflineDevices posts prune endpoint, sends Bearer auth, and returns deleted count", async () => {
  const origFetch = globalThis.fetch;
  const calls = [];
  globalThis.fetch = async (url, init = {}) => {
    calls.push({ url: String(url), init });
    return new Response(
      JSON.stringify({ ok: true, deleted: ["dev-1", "dev-2"], deleted_count: 2 }),
      { status: 200, headers: { "content-type": "application/json" } },
    );
  };

  try {
    const api = new ConsoleApi({ baseUrl: "http://controller.example" });
    api.setToken("prune-master-token");

    const res = await api.pruneOfflineDevices(["dev-1", "dev-2"]);
    assert.deepEqual(res, { ok: true, deleted: ["dev-1", "dev-2"], deleted_count: 2 });
    assert.equal(calls.length, 1);
    assert.equal(calls[0].url, "http://controller.example/api/v1/devices/prune-offline");
    assert.equal(calls[0].init.method, "POST");
    assert.equal(new Headers(calls[0].init.headers).get("Authorization"), "Bearer prune-master-token");
  } finally {
    globalThis.fetch = origFetch;
  }
});

test("ConsoleApi pruneOfflineDevices falls back to per-device DELETE on HTTP 404 and 405", async (t) => {
  for (const status of [404, 405]) {
    await t.test(`HTTP ${status}`, async () => {
      const origFetch = globalThis.fetch;
      const calls = [];
      globalThis.fetch = async (url, init = {}) => {
        const urlText = String(url);
        calls.push({ url: urlText, init });
        if (urlText.endsWith("/api/v1/devices/prune-offline")) {
          return new Response(JSON.stringify({ error: "not supported" }), {
            status,
            headers: { "content-type": "application/json" },
          });
        }
        return new Response(JSON.stringify({ ok: true }), {
          status: 200,
          headers: { "content-type": "application/json" },
        });
      };

      try {
        const api = new ConsoleApi({ baseUrl: "http://controller.example" });
        api.setToken("fallback-master-token");
        const res = await api.pruneOfflineDevices(["dev 1", "dev-2", "dev 1"]);

        assert.deepEqual(res, { ok: true, deleted: ["dev 1", "dev-2"], deleted_count: 2 });
        assert.equal(calls.length, 3);
        assert.equal(calls[0].init.method, "POST");
        assert.equal(calls[0].url, "http://controller.example/api/v1/devices/prune-offline");
        assert.equal(calls[1].init.method, "DELETE");
        assert.equal(calls[1].url, "http://controller.example/api/v1/devices/dev%201");
        assert.equal(calls[2].init.method, "DELETE");
        assert.equal(calls[2].url, "http://controller.example/api/v1/devices/dev-2");
        for (const call of calls) {
          assert.equal(
            new Headers(call.init.headers).get("Authorization"),
            "Bearer fallback-master-token",
          );
        }
      } finally {
        globalThis.fetch = origFetch;
      }
    });
  }
});

test("Wave 22 offline cleanup UI exposes prune control, confirms, and refreshes devices/links/network", async () => {
  const css = await readFile(resolve(DIST_DIR, "styles.css"), "utf8");
  const app = await readFile(resolve(DIST_DIR, "app.js"), "utf8");

  assert.ok(app.includes('data-prune-offline'), "Offline group header must expose a prune button");
  assert.ok(app.includes("清除离线"), "Prune button label missing");
  assert.ok(app.includes("async function pruneOfflineDevices"), "Missing pruneOfflineDevices UI flow");
  assert.ok(app.includes("async function refreshNetwork"), "Missing refreshNetwork helper");
  assert.ok(app.includes("确定清除 ${offline.length} 台离线设备吗？"), "Missing prune confirm text");
  const refreshCalls = app.match(
    /Promise\.all\(\[refreshDevices\(\), refreshLinks\(\), refreshNetwork\(\)\]\)/g,
  ) || [];
  assert.ok(
    refreshCalls.length >= 2,
    "Both prune-offline and single-device remove must refresh devices, links, and network",
  );
  assert.ok(css.includes(".rail-prune-btn"), "Missing prune button styles");
  assert.ok(css.includes("white-space: nowrap"), "Prune button must not wrap/overlap on narrow screens");
  assert.ok(
    /@media \(max-width: 900px\) \{[\s\S]*?\.rail-group-label \{\s*display: inline-flex;[\s\S]*?flex-shrink: 0;/.test(css),
    "Narrow layout must keep the prune control visible without squeezing",
  );
});

test("shouldAutoFallbackToProxy handles network errors and HTTP 502 when allow_file_proxy is true", () => {
  assert.equal(shouldAutoFallbackToProxy(new TypeError("Failed to fetch"), true), true);
  assert.equal(shouldAutoFallbackToProxy({ status: 502, message: "Bad Gateway" }, true), true);
  assert.equal(shouldAutoFallbackToProxy({ status: 502, message: "Bad Gateway" }, false), false);
  assert.equal(shouldAutoFallbackToProxy({ status: 404, message: "Not Found" }, true), false);
  assert.equal(shouldAutoFallbackToProxy({ status: 401, message: "Unauthorized" }, true), false);
  assert.equal(isLocalAgentUnreachable({ status: 502 }), false);
  assert.equal(isLocalAgentUnreachable(new TypeError("network error")), true);
});

test("Console UI includes 127.0.0.1:47989 endpoint, SSE/polling, progress UI, and 502/capability guards", async () => {
  const html = await readFile(resolve(DIST_DIR, "index.html"), "utf8");
  const css = await readFile(resolve(DIST_DIR, "styles.css"), "utf8");
  const app = await readFile(resolve(DIST_DIR, "app.js"), "utf8");

  assert.ok(app.includes("127.0.0.1:47989"), "Moonlight copy address must be 127.0.0.1:47989");
  assert.equal(app.includes("127.0.0.1:47984"), false, "Legacy 127.0.0.1:47984 copy address must be removed");

  assert.ok(app.includes("new EventSource(api.eventsUrl())"));
  assert.ok(app.includes("refreshLiveState"));
  assert.ok(app.includes("state.networkDirty"));
  assert.ok(app.includes("visibilitychange"));
  assert.ok(app.includes("2000"));
  assert.ok(app.includes("10000"));

  assert.ok(html.includes('id="globalProgressBar"'));
  assert.ok(html.includes('id="btnReconnectAll"'));
  assert.ok(css.includes(".btn-spinner"));
  assert.ok(app.includes("withButtonLoading"));
  assert.ok(app.includes("state.fileLoading"));
  assert.ok(app.includes("Number(err?.status) === 502"));
  assert.ok(app.includes("shouldAutoFallbackToProxy"));
  assert.ok(app.includes("[未开启文件共享]"));
});

test("findSelfLink and findOtherLinks strictly separate local pairwise links from third-party links", async () => {
  const links = [
    { from_device_id: "win-home-host", to_device_id: "onecloud", state: "connected", path_kind: "direct_lan", rtt_ms: 1.2 },
    { from_device_id: "android-local", to_device_id: "onecloud", state: "punching_ipv4", attempt_count: 3, rtt_ms: 99 },
    { from_device_id: "win-home-host", to_device_id: "laptop-b", state: "connected", path_kind: "direct_ipv6", rtt_ms: 14 },
  ];

  // When selfDeviceId is known, win-home-host has NO self link with android-local.
  assert.equal(findSelfLink(links, "android-local", "win-home-host"), null);
  const winOthers = findOtherLinks(links, "android-local", "win-home-host");
  assert.equal(winOthers.length, 2);

  // android-local ↔ onecloud returns the punching self link ONLY.
  const onecloudSelf = findSelfLink(links, "android-local", "onecloud");
  assert.ok(onecloudSelf);
  assert.equal(onecloudSelf.state, "punching_ipv4");
  assert.equal(onecloudSelf.attempt_count, 3);
  const onecloudOthers = findOtherLinks(links, "android-local", "onecloud");
  assert.equal(onecloudOthers.length, 1);
  assert.equal(onecloudOthers[0].from_device_id, "win-home-host");

  // Self-to-self never returns a link.
  assert.equal(findSelfLink(links, "android-local", "android-local"), null);

  // Agentless mode (empty selfDeviceId): findSelfLink returns null, findOtherLinks returns all related links.
  assert.equal(findSelfLink(links, "", "win-home-host"), null);
  assert.equal(findOtherLinks(links, "", "win-home-host").length, 2);
  assert.equal(peerDeviceIdForLink(links[0], "win-home-host"), "onecloud");
  assert.equal(peerDeviceIdForLink(links[0], "onecloud"), "win-home-host");

  const app = await readFile(resolve(DIST_DIR, "app.js"), "utf8");
  assert.ok(app.includes("function deviceSelfLink(deviceId)"));
  assert.ok(app.includes("function deviceOtherLinks(deviceId)"));
  assert.ok(app.includes("本机未直连"));
  assert.ok(app.includes("已与其他 ${otherConnectedCount} 台互联"));
});

test("formatTopbarFleetSummary computes accurate counts across connected, punching, and failed pairs", () => {
  assert.deepEqual(formatTopbarFleetSummary([]), {
    text: "暂无直连隧道",
    cls: "is-wait",
    connectedPairs: 0,
    punchingCount: 0,
    failedCount: 0,
  });

  // Bidirectional entries for the same pair count as 1 pair.
  const dupConnected = [
    { from_device_id: "a", to_device_id: "b", state: "connected", path_kind: "direct_lan" },
    { from_device_id: "b", to_device_id: "a", state: "connected", path_kind: "direct_lan" },
  ];
  assert.equal(formatTopbarFleetSummary(dupConnected).text, "1 条直连 · 零中继");
  assert.equal(formatTopbarFleetSummary(dupConnected).cls, "");

  const mixed = [
    { from_device_id: "a", to_device_id: "b", state: "connected", path_kind: "direct_ipv6" },
    { from_device_id: "a", to_device_id: "c", state: "connected", path_kind: "punch_ipv4" },
    { from_device_id: "b", to_device_id: "c", state: "punching_ipv4" },
  ];
  assert.equal(formatTopbarFleetSummary(mixed).text, "2 条直连 · 1 条打洞中 · 零中继");
  assert.equal(formatTopbarFleetSummary(mixed).cls, "");

  const onlyPunching = [{ from_device_id: "a", to_device_id: "b", state: "punching_ipv4" }];
  assert.equal(formatTopbarFleetSummary(onlyPunching).text, "1 条打洞中");
  assert.equal(formatTopbarFleetSummary(onlyPunching).cls, "is-warn");

  const onlyFailed = [{ from_device_id: "a", to_device_id: "b", state: "failed" }];
  assert.equal(formatTopbarFleetSummary(onlyFailed).text, "暂无直连隧道");
  assert.equal(formatTopbarFleetSummary(onlyFailed).cls, "is-danger");
});

test("evaluateSunshineTarget blocks self-mapping and warns on non-Windows targets", () => {
  const selfCheck = evaluateSunshineTarget("dev-1", { device_id: "dev-1", os: "windows" });
  assert.equal(selfCheck.allowed, false);
  assert.equal(selfCheck.warnNonWindows, false);

  const emptySrc = evaluateSunshineTarget("", { device_id: "dev-1", os: "windows" });
  assert.equal(emptySrc.allowed, false);

  const winOk = evaluateSunshineTarget("laptop", { device_id: "win-host", os: "Windows" });
  assert.equal(winOk.allowed, true);
  assert.equal(winOk.warnNonWindows, false);

  const linuxWarn = evaluateSunshineTarget("laptop", { device_id: "onecloud", os: "linux" });
  assert.equal(linuxWarn.allowed, true);
  assert.equal(linuxWarn.warnNonWindows, true);
  assert.ok(linuxWarn.reason.includes("Windows"));
});

test("Web Console UI enforces agentless pair labeling, 来源 → 目标 table headers, and attempt_count display", async () => {
  const html = await readFile(resolve(DIST_DIR, "index.html"), "utf8");
  const app = await readFile(resolve(DIST_DIR, "app.js"), "utf8");

  assert.equal((html.match(/<th>来源 → 目标<\/th>/g) || []).length, 2, "Both link tables must use 来源 → 目标 header");
  assert.ok(app.includes("↔ ${escapeHtml(peerName)} · ${escapeHtml(phase.label)}"), "Agentless rail must label peer pair with ↔");
  assert.ok(app.includes("↔ ${displayPeerName} · ${phase.label}"), "Agentless stage must label peer pair with ↔");
  assert.ok(app.includes("attempt_count"), "Link table/badges must surface attempt_count");
  assert.ok(app.includes("evaluateSunshineTarget"), "setSelectedAsSunshineHost must use evaluateSunshineTarget");
});

test("styles.css enforces global [hidden] { display: none !important; }", async () => {
  const css = await readFile(resolve(DIST_DIR, "styles.css"), "utf8");
  assert.match(css, /\[hidden\]\s*\{\s*display:\s*none\s*!important;\s*\}/);
});

test("Wave 23 FEC is constrained to 1..=64 and the UI no longer offers value 0", async () => {
  assert.equal(UDP_FEC_MIN, 1);
  assert.equal(UDP_FEC_MAX, 64);
  assert.equal(normalizeUdpFecK(0), DEFAULT_UDP_FEC_K);
  assert.equal(normalizeUdpFecK(65), DEFAULT_UDP_FEC_K);
  assert.equal(normalizeUdpFecK(1), 1);
  assert.equal(normalizeUdpFecK(64), 64);
  assert.equal(normalizeUdpFecK("8"), 8);
  assert.equal(buildNetworkPayload({ udp_fec_k: 0 }).udp_fec_k, DEFAULT_UDP_FEC_K);
  assert.equal(buildNetworkPayload({ udp_fec_k: 64 }).udp_fec_k, 64);

  const html = await readFile(resolve(DIST_DIR, "index.html"), "utf8");
  const app = await readFile(resolve(DIST_DIR, "app.js"), "utf8");
  const fecBlock = html.match(/<select[^>]*id="netFec"[\s\S]*?<\/select>/)?.[0] || "";
  assert.ok(fecBlock.includes('id="netFec"'));
  assert.equal(fecBlock.includes('value="0"'), false, "FEC select must not offer closed/0 option");
  assert.equal(fecBlock.includes(">关闭<"), false, "FEC select must not label an option 关闭");
  assert.ok(fecBlock.includes('<option value="4">k=4 (推荐)</option>'));
  assert.ok(fecBlock.includes('<option value="8">k=8</option>'));
  assert.ok(app.includes('normalizeUdpFecK($("netFec").value'));
});

test("Wave 23 mapping addresses stay aligned with SocketAddr and dedupe by source+proto+listen", () => {
  assert.equal(validateMappingAddr("localhost:8080"), false);
  assert.equal(validateMappingAddr("127.0.0.1:0"), false);
  assert.equal(validateMappingAddr("192.168.1.10:47989"), true);
  assert.equal(validateMappingAddr("[2001:db8::1]:47989"), true);
  assert.equal(validateMappingAddr("[0:0:0:0:0:0:0:1]:47989"), true);
  assert.equal(parseMappingAddr("[0:0:0:0:0:0:0:1]:47989").normalized, "[::1]:47989");
  assert.equal(normalizeMappingAddr("127.0.0.1:047989"), "127.0.0.1:47989");
  assert.equal(parseMappingAddr("localhost:8080"), null);

  const a = buildSunshinePreset("src-a", "dst-a")[0];
  const b = buildSunshinePreset("src-b", "dst-b")[0];
  const sameListenerOtherTarget = { ...a, id: "another", target_device_id: "dst-c", target_addr: "127.0.0.1:47984" };
  assert.notEqual(mappingRuleDedupeKey(a), mappingRuleDedupeKey(b));
  assert.equal(mappingRuleDedupeKey(a), mappingRuleDedupeKey(sameListenerOtherTarget));

  const result = findMappingRuleConflicts([a], [sameListenerOtherTarget, b]);
  assert.equal(result.conflicts.length, 1);
  assert.equal(result.accepted.length, 1);
  assert.equal(mappingRuleDedupeKey(result.accepted[0]), mappingRuleDedupeKey(b));
});

test("Wave 23 preset summary lists source/target ports for Sunshine, SSH and RDP", () => {
  const sunshine = summarizePresetRules(buildSunshinePreset("src", "dst"));
  assert.equal(sunshine.count, 9);
  assert.equal(sunshine.portLines.length, 2);
  assert.ok(sunshine.portLines[0].includes("TCP 端口 47984"));
  assert.ok(sunshine.portLines[1].includes("UDP 端口 47998"));
  assert.equal(sunshine.ruleLines.length, 9);
  assert.ok(sunshine.ruleLines[0].includes("→"));

  const ssh = summarizePresetRules(buildSshPreset("src", "dst"));
  assert.equal(ssh.ruleLines[0], "TCP 127.0.0.1:2222 → 127.0.0.1:22");
  const rdp = summarizePresetRules(buildRdpPreset("src", "dst"));
  assert.equal(rdp.ruleLines[0], "TCP 127.0.0.1:13389 → 127.0.0.1:3389");
  assert.equal(formatRelayPolicyLabel(false), "直连优先 · 零中继");
  assert.equal(formatRelayPolicyLabel(true), "直连优先 · 零中继（应急文件代理除外）");
});

test("Wave 23 machine errors are translated into Chinese reason plus next action", () => {
  const fec = explainError({
    status: 400,
    payload: { error: "invalid_network_config", message: "udp_fec_k must be in 1..=64, got 0" },
  });
  assert.ok(fec.reason.includes("FEC"));
  assert.ok(fec.suggestion.includes("1–64"));
  assert.equal(/invalid_network_config|udp_fec_k/.test(fec.text), false);

  const tooLarge = humanizeError({ status: 413, payload: { error: "payload_too_large" } });
  assert.ok(tooLarge.includes("128 MiB"));
  assert.ok(tooLarge.includes("文件"));

  const auth = humanizeError({ status: 401, payload: { error: "unauthorized" } });
  assert.ok(auth.includes("Token"));

  const localAgent = humanizeError(new TypeError("Failed to fetch"), {
    fallback: "操作失败",
    context: "local-agent",
  });
  assert.ok(localAgent.includes("本机 Agent"));
  assert.ok(localAgent.includes("托盘程序"));

  const offline = humanizeError({ status: 502 });
  assert.ok(offline.includes("直连"));
  assert.ok(humanizeError({ message: "Cannot set properties of null" }).includes("请稍后重试"));
});

test("Wave 23 console regressions: loading DOM, preset confirm, SSE throttle, focus guard and mobile CSS", async () => {
  const html = await readFile(resolve(DIST_DIR, "index.html"), "utf8");
  const css = await readFile(resolve(DIST_DIR, "styles.css"), "utf8");
  const app = await readFile(resolve(DIST_DIR, "app.js"), "utf8");

  // P1-1: loading never replaces button child DOM; hero label has null guards.
  assert.equal(app.includes("btn.innerHTML"), false, "withButtonLoading must not overwrite button innerHTML");
  assert.ok(app.includes('spinner.dataset.injectedSpinner = "1"'));
  assert.ok(css.includes('[data-loading="1"] > :not(.btn-spinner):not(.btn-loading-text)'));
  assert.ok(app.includes("if (primaryLabel) primaryLabel.textContent"));
  assert.ok(app.includes("if (primaryBtn && !primaryLoading) primaryBtn.disabled = false"));

  // P1-2: throttled, domain-aware SSE refresh; hidden pages pause and stop SSE.
  assert.ok(app.includes("LIVE_REFRESH_MIN_INTERVAL_MS"));
  assert.ok(app.includes("LIVE_REFRESH_MIN_INTERVAL_MS - sinceLast"));
  assert.ok(app.includes("eventDomains(evt?.type"));
  assert.ok(app.includes('if (typeof document !== "undefined" && document.hidden) return;'));
  assert.ok(app.includes("disconnectEventStream();") && app.includes("refreshLiveState({ force: true, all: true })"));
  assert.ok(app.includes("setHtmlPreservingFocus"));
  assert.ok(app.includes("captureFocusSnapshot(el)"));
  assert.ok(app.includes("state.fileDeviceSig"));

  // P1-3/P1-7/P1-8: FEC options, preset confirm modal and summary.
  assert.ok(html.includes('id="presetModal"'));
  assert.ok(html.includes('id="presetSource"'));
  assert.ok(html.includes('id="presetTarget"'));
  assert.ok(html.includes('id="presetConfirmBtn"'));
  assert.ok(html.includes('id="presetSummary"'));
  assert.ok(app.includes("summarizePresetRules(rules)"));
  assert.ok(app.includes("findMappingRuleConflicts(state.network.port_mappings"));
  assert.ok(app.includes("describeRuleConflict"));

  // P1-4/5/6: 390px topbar rows, wrapping transfer card head, ellipsis file table.
  assert.ok(css.includes("@media (max-width: 640px)"));
  assert.ok(css.includes("grid-template-rows: auto auto auto"));
  assert.ok(css.includes("flex: 1 1 100%"));
  assert.ok(css.includes("table-layout: fixed"));
  assert.ok(css.includes("text-overflow: ellipsis"));
  assert.ok(html.includes('class="files-table"'));
  assert.ok(app.includes('title="${escapeHtml(entry.name)}"'));

  // Power mode + undo countdown wording.
  assert.ok(html.includes('id="powerModeBadge"'));
  assert.ok(app.includes("可撤销倒计时"));
  assert.ok(app.includes("演练模式：未实际执行"));
  assert.ok(app.includes("真实模式：已向"));

  // Global zero-relay wording reflects the opt-in emergency file proxy.
  assert.ok(html.includes("直连优先 · 零中继"));
  assert.ok(app.includes("formatRelayPolicyLabel"));
  assert.ok(app.includes("homeTransferPolicy"));
  assert.ok(app.includes("updateRelayScopeWording"));
});

test("Local Agent detection cooldown, peer_timeout wording, and auto-recovery from proxy", async () => {
  const app = await readFile(resolve(DIST_DIR, "app.js"), "utf8");

  assert.ok(app.includes("const LOCAL_AGENT_PROBE_COOLDOWN_MS = 8_000;"));
  assert.ok(app.includes("function isLoopbackHost(hostname)"));
  assert.ok(app.includes('h === "127.0.0.1"'));
  assert.ok(app.includes('h === "localhost"'));
  assert.ok(app.includes('h === "::1"'));
  assert.ok(app.includes('h === "[::1]"'));

  // Fast /local-api/status probe (1500ms) separated from generous 10_000ms remote peer RPC.
  assert.ok(app.includes("setTimeout(() => controller.abort(), 1500)"));
  assert.ok(app.includes("setTimeout(() => probeController.abort(), 10_000)"));

  // Timeout during peer RPC must not poison localAgentReachable = false.
  assert.ok(app.includes('const isTimeout = err?.name === "AbortError";'));
  assert.ok(app.includes("const unreachable = isLocalAgentUnreachable(err) && !isTimeout;"));
  assert.ok(app.includes('state.fileChannelReason === "peer_timeout"'));
  assert.ok(
    app.includes(
      "直连优先 · 零中继（应急文件代理除外）：本机 Agent 在线，但与该设备的直连文件通道响应超时，已自动切换应急文件代理（仅限文件传输，隧道中继仍禁止）",
    ),
  );
  assert.ok(app.includes("（若本机 Agent 已运行，请检查浏览器「本地网络访问」权限或点右侧「应用」重连）"));

  // Refresh button and files navigation recover back to local direct when possible.
  assert.ok(
    app.includes(
      'if (state.fileChannelMode === "auto" && state.fileActiveChannel === "proxy")',
    ),
  );
  assert.ok(
    app.includes("if (state.localAgentReachable !== true && !shouldSkipAutoProbe())"),
  );
});

test("Wave 23g same-origin loopback console binds port 18800 and offers safe local console link on fallback", async () => {
  const app = await readFile(resolve(DIST_DIR, "app.js"), "utf8");

  assert.ok(app.includes('window.location?.port === "18800"'));
  assert.ok(app.includes("api.localAgentOrigin = window.location.origin;"));
  assert.ok(app.includes("isSafeHttpUrl(localUrl)"));
  assert.ok(app.includes("打开本机零中继控制台"));
  assert.ok(app.includes('rel="noopener noreferrer"'));
  assert.ok(app.includes("/#files"));
});

test("Wave 24a fsDownloadUrl and proxyFsDownloadUrl append inline=1 only when inline=true", () => {
  const api = new ConsoleApi({ baseUrl: "https://ctrl.example.com" });
  api.localAgentOrigin = "http://127.0.0.1:18800";
  api.setToken("tok-inline-test");

  const directDefault = new URL(api.fsDownloadUrl("peer-1", "/videos/demo.mp4"));
  assert.equal(directDefault.searchParams.get("inline"), null);
  assert.equal(directDefault.searchParams.get("peer"), "peer-1");
  assert.equal(directDefault.searchParams.get("path"), "/videos/demo.mp4");

  const directInline = new URL(api.fsDownloadUrl("peer-1", "/videos/demo.mp4", { inline: true }));
  assert.equal(directInline.searchParams.get("inline"), "1");
  assert.equal(directInline.searchParams.get("token"), "tok-inline-test");

  const directExplicitFalse = new URL(api.fsDownloadUrl("peer-1", "/videos/demo.mp4", { inline: false }));
  assert.equal(directExplicitFalse.searchParams.get("inline"), null);

  const proxyDefault = new URL(api.proxyFsDownloadUrl("dev-9", "D:\\Movies\\clip.webm"));
  assert.equal(proxyDefault.searchParams.get("inline"), null);
  assert.equal(proxyDefault.searchParams.get("device"), "dev-9");

  const proxyInline = new URL(api.proxyFsDownloadUrl("dev-9", "D:\\Movies\\clip.webm", { inline: true }));
  assert.equal(proxyInline.searchParams.get("inline"), "1");
  assert.equal(proxyInline.searchParams.get("device"), "dev-9");
  assert.equal(proxyInline.searchParams.get("path"), "D:\\Movies\\clip.webm");
  assert.equal(proxyInline.searchParams.get("token"), "tok-inline-test");
});

test("Wave 24a classifyPreviewKind classifies media, documents, code, and unknown files", () => {
  assert.equal(classifyPreviewKind("movie.mp4"), "video");
  assert.equal(classifyPreviewKind("C:\\Videos\\CLIP.MKV"), "video");
  assert.equal(classifyPreviewKind("/media/stream.webm"), "video");
  assert.equal(classifyPreviewKind("clip.mov"), "video");
  assert.equal(classifyPreviewKind("recording.m2ts"), "video");
  assert.equal(classifyPreviewKind("broadcast.ts"), "video");
  assert.equal(classifyPreviewKind("camera.MTS"), "video");
  assert.equal(classifyPreviewKind("legacy.flv"), "video");

  assert.equal(classifyPreviewKind("track.mp3"), "audio");
  assert.equal(classifyPreviewKind("voice.OPUS"), "audio");
  assert.equal(classifyPreviewKind("album/lossless.flac"), "audio");
  assert.equal(classifyPreviewKind("note.m4a"), "audio");
  assert.equal(classifyPreviewKind("legacy.wma"), "audio");
  assert.equal(classifyPreviewKind("memo.amr"), "audio");
  assert.equal(classifyPreviewKind("studio.aiff"), "audio");
  assert.equal(classifyPreviewKind("sample.AIF"), "audio");
  assert.equal(classifyPreviewKind("master.ape"), "audio");

  assert.equal(classifyPreviewKind("photo.png"), "image");
  assert.equal(classifyPreviewKind("scan.JPG"), "image");
  assert.equal(classifyPreviewKind("diagram.svg"), "image");
  assert.equal(classifyPreviewKind("banner.webp"), "image");
  assert.equal(classifyPreviewKind("icon.avif"), "image");

  assert.equal(classifyPreviewKind("manual.pdf"), "pdf");
  assert.equal(classifyPreviewKind("REPORT.PDF"), "pdf");
  assert.equal(classifyPreviewKind("report.docx"), "docx");
  assert.equal(classifyPreviewKind("REPORT.DOCX"), "docx");
  assert.equal(classifyPreviewKind("sheet.xlsx"), "xlsx");
  assert.equal(classifyPreviewKind("BUDGET.XLSX"), "xlsx");

  assert.equal(classifyPreviewKind("notes.txt"), "text");
  assert.equal(classifyPreviewKind("config.yaml"), "text");
  assert.equal(classifyPreviewKind("app.log"), "text");
  assert.equal(classifyPreviewKind("component.tsx"), "text");
  assert.equal(classifyPreviewKind("main.rs"), "text");
  assert.equal(classifyPreviewKind("/repo/README"), "text");
  assert.equal(classifyPreviewKind("C:\\src\\Dockerfile"), "text");
  assert.equal(classifyPreviewKind("Makefile"), "text");

  assert.equal(classifyPreviewKind("archive.zip"), "none");
  assert.equal(classifyPreviewKind("installer.exe"), "none");
  assert.equal(classifyPreviewKind("firmware.bin"), "none");
  assert.equal(classifyPreviewKind(""), "none");
  assert.equal(classifyPreviewKind("noextfile"), "none");
  assert.equal(classifyPreviewKind("trailingdot."), "none");
});

test("Wave 24a computeBufferedAhead computes contiguous ahead buffer accurately", () => {
  const ranges = [
    [0, 5.2],
    [10, 18.5],
  ];
  assert.equal(computeBufferedAhead(ranges, 0), 5.2);
  assert.ok(Math.abs(computeBufferedAhead(ranges, 2.2) - 3.0) < 1e-6);
  assert.equal(computeBufferedAhead(ranges, 6.0), 0);
  assert.ok(Math.abs(computeBufferedAhead(ranges, 9.8) - 8.7) < 1e-6);
  assert.equal(computeBufferedAhead(ranges, 20), 0);

  const timeRangesLike = {
    length: 2,
    start: (i) => ranges[i][0],
    end: (i) => ranges[i][1],
  };
  assert.ok(Math.abs(computeBufferedAhead(timeRangesLike, 1.0) - 4.2) < 1e-6);
  assert.equal(computeBufferedAhead(null, 3), 0);
  assert.equal(computeBufferedAhead([], 3), 0);
  assert.equal(computeBufferedAhead(ranges, -1), 0);
});

test("Wave 24a preserveView, batch select, sticky batch bar, and smooth video preview modal", async () => {
  const html = await readFile(resolve(DIST_DIR, "index.html"), "utf8");
  const css = await readFile(resolve(DIST_DIR, "styles.css"), "utf8");
  const app = await readFile(resolve(DIST_DIR, "app.js"), "utf8");

  // 1. Preserve directory & scroll position after mutations
  assert.ok(app.includes("{ rethrow = false, preserveView = false } = {}"));
  assert.ok(app.includes("window.scrollY"));
  assert.ok(app.includes("scrollTop"));
  assert.ok(app.includes("restoreFilesScroll(scrollSnap)"));
  assert.ok(
    (app.match(/preserveView:\s*true/g) || []).length >= 5,
    "mkdir, upload, rename, single delete, and batch delete must refresh with preserveView: true",
  );
  assert.ok(app.includes("state.fileEntries = state.fileEntries.filter((item) => item.path !== path)"));

  // 2. Left checkboxes, tri-state select-all, shift-click range, sticky batch bar
  assert.ok(html.includes('id="fileSelectAll"'));
  assert.ok(html.includes('aria-label="全选"'));
  assert.ok(html.includes('class="col-check"'));
  assert.ok(html.includes('id="fileBatchBar"'));
  assert.ok(html.includes('id="btnBatchSelectAll"'));
  assert.ok(html.includes('id="btnBatchClear"'));
  assert.ok(html.includes('id="btnBatchDownload"'));
  assert.ok(html.includes('id="btnBatchDelete"'));
  assert.ok(html.includes('colspan="6"'));

  assert.ok(app.includes("selectedFilePaths: new Set()"));
  assert.ok(app.includes("selectAll.indeterminate ="));
  assert.ok(app.includes("e.shiftKey"));
  assert.ok(app.includes("data-fs-select="));
  assert.ok(app.includes("正在删除 ${i + 1}/${total}…"));
  assert.ok(app.includes("triggerStaggeredBatchDownload"));
  assert.ok(app.includes("runBatchDelete"));

  // 3. Preview modal & smooth auto-buffering video player
  assert.ok(html.includes('id="filePreviewModal"'));
  assert.ok(html.includes('id="btnPreviewPrev"'));
  assert.ok(html.includes('id="btnPreviewNext"'));
  assert.ok(html.includes('id="btnPreviewDownload"'));
  assert.ok(html.includes('id="btnPreviewCopyLink"'));
  assert.ok(html.includes('id="btnPreviewClose"'));

  assert.ok(app.includes('id="previewVideo"'));
  assert.ok(app.includes('class="preview-video-el" playsinline preload="auto"'));
  assert.equal(app.includes('id="previewVideo" class="preview-video-el" controls'), false);
  assert.ok(app.includes("vp-progress-wrap"));
  assert.ok(app.includes("vp-speed-menu"));
  assert.ok(app.includes("AUTO_BUFFER_RESUME_SECS = 1.2"));
  assert.ok(app.includes("if (video.currentTime > 0)"));
  assert.ok(app.includes("video.readyState >= 2"));
  assert.ok(app.includes("正在自动缓冲…"));
  assert.ok(app.includes("[0.5, 0.75, 1, 1.25, 1.5, 2, 3]"));
  assert.ok(app.includes("canplaythrough"));
  assert.ok(app.includes('media.removeAttribute("src")'));
  assert.ok(app.includes("media.pause()"));
  assert.ok(app.includes("media.load()"));
  assert.ok(app.includes("TEXT_PREVIEW_MAX_BYTES = 512 * 1024"));
  assert.ok(app.includes("已截断：仅显示前 512 KiB 内容"));
  assert.ok(app.includes("preview-pdf-frame"));
  assert.ok(app.includes("preview-image-el"));
  assert.ok(app.includes("is-zoomed"));
  assert.ok(app.includes("ArrowLeft") && app.includes("ArrowRight"));
  assert.ok(app.includes("data-fs-preview="));
  assert.ok(app.includes("inline: true"));

  // 4. D1 Cloud Precision CSS polish
  assert.ok(css.includes(".file-batch-bar"));
  assert.ok(css.includes("position: sticky;"));
  assert.ok(css.includes(".file-type-chip.is-folder"));
  assert.ok(css.includes(".file-type-chip.is-video"));
  assert.ok(css.includes(".file-type-chip.is-image"));
  assert.ok(css.includes(".file-type-chip.is-audio"));
  assert.ok(css.includes(".file-type-chip.is-pdf"));
  assert.ok(css.includes(".file-type-chip.is-text"));
  assert.ok(css.includes(".file-row.is-selected"));
  assert.ok(css.includes(".preview-modal"));
  assert.ok(css.includes(".preview-buffer-bar"));
  assert.ok(css.includes(".preview-rate-chip"));
});

// ---- Wave 24b tests: .ts/.mkv/.flv video streaming, codec fallback, Office ZIP/DOCX/XLSX preview, text copy ----

function buildTestZip(entries) {
  const enc = new TextEncoder();
  const localParts = [];
  const cdParts = [];
  let offset = 0;

  for (const { name, content, method = 8 } of entries) {
    const nameBytes = enc.encode(name);
    const rawBytes = content instanceof Uint8Array ? content : enc.encode(String(content));
    const compBytes = method === 8 ? new Uint8Array(deflateRawSync(rawBytes)) : rawBytes;

    const lfh = new Uint8Array(30 + nameBytes.length);
    const lfv = new DataView(lfh.buffer);
    lfv.setUint32(0, 0x04034b50, true);
    lfv.setUint16(4, 20, true);
    lfv.setUint16(6, 0, true);
    lfv.setUint16(8, method, true);
    lfv.setUint32(18, compBytes.length, true);
    lfv.setUint32(22, rawBytes.length, true);
    lfv.setUint16(26, nameBytes.length, true);
    lfv.setUint16(28, 0, true);
    lfh.set(nameBytes, 30);

    const cdh = new Uint8Array(46 + nameBytes.length);
    const cdv = new DataView(cdh.buffer);
    cdv.setUint32(0, 0x02014b50, true);
    cdv.setUint16(4, 20, true);
    cdv.setUint16(6, 20, true);
    cdv.setUint16(8, 0, true);
    cdv.setUint16(10, method, true);
    cdv.setUint32(20, compBytes.length, true);
    cdv.setUint32(24, rawBytes.length, true);
    cdv.setUint16(28, nameBytes.length, true);
    cdv.setUint16(30, 0, true);
    cdv.setUint16(32, 0, true);
    cdv.setUint32(42, offset, true);
    cdh.set(nameBytes, 46);

    localParts.push(lfh, compBytes);
    cdParts.push(cdh);
    offset += lfh.length + compBytes.length;
  }

  const cdSize = cdParts.reduce((s, p) => s + p.length, 0);
  const eocd = new Uint8Array(22);
  const ev = new DataView(eocd.buffer);
  ev.setUint32(0, 0x06054b50, true);
  ev.setUint16(8, entries.length, true);
  ev.setUint16(10, entries.length, true);
  ev.setUint32(12, cdSize, true);
  ev.setUint32(16, offset, true);

  const totalLen = offset + cdSize + eocd.length;
  const out = new Uint8Array(totalLen);
  let pos = 0;
  for (const part of [...localParts, ...cdParts, eocd]) {
    out.set(part, pos);
    pos += part.length;
  }
  return out.buffer;
}

class MiniXmlDOMParser {
  parseFromString(xml) {
    const decodeEnt = (s) =>
      String(s)
        .replace(/&lt;/g, "<")
        .replace(/&gt;/g, ">")
        .replace(/&quot;/g, '"')
        .replace(/&apos;/g, "'")
        .replace(/&amp;/g, "&");

    const makeEl = (tagName, attrs) => {
      const colonIdx = tagName.indexOf(":");
      const el = {
        nodeType: 1,
        tagName,
        nodeName: tagName,
        localName: colonIdx >= 0 ? tagName.slice(colonIdx + 1) : tagName,
        attributes: attrs,
        childNodes: [],
        getAttribute(name) {
          const hit = attrs.find((a) => a.name === name);
          return hit ? hit.value : null;
        },
        get textContent() {
          return this.childNodes.map((c) => c.textContent).join("");
        },
      };
      return el;
    };

    const root = makeEl("__root__", []);
    const stack = [root];
    const tokenRe = /<\?[\s\S]*?\?>|<!--[\s\S]*?-->|<\/([A-Za-z0-9_.:-]+)\s*>|<([A-Za-z0-9_.:-]+)((?:\s+[A-Za-z0-9_.:-]+="[^"]*")*)\s*(\/?)>|([^<]+)/g;
    let m;
    while ((m = tokenRe.exec(xml)) !== null) {
      if (m[1]) {
        if (stack.length > 1) stack.pop();
      } else if (m[2]) {
        const attrs = [];
        const attrStr = m[3] || "";
        const attrRe = /([A-Za-z0-9_.:-]+)="([^"]*)"/g;
        let am;
        while ((am = attrRe.exec(attrStr)) !== null) {
          const ac = am[1].indexOf(":");
          attrs.push({
            name: am[1],
            localName: ac >= 0 ? am[1].slice(ac + 1) : am[1],
            value: decodeEnt(am[2]),
          });
        }
        const el = makeEl(m[2], attrs);
        stack[stack.length - 1].childNodes.push(el);
        if (!m[4]) stack.push(el);
      } else if (m[5]) {
        const text = decodeEnt(m[5]);
        stack[stack.length - 1].childNodes.push({ nodeType: 3, textContent: text });
      }
    }

    const docEl = root.childNodes.find((c) => c.nodeType === 1) || null;
    return {
      documentElement: docEl,
      getElementsByTagName: (tag) => {
        const found = [];
        const walk = (n) => {
          if (!n || n.nodeType !== 1) return;
          if (n.tagName === tag || n.localName === tag) found.push(n);
          for (const c of n.childNodes) walk(c);
        };
        walk(docEl);
        return found;
      },
    };
  }
}

test("Wave 24b parseZipEntries reads stored and deflate-raw entries and supports filtering", async () => {
  const docxXml = `<?xml version="1.0" encoding="UTF-8"?>
    <w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
      <w:body>
        <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Hello &lt;World&gt;</w:t></w:r></w:p>
        <w:p><w:r><w:rPr><w:b/></w:rPr><w:t>Bold text</w:t></w:r><w:r><w:t> and &lt;script&gt;alert(1)&lt;/script&gt;</w:t></w:r></w:p>
        <w:tbl><w:tr><w:tc><w:p><w:r><w:t>Cell A</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>Cell B</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
      </w:body>
    </w:document>`;
  const zipBuf = buildTestZip([
    { name: "word/document.xml", content: docxXml, method: 8 },
    { name: "docProps/app.xml", content: "<Properties/>", method: 0 },
    { name: "word/media/", content: "", method: 0 },
  ]);

  const allEntries = await parseZipEntries(zipBuf);
  assert.equal(allEntries.size, 2);
  assert.ok(allEntries.has("word/document.xml"));
  assert.ok(allEntries.has("docProps/app.xml"));

  const filtered = await parseZipEntries(zipBuf, { filter: (p) => p === "word/document.xml" });
  assert.equal(filtered.size, 1);

  const decoded = new TextDecoder().decode(filtered.get("word/document.xml"));
  const docModel = parseDocxXml(decoded, MiniXmlDOMParser);
  assert.equal(docModel.blocks.length, 3);
  assert.equal(docModel.blocks[0].type, "heading");
  assert.equal(docModel.blocks[0].level, 1);
  assert.equal(docModel.blocks[0].runs[0].text, "Hello <World>");
  assert.equal(docModel.blocks[1].type, "paragraph");
  assert.equal(docModel.blocks[1].runs[0].bold, true);
  assert.equal(docModel.blocks[1].runs[1].text, " and <script>alert(1)</script>");
  assert.equal(docModel.blocks[2].type, "table");
  assert.equal(docModel.blocks[2].rows[0][0].paragraphs[0].runs[0].text, "Cell A");
  assert.equal(docModel.blocks[2].rows[0][1].paragraphs[0].runs[0].text, "Cell B");

  await assert.rejects(() => parseZipEntries(new Uint8Array([1, 2, 3]).buffer), /ZIP/);
});

test("Wave 24b parseXlsxPackage parses sharedStrings, sheet tabs, inlineStr, and enforces row cap", async () => {
  assert.equal(columnRefToIndex("A"), 0);
  assert.equal(columnRefToIndex("Z"), 25);
  assert.equal(columnRefToIndex("AA"), 26);
  assert.equal(columnRefToIndex("AB12"), 27);
  assert.equal(OFFICE_PREVIEW_MAX_BYTES, 25 * 1024 * 1024);
  assert.equal(OFFICE_XLSX_MAX_ROWS, 2000);

  const workbookXml = `<?xml version="1.0"?>
    <workbook xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
      <sheets>
        <sheet name="Overview" sheetId="1" r:id="rId1"/>
        <sheet name="Extra" sheetId="2" r:id="rId2"/>
      </sheets>
    </workbook>`;
  const relsXml = `<?xml version="1.0"?>
    <Relationships>
      <Relationship Id="rId1" Target="worksheets/sheet1.xml"/>
      <Relationship Id="rId2" Target="/xl/worksheets/sheet2.xml"/>
    </Relationships>`;
  const sharedStringsXml = `<?xml version="1.0"?>
    <sst>
      <si><t>Item</t></si>
      <si><r><t>Total </t></r><r><t>Amount</t></r></si>
      <si><t>Alpha</t></si>
    </sst>`;
  const sheet1Rows = [
    `<row r="1"><c r="A1" t="s"><v>0</v></c><c r="B1" t="s"><v>1</v></c><c r="C1" t="inlineStr"><is><t>Flag</t></is></c></row>`,
    `<row r="2"><c r="A2" t="s"><v>2</v></c><c r="B2"><v>42.5</v></c><c r="C2" t="b"><v>1</v></c></row>`,
    `<row r="3"><c r="A3" t="inlineStr"><is><t>&lt;img src=x onerror=alert(1)&gt;</t></is></c><c r="B3"><v>99</v></c></row>`,
  ].join("");
  const sheet1Xml = `<?xml version="1.0"?><worksheet><sheetData>${sheet1Rows}</sheetData></worksheet>`;
  const sheet2Xml = `<?xml version="1.0"?><worksheet><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>Second</t></is></c></row></sheetData></worksheet>`;

  const zipBuf = buildTestZip([
    { name: "xl/workbook.xml", content: workbookXml, method: 8 },
    { name: "xl/_rels/workbook.xml.rels", content: relsXml, method: 8 },
    { name: "xl/sharedStrings.xml", content: sharedStringsXml, method: 8 },
    { name: "xl/worksheets/sheet1.xml", content: sheet1Xml, method: 8 },
    { name: "xl/worksheets/sheet2.xml", content: sheet2Xml, method: 0 },
  ]);

  const entries = await parseZipEntries(zipBuf);
  const wb = parseXlsxPackage(entries, MiniXmlDOMParser, { maxRows: 2 });
  assert.equal(wb.sheets.length, 2);
  assert.equal(wb.sheets[0].name, "Overview");
  assert.equal(wb.sheets[0].truncated, true);
  assert.equal(wb.sheets[0].totalRows, 3);
  assert.equal(wb.sheets[0].rows.length, 2);
  assert.deepEqual(wb.sheets[0].rows[0].values, ["Item", "Total Amount", "Flag"]);
  assert.deepEqual(wb.sheets[0].rows[1].values, ["Alpha", "42.5", "TRUE"]);
  assert.equal(wb.sheets[1].name, "Extra");
  assert.equal(wb.sheets[1].truncated, false);
  assert.deepEqual(wb.sheets[1].rows[0].values, ["Second"]);
});

test("Wave 24b video codec fallback, buffered %, Office XSS-safe preview, and text copy UI", async () => {
  const css = await readFile(resolve(DIST_DIR, "styles.css"), "utf8");
  const app = await readFile(resolve(DIST_DIR, "app.js"), "utf8");

  // Video codec fallback & buffered-% indicator
  assert.ok(app.includes("VIDEO_CODEC_FALLBACK_EXTS"));
  assert.ok(app.includes("复制直链 (VLC / PotPlayer)"));
  assert.ok(app.includes("previewCodecHint"));
  assert.ok(app.includes("video.videoTracks.length === 0"));
  assert.ok(app.includes("video.videoWidth > 0 && video.videoHeight > 0"));
  assert.ok(app.includes("已缓冲 ${ahead.toFixed(1)}s (${bufferedPct}%)"));
  assert.ok(css.includes(".preview-codec-hint"));

  // Office preview wiring & XSS safety (no innerHTML in DOCX/XLSX renderers)
  assert.ok(app.includes("renderDocxPreview"));
  assert.ok(app.includes("renderXlsxPreview"));
  assert.ok(app.includes("OFFICE_PREVIEW_MAX_BYTES"));
  assert.ok(app.includes("OFFICE_XLSX_MAX_ROWS"));
  assert.ok(app.includes("DecompressionStream"));
  assert.ok(css.includes(".preview-docx-paper"));
  assert.ok(css.includes(".preview-xlsx-table"));
  assert.ok(css.includes(".preview-xlsx-tab"));
  assert.ok(css.includes(".file-type-chip.is-docx"));
  assert.ok(css.includes(".file-type-chip.is-xlsx"));

  const docxFnBody = app.slice(app.indexOf("function appendDocxRuns"), app.indexOf("function renderTextPreview"));
  assert.equal(docxFnBody.includes("innerHTML"), false, "DOCX/XLSX renderers must never assign innerHTML");

  // Text preview selection & copy button
  assert.ok(app.includes("复制文本"));
  assert.match(css, /\.preview-text-pre\s*\{[\s\S]*?user-select:\s*text;/);

  // Audio preview enhanced controls & codec fallback
  assert.ok(app.includes("renderAudioPreview(body, entry, inlineUrl, ctx)"));
  assert.ok(app.includes("previewAudioBufferBadge"));
  assert.ok(app.includes("previewAudioBufferBar"));
  assert.ok(app.includes("previewAudioCodecHint"));
  assert.ok(app.includes("复制音频直链"));
  assert.ok(css.includes(".preview-audio-hud"));
  assert.ok(css.includes(".preview-audio-codec-hint"));
});

// ---- Wave 25 tests: mpegts.js MSE, 4K compat=1, file sort/filter/search, per-host home/shortcuts, HIG accordions ----

test("Wave 25 sortFileEntries sorts by name/modified/size/type in asc/desc while keeping folders grouped first", () => {
  const entries = [
    { name: "z_movie.mp4", is_dir: false, size: 500, modified_unix: 100 },
    { name: "FolderB", is_dir: true, size: 0, modified_unix: 200 },
    { name: "a_note.txt", is_dir: false, size: 2000, modified_unix: 300 },
    { name: "FolderA", is_dir: true, size: 0, modified_unix: 50 },
    { name: "b_clip.mkv", is_dir: false, size: 100, modified_unix: 250 },
  ];

  const byNameAsc = sortFileEntries(entries, "name", "asc");
  assert.deepEqual(
    byNameAsc.map((e) => e.name),
    ["FolderA", "FolderB", "a_note.txt", "b_clip.mkv", "z_movie.mp4"],
  );
  // Original array is never mutated
  assert.equal(entries[0].name, "z_movie.mp4");

  const byNameDesc = sortFileEntries(entries, "name", "desc");
  assert.deepEqual(
    byNameDesc.map((e) => e.name),
    ["FolderB", "FolderA", "z_movie.mp4", "b_clip.mkv", "a_note.txt"],
  );

  const bySizeDesc = sortFileEntries(entries, "size", "desc");
  assert.deepEqual(
    bySizeDesc.map((e) => e.name),
    ["FolderB", "FolderA", "a_note.txt", "z_movie.mp4", "b_clip.mkv"],
  );

  const byModDesc = sortFileEntries(entries, "modified", "desc");
  assert.deepEqual(
    byModDesc.map((e) => e.name),
    ["FolderB", "FolderA", "a_note.txt", "b_clip.mkv", "z_movie.mp4"],
  );

  const byTypeAsc = sortFileEntries(entries, "type", "asc");
  assert.deepEqual(
    byTypeAsc.map((e) => e.name),
    ["FolderA", "FolderB", "b_clip.mkv", "z_movie.mp4", "a_note.txt"],
  );
});

test("Wave 25 filterFileEntries filters by kind (all/dir/video/audio/image/doc/other) and search query", () => {
  const entries = [
    { name: "Movies", is_dir: true },
    { name: "4K_Demo.mp4", is_dir: false },
    { name: "stream.ts", is_dir: false },
    { name: "song.flac", is_dir: false },
    { name: "cover.png", is_dir: false },
    { name: "Spec.docx", is_dir: false },
    { name: "notes.md", is_dir: false },
    { name: "archive.zip", is_dir: false },
  ];

  assert.equal(classifyFileFilterKind(entries[0]), "dir");
  assert.equal(classifyFileFilterKind(entries[1]), "video");
  assert.equal(classifyFileFilterKind(entries[3]), "audio");
  assert.equal(classifyFileFilterKind(entries[4]), "image");
  assert.equal(classifyFileFilterKind(entries[5]), "doc");
  assert.equal(classifyFileFilterKind(entries[7]), "other");

  assert.equal(filterFileEntries(entries, "all", "").length, 8);
  assert.deepEqual(filterFileEntries(entries, "dir").map((e) => e.name), ["Movies"]);
  assert.deepEqual(filterFileEntries(entries, "video").map((e) => e.name), ["4K_Demo.mp4", "stream.ts"]);
  assert.deepEqual(filterFileEntries(entries, "audio").map((e) => e.name), ["song.flac"]);
  assert.deepEqual(filterFileEntries(entries, "image").map((e) => e.name), ["cover.png"]);
  assert.deepEqual(filterFileEntries(entries, "doc").map((e) => e.name), ["Spec.docx", "notes.md"]);
  assert.deepEqual(filterFileEntries(entries, "other").map((e) => e.name), ["archive.zip"]);

  assert.deepEqual(filterFileEntries(entries, "all", "4k").map((e) => e.name), ["4K_Demo.mp4"]);
  assert.deepEqual(filterFileEntries(entries, "video", "TS").map((e) => e.name), ["stream.ts"]);
  assert.deepEqual(filterFileEntries(entries, "audio", "4k").map((e) => e.name), []);
});

test("Wave 25 per-host defaultHomeDir and customShortcuts persist cleanly in localStorage", () => {
  const store = new Map();
  const origStorage = globalThis.localStorage;
  globalThis.localStorage = {
    getItem: (k) => (store.has(k) ? store.get(k) : null),
    setItem: (k, v) => store.set(k, String(v)),
    removeItem: (k) => store.delete(k),
  };

  try {
    assert.equal(HOST_HOME_DIRS_STORAGE_KEY, "p2p_host_home_dirs");
    assert.equal(HOST_CUSTOM_SHORTCUTS_STORAGE_KEY, "p2p_host_custom_shortcuts");

    assert.equal(getHostHomeDir("win-01"), "");
    setHostHomeDir("win-01", "D:\\Media");
    setHostHomeDir("nas-01", "/srv/videos");
    assert.equal(getHostHomeDir("win-01"), "D:\\Media");
    assert.equal(getHostHomeDir("nas-01"), "/srv/videos");
    assert.deepEqual(loadHostHomeDirs(), { "win-01": "D:\\Media", "nas-01": "/srv/videos" });

    // Resetting clears only that host
    setHostHomeDir("win-01", "");
    assert.equal(getHostHomeDir("win-01"), "");
    assert.equal(getHostHomeDir("nas-01"), "/srv/videos");

    // Custom shortcuts per host with dedupe and remove
    addHostCustomShortcut("win-01", "D:\\Games");
    addHostCustomShortcut("win-01", "D:\\Games");
    addHostCustomShortcut("win-01", "E:\\Projects", "项目");
    const list = getHostCustomShortcuts("win-01");
    assert.equal(list.length, 2);
    assert.equal(list[0].label, "Games");
    assert.equal(list[1].label, "项目");
    assert.equal(loadHostCustomShortcuts()["win-01"].length, 2);

    removeHostCustomShortcut("win-01", "D:\\Games");
    assert.deepEqual(getHostCustomShortcuts("win-01").map((s) => s.path), ["E:\\Projects"]);
  } finally {
    globalThis.localStorage = origStorage;
  }
});

test("Wave 25 mpegts.js vendor bundle, .ts MSE wiring, and 4K HEVC compat=1 fallback", async () => {
  const html = await readFile(resolve(DIST_DIR, "index.html"), "utf8");
  const app = await readFile(resolve(DIST_DIR, "app.js"), "utf8");
  const vendor = await readFile(resolve(DIST_DIR, "vendor/mpegts.min.js"), "utf8");

  assert.ok(vendor.length > 50_000, "Vendored mpegts.min.js must exist and be non-empty");
  assert.ok(
    html.includes('<script src="./vendor/mpegts.min.js" defer></script>'),
    "index.html must reference vendored mpegts.min.js with defer",
  );
  assert.equal(html.includes("cdn.jsdelivr.net"), false, "No runtime CDN links allowed");
  assert.equal(html.includes("unpkg.com"), false, "No runtime CDN links allowed");

  // mpegts.js .ts/.m2ts/.mts MSE playback and clean teardown
  assert.ok(app.includes('const MPEGTS_EXTS = new Set(["ts", "m2ts", "mts"]);'));
  assert.ok(app.includes("window.mpegts.isSupported()"));
  assert.ok(app.includes("window.mpegts.createPlayer"));
  assert.ok(app.includes('type: "mpegts"'));
  assert.ok(app.includes("stashInitialSize: 64 * 1024"));
  assert.ok(app.includes("tsPlayer.unload()"));
  assert.ok(app.includes("tsPlayer.detachMediaElement()"));
  assert.ok(app.includes("tsPlayer.destroy()"));

  // 4K MP4 / HEVC audio-only videoWidth === 0 detection + compat=1 fallback
  assert.ok(app.includes("video.videoWidth === 0"));
  assert.ok(app.includes('video.addEventListener("loadeddata", onLoadedData)'));
  assert.ok(app.includes("scheduleTrackCheck(1500)"));
  assert.ok(app.includes("开启兼容转码播放 (修复无画面)"));
  assert.ok(app.includes("&compat=1"));
  assert.ok(app.includes("destroyMpegtsPlayer();"));
  assert.ok(app.includes("复制直链 (VLC / PotPlayer)"));
  assert.ok(app.includes("下载文件"));
});

test("Wave 25 Apple/Google HIG visual system, Finder toolbar, per-host home UI, and collapsible settings", async () => {
  const html = await readFile(resolve(DIST_DIR, "index.html"), "utf8");
  const css = await readFile(resolve(DIST_DIR, "styles.css"), "utf8");
  const app = await readFile(resolve(DIST_DIR, "app.js"), "utf8");

  // Collapsible settings accordions
  assert.ok(html.includes('<details class="settings-accordion" id="accTransportAdvanced">'));
  assert.ok(html.includes('<details class="settings-accordion" id="accFileProxySettings">'));
  assert.ok(html.includes('<details class="settings-accordion" id="accInstallDetails"'));
  assert.ok(html.includes('id="accTransportSummary"'));
  assert.ok(html.includes('id="accFileProxySummary"'));

  // Finder / Drive single-row toolbar & per-host home / shortcuts UI
  assert.ok(html.includes('id="fileToolbar"'));
  assert.ok(html.includes('id="fileFilterPills"'));
  assert.ok(html.includes('id="fileSortSelect"'));
  assert.ok(html.includes('id="btnFileSortDir"'));
  assert.ok(html.includes('id="fileSearchInput"'));
  assert.ok(html.includes('id="btnSetHomeDir"'));
  assert.ok(html.includes('id="btnResetHomeDir"'));
  assert.ok(html.includes('id="btnToggleBookmarkDir"'));
  assert.ok(app.includes("★ 当前主目录"));
  assert.ok(app.includes("getHostHomeDir(deviceId)"));
  assert.ok(app.includes("data-remove-custom-shortcut"));

  // Apple / Google HIG visual tokens
  assert.ok(css.includes("backdrop-filter: blur(18px);"));
  assert.ok(css.includes("rgba(255, 255, 255, 0.82)"));
  assert.ok(css.includes('"SF Pro Text"'));
  assert.ok(css.includes(".settings-accordion"));
  assert.ok(css.includes(".file-toolbar"));
  assert.ok(css.includes(".shortcut-chip-wrap"));
});

test("Wave 27 normalizePortAddrInput, 0.5x/3x playback rates, compat=remux .ts preference, and auto-compat fallback", async () => {
  // Bare port normalization and full IPv4/IPv6 passthrough
  assert.equal(normalizePortAddrInput("8080"), "127.0.0.1:8080");
  assert.equal(normalizePortAddrInput(" 443 "), "127.0.0.1:443");
  assert.equal(normalizePortAddrInput("192.168.1.5:3389"), "192.168.1.5:3389");
  assert.equal(normalizePortAddrInput("[::1]:8080"), "[::1]:8080");
  assert.equal(normalizePortAddrInput("0"), "0");
  assert.equal(normalizePortAddrInput("70000"), "70000");
  assert.equal(normalizePortAddrInput("localhost:8080"), "localhost:8080");
  assert.equal(validateMappingAddr(normalizePortAddrInput("8080")), true);
  assert.equal(validateMappingAddr(normalizePortAddrInput("0")), false);

  // .ts/.m2ts/.mts prefers compat=remux when direct + local ffmpeg available
  assert.equal(
    chooseVideoPlaybackStrategy({ ext: "ts", channel: "direct", localFfmpegAvailable: true, mpegtsSupported: true }),
    "compat_remux",
  );
  assert.equal(
    chooseVideoPlaybackStrategy({ ext: "m2ts", channel: "direct", localFfmpegAvailable: true, mpegtsSupported: false }),
    "compat_remux",
  );
  assert.equal(
    chooseVideoPlaybackStrategy({ ext: "ts", channel: "direct", localFfmpegAvailable: false, mpegtsSupported: true }),
    "mpegts",
  );
  assert.equal(
    chooseVideoPlaybackStrategy({ ext: "ts", channel: "proxy", localFfmpegAvailable: true, mpegtsSupported: true }),
    "mpegts",
  );
  assert.equal(
    chooseVideoPlaybackStrategy({ ext: "mp4", channel: "direct", localFfmpegAvailable: true, mpegtsSupported: true }),
    "native",
  );
  assert.equal(
    chooseVideoPlaybackStrategy({ ext: "rmvb", channel: "direct", localFfmpegAvailable: true, mpegtsSupported: true }),
    "compat_transcode",
  );
  assert.equal(
    chooseVideoPlaybackStrategy({ ext: "avi", channel: "direct", localFfmpegAvailable: true, mpegtsSupported: false }),
    "compat_transcode",
  );

  // Auto-compat fallback only fires on direct channel with local ffmpeg when not already in compatMode
  assert.equal(shouldAutoSwitchToCompat({ channel: "direct", localFfmpegAvailable: true, compatMode: false }), true);
  assert.equal(shouldAutoSwitchToCompat({ channel: "direct", localFfmpegAvailable: false, compatMode: false }), false);
  assert.equal(shouldAutoSwitchToCompat({ channel: "proxy", localFfmpegAvailable: true, compatMode: false }), false);
  assert.equal(shouldAutoSwitchToCompat({ channel: "direct", localFfmpegAvailable: true, compatMode: true }), false);

  const app = await readFile(resolve(DIST_DIR, "app.js"), "utf8");
  const html = await readFile(resolve(DIST_DIR, "index.html"), "utf8");

  // 0.5x and 3x playback rates
  assert.ok(app.includes("const VIDEO_PLAYBACK_RATES = [0.5, 0.75, 1, 1.25, 1.5, 2, 3];"));
  // compat=remux & auto-compat pill copy & tuned mpegts.js options
  assert.ok(app.includes("&compat=remux"));
  assert.ok(app.includes("已自动启用本机兼容解码（4K/HEVC → H.264）"));
  assert.ok(app.includes("autoCleanupSourceBuffer: true"));
  assert.ok(app.includes("fixAudioTimestampGap: true"));
  // Live TUN status bar & edit rule button + immediate save
  assert.ok(html.includes('id="networkTunStatusBar"'));
  assert.ok(app.includes("data-rule-edit="));
  assert.ok(app.includes("await saveNetworkConfig();"));
});

test("reconcileMemberVirtualIps remaps out-of-subnet IPs preserving host suffixes and member fields", () => {
  const members = [
    { device_id: "dev-1", name: "Host A", virtual_ip: "10.3.2.1", shared_routes: ["192.168.1.0/24"], role_hint: "host" },
    { device_id: "dev-2", name: "Host B", virtual_ip: "10.3.2.2", shared_routes: [], role_hint: "guest" },
    { device_id: "dev-4", name: "Host D", virtual_ip: "10.3.2.4", shared_routes: ["10.9.0.0/24"], role_hint: null },
  ];

  const remapped = reconcileMemberVirtualIps("10.3.1.0/24", members);
  assert.deepEqual(
    remapped.map((m) => m.virtual_ip),
    ["10.3.1.1", "10.3.1.2", "10.3.1.4"],
  );
  assert.equal(remapped[0].device_id, "dev-1");
  assert.equal(remapped[0].name, "Host A");
  assert.deepEqual(remapped[0].shared_routes, ["192.168.1.0/24"]);
  assert.equal(remapped[0].role_hint, "host");
  // Original array objects are not mutated
  assert.equal(members[0].virtual_ip, "10.3.2.1");
});

test("reconcileMemberVirtualIps keeps already-in-subnet IPs unchanged", () => {
  const members = [
    { device_id: "a", name: "A", virtual_ip: "10.3.1.5" },
    { device_id: "b", name: "B", virtual_ip: "10.3.1.12" },
    { device_id: "c", name: "C", virtual_ip: "10.3.2.20" },
  ];

  const result = reconcileMemberVirtualIps("10.3.1.0/24", members);
  assert.deepEqual(
    result.map((m) => m.virtual_ip),
    ["10.3.1.5", "10.3.1.12", "10.3.1.20"],
  );
});

test("reconcileMemberVirtualIps resolves duplicate and colliding host suffixes to next unused host IP", () => {
  const members = [
    { device_id: "a", name: "A", virtual_ip: "10.3.2.1" },
    { device_id: "b", name: "B", virtual_ip: "10.3.9.1" },
    { device_id: "c", name: "C", virtual_ip: "10.3.1.2" },
    { device_id: "d", name: "D", virtual_ip: "10.3.1.2" },
    { device_id: "e", name: "E", virtual_ip: "" },
  ];

  // Pass 1 keeps c (10.3.1.2).
  // Pass 2: a -> 10.3.1.1 (suffix .1); b -> suffix .1 taken -> lowest unused 10.3.1.3;
  // d -> suffix .2 taken -> lowest unused 10.3.1.4; e -> lowest unused 10.3.1.5.
  const result = reconcileMemberVirtualIps("10.3.1.0/24", members);
  assert.deepEqual(
    result.map((m) => m.virtual_ip),
    ["10.3.1.1", "10.3.1.3", "10.3.1.2", "10.3.1.4", "10.3.1.5"],
  );
});

test("reconcileMemberVirtualIps leaves members untouched when virtualCidr is incomplete or invalid", () => {
  const members = [
    { device_id: "a", name: "A", virtual_ip: "10.3.2.1" },
    { device_id: "b", name: "B", virtual_ip: "10.3.2.2" },
  ];

  for (const badCidr of ["10.3.", "", "10.3.1.0", "10.3.1.0/0", "10.3.1.0/31", "10.3.1.0/32", "not-a-cidr"]) {
    const out = reconcileMemberVirtualIps(badCidr, members);
    assert.deepEqual(out, members, `Expected untouched members for invalid CIDR "${badCidr}"`);
    assert.notEqual(out[0], members[0]);
  }
  assert.deepEqual(reconcileMemberVirtualIps("10.3.1.0/24", null), []);
});

test("Wave 29: OTA helpers compareSemver, normalizePlatformKey, evaluateDeviceUpdate, formatUpdateStage", () => {
  assert.equal(compareSemver("0.2.20", "0.2.19"), 1);
  assert.equal(compareSemver("v0.2.20", "0.2.20"), 0);
  assert.equal(compareSemver("0.2.19", "0.2.20"), -1);

  assert.equal(normalizePlatformKey("windows", "amd64"), "windows-x86_64");
  assert.equal(normalizePlatformKey("linux", "arm"), "linux-armv7");
  assert.equal(normalizePlatformKey("linux", "arm64"), "linux-aarch64");
  assert.equal(normalizePlatformKey("android", "aarch64"), "android-apk");

  const manifest = {
    schema_version: 1,
    targets: {
      "windows-x86_64": {
        version: "0.2.20",
        artifacts: {
          agent: { filename: "p2p-agent-windows-x86_64.exe", sha256: "a".repeat(64), size_bytes: 100, url: "/api/v1/releases/download/windows-x86_64/agent" },
        },
      },
      "android-apk": {
        version: "0.2.20",
        artifacts: {
          "arm64-v8a": { filename: "p2p-remote-android-arm64-v8a.apk", sha256: "b".repeat(64), size_bytes: 200, url: "/api/v1/releases/download/android-apk/arm64-v8a" },
        },
      },
    },
  };

  const winEval = evaluateDeviceUpdate(
    { device_id: "win-1", os: "windows", arch: "x86_64", version: "0.2.19", online: true, capabilities: { ota_update: true } },
    manifest,
  );
  assert.equal(winEval.hasUpdate, true);
  assert.equal(winEval.canAutoUpdate, true);
  assert.equal(winEval.targetKey, "windows-x86_64");

  const winSame = evaluateDeviceUpdate(
    { device_id: "win-1", os: "windows", arch: "x86_64", version: "0.2.20", online: true, capabilities: { ota_update: true } },
    manifest,
  );
  assert.equal(winSame.hasUpdate, false);

  const andEval = evaluateDeviceUpdate(
    { device_id: "and-1", os: "android", arch: "aarch64", version: "0.2.19", online: true },
    manifest,
  );
  assert.equal(andEval.isAndroid, true);
  assert.equal(andEval.canAutoUpdate, false);
  assert.equal(andEval.hasUpdate, true);

  const stage = formatUpdateStage({ stage: "downloading", progress_pct: 64, target_version: "0.2.20" });
  assert.equal(stage.active, true);
  assert.equal(stage.pct, 64);
  assert.ok(stage.label.includes("64%"));
});

test("Wave 29: non-punched browser controller fallback for sendPowerAction and saveNetwork POST alias", async () => {
  const calls = [];
  const origFetch = globalThis.fetch;
  globalThis.fetch = async (url, init) => {
    calls.push({ url: String(url), method: init?.method || "GET" });
    if (String(url).includes("/local-api/power")) {
      throw new TypeError("Failed to fetch");
    }
    if (String(url).endsWith("/api/v1/network") && init?.method === "PUT") {
      return new Response(JSON.stringify({ error: "method not allowed" }), {
        status: 405,
        headers: { "content-type": "application/json" },
      });
    }
    return new Response(JSON.stringify({ ok: true, mode: "port_forward", pushed_to: 2 }), {
      status: 200,
      headers: { "content-type": "application/json" },
    });
  };
  try {
    const api = new ConsoleApi({ baseUrl: "https://ctrl.example.test" });
    api.token = "test-tok";

    const powerRes = await api.sendPowerAction("win-1", "reboot", 5, "REBOOT");
    assert.equal(powerRes.ok, true);
    assert.equal(calls[0].url, "http://127.0.0.1:18800/local-api/power");
    assert.equal(calls[1].url, "https://ctrl.example.test/api/v1/devices/win-1/power");

    const netRes = await api.saveNetwork({ mode: "port_forward", virtual_cidr: "10.3.1.0/24", members: [], port_mappings: [] });
    assert.equal(netRes.pushed_to, 2);
    assert.equal(calls[2].method, "PUT");
    assert.equal(calls[3].method, "POST");
  } finally {
    globalThis.fetch = origFetch;
  }
});

test("Wave 29: HTML and app.js include OTA update triggers and live SSE progress handler", async () => {
  const html = await readFile(resolve(DIST_DIR, "index.html"), "utf8");
  const app = await readFile(resolve(DIST_DIR, "app.js"), "utf8");
  assert.ok(html.includes('id="btnUpdateHost"'));
  assert.ok(html.includes('id="btnUpdateAllOnline"'));
  assert.ok(html.includes('id="hostUpdateBanner"'));
  assert.ok(html.includes('id="btnRefreshManifest"'));
  assert.ok(app.includes('parsed?.kind === "update_progress"'));
  assert.ok(app.includes("preferController: state.localAgentReachable === false"));
});

test("Wave 33 Batch 1 TDD: bulk OTA response fields, promptModal retry recovery, and sandboxed PDF iframe", async () => {
  const app = await readFile(resolve(DIST_DIR, "app.js"), "utf8");

  // 1) triggerUpdateAllOnlineDevices must read backend's `queued` / `queued_count`
  const bulkBlockMatch = app.match(/async function triggerUpdateAllOnlineDevices[\s\S]*?\n\}/);
  assert.ok(bulkBlockMatch, "triggerUpdateAllOnlineDevices must exist");
  assert.ok(
    bulkBlockMatch[0].includes("res?.queued") && bulkBlockMatch[0].includes("res?.queued_count"),
    "triggerUpdateAllOnlineDevices must read res?.queued and res?.queued_count from controller 202 response",
  );

  // 2) promptForm must track promptSeq and classList.contains("open") when restoring promptCallback
  const promptBlockMatch = app.match(/\$\("promptForm"\)\.addEventListener\("submit"[\s\S]*?\n  \}\);/);
  assert.ok(promptBlockMatch, "promptForm submit handler must exist");
  assert.ok(
    promptBlockMatch[0].includes("state.promptSeq") &&
      promptBlockMatch[0].includes('classList.contains("open")') &&
      promptBlockMatch[0].includes("state.promptCallback = cb"),
    "promptForm must guard modal close and callback restoration with promptSeq and .open class",
  );

  // 3) renderPdfPreview iframe must NOT break Chromium PDF viewer with opaque sandbox
  const pdfBlockMatch = app.match(/function renderPdfPreview\([\s\S]*?\n\}/);
  assert.ok(pdfBlockMatch, "renderPdfPreview must exist");
  assert.ok(
    !pdfBlockMatch[0].includes("sandbox="),
    "renderPdfPreview iframe must not use sandbox= (backend enforces nosniff and sandboxes SVG/HTML)",
  );
});

test("Wave 33 Batch 2 TDD: saveNetwork does not double-submit POST on network error, tokenForm disconnects SSE first, and styles.css removes duplicate block", async () => {
  const calls = [];
  const origFetch = globalThis.fetch;
  globalThis.fetch = async (url, init) => {
    calls.push({ url: String(url), method: init?.method || "GET", hasSignal: Boolean(init?.signal) });
    throw new TypeError("Failed to fetch");
  };
  try {
    const api = new ConsoleApi({ baseUrl: "https://ctrl.example.test" });
    api.token = "test-tok";
    await assert.rejects(
      () => api.saveNetwork({ mode: "tun_mesh", virtual_cidr: "10.3.1.0/24", members: [], port_mappings: [] }),
      TypeError,
    );
    assert.equal(calls.length, 1, "saveNetwork must NOT retry mutating PUT with POST on network error");
    assert.equal(calls[0].method, "PUT");
    assert.equal(calls[0].hasSignal, true, "ConsoleApi.request must attach a default timeout AbortSignal");
  } finally {
    globalThis.fetch = origFetch;
  }

  const app = await readFile(resolve(DIST_DIR, "app.js"), "utf8");
  const tokenBlock = app.match(/\$\("tokenForm"\)\.addEventListener\("submit"[\s\S]*?\n  \}\);/);
  assert.ok(tokenBlock, "tokenForm submit handler must exist");
  const idxDisconnect = tokenBlock[0].indexOf("disconnectEventStream()");
  const idxRefresh = tokenBlock[0].indexOf("await refreshAll()");
  assert.ok(
    idxDisconnect >= 0 && idxDisconnect < idxRefresh,
    "tokenForm must call disconnectEventStream() before await refreshAll()",
  );

  const css = await readFile(resolve(DIST_DIR, "styles.css"), "utf8");
  const natPillMatches = css.match(/\.nat-pill\s*\{/g) || [];
  assert.equal(natPillMatches.length, 1, "styles.css must not duplicate .nat-pill block inside @media");
});

test("UI/UX v2 Beta: dual-mode theme tokens, Home de-clutter, honest streaming guide, silent files fallback, and clean copy", async () => {
  const html = await readFile(resolve(DIST_DIR, "index.html"), "utf8");
  const css = await readFile(resolve(DIST_DIR, "styles.css"), "utf8");
  const app = await readFile(resolve(DIST_DIR, "app.js"), "utf8");

  // 1) Dual-mode Light + Dark tokens & switcher
  assert.ok(html.includes('<meta name="color-scheme" content="light dark"'));
  assert.ok(html.includes('id="themeSwitcher"'));
  assert.ok(css.includes(':root[data-theme="dark"]'));
  assert.ok(css.includes("@media (prefers-color-scheme: dark)"));
  assert.ok(css.includes("theme-switching"));
  assert.ok(app.includes("p2p_theme_mode"));

  // 2) Home de-clutter: diagnostics drawer & power menu inside more dropdown
  assert.ok(html.includes('id="homeDiagDrawer"'));
  assert.ok(html.includes('id="btnToolMore"'));
  const moreMenuIdx = html.indexOf('id="toolMoreMenu"');
  const rebootIdx = html.indexOf('id="toolReboot"');
  const shutdownIdx = html.indexOf('id="toolShutdown"');
  assert.ok(moreMenuIdx > 0 && rebootIdx > moreMenuIdx && shutdownIdx > moreMenuIdx);

  // 3) Honest streaming CTA & guided modal
  assert.ok(app.includes("串流到此电脑"));
  assert.ok(!app.includes('"启动 Moonlight"'));
  assert.ok(html.includes('id="streamGuideModal"'));
  assert.ok(html.includes('id="streamCopyFeedback"'));

  // 4) Silent fallback drawer on #files
  const connDrawerIdx = html.indexOf('id="fileConnSettingsDrawer"');
  const channelTabsIdx = html.indexOf('id="fileChannelTabs"');
  const localAgentIdx = html.indexOf('id="localAgentControl"');
  assert.ok(connDrawerIdx > 0 && channelTabsIdx > connDrawerIdx && localAgentIdx > connDrawerIdx);

  // 5) De-jargonized copy
  assert.ok(!html.includes("allow_relay = false"));
  assert.ok(!app.includes("allow_file_proxy = ${"));
  assert.ok(!html.includes("GET /api/v1/releases"));
  assert.ok(!html.includes("latest.json"));
  assert.ok(!html.includes("VPS"));
});

test("TDD v0.2.29: Web video startup avoids premature compat double-fetch and minimizes mpegts stash", async () => {
  const app = await readFile(resolve(DIST_DIR, "app.js"), "utf8");
  const start = app.indexOf("const onLoadedData = () => {");
  assert.ok(start > 0, "onLoadedData handler must exist");
  const end = app.indexOf("const onCanPlay = () => {", start);
  const block = app.slice(start, end);
  assert.equal(
    block.includes("checkVideoTrackPresence();"),
    false,
    "onLoadedData must not synchronously call checkVideoTrackPresence() (causes false-positive compat=1 double-fetch before frame 0 renders)",
  );
  assert.ok(
    block.includes("scheduleTrackCheck("),
    "onLoadedData should defer track check via scheduleTrackCheck() grace window",
  );
  assert.ok(
    app.includes("stashInitialSize: 64 * 1024"),
    "mpegts.js stashInitialSize should be 64 KiB for faster first-frame append",
  );
});

test("createBoundedMemoryCache enforces LRU eviction, byte budget, TTL expiration, delete, and clear", () => {
  let clock = 1000;
  const cache = createBoundedMemoryCache({
    maxEntries: 3,
    maxBytes: 100,
    ttlMs: 500,
    now: () => clock,
  });

  // Entry-count LRU eviction (get promotes MRU)
  assert.equal(cache.set("a", "val-a", 20), true);
  assert.equal(cache.set("b", "val-b", 20), true);
  assert.equal(cache.set("c", "val-c", 20), true);
  assert.equal(cache.get("a"), "val-a"); // promotes "a", so "b" is now LRU
  assert.equal(cache.set("d", "val-d", 20), true);
  assert.equal(cache.get("b"), undefined);
  assert.equal(cache.get("a"), "val-a");
  assert.equal(cache.get("c"), "val-c");
  assert.equal(cache.get("d"), "val-d");
  assert.equal(cache.stats().entries, 3);
  assert.equal(cache.stats().bytes, 60);

  // Byte-budget eviction
  assert.equal(cache.set("big", "val-big", 70), true);
  assert.equal(cache.stats().bytes <= 100, true);
  assert.equal(cache.get("big"), "val-big");
  assert.equal(cache.get("a"), undefined); // evicted for byte budget

  // Oversized entry exceeding maxBytes is rejected without corrupting accounting
  const before = cache.stats();
  assert.equal(cache.set("huge", "too-big", 200), false);
  assert.deepEqual(cache.stats(), before);

  // Replacing an existing key updates byte total cleanly
  assert.equal(cache.set("big", "val-big-2", 50), true);
  assert.equal(cache.get("big"), "val-big-2");

  // Delete decrements entry and byte counts
  assert.equal(cache.delete("big"), true);
  assert.equal(cache.delete("big"), false);
  assert.equal(cache.get("big"), undefined);

  // TTL expiration
  assert.equal(cache.set("ephemeral", "temp", 15), true);
  clock += 499;
  assert.equal(cache.get("ephemeral"), "temp");
  clock += 1;
  assert.equal(cache.get("ephemeral"), undefined);
  assert.equal(cache.stats().entries, 0);
  assert.equal(cache.stats().bytes, 0);

  // Clear resets everything
  cache.set("x", 1, 10);
  cache.set("y", 2, 10);
  cache.clear();
  assert.equal(cache.stats().entries, 0);
  assert.equal(cache.stats().bytes, 0);
});

test("parseZipEntries stops promptly with AbortError when AbortSignal is aborted", async () => {
  const controller = new AbortController();
  controller.abort();
  const buf = new Uint8Array(64).buffer;
  await assert.rejects(
    () => parseZipEntries(buf, { signal: controller.signal }),
    (err) => err?.name === "AbortError",
  );
});

test("ConsoleApi fsThumbUrl and proxyFsThumbUrl construct exact direct and proxy thumbnail URLs", () => {
  const api = new ConsoleApi({ baseUrl: "https://ctrl.example.com/" });
  api.localAgentOrigin = "http://127.0.0.1:18800";
  api.setToken("tok+thumb=1");

  const directUrl = api.fsThumbUrl("win-host-01", "D:\\Photos\\cat pic.jpg", {
    maxDim: 160,
    version: "102400-1700000000",
  });
  assert.ok(directUrl.startsWith("http://127.0.0.1:18800/local-api/fs/thumb?"));
  const parsedDirect = new URL(directUrl);
  assert.equal(parsedDirect.searchParams.get("peer"), "win-host-01");
  assert.equal(parsedDirect.searchParams.get("path"), "D:\\Photos\\cat pic.jpg");
  assert.equal(parsedDirect.searchParams.get("w"), "160");
  assert.equal(parsedDirect.searchParams.get("v"), "102400-1700000000");
  assert.equal(parsedDirect.searchParams.get("token"), "tok+thumb=1");

  const proxyUrl = api.proxyFsThumbUrl("linux-01", "/srv/media/clip.mp4", {
    maxDim: 120,
    version: "2048-1700000099",
  });
  assert.ok(proxyUrl.startsWith("https://ctrl.example.com/api/v1/proxy-fs/thumb?"));
  const parsedProxy = new URL(proxyUrl);
  assert.equal(parsedProxy.searchParams.get("device"), "linux-01");
  assert.equal(parsedProxy.searchParams.get("path"), "/srv/media/clip.mp4");
  assert.equal(parsedProxy.searchParams.get("w"), "120");
  assert.equal(parsedProxy.searchParams.get("v"), "2048-1700000099");
  assert.equal(parsedProxy.searchParams.get("token"), "tok+thumb=1");

  // Default maxDim = 160 and omits empty version param
  const minimalUrl = api.fsThumbUrl("peer-2", "/a.png");
  const parsedMinimal = new URL(minimalUrl);
  assert.equal(parsedMinimal.searchParams.get("w"), "160");
  assert.equal(parsedMinimal.searchParams.has("v"), false);
});

test("Preview RAM cache, clean iframe/img teardown, lazy thumbnails, and strict Web safety invariants", async () => {
  const app = await readFile(resolve(DIST_DIR, "app.js"), "utf8");
  const css = await readFile(resolve(DIST_DIR, "styles.css"), "utf8");

  // Strict invariants preserved
  assert.equal(app.includes("URL.createObjectURL"), false, "app.js must never use URL.createObjectURL");
  const pdfBlockMatch = app.match(/function renderPdfPreview\([\s\S]*?\n\}/);
  assert.ok(pdfBlockMatch && !pdfBlockMatch[0].includes("sandbox="), "PDF iframe must not set sandbox=");

  // teardownPreviewMedia clears iframe.src and img.src before clearing DOM
  const teardownMatch = app.match(/function teardownPreviewMedia\(\)[\s\S]*?\n\}/);
  assert.ok(teardownMatch, "teardownPreviewMedia must exist");
  assert.ok(teardownMatch[0].includes('frame.src = "about:blank"'), "teardownPreviewMedia must reset iframe.src to about:blank");
  assert.ok(teardownMatch[0].includes('img.src = ""'), "teardownPreviewMedia must reset img.src to empty string");

  // RAM document preview cache & lifecycle cleanup
  assert.ok(app.includes("docPreviewMemCache = createBoundedMemoryCache"));
  assert.ok(app.includes("thumbMemCache = createBoundedMemoryCache"));
  assert.ok(app.includes("signal: ctx.abortController?.signal"));
  assert.ok(app.includes('window.addEventListener("pagehide"'));
  assert.ok(app.includes('window.addEventListener("beforeunload"'));

  // Lazy thumbnail engine & styling
  assert.ok(app.includes("buildFsThumbUrl"));
  assert.ok(app.includes("new IntersectionObserver"));
  assert.ok(app.includes("pauseThumbLoads"));
  assert.ok(app.includes("resumeThumbLoads"));
  assert.ok(css.includes(".file-thumb-slot"));
  assert.ok(css.includes(".file-thumb-img"));
  assert.ok(css.includes(".file-thumb-play"));
});

test("Wave A: multi-file upload, drag-and-drop overlay/handlers, failed upload retry, and styled D1 confirm modal", async () => {
  const html = await readFile(resolve(DIST_DIR, "index.html"), "utf8");
  const css = await readFile(resolve(DIST_DIR, "styles.css"), "utf8");
  const app = await readFile(resolve(DIST_DIR, "app.js"), "utf8");

  // 1) Multi-file upload input & queue pipeline
  assert.match(html, /<input[^>]*id="fileUploadInput"[^>]*\bmultiple\b[^>]*>/);
  assert.ok(app.includes("function enqueueFilesUpload("), "app.js must implement multi-file enqueueFilesUpload");
  assert.ok(app.includes("async function drainUploadQueue("), "app.js must implement drainUploadQueue");
  assert.ok(app.includes("const files = Array.from(e.target.files || []);"), "fileUploadInput change handler must read all selected files");

  // 2) Drag-and-drop on #filesTableWrap with depth counter and overlay hint
  assert.ok(html.includes('id="filesDropOverlay"'), "index.html must include drag-and-drop overlay");
  assert.ok(html.includes("松开鼠标上传到当前目录"), "Drop hint text missing");
  assert.ok(app.includes('const filesDropZone = $("filesTableWrap");'), "app.js must bind drag-and-drop on #filesTableWrap");
  assert.ok(app.includes('filesDropZone.addEventListener("dragenter"'));
  assert.ok(app.includes('filesDropZone.addEventListener("dragover"'));
  assert.ok(app.includes('filesDropZone.addEventListener("dragleave"'));
  assert.ok(app.includes('filesDropZone.addEventListener("drop"'));
  assert.ok(app.includes("state.fileDragDepth"), "Drag-and-drop must use a drag depth counter to avoid flicker");
  assert.ok(app.includes('"is-drop-active"'), "Drag-and-drop must toggle .is-drop-active");
  assert.ok(css.includes(".files-table-wrap.is-drop-active"), "styles.css must style .files-table-wrap.is-drop-active");
  assert.ok(css.includes(".files-drop-overlay"), "styles.css must style .files-drop-overlay");

  // 3) One-click retry on failed uploads with bounded File reference retention
  assert.ok(app.includes("MAX_RETAINED_FAILED_UPLOADS"), "Failed upload retry payload retention must be bounded");
  assert.ok(app.includes("transfer.retryPayload = { file, deviceId, dirPath, channel }"), "Failed transfer must retain { file, deviceId, dirPath, channel }");
  assert.ok(app.includes("function retryTransferItem("), "app.js must define retryTransferItem");
  assert.ok(app.includes("data-transfer-retry="), "Failed transfer row must render retry button attribute");
  assert.ok(app.includes(">重试</button>"), "Failed transfer row must render crisp 重试 button");
  assert.ok(app.includes("data-transfer-dismiss="), "Failed transfer row must allow dismissing and releasing File ref");

  // 4) Styled D1 confirm modal replaces ALL raw window.confirm calls
  assert.ok(html.includes('id="confirmModal"'), "index.html must include #confirmModal");
  assert.ok(html.includes('id="btnConfirmOk"'), "index.html must include #btnConfirmOk");
  assert.ok(html.includes('id="btnConfirmCancel"'), "index.html must include #btnConfirmCancel");
  assert.ok(css.includes(".modal-confirm"), "styles.css must style .modal-confirm");
  assert.ok(app.includes("function openConfirmModal("), "app.js must define openConfirmModal");
  assert.ok(app.includes("function settleConfirmModal("), "app.js must define settleConfirmModal");
  assert.equal(app.includes("window.confirm"), false, "app.js must have zero raw window.confirm calls");
  assert.equal(/\bconfirm\s*\(/.test(app), false, "app.js must have zero raw confirm() calls");
});

test("Wave B: Cloudflare 413 100 MB error mapping, extractTokenFromInput, token eye toggle, and fallback_controller_url", async () => {
  // 1) extractTokenFromInput parses p2p-remote://bind?... URIs and plain tokens cleanly
  const uri = "p2p-remote://bind?controller=https%3A%2F%2Fp2p.example.com&token=my%2Bsecret%3Dtok&fallback=https%3A%2F%2Fdirect.example.com";
  const parsed = extractTokenFromInput(uri);
  assert.equal(parsed.extractedFromUri, true);
  assert.equal(parsed.token, "my+secret=tok");
  assert.equal(parsed.controllerUrl, "https://p2p.example.com");
  assert.equal(parsed.fallbackControllerUrl, "https://direct.example.com");

  const quoted = extractTokenFromInput(`  "${uri}"  `);
  assert.equal(quoted.extractedFromUri, true);
  assert.equal(quoted.token, "my+secret=tok");

  const plain = extractTokenFromInput("  plain-master-token  ");
  assert.equal(plain.extractedFromUri, false);
  assert.equal(plain.token, "plain-master-token");

  const empty = extractTokenFromInput("   ");
  assert.equal(empty.token, "");
  assert.equal(empty.extractedFromUri, false);

  // buildBindUri supports optional fallback controller URL
  const withFallback = buildBindUri("https://p2p.example.com/", "tok123", "https://direct.example.com/");
  assert.equal(
    withFallback,
    "p2p-remote://bind?controller=https%3A%2F%2Fp2p.example.com&token=tok123&fallback=https%3A%2F%2Fdirect.example.com",
  );

  // 2) HTTP 413 error mapping covers Cloudflare Free 100 MB limit + Direct P2P / direct.* guidance
  const proxy413 = humanizeError({ status: 413 }, { fallback: "上传失败", context: "proxy-fs-upload" });
  assert.ok(proxy413.includes("Cloudflare Free"), `Expected Cloudflare Free hint, got: ${proxy413}`);
  assert.ok(proxy413.includes("100 MB"), `Expected 100 MB limit hint, got: ${proxy413}`);
  assert.ok(proxy413.includes("P2P"), `Expected Direct P2P hint, got: ${proxy413}`);
  assert.ok(proxy413.includes("direct.*"), `Expected direct.* hint, got: ${proxy413}`);

  const general413 = explainError({ status: 413, payload: { error: "payload_too_large" } });
  assert.ok(general413.text.includes("Cloudflare Free"));
  assert.ok(general413.text.includes("100 MB"));
  assert.ok(general413.text.includes("128 MiB"));
  assert.ok(general413.text.includes("direct.*"));

  // ConsoleApi.proxyFsUploadWithProgress maps HTTP 413 to Cloudflare 100 MB ApiError
  const origXhr = globalThis.XMLHttpRequest;
  class Mock413XHR {
    constructor() {
      this.upload = {};
      this.status = 413;
      this.responseText = "<html>413 Request Entity Too Large</html>";
    }
    open() {}
    setRequestHeader() {}
    getResponseHeader() {
      return "text/html";
    }
    send() {
      if (typeof this.onload === "function") this.onload();
    }
    abort() {}
  }
  globalThis.XMLHttpRequest = Mock413XHR;
  try {
    const api = new ConsoleApi({ baseUrl: "https://p2p.example.com" });
    api.setToken("tok-413");
    const file = new Blob([new Uint8Array(16)], { type: "application/octet-stream" });
    await assert.rejects(
      () => api.proxyFsUploadWithProgress("dev-1", "/tmp/big.iso", file),
      (err) =>
        err?.status === 413 &&
        err.message.includes("Cloudflare Free") &&
        err.message.includes("100 MB") &&
        err.message.includes("direct.*"),
    );
  } finally {
    globalThis.XMLHttpRequest = origXhr;
  }

  // 3) Token modal show/hide toggle + p2p-remote://bind paste wiring + fallback_controller_url UI
  const html = await readFile(resolve(DIST_DIR, "index.html"), "utf8");
  const css = await readFile(resolve(DIST_DIR, "styles.css"), "utf8");
  const app = await readFile(resolve(DIST_DIR, "app.js"), "utf8");

  assert.ok(html.includes('id="btnToggleTokenVisibility"'), "index.html must include token password visibility toggle");
  assert.ok(html.includes('id="installFallbackHint"'), "index.html must include fallback_controller_url hint slot");
  assert.ok(css.includes(".input-password-wrap"), "styles.css must style .input-password-wrap");
  assert.ok(css.includes(".input-eye-btn"), "styles.css must style .input-eye-btn");
  assert.ok(app.includes("function setTokenInputVisible("), "app.js must implement setTokenInputVisible");
  assert.ok(app.includes("function applyTokenPasteExtraction("), "app.js must implement applyTokenPasteExtraction");
  assert.ok(app.includes("extractTokenFromInput"), "app.js must use extractTokenFromInput");
  assert.ok(app.includes("info?.fallback_controller_url"), "app.js loadInstallInfo must handle fallback_controller_url");
});

test("Wave D: resolveUniqueFileName handles collisions, multi-collisions, case-insensitivity, extensionless files, and dotfiles", () => {
  assert.equal(resolveUniqueFileName(["a.txt"], "b.txt"), "b.txt");
  assert.equal(resolveUniqueFileName(["foo.jpg"], "foo.jpg"), "foo (1).jpg");
  assert.equal(resolveUniqueFileName(["foo.jpg", "foo (1).jpg"], "foo.jpg"), "foo (2).jpg");
  assert.equal(resolveUniqueFileName(["FOO.JPG", "foo (1).jpg", "foo (2).JPG"], "foo.jpg"), "foo (3).jpg");
  assert.equal(resolveUniqueFileName(["README"], "README"), "README (1)");
  assert.equal(resolveUniqueFileName(["README", "README (1)"], "README"), "README (2)");
  assert.equal(resolveUniqueFileName([".gitignore"], ".gitignore"), ".gitignore (1)");
  assert.equal(resolveUniqueFileName(new Set(["archive.tar.gz"]), "archive.tar.gz"), "archive.tar (1).gz");
});

test("Wave D: ConsoleApi.proxyFsUploadWithProgress uses chunked upload for >16 MiB files, aborts cleanly, and falls back only on 404", async () => {
  const origFetch = globalThis.fetch;
  const origXhr = globalThis.XMLHttpRequest;

  const makeVirtualFile = (size) => ({
    size,
    slice(start, end) {
      return { size: Math.max(0, end - start), start, end };
    },
  });

  // 1) Happy path: 18 MiB file -> upload-init -> 5 chunks (4,4,4,4,2 MiB) -> upload-finish
  const fetchCalls = [];
  const xhrCalls = [];
  globalThis.fetch = async (url, init = {}) => {
    const u = String(url);
    fetchCalls.push({ url: u, method: init.method, auth: new Headers(init.headers).get("Authorization"), body: init.body });
    if (u.endsWith("/api/v1/proxy-fs/upload-init")) {
      return new Response(
        JSON.stringify({ ok: true, upload_id: "up-123", chunk_size: PROXY_CHUNK_SIZE_BYTES, max_bytes: 512 * 1024 * 1024 }),
        { status: 200, headers: { "content-type": "application/json" } },
      );
    }
    if (u.endsWith("/api/v1/proxy-fs/upload-finish")) {
      return new Response(
        JSON.stringify({ ok: true, path: "/data/big.mp4", bytes_written: 18 * 1024 * 1024, sha256: "abc123" }),
        { status: 200, headers: { "content-type": "application/json" } },
      );
    }
    return new Response(JSON.stringify({ ok: true }), { status: 200, headers: { "content-type": "application/json" } });
  };

  class ChunkMockXHR {
    constructor() {
      this.headers = {};
      this.upload = {};
      this.status = 200;
      this.responseText = JSON.stringify({ ok: true, upload_id: "up-123", received_bytes: 0 });
    }
    open(method, url) {
      this.method = method;
      this.url = url;
    }
    setRequestHeader(k, v) {
      this.headers[k] = v;
    }
    getResponseHeader(k) {
      return k.toLowerCase() === "content-type" ? "application/json" : null;
    }
    send(body) {
      xhrCalls.push({ method: this.method, url: this.url, headers: { ...this.headers }, body });
      if (typeof this.upload.onprogress === "function") {
        this.upload.onprogress({ lengthComputable: true, loaded: body.size, total: body.size });
      }
      if (typeof this.onload === "function") this.onload();
    }
    abort() {
      if (typeof this.onabort === "function") this.onabort();
    }
  }
  globalThis.XMLHttpRequest = ChunkMockXHR;

  try {
    const api = new ConsoleApi({ baseUrl: "https://ctrl.example" });
    api.setToken("chunk-tok");
    const totalSize = 18 * 1024 * 1024;
    assert.ok(totalSize > PROXY_CHUNKED_THRESHOLD_BYTES);

    const progressEvents = [];
    const res = await api.proxyFsUploadWithProgress(
      "win-01",
      "/data/big.mp4",
      makeVirtualFile(totalSize),
      (p) => progressEvents.push(p),
    );

    assert.equal(res.ok, true);
    assert.equal(res.bytes_written, totalSize);
    assert.equal(fetchCalls.length, 2);
    assert.equal(fetchCalls[0].url, "https://ctrl.example/api/v1/proxy-fs/upload-init");
    assert.equal(fetchCalls[0].auth, "Bearer chunk-tok");
    assert.deepEqual(JSON.parse(fetchCalls[0].body), { device: "win-01", path: "/data/big.mp4", total_size: totalSize });

    assert.equal(xhrCalls.length, 5);
    assert.equal(
      xhrCalls[0].url,
      "https://ctrl.example/api/v1/proxy-fs/upload-chunk?device=win-01&upload_id=up-123&offset=0",
    );
    assert.equal(xhrCalls[0].headers["Authorization"], "Bearer chunk-tok");
    assert.equal(xhrCalls[0].headers["Content-Type"], "application/octet-stream");
    assert.equal(xhrCalls[0].body.size, 4 * 1024 * 1024);
    assert.equal(
      xhrCalls[4].url,
      `https://ctrl.example/api/v1/proxy-fs/upload-chunk?device=win-01&upload_id=up-123&offset=${16 * 1024 * 1024}`,
    );
    assert.equal(xhrCalls[4].body.size, 2 * 1024 * 1024);

    assert.equal(fetchCalls[1].url, "https://ctrl.example/api/v1/proxy-fs/upload-finish");
    assert.deepEqual(JSON.parse(fetchCalls[1].body), { device: "win-01", upload_id: "up-123" });
    assert.equal(progressEvents[progressEvents.length - 1].percent, 100);

    // 2) Cancel mid-upload triggers upload-abort with Bearer auth and rejects with AbortError
    const abortCalls = [];
    const ac = new AbortController();
    let chunkCount = 0;
    globalThis.fetch = async (url, init = {}) => {
      const u = String(url);
      if (u.endsWith("/api/v1/proxy-fs/upload-init")) {
        return new Response(
          JSON.stringify({ ok: true, upload_id: "up-abort-9", chunk_size: 4 * 1024 * 1024 }),
          { status: 200, headers: { "content-type": "application/json" } },
        );
      }
      if (u.endsWith("/api/v1/proxy-fs/upload-abort")) {
        abortCalls.push({ url: u, auth: new Headers(init.headers).get("Authorization"), body: JSON.parse(init.body) });
        return new Response(JSON.stringify({ ok: true }), { status: 200, headers: { "content-type": "application/json" } });
      }
      return new Response(JSON.stringify({ ok: true }), { status: 200, headers: { "content-type": "application/json" } });
    };
    globalThis.XMLHttpRequest = class AbortOnSecondChunkXHR extends ChunkMockXHR {
      send(body) {
        chunkCount += 1;
        if (chunkCount === 2) {
          ac.abort();
          return;
        }
        super.send(body);
      }
    };

    await assert.rejects(
      () => api.proxyFsUploadWithProgress("win-01", "/data/cancel.bin", makeVirtualFile(totalSize), null, { signal: ac.signal }),
      (err) => err?.name === "AbortError",
    );
    assert.equal(abortCalls.length, 1);
    assert.equal(abortCalls[0].auth, "Bearer chunk-tok");
    assert.deepEqual(abortCalls[0].body, { device: "win-01", upload_id: "up-abort-9" });

    // 3) HTTP 404 on upload-init falls back gracefully to legacy single-POST /api/v1/proxy-fs/upload
    const legacyHits = [];
    globalThis.fetch = async (url) => {
      if (String(url).endsWith("/api/v1/proxy-fs/upload-init")) {
        return new Response(JSON.stringify({ error: "not_found" }), {
          status: 404,
          headers: { "content-type": "application/json" },
        });
      }
      throw new Error(`Unexpected fetch: ${url}`);
    };
    globalThis.XMLHttpRequest = class LegacyFallbackXHR extends ChunkMockXHR {
      send(body) {
        legacyHits.push({ url: this.url, body });
        this.responseText = JSON.stringify({ ok: true, bytes_written: body.size });
        if (typeof this.onload === "function") this.onload();
      }
    };

    const legacyRes = await api.proxyFsUploadWithProgress("win-01", "/data/old-server.bin", makeVirtualFile(totalSize));
    assert.equal(legacyRes.ok, true);
    assert.equal(legacyHits.length, 1);
    assert.equal(legacyHits[0].url, "https://ctrl.example/api/v1/proxy-fs/upload?device=win-01&path=%2Fdata%2Fold-server.bin");

    // 4) Non-404 error (e.g. 403) does NOT fall back to legacy upload
    const forbiddenHits = [];
    globalThis.fetch = async () =>
      new Response(JSON.stringify({ error: "file_proxy_disabled" }), {
        status: 403,
        headers: { "content-type": "application/json" },
      });
    globalThis.XMLHttpRequest = class ShouldNotRunXHR extends ChunkMockXHR {
      send() {
        forbiddenHits.push(this.url);
      }
    };
    await assert.rejects(
      () => api.proxyFsUploadWithProgress("win-01", "/data/no-fallback.bin", makeVirtualFile(totalSize)),
      (err) => err?.status === 403,
    );
    assert.equal(forbiddenHits.length, 0);
  } finally {
    globalThis.fetch = origFetch;
    globalThis.XMLHttpRequest = origXhr;
  }
});

test("Wave D: Video resume store persists positions, clears near end, and bounds to 60 entries", () => {
  const origStorage = globalThis.localStorage;
  const mem = new Map();
  globalThis.localStorage = {
    getItem: (k) => (mem.has(k) ? mem.get(k) : null),
    setItem: (k, v) => mem.set(k, String(v)),
    removeItem: (k) => mem.delete(k),
  };

  try {
    const entry = { path: "/movies/demo.mp4", size: 102400, modified_unix: 1700000100 };
    assert.equal(buildVideoResumeKey("dev-1", entry), "dev-1|/movies/demo.mp4|102400|1700000100");
    assert.equal(VIDEO_RESUME_STORAGE_KEY, "p2p_video_resume_v1");
    assert.equal(VIDEO_RESUME_MAX_ENTRIES, 60);

    // Ignores positions <= 5s
    assert.equal(saveVideoResumePosition("dev-1", entry, 4.5, 300, 1000), false);
    assert.equal(getVideoResumePosition("dev-1", entry), 0);

    // Saves valid mid-video position
    assert.equal(saveVideoResumePosition("dev-1", entry, 83.9, 300, 2000), true);
    assert.equal(getVideoResumePosition("dev-1", entry), 83);

    // Clears entry once within 10s of end
    assert.equal(saveVideoResumePosition("dev-1", entry, 291, 300, 3000), false);
    assert.equal(getVideoResumePosition("dev-1", entry), 0);

    // Explicit clear works
    saveVideoResumePosition("dev-1", entry, 50, 300, 4000);
    assert.equal(getVideoResumePosition("dev-1", entry), 50);
    clearVideoResumePosition("dev-1", entry);
    assert.equal(getVideoResumePosition("dev-1", entry), 0);

    // Bounds store to 60 entries evicting oldest updatedAt
    for (let i = 0; i < 65; i += 1) {
      saveVideoResumePosition("dev-1", { path: `/v/${i}.mp4`, size: 1000, modified_unix: i }, 40, 200, 10_000 + i);
    }
    const store = loadVideoResumeStore();
    assert.equal(Object.keys(store).length, 60);
    assert.equal(getVideoResumePosition("dev-1", { path: "/v/0.mp4", size: 1000, modified_unix: 0 }), 0);
    assert.equal(getVideoResumePosition("dev-1", { path: "/v/64.mp4", size: 1000, modified_unix: 64 }), 40);
  } finally {
    globalThis.localStorage = origStorage;
  }
});

test("Wave D: Editable shortcut preferences persist hide, rename, reorder, restore, and reset per host", () => {
  const origStorage = globalThis.localStorage;
  const mem = new Map();
  globalThis.localStorage = {
    getItem: (k) => (mem.has(k) ? mem.get(k) : null),
    setItem: (k, v) => mem.set(k, String(v)),
    removeItem: (k) => mem.delete(k),
  };

  try {
    assert.equal(SHORTCUT_PREFS_STORAGE_KEY, "p2p_shortcut_prefs_v1");
    assert.equal(normalizeShortcutPrefPath("C:/Users/Alice/"), "c:\\users\\alice");
    assert.equal(normalizeShortcutPrefPath("/home/alice/"), "/home/alice");

    const discovered = [
      { label: "桌面", path: "C:\\Users\\Alice\\Desktop", kind: "folder", isCustom: false },
      { label: "下载", path: "C:\\Users\\Alice\\Downloads", kind: "folder", isCustom: false },
      { label: "文档", path: "C:\\Users\\Alice\\Documents", kind: "folder", isCustom: false },
    ];

    saveHostShortcutPrefs("win-host", {
      hiddenPaths: ["C:\\Users\\Alice\\Desktop"],
      labelOverrides: { "C:\\Users\\Alice\\Documents": "工作文档" },
      orderedPaths: ["C:\\Users\\Alice\\Documents", "C:\\Users\\Alice\\Downloads"],
    });

    const prefs = getHostShortcutPrefs("win-host");
    const applied = applyHostShortcutPrefs(discovered, prefs);
    assert.deepEqual(
      applied.visible.map((s) => s.label),
      ["工作文档", "下载"],
    );
    assert.deepEqual(
      applied.hidden.map((s) => s.label),
      ["桌面"],
    );

    resetHostShortcutPrefs("win-host");
    const afterReset = applyHostShortcutPrefs(discovered, getHostShortcutPrefs("win-host"));
    assert.deepEqual(
      afterReset.visible.map((s) => s.label),
      ["桌面", "下载", "文档"],
    );
    assert.equal(afterReset.hidden.length, 0);
  } finally {
    globalThis.localStorage = origStorage;
  }
});

test("Wave D: buildPlainConnectionDiagnosis generates jargon-free 3-step guidance only when needed", () => {
  const onlineHost = { device_id: "win-1", name: "客厅电脑", online: true, is_self: false, nat_type: "LinearSymmeric" };

  // Healthy direct link -> no card needed
  assert.equal(
    buildPlainConnectionDiagnosis({
      device: onlineHost,
      link: { state: "connected", path_kind: "direct_lan", rtt_ms: 2.1, loss_pct: 0 },
      localAgentReachable: true,
    }),
    null,
  );

  // Offline or self host -> no card
  assert.equal(buildPlainConnectionDiagnosis({ device: { ...onlineHost, online: false } }), null);
  assert.equal(buildPlainConnectionDiagnosis({ device: { ...onlineHost, is_self: true } }), null);

  // Failed symmetric NAT link -> 3-step plain-language diagnosis
  const failedDiag = buildPlainConnectionDiagnosis({
    device: onlineHost,
    link: { state: "failed", phase_detail: "punch timeout" },
    localAgentReachable: true,
    allowFileProxy: true,
    fileActiveChannel: "direct",
  });
  assert.ok(failedDiag?.visible);
  assert.equal(failedDiag.tone, "danger");
  assert.equal(failedDiag.step1Title, "① 控制中心已连通");
  assert.ok(failedDiag.step2Title.startsWith("② "));
  assert.ok(failedDiag.step2Detail.includes("防火墙"));
  assert.equal(failedDiag.step3Title, "③ 可用操作");
  assert.ok(failedDiag.step3Detail.includes("切换应急文件通道"));

  // Degraded connected link (high loss) -> warn diagnosis
  const degradedDiag = buildPlainConnectionDiagnosis({
    device: onlineHost,
    link: { state: "connected", path_kind: "punch_ipv4", rtt_ms: 320, loss_pct: 8.5 },
    localAgentReachable: true,
    allowFileProxy: false,
  });
  assert.ok(degradedDiag?.visible);
  assert.equal(degradedDiag.tone, "warn");
  assert.ok(degradedDiag.step2Title.includes("波动"));
});

test("Wave D: UI wiring and strict Web safety invariants (Grid view, Video Resume/PiP/Double-tap, Editable Shortcuts, popstate Back nav, Conflict Modal, Plain Diagnostics)", async () => {
  const html = await readFile(resolve(DIST_DIR, "index.html"), "utf8");
  const css = await readFile(resolve(DIST_DIR, "styles.css"), "utf8");
  const app = await readFile(resolve(DIST_DIR, "app.js"), "utf8");

  // 1) Grid / Gallery View Toggle
  assert.equal(FILE_VIEW_MODE_STORAGE_KEY, "p2p_file_view_mode");
  assert.ok(html.includes('id="fileViewToggle"'));
  assert.ok(html.includes('data-file-view="list"'));
  assert.ok(html.includes('data-file-view="grid"'));
  assert.ok(html.includes('id="filesGrid"'));
  assert.ok(css.includes(".files-grid"));
  assert.ok(css.includes(".file-grid-card"));
  assert.ok(css.includes("aspect-ratio: 4 / 3"));
  assert.ok(css.includes("-webkit-line-clamp: 2"));
  assert.ok(app.includes("FILE_VIEW_MODE_STORAGE_KEY"));
  assert.ok(app.includes('state.fileViewMode === "grid" ? $("filesGrid") : $("filesTableBody")'));

  // 2) Video Resume Memory + PiP + Touch Double-Tap Seek
  assert.ok(app.includes("getVideoResumePosition"));
  assert.ok(app.includes("saveVideoResumePosition"));
  assert.ok(app.includes("clearVideoResumePosition"));
  assert.ok(app.includes("已续播至 "));
  assert.ok(app.includes("从头播放"));
  assert.ok(app.includes("document.pictureInPictureEnabled"));
  assert.ok(app.includes("video.requestPictureInPicture"));
  assert.ok(app.includes("画中画"));
  assert.ok(app.includes('relX <= 0.35 ? "left" : relX >= 0.65 ? "right" : "center"'));
  assert.ok(app.includes('"-10 秒"') && app.includes('"+10 秒"'));
  assert.ok(css.includes(".vp-resume-pill"));
  assert.ok(css.includes(".vp-seek-hud"));
  assert.ok(css.includes(".vp-pip-btn"));

  // 3) Editable Common Shortcuts + Browser Back-Button Folder Navigation
  assert.ok(app.includes("getHostShortcutPrefs"));
  assert.ok(app.includes("saveHostShortcutPrefs"));
  assert.ok(app.includes("resetHostShortcutPrefs"));
  assert.ok(app.includes("applyHostShortcutPrefs"));
  assert.ok(app.includes("data-toggle-shortcut-edit"));
  assert.ok(app.includes("data-shortcut-reset"));
  assert.ok(app.includes("恢复默认"));
  assert.ok(app.includes('window.history.pushState(nextState, "")'));
  assert.ok(app.includes('p2pView: "files"'));
  assert.ok(app.includes('window.addEventListener("popstate"'));
  assert.ok(css.includes(".shortcuts-bar.is-editing"));
  assert.ok(css.includes(".shortcut-edit-chip"));

  // 4) Upload Overwrite Conflict 3-Button Modal
  assert.ok(html.includes('id="uploadConflictModal"'));
  assert.ok(html.includes("覆盖原文件"));
  assert.ok(html.includes("保留两者（自动编号）"));
  assert.ok(app.includes("openUploadConflictModal"));
  assert.ok(app.includes("resolveUniqueFileName"));

  // 5) Plain-Language Connection Diagnostics Card
  assert.ok(html.includes('id="hostConnDiagCard"'));
  assert.ok(html.includes('id="filesConnDiagCard"'));
  assert.ok(app.includes("buildPlainConnectionDiagnosis"));
  assert.ok(app.includes("立即重连"));
  assert.ok(app.includes("切换应急文件通道"));
  assert.ok(css.includes(".conn-diag-card"));
  assert.ok(css.includes(".conn-diag-steps"));

  // 6) Strict Safety Invariants
  assert.equal(app.includes("URL.createObjectURL"), false, "Zero URL.createObjectURL allowed in app.js");
  assert.equal(app.includes("window.confirm"), false, "Zero window.confirm allowed in app.js");
  assert.equal(/\bconfirm\s*\(/.test(app), false, "Zero raw confirm() calls allowed in app.js");
  const pdfBlock = app.match(/function renderPdfPreview\([\s\S]*?\n\}/);
  assert.ok(pdfBlock && !pdfBlock[0].includes("sandbox="), "PDF iframe must not use sandbox=");

  // DOCX/XLSX DOM renderers must remain 100% XSS-safe (zero innerHTML)
  for (const fnName of ["mountDocxBlocks", "mountXlsxSheets", "buildXlsxTableElement"]) {
    const fnMatch = app.match(new RegExp(`function ${fnName}\\([\\s\\S]*?\\n\\}`));
    assert.ok(fnMatch, `${fnName} must exist`);
    assert.equal(fnMatch[0].includes("innerHTML"), false, `${fnName} must not use innerHTML`);
  }
});
