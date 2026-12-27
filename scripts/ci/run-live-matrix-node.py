#!/usr/bin/env python3
"""Cross-platform live P2P punch matrix node runner (Linux & Windows).

Reads controller coordinates strictly from environment variables:
  - LIVE_TEST_CONTROLLER_URL
  - LIVE_TEST_TOKEN

NEVER accepts secrets via CLI arguments, NEVER prints tokens or controller URLs,
and NEVER writes raw external IP addresses into stdout or the JSON report.
"""

from __future__ import annotations

import argparse
import hashlib
import ipaddress
import json
import os
import platform
import random
import re
import secrets
import shutil
import socket
import subprocess
import sys
import tempfile
import threading
import time
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path
from typing import Any, Dict, List, Optional, Tuple


REPO_ROOT = Path(__file__).resolve().parents[2]
EXE_SUFFIX = ".exe" if os.name == "nt" else ""
IPV4_RE = re.compile(r"\b(?:\d{1,3}\.){3}\d{1,3}\b")


def log(msg: str) -> None:
    ts = time.strftime("%H:%M:%S")
    print(f"[live-node {ts}] {msg}", flush=True)


def sanitize_text(text: str, *, controller_url: str = "", token: str = "") -> str:
    cleaned = text or ""
    if token:
        cleaned = cleaned.replace(token, "[REDACTED_TOKEN]")
    if controller_url:
        cleaned = cleaned.replace(controller_url, "[REDACTED_URL]")
    cleaned = IPV4_RE.sub("[REDACTED_IP]", cleaned)
    return cleaned


def parse_bool(raw: str) -> bool:
    v = raw.strip().lower()
    if v in ("true", "1", "yes", "y"):
        return True
    if v in ("false", "0", "no", "n"):
        return False
    raise argparse.ArgumentTypeError(f"invalid boolean value: {raw!r}")


def parse_csv(raw: str) -> List[str]:
    return [part.strip() for part in (raw or "").split(",") if part.strip()]


def find_agent_binary(explicit: Optional[str]) -> Path:
    if explicit:
        p = Path(explicit).expanduser().resolve()
        if not p.is_file():
            raise FileNotFoundError(f"p2p-agent binary not found: {p}")
        return p
    filename = f"p2p-agent{EXE_SUFFIX}"
    for profile in ("release", "debug"):
        candidate = REPO_ROOT / "target" / profile / filename
        if candidate.is_file():
            return candidate
    raise FileNotFoundError(
        f"Could not locate {filename} in target/release or target/debug"
    )


def http_request(
    method: str,
    url: str,
    *,
    body: Optional[bytes] = None,
    headers: Optional[Dict[str, str]] = None,
    timeout: float = 20.0,
) -> Tuple[int, Dict[str, str], bytes]:
    req = urllib.request.Request(url, data=body, headers=dict(headers or {}), method=method)
    try:
        with urllib.request.urlopen(req, timeout=timeout) as resp:
            resp_headers = {k.lower(): v for k, v in resp.headers.items()}
            return resp.status, resp_headers, resp.read()
    except urllib.error.HTTPError as exc:
        resp_headers = {k.lower(): v for k, v in exc.headers.items()}
        return exc.code, resp_headers, exc.read()


def http_json(
    method: str,
    url: str,
    *,
    payload: Optional[Any] = None,
    token: Optional[str] = None,
    timeout: float = 20.0,
) -> Any:
    headers: Dict[str, str] = {"Accept": "application/json"}
    body: Optional[bytes] = None
    if payload is not None:
        body = json.dumps(payload).encode("utf-8")
        headers["Content-Type"] = "application/json"
    if token:
        headers["Authorization"] = f"Bearer {token}"
    status, _, raw = http_request(method, url, body=body, headers=headers, timeout=timeout)
    if status < 200 or status >= 300:
        raise RuntimeError(f"HTTP {method} failed with status {status}")
    if not raw:
        return None
    return json.loads(raw.decode("utf-8"))


