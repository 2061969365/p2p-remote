import test from "node:test";
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { resolve, dirname } from "node:path";
import { fileURLToPath } from "node:url";

import {
  ConsoleApi,
  DEFAULT_VIRTUAL_CIDR,
  DEFAULT_UDP_FEC_K,
  buildBindUri,
  buildSunshinePreset,
  buildSshPreset,
  buildRdpPreset,
  buildNetworkPayload,
  evaluateSunshineTarget,
  findActiveRoot,
  findOtherLinks,
  findSelfLink,
  formatBytes,
  formatLinkPhase,
  formatNatBadge,
  formatRtt,
  formatSpeed,
  formatTopbarFleetSummary,
  isLocalAgentUnreachable,
  isRootActive,
  isSafeHttpUrl,
  joinRemotePath,
  parentRemotePath,
  peerDeviceIdForLink,
  shouldAutoFallbackToProxy,
  splitBreadcrumbs,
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
