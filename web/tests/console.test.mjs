import test from "node:test";
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { resolve, dirname } from "node:path";
import { fileURLToPath } from "node:url";

import {
  ConsoleApi,
  DEFAULT_VIRTUAL_CIDR,
  DEFAULT_UDP_FEC_K,
  UDP_FEC_MAX,
  UDP_FEC_MIN,
  buildBindUri,
  buildSunshinePreset,
  buildSshPreset,
  buildRdpPreset,
  buildNetworkPayload,
  classifyPreviewKind,
  computeBufferedAhead,
  evaluateSunshineTarget,
  explainError,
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
  humanizeError,
  isLocalAgentUnreachable,
  isRootActive,
  isSafeHttpUrl,
  joinRemotePath,
  mappingRuleDedupeKey,
  normalizeMappingAddr,
  normalizeUdpFecK,
  parseMappingAddr,
  parentRemotePath,
  peerDeviceIdForLink,
  shouldAutoFallbackToProxy,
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

  // D1 Cloud Precision CSS tokens
  assert.ok(css.includes("--canvas: #F5F6F8;"));
  assert.ok(css.includes("--surface: #FFFFFF;"));
  assert.ok(css.includes("--ink: #111318;"));
  assert.ok(css.includes("--accent: #2563EB;"));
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

  assert.equal(classifyPreviewKind("track.mp3"), "audio");
  assert.equal(classifyPreviewKind("voice.OPUS"), "audio");
  assert.equal(classifyPreviewKind("album/lossless.flac"), "audio");
  assert.equal(classifyPreviewKind("note.m4a"), "audio");

  assert.equal(classifyPreviewKind("photo.png"), "image");
  assert.equal(classifyPreviewKind("scan.JPG"), "image");
  assert.equal(classifyPreviewKind("diagram.svg"), "image");
  assert.equal(classifyPreviewKind("banner.webp"), "image");
  assert.equal(classifyPreviewKind("icon.avif"), "image");

  assert.equal(classifyPreviewKind("manual.pdf"), "pdf");
  assert.equal(classifyPreviewKind("REPORT.PDF"), "pdf");

  assert.equal(classifyPreviewKind("notes.txt"), "text");
  assert.equal(classifyPreviewKind("config.yaml"), "text");
  assert.equal(classifyPreviewKind("app.log"), "text");
  assert.equal(classifyPreviewKind("index.ts"), "text");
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
  assert.ok(app.includes('controls playsinline preload="auto"'));
  assert.ok(app.includes("AUTO_BUFFER_RESUME_SECS = 2.5"));
  assert.ok(app.includes("正在自动缓冲…"));
  assert.ok(app.includes("已缓冲 ${ahead.toFixed(1)}s"));
  assert.ok(app.includes("[0.75, 1, 1.25, 1.5, 2]"));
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