class EchoServers:
    """Loopback TCP + UDP echo servers for port-mapping verification."""

    def __init__(self, tcp_port: int = 0, udp_port: int = 0) -> None:
        self._stop = threading.Event()
        self.tcp_sock = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
        self.tcp_sock.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        self.tcp_sock.bind(("127.0.0.1", tcp_port))
        self.tcp_sock.listen(16)
        self.tcp_sock.settimeout(0.25)
        self.tcp_port = int(self.tcp_sock.getsockname()[1])

        self.udp_sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        self.udp_sock.bind(("127.0.0.1", udp_port))
        self.udp_sock.settimeout(0.25)
        self.udp_port = int(self.udp_sock.getsockname()[1])

        self._tcp_thread = threading.Thread(target=self._serve_tcp, daemon=True)
        self._udp_thread = threading.Thread(target=self._serve_udp, daemon=True)

    def start(self) -> None:
        self._tcp_thread.start()
        self._udp_thread.start()

    def stop(self) -> None:
        self._stop.set()
        for sock in (self.tcp_sock, self.udp_sock):
            try:
                sock.close()
            except OSError:
                pass
        self._tcp_thread.join(timeout=2.0)
        self._udp_thread.join(timeout=2.0)

    def _serve_tcp(self) -> None:
        while not self._stop.is_set():
            try:
                conn, _ = self.tcp_sock.accept()
            except socket.timeout:
                continue
            except OSError:
                break
            threading.Thread(target=self._handle_tcp, args=(conn,), daemon=True).start()

    def _handle_tcp(self, conn: socket.socket) -> None:
        with conn:
            conn.settimeout(5.0)
            while not self._stop.is_set():
                try:
                    data = conn.recv(65536)
                except OSError:
                    break
                if not data:
                    break
                try:
                    conn.sendall(data)
                except OSError:
                    break

    def _serve_udp(self) -> None:
        while not self._stop.is_set():
            try:
                data, addr = self.udp_sock.recvfrom(65535)
            except socket.timeout:
                continue
            except OSError:
                break
            try:
                self.udp_sock.sendto(data, addr)
            except OSError:
                break


def pick_unused_virtual_ip(net_cfg: Dict[str, Any]) -> Optional[str]:
    cidr = str(net_cfg.get("virtual_cidr") or "10.3.2.0/24")
    try:
        network = ipaddress.IPv4Network(cidr, strict=False)
    except ValueError:
        return None
    used = {
        str(m.get("virtual_ip")).strip()
        for m in net_cfg.get("members", [])
        if isinstance(m, dict) and m.get("virtual_ip")
    }
    hosts = list(network.hosts())
    # Leave .1 free as conventional anchor if possible.
    ordered = hosts[1:] + hosts[:1] if len(hosts) > 1 else hosts
    for ip in ordered:
        s = str(ip)
        if s not in used:
            return s
    return None


def register_member_with_retry(
    ctrl_url: str,
    token: str,
    device_id: str,
    device_name: str,
    role_hint: str,
) -> Tuple[bool, Optional[str]]:
    last_err: Optional[str] = None
    for attempt in range(1, 11):
        try:
            net_cfg = http_json("GET", f"{ctrl_url}/api/v1/network", token=token, timeout=15.0)
            if not isinstance(net_cfg, dict):
                raise RuntimeError("unexpected /api/v1/network response")
            members = list(net_cfg.get("members") or [])
            if not any(isinstance(m, dict) and m.get("device_id") == device_id for m in members):
                members.append(
                    {
                        "device_id": device_id,
                        "name": device_name,
                        "virtual_ip": pick_unused_virtual_ip(net_cfg),
                        "shared_routes": [],
                        "role_hint": role_hint,
                    }
                )
            net_cfg["members"] = members
            net_cfg["allow_relay"] = False
            net_cfg["updated_at_unix"] = int(time.time())
            http_json("PUT", f"{ctrl_url}/api/v1/network", payload=net_cfg, token=token, timeout=15.0)
            time.sleep(0.25)
            verify_cfg = http_json("GET", f"{ctrl_url}/api/v1/network", token=token, timeout=15.0)
            if any(
                isinstance(m, dict) and m.get("device_id") == device_id
                for m in (verify_cfg.get("members") or [])
            ):
                return True, None
            last_err = f"member_missing_after_put_attempt_{attempt}"
        except Exception as exc:  # noqa: BLE001
            last_err = sanitize_text(str(exc), controller_url=ctrl_url, token=token)
        time.sleep(0.35 + random.random() * 0.75)
    return False, last_err


