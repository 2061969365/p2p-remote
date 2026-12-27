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
  findActiveRoot,
  formatBytes,
  formatRtt,
  isRootActive,
  isSafeHttpUrl,
  joinRemotePath,
  parentRemotePath,
  splitBreadcrumbs,
  unwrapNetworkResponse,
  validateMappingAddr,
  validateSingleSegmentName,
} from "../dist/api.js";
import { encodeQrMatrix, renderQrSvg } from "../dist/qr.js";

const __dirname = dirname(fileURLToPath(import.meta.url));
const DIST_DIR = resolve(__dirname, "../dist");

test("buildSunshinePreset returns exactly 7 matching TCP/UDP rules", () => {
  const rules = buildSunshinePreset("laptop-01", "desktop-01");
  assert.equal(rules.length, 7);

  const summary = rules.map((r) => `${r.proto}:${r.listen_addr.split(":")[1]}`);
  assert.deepEqual(summary, [
    "tcp:47984",
    "tcp:47989",
    "tcp:47990",
    "tcp:48010",
    "udp:47998",
    "udp:47999",
    "udp:48000",
  ]);
  for (const r of rules) {
    assert.equal(r.preset, "sunshine");
    assert.equal(r.source_device_id, "laptop-01");
    assert.equal(r.target_device_id, "desktop-01");
    assert.equal(r.enabled, true);
  }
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
  assert.equal(payload.port_mappings.length, 7);
});

test("formatBytes and formatRtt format values accurately", () => {
  assert.equal(formatBytes(0), "0 B");
  assert.equal(formatBytes(512), "512 B");
  assert.equal(formatBytes(2048), "2.0 KB");
  assert.equal(formatBytes(5 * 1024 * 1024), "5.0 MB");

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

test("index.html contains all 5 navigation views and zero hardcoded secrets or personal IPs", async () => {
  const html = await readFile(resolve(DIST_DIR, "index.html"), "utf8");
  for (const route of ["home", "devices", "network", "files", "install"]) {
    assert.ok(html.includes(`href="#${route}"`), `Missing nav link #${route}`);
    assert.ok(html.includes(`id="view-${route}"`), `Missing view container #view-${route}`);
  }
  assert.ok(html.includes("仅直连 · 零中继"));
  assert.ok(html.includes("禁止（仅直连）"));
  assert.ok(html.includes("零中继直连加密传输（字节不经过控制中心）"));
  assert.ok(html.includes("Master Token"));
  assert.equal(html.includes("命令中不包含硬编码凭据"), false);
  assert.ok(html.includes("FEC 发送 / 恢复"));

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

test("ConsoleApi fsDownloadUrl uses peer query param instead of device_id", () => {
  const api = new ConsoleApi();
  api.localAgentOrigin = "http://127.0.0.1:18800";
  const url = api.fsDownloadUrl("onecloud-armv7", "/tmp/hello world.txt");
  assert.ok(url.startsWith("http://127.0.0.1:18800/local-api/fs/download?"));
  assert.ok(url.includes("peer=onecloud-armv7"));
  assert.equal(url.includes("device_id="), false);
});

test("ConsoleApi local-api file and power calls target localAgentOrigin with peer and omit Authorization", async () => {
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
      assert.equal(headers.has("Authorization"), false, `Unexpected Authorization header on ${c.url}`);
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
  assert.equal(payload.port_mappings.length, 7);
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
    assert.equal(h0.has("Authorization"), false);
    assert.equal(calls[0].init.body, rawBytes);

    const h1 = new Headers(calls[1].init.headers);
    assert.equal(h1.get("content-type"), "application/octet-stream");
    assert.equal(h1.has("Authorization"), false);
    assert.equal(calls[1].init.body, blob);

    const h2 = new Headers(calls[2].init.headers);
    assert.equal(h2.get("content-type"), "application/json");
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
