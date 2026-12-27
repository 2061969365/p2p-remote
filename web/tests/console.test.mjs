import test from "node:test";
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { resolve, dirname } from "node:path";
import { fileURLToPath } from "node:url";

import {
  ConsoleApi,
  DEFAULT_VIRTUAL_CIDR,
  DEFAULT_UDP_FEC_K,
  buildSunshinePreset,
  buildSshPreset,
  buildRdpPreset,
  buildNetworkPayload,
  formatBytes,
  formatRtt,
  joinRemotePath,
  parentRemotePath,
  splitBreadcrumbs,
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