def wait_for_local_health(local_api: str, timeout: float = 20.0) -> None:
    deadline = time.monotonic() + timeout
    last_err: Optional[str] = None
    while time.monotonic() < deadline:
        try:
            resp = http_json("GET", f"{local_api}/local-api/health", timeout=2.0)
            if isinstance(resp, dict) and resp.get("ok"):
                return
        except Exception as exc:  # noqa: BLE001
            last_err = str(exc)
        time.sleep(0.2)
    raise TimeoutError(f"p2p-agent local API did not become healthy: {last_err}")


def pick_safe_writable_base(roots: List[str]) -> Tuple[str, str]:
    first = roots[0].strip()
    is_win = (len(first) >= 2 and first[0].isalpha() and first[1] == ":") or ("\\" in first)
    if is_win:
        normalized = first.rstrip("\\/")
        if len(normalized) > 2:
            return normalized, "\\"
        for r in roots:
            if r.strip().lower().startswith("c:"):
                return r"C:\Users\Public", "\\"
        return f"{normalized}\\", "\\"
    normalized = first.rstrip("/")
    if normalized:
        return normalized, "/"
    return "/tmp", "/"


def join_remote(base: str, child: str, sep: str) -> str:
    clean = base.rstrip("/\\")
    if not clean and sep == "/":
        return f"/{child}"
    return f"{clean}{sep}{child}"


def verify_direct_fs_peer(
    local_api: str,
    token: str,
    peer_id: str,
    self_id: str,
    *,
    ctrl_url: str,
) -> Dict[str, Any]:
    started = time.monotonic()
    qp_peer = urllib.parse.quote(peer_id, safe="")
    auth = {"Authorization": f"Bearer {token}"}
    result: Dict[str, Any] = {"ok": False}
    created_dir: Optional[str] = None
    try:
        roots_resp = http_json("GET", f"{local_api}/local-api/fs/roots?peer={qp_peer}", token=token, timeout=30.0)
        roots = [str(r) for r in (roots_resp.get("roots") or []) if str(r).strip()]
        if not roots:
            result["error"] = "empty_roots"
            return result
        result["roots_count"] = len(roots)

        # Shortcuts probe (best-effort informational + validation)
        sc_resp = http_json("GET", f"{local_api}/local-api/fs/shortcuts?peer={qp_peer}", token=token, timeout=30.0)
        result["shortcuts_count"] = len(sc_resp.get("shortcuts") or [])

        base_dir, sep = pick_safe_writable_base(roots)
        tag = f"p2p-live-{self_id}-{int(time.time())}-{secrets.token_hex(3)}"
        test_dir = join_remote(base_dir, tag, sep)
        created_dir = test_dir

        mk = http_json(
            "POST",
            f"{local_api}/local-api/fs/mkdir",
            payload={"peer": peer_id, "path": test_dir},
            token=token,
            timeout=30.0,
        )
        if not mk.get("ok"):
            raise RuntimeError("fs/mkdir returned ok=false")
        result["mkdir_ok"] = True

        payload = secrets.token_bytes(256 * 1024)
        expected_sha = hashlib.sha256(payload).hexdigest()
        orig_path = join_remote(test_dir, "matrix-payload.bin", sep)
        renamed_path = join_remote(test_dir, "matrix-payload-renamed.bin", sep)
        qp_orig = urllib.parse.quote(orig_path, safe="")

        up_status, _, up_raw = http_request(
            "POST",
            f"{local_api}/local-api/fs/upload?peer={qp_peer}&path={qp_orig}",
            body=payload,
            headers={**auth, "Content-Type": "application/octet-stream"},
            timeout=60.0,
        )
        if up_status != 200:
            raise RuntimeError(f"fs/upload status={up_status}")
        up_json = json.loads(up_raw.decode("utf-8"))
        if not up_json.get("ok") or up_json.get("sha256") != expected_sha:
            raise RuntimeError("fs/upload sha256 mismatch")
        result["upload_ok"] = True

        qp_dir = urllib.parse.quote(test_dir, safe="")
        ls = http_json("GET", f"{local_api}/local-api/fs/list?peer={qp_peer}&path={qp_dir}", token=token, timeout=30.0)
        names = [e.get("name") for e in (ls.get("entries") or [])]
        if "matrix-payload.bin" not in names:
            raise RuntimeError("uploaded file missing from fs/list")
        result["list_ok"] = True

        st = http_json("GET", f"{local_api}/local-api/fs/stat?peer={qp_peer}&path={qp_orig}", token=token, timeout=30.0)
        if (st.get("entry") or {}).get("size") != len(payload):
            raise RuntimeError("fs/stat size mismatch")
        result["stat_ok"] = True

        # Range 206 partial download check
        range_end = 4095
        r_status, r_headers, r_bytes = http_request(
            "GET",
            f"{local_api}/local-api/fs/download?peer={qp_peer}&path={qp_orig}",
            headers={**auth, "Range": f"bytes=0-{range_end}"},
            timeout=60.0,
        )
        content_range = r_headers.get("content-range", "")
        range_ok = (
            r_status == 206
            and content_range.startswith(f"bytes 0-{range_end}/")
            and r_bytes == payload[: range_end + 1]
        )
        result["range_206_ok"] = range_ok
        if not range_ok:
            raise RuntimeError(f"Range 206 check failed (status={r_status}, len={len(r_bytes)})")

        ren = http_json(
            "POST",
            f"{local_api}/local-api/fs/rename",
            payload={"peer": peer_id, "from": orig_path, "to": renamed_path},
            token=token,
            timeout=30.0,
        )
        if not ren.get("ok"):
            raise RuntimeError("fs/rename returned ok=false")
        result["rename_ok"] = True

        qp_ren = urllib.parse.quote(renamed_path, safe="")
        dl_status, dl_headers, dl_bytes = http_request(
            "GET",
            f"{local_api}/local-api/fs/download?peer={qp_peer}&path={qp_ren}",
            headers=auth,
            timeout=60.0,
        )
        if dl_status != 200:
            raise RuntimeError(f"fs/download status={dl_status}")
        dl_sha = hashlib.sha256(dl_bytes).hexdigest()
        hdr_sha = dl_headers.get("x-content-sha256")
        if dl_sha != expected_sha or (hdr_sha and hdr_sha != expected_sha):
            raise RuntimeError("fs/download sha256 mismatch")
        result["download_ok"] = True
        result["sha256_match"] = True

        del_file = http_json(
            "POST",
            f"{local_api}/local-api/fs/delete",
            payload={"peer": peer_id, "path": renamed_path, "recursive": False},
            token=token,
            timeout=30.0,
        )
        del_dir = http_json(
            "POST",
            f"{local_api}/local-api/fs/delete",
            payload={"peer": peer_id, "path": test_dir, "recursive": True},
            token=token,
            timeout=30.0,
        )
        if del_dir.get("ok"):
            created_dir = None
        result["delete_ok"] = bool(del_file.get("ok") and del_dir.get("ok"))
        result["bytes"] = len(payload)
        result["elapsed_ms"] = int((time.monotonic() - started) * 1000)
        result["ok"] = result["delete_ok"]
    except Exception as exc:  # noqa: BLE001
        result["ok"] = False
        result["error"] = sanitize_text(str(exc), controller_url=ctrl_url, token=token)
        result["elapsed_ms"] = int((time.monotonic() - started) * 1000)
    finally:
        if created_dir is not None:
            try:
                http_json(
                    "POST",
                    f"{local_api}/local-api/fs/delete",
                    payload={"peer": peer_id, "path": created_dir, "recursive": True},
                    token=token,
                    timeout=15.0,
                )
            except Exception:  # noqa: BLE001
                pass
    return result


def verify_safe_power_dry_run(
    local_api: str, token: str, peer_id: str, *, ctrl_url: str
) -> Dict[str, Any]:
    try:
        resp = http_json(
            "POST",
            f"{local_api}/local-api/power",
            payload={
                "peer": peer_id,
                "action": "reboot",
                "delay_secs": 5,
                "confirm_token": "live-matrix-dry-run",
            },
            token=token,
            timeout=20.0,
        )
        res = resp.get("result") or {}
        ok = bool(resp.get("ok") and res.get("accepted") and res.get("dry_run"))
        return {
            "ok": ok,
            "accepted": bool(res.get("accepted")),
            "dry_run": bool(res.get("dry_run")),
        }
    except Exception as exc:  # noqa: BLE001
        return {
            "ok": False,
            "error": sanitize_text(str(exc), controller_url=ctrl_url, token=token),
        }


def probe_tcp_echo(port: int) -> Dict[str, Any]:
    payload = b"p2p-live-tcp-echo:" + secrets.token_bytes(512)
    last_err: Optional[str] = None
    for _ in range(5):
        started = time.monotonic()
        try:
            with socket.create_connection(("127.0.0.1", port), timeout=3.0) as sock:
                sock.settimeout(5.0)
                sock.sendall(payload)
                got = bytearray()
                while len(got) < len(payload):
                    chunk = sock.recv(4096)
                    if not chunk:
                        break
                    got.extend(chunk)
                if bytes(got) == payload:
                    return {
                        "ok": True,
                        "port": port,
                        "bytes": len(payload),
                        "rtt_ms": round((time.monotonic() - started) * 1000.0, 2),
                    }
                last_err = "tcp_echo_mismatch"
        except Exception as exc:  # noqa: BLE001
            last_err = str(exc)
            time.sleep(0.5)
    return {"ok": False, "port": port, "error": last_err or "tcp_echo_failed"}


def probe_udp_echo(port: int) -> Dict[str, Any]:
    payload = b"p2p-live-udp-echo:" + secrets.token_bytes(256)
    last_err: Optional[str] = None
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as sock:
        sock.settimeout(2.0)
        for _ in range(5):
            started = time.monotonic()
            try:
                sock.sendto(payload, ("127.0.0.1", port))
                data, _ = sock.recvfrom(65535)
                if data == payload:
                    return {
                        "ok": True,
                        "port": port,
                        "bytes": len(payload),
                        "rtt_ms": round((time.monotonic() - started) * 1000.0, 2),
                    }
                last_err = "udp_echo_mismatch"
            except Exception as exc:  # noqa: BLE001
                last_err = str(exc)
                time.sleep(0.4)
    return {"ok": False, "port": port, "error": last_err or "udp_echo_failed"}


def write_agent_toml(
    path: Path,
    *,
    device_id: str,
    device_name: str,
    role: str,
    local_api_listen: str,
    fs_sandbox: Path,
    disable_ipv6: bool,
) -> None:
    # Secrets (controller_url, master_token) are NEVER written to disk;
    # they are injected strictly via child process environment variables.
    lines = [
        f"device_id = {json.dumps(device_id)}",
        f"device_name = {json.dumps(device_name)}",
        f"role = {json.dumps(role)}",
        f"local_api_listen = {json.dumps(local_api_listen)}",
        "fs_enabled = true",
        "fs_read_only = false",
        f"fs_allowed_roots = [{json.dumps(str(fs_sandbox))}]",
        "power_enabled = true",
        "power_dry_run = true",
        "tun_enabled = false",
        f"disable_ipv6_discovery = {'true' if disable_ipv6 else 'false'}",
    ]
    path.write_text("\n".join(lines) + "\n", encoding="utf-8")


def main() -> int:
    parser = argparse.ArgumentParser(description="Live P2P punch matrix node runner")
    parser.add_argument("--device-id", required=True)
    parser.add_argument("--device-name", default="")
    parser.add_argument("--role", default="auto")
    parser.add_argument("--disable-ipv6", type=parse_bool, default=True)
    parser.add_argument("--local-api-listen", default="127.0.0.1:18800")
    parser.add_argument("--target-peers", default="")
    parser.add_argument("--fs-peers", default="")
    parser.add_argument("--safe-power-peers", default="")
    parser.add_argument("--tcp-echo-port", type=int, default=0)
    parser.add_argument("--udp-echo-port", type=int, default=0)
    parser.add_argument("--tcp-fwd-port", type=int, default=0)
    parser.add_argument("--udp-fwd-port", type=int, default=0)
    parser.add_argument("--punch-timeout-secs", type=int, default=180)
    parser.add_argument("--hold-secs", type=int, default=90)
    parser.add_argument("--report-out", default="live-matrix-report.json")
    parser.add_argument("--agent-bin", default=None)
    args = parser.parse_args()

    ctrl_url = os.environ.get("LIVE_TEST_CONTROLLER_URL", "").strip().rstrip("/")
    token = os.environ.get("LIVE_TEST_TOKEN", "").strip()
    if not ctrl_url or not token:
        print(
            "ERROR: LIVE_TEST_CONTROLLER_URL and LIVE_TEST_TOKEN environment variables are required.",
            file=sys.stderr,
        )
        return 2

    device_id = args.device_id.strip()
    device_name = (args.device_name or device_id).strip()
    target_peers = [p for p in parse_csv(args.target_peers) if p != device_id]
    fs_peers = [p for p in parse_csv(args.fs_peers) if p != device_id]
    safe_power_peers = [p for p in parse_csv(args.safe_power_peers) if p != device_id]

    agent_bin = find_agent_binary(args.agent_bin)
    tmp_root = Path(tempfile.mkdtemp(prefix=f"p2p-live-{device_id}-"))
    fs_sandbox = tmp_root / "fs_sandbox"
    fs_sandbox.mkdir(parents=True, exist_ok=True)
    agent_toml = tmp_root / "agent.toml"
    agent_log_path = tmp_root / "agent.log"

    local_api = f"http://{args.local_api_listen}"
    started_at = time.monotonic()

    report: Dict[str, Any] = {
        "device_id": device_id,
        "os": platform.system().lower(),
        "arch": platform.machine(),
        "disable_ipv6": args.disable_ipv6,
        "allow_relay": False,
        "target_peers": target_peers,
        "member_registered": False,
        "controller_connected": False,
        "peers": {},
        "direct_fs": {},
        "port_forwarding": {},
        "power": {},
        "errors": [],
    }

    echo = EchoServers(tcp_port=args.tcp_echo_port, udp_port=args.udp_echo_port)
    proc: Optional[subprocess.Popen[str]] = None
    log_file: Optional[Any] = None

    try:
        echo.start()
        report["echo_servers"] = {
            "tcp_port": echo.tcp_port,
            "udp_port": echo.udp_port,
        }
        log(f"Started node '{device_id}' (disable_ipv6={args.disable_ipv6}, echo tcp={echo.tcp_port} udp={echo.udp_port})")

        # Verify controller auth & zero-relay health
        health = http_json("GET", f"{ctrl_url}/api/v1/health", timeout=15.0)
        if not isinstance(health, dict) or not health.get("ok") or health.get("relay_enabled") is not False:
            raise RuntimeError("controller health check failed or relay_enabled != false")
        auth = http_json("POST", f"{ctrl_url}/api/v1/auth/verify", payload={}, token=token, timeout=15.0)
        if not isinstance(auth, dict) or not auth.get("ok"):
            raise RuntimeError("controller auth verification failed")

        # Register member in PUT /api/v1/network before starting agent
        reg_ok, reg_err = register_member_with_retry(
            ctrl_url, token, device_id, device_name, args.role
        )
        report["member_registered"] = reg_ok
        if not reg_ok:
            report["errors"].append(f"member_register: {reg_err}")
            raise RuntimeError(f"failed to register member: {reg_err}")
        log(f"Registered '{device_id}' in controller network config")

        write_agent_toml(
            agent_toml,
            device_id=device_id,
            device_name=device_name,
            role=args.role,
            local_api_listen=args.local_api_listen,
            fs_sandbox=fs_sandbox,
            disable_ipv6=args.disable_ipv6,
        )

        child_env = os.environ.copy()
        child_env["P2P_CONTROLLER_URL"] = ctrl_url
        child_env["P2P_MASTER_TOKEN"] = token
        child_env["RUST_LOG"] = "info"
        if args.disable_ipv6:
            child_env["P2P_DISABLE_IPV6"] = "true"
        else:
            child_env.pop("P2P_DISABLE_IPV6", None)

        log_file = open(agent_log_path, "w", encoding="utf-8")
        creationflags = getattr(subprocess, "CREATE_NEW_PROCESS_GROUP", 0) if os.name == "nt" else 0
        proc = subprocess.Popen(
            [str(agent_bin), "--config", str(agent_toml)],
            stdout=log_file,
            stderr=subprocess.STDOUT,
            text=True,
            env=child_env,
            creationflags=creationflags,
        )

        wait_for_local_health(local_api, timeout=25.0)
        log("Local API healthy; waiting for P2P hole-punching across target peers...")

        # Poll /local-api/status until all target peers connect or punch_timeout_secs expires.
        punch_start = time.monotonic()
        punch_deadline = punch_start + max(10, args.punch_timeout_secs)
        first_connected_ms: Dict[str, int] = {}
        connected_set: set[str] = set()
        last_status: Dict[str, Any] = {}

        while time.monotonic() < punch_deadline:
            if proc.poll() is not None:
                raise RuntimeError(f"p2p-agent exited prematurely with code {proc.returncode}")
            try:
                st = http_json("GET", f"{local_api}/local-api/status", token=token, timeout=5.0)
                if isinstance(st, dict):
                    last_status = st
                    now_ms = int((time.monotonic() - punch_start) * 1000)
                    for link in st.get("links") or []:
                        peer_id = str(link.get("to_device_id") or "")
                        state = str(link.get("state") or "").lower()
                        if peer_id and state == "connected":
                            if peer_id not in first_connected_ms:
                                first_connected_ms[peer_id] = now_ms
                                log(
                                    f"Connected to peer '{peer_id}' "
                                    f"(path={link.get('path_kind')}, rtt_ms={link.get('rtt_ms')}, ttc_ms={now_ms})"
                                )
                            connected_set.add(peer_id)
            except Exception as exc:  # noqa: BLE001
                log(f"status poll warning: {sanitize_text(str(exc), controller_url=ctrl_url, token=token)}")

            if not target_peers and last_status.get("controller_connected"):
                break
            if target_peers and all(p in connected_set for p in target_peers):
                break
            time.sleep(1.0)

        # Refresh final status snapshot (strip all raw endpoints/IPs!).
        try:
            latest = http_json("GET", f"{local_api}/local-api/status", token=token, timeout=5.0)
            if isinstance(latest, dict):
                last_status = latest
        except Exception:  # noqa: BLE001
            pass

        report["controller_connected"] = bool(last_status.get("controller_connected"))
        links_by_peer: Dict[str, Dict[str, Any]] = {}
        for link in last_status.get("links") or []:
            pid = str(link.get("to_device_id") or "")
            if pid:
                links_by_peer[pid] = link

        observed_peers = list(dict.fromkeys(target_peers + list(links_by_peer.keys())))
        for pid in observed_peers:
            link = links_by_peer.get(pid)
            is_conn = (link is not None and str(link.get("state", "")).lower() == "connected") or (
                pid in connected_set
            )
            rtt_val = link.get("rtt_ms") if link else None
            report["peers"][pid] = {
                "connected": is_conn,
                "state": (link.get("state") if link else ("connected" if is_conn else "timeout")),
                "path_kind": (link.get("path_kind") if link else "none"),
                "rtt_ms": round(float(rtt_val), 2) if isinstance(rtt_val, (int, float)) else None,
                "time_to_connect_ms": first_connected_ms.get(pid),
            }

        # Inspect peer capabilities from controller (no IP candidates stored!).
        peer_caps: Dict[str, Dict[str, Any]] = {}
        try:
            devs = http_json("GET", f"{ctrl_url}/api/v1/devices", token=token, timeout=15.0)
            items = devs.get("devices", []) if isinstance(devs, dict) else devs
            if isinstance(items, list):
                for item in items:
                    if isinstance(item, dict) and item.get("device_id"):
                        peer_caps[str(item["device_id"])] = {
                            "os": item.get("os"),
                            "capabilities": item.get("capabilities") or {},
                        }
        except Exception as exc:  # noqa: BLE001
            report["errors"].append(
                f"devices_query: {sanitize_text(str(exc), controller_url=ctrl_url, token=token)}"
            )

        # Direct FS CRUD + Range 206 + SHA-256 checks
        for pid in fs_peers:
            caps = (peer_caps.get(pid) or {}).get("capabilities") or {}
            if caps.get("file_manager") is False:
                report["direct_fs"][pid] = {"skipped": True, "reason": "file_manager_disabled"}
                continue
            if pid not in connected_set:
                report["direct_fs"][pid] = {"ok": False, "error": "peer_not_connected"}
                continue
            log(f"Running Direct FS CRUD + Range 206 + SHA-256 against '{pid}'...")
            fs_res = verify_direct_fs_peer(local_api, token, pid, device_id, ctrl_url=ctrl_url)
            report["direct_fs"][pid] = fs_res
            log(f"Direct FS '{pid}': ok={fs_res.get('ok')} range_206={fs_res.get('range_206_ok')}")

        # Forwarded TCP / UDP echo checks (if configured)
        if args.tcp_fwd_port > 0:
            report["port_forwarding"]["tcp_echo"] = probe_tcp_echo(args.tcp_fwd_port)
        if args.udp_fwd_port > 0:
            report["port_forwarding"]["udp_echo"] = probe_udp_echo(args.udp_fwd_port)

        # Safe dry-run power checks (ONLY for explicitly specified GH mock peers)
        for pid in safe_power_peers:
            if pid not in connected_set:
                report["power"][pid] = {"ok": False, "error": "peer_not_connected"}
                continue
            log(f"Running safe dry-run power check against '{pid}'...")
            report["power"][pid] = verify_safe_power_dry_run(
                local_api, token, pid, ctrl_url=ctrl_url
            )

        # Hold tunnel alive so sibling jobs can finish reverse FS / Power checks.
        if args.hold_secs > 0:
            log(f"Holding tunnel alive for {args.hold_secs}s for sibling peer verification...")
            hold_end = time.monotonic() + args.hold_secs
            while time.monotonic() < hold_end:
                if proc.poll() is not None:
                    report["errors"].append(f"agent_exited_during_hold_code_{proc.returncode}")
                    break
                time.sleep(1.0)

    except Exception as exc:  # noqa: BLE001
        safe_err = sanitize_text(str(exc), controller_url=ctrl_url, token=token)
        report["errors"].append(safe_err)
        log(f"ERROR: {safe_err}")
    finally:
        report["elapsed_ms"] = int((time.monotonic() - started_at) * 1000)

        if proc is not None and proc.poll() is None:
            proc.terminate()
            try:
                proc.wait(timeout=5.0)
            except subprocess.TimeoutExpired:
                proc.kill()
                try:
                    proc.wait(timeout=3.0)
                except subprocess.TimeoutExpired:
                    pass
        if log_file is not None:
            try:
                log_file.close()
            except OSError:
                pass
        echo.stop()

        report_path = Path(args.report_out)
        report_path.parent.mkdir(parents=True, exist_ok=True)
        report_path.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
        log(f"Wrote sanitized matrix report to {report_path}")

        shutil.rmtree(tmp_root, ignore_errors=True)

    # Determine exit code: fail if errors occurred or any target peer failed to connect / FS failed.
    all_connected = all(
        (report["peers"].get(p) or {}).get("connected") is True for p in target_peers
    )
    all_fs_ok = all(
        (res.get("skipped") is True or res.get("ok") is True)
        for res in report["direct_fs"].values()
    )
    all_power_ok = all(res.get("ok") is True for res in report["power"].values())
    all_fwd_ok = all(res.get("ok") is True for res in report["port_forwarding"].values())

    if report["errors"] or not all_connected or not all_fs_ok or not all_power_ok or not all_fwd_ok:
        log(
            f"Matrix run finished with failures: connected={all_connected} "
            f"fs={all_fs_ok} power={all_power_ok} fwd={all_fwd_ok} errors={len(report['errors'])}"
        )
        return 1

    log("Matrix run PASSED all checks!")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
