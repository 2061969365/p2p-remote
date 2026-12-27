#!/usr/bin/env python3
"""Cross-platform (Linux & Windows) zero-relay E2E matrix harness for p2p-remote-public.

Uses Python 3 stdlib only. Drives real `p2p-controller` and `p2p-agent` binaries
to verify:
  - Controller health (`relay_enabled == false`)
  - Direct bidirectional P2P UDP sessions (normal and swapped Host/Guest roles)
  - Multi-agent concurrent registration against one controller
  - TCP echo and UDP echo port mapping across encrypted tunnels
  - File manager RPC E2E (roots, mkdir, 1 MiB upload, list, stat, rename,
    download + exact SHA-256 verification, delete)
  - Power control RPC E2E with `--power-dry-run` (reboot, shutdown, cancel)
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import platform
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


def log(msg: str) -> None:
    ts = time.strftime("%H:%M:%S")
    print(f"[matrix {ts}] {msg}", flush=True)


def find_binary(name: str, explicit: Optional[str]) -> Path:
    if explicit:
        p = Path(explicit).expanduser().resolve()
        if not p.is_file():
            raise FileNotFoundError(f"Binary not found: {p}")
        return p
    filename = f"{name}{EXE_SUFFIX}"
    for profile in ("release", "debug"):
        candidate = REPO_ROOT / "target" / profile / filename
        if candidate.is_file():
            return candidate
    raise FileNotFoundError(
        f"Could not find {filename} in target/release or target/debug. "
        f"Build it first or pass --{name.replace('p2p-', '')}-bin."
    )


def pick_free_tcp_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as s:
        s.bind(("127.0.0.1", 0))
        return int(s.getsockname()[1])


def pick_free_udp_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as s:
        s.bind(("127.0.0.1", 0))
        return int(s.getsockname()[1])


def http_request(
    method: str,
    url: str,
    *,
    body: Optional[bytes] = None,
    headers: Optional[Dict[str, str]] = None,
    timeout: float = 15.0,
) -> Tuple[int, Dict[str, str], bytes]:
    req_headers = dict(headers or {})
    req = urllib.request.Request(url, data=body, headers=req_headers, method=method)
    try:
        with urllib.request.urlopen(req, timeout=timeout) as resp:
            resp_headers = {k.lower(): v for k, v in resp.headers.items()}
            return resp.status, resp_headers, resp.read()
    except urllib.error.HTTPError as e:
        resp_headers = {k.lower(): v for k, v in e.headers.items()}
        return e.code, resp_headers, e.read()


def http_json(
    method: str,
    url: str,
    *,
    payload: Optional[Any] = None,
    token: Optional[str] = None,
    timeout: float = 15.0,
) -> Any:
    headers: Dict[str, str] = {}
    body: Optional[bytes] = None
    if payload is not None:
        body = json.dumps(payload).encode("utf-8")
        headers["Content-Type"] = "application/json"
    if token:
        headers["Authorization"] = f"Bearer {token}"
    status, _, raw = http_request(method, url, body=body, headers=headers, timeout=timeout)
    if status < 200 or status >= 300:
        raise RuntimeError(
            f"HTTP {method} {url} failed with {status}: {raw.decode('utf-8', errors='replace')}"
        )
    if not raw:
        return None
    return json.loads(raw.decode("utf-8"))


def wait_for_http(url: str, timeout: float = 20.0) -> Any:
    deadline = time.monotonic() + timeout
    last_err: Optional[Exception] = None
    while time.monotonic() < deadline:
        try:
            return http_json("GET", url, timeout=2.0)
        except Exception as exc:  # noqa: BLE001
            last_err = exc
            time.sleep(0.15)
    raise TimeoutError(f"Timed out waiting for {url}: {last_err}")


def wait_for_peer_connected(
    local_api: str, peer_id: str, timeout: float = 20.0, token: Optional[str] = None
) -> Dict[str, Any]:
    deadline = time.monotonic() + timeout
    last_status: Any = None
    while time.monotonic() < deadline:
        try:
            st = http_json("GET", f"{local_api}/local-api/status", token=token, timeout=2.0)
            last_status = st
            for link in st.get("links", []):
                if link.get("to_device_id") == peer_id and str(link.get("state", "")).lower() == "connected":
                    return st
        except Exception as exc:  # noqa: BLE001
            last_status = str(exc)
        time.sleep(0.2)
    raise TimeoutError(
        f"Timed out waiting for peer '{peer_id}' on {local_api}; last={last_status}"
    )


def wait_for_devices_online(
    ctrl_url: str, token: str, expected_ids: List[str], timeout: float = 20.0
) -> List[str]:
    deadline = time.monotonic() + timeout
    seen: List[str] = []
    while time.monotonic() < deadline:
        try:
            devs = http_json("GET", f"{ctrl_url}/api/v1/devices", token=token, timeout=2.0)
            if isinstance(devs, dict):
                items = devs.get("devices", [])
            else:
                items = devs
            seen = sorted(
                d["device_id"] for d in items if d.get("online") and "device_id" in d
            )
            if all(eid in seen for eid in expected_ids):
                return seen
        except Exception:  # noqa: BLE001
            pass
        time.sleep(0.25)
    raise TimeoutError(f"Expected online devices {expected_ids}, saw {seen}")


class EchoServers:
    """Loopback TCP and UDP echo servers for port-mapping verification."""

    def __init__(self) -> None:
        self._stop = threading.Event()
        self.tcp_sock = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
        self.tcp_sock.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        self.tcp_sock.bind(("127.0.0.1", 0))
        self.tcp_sock.listen(16)
        self.tcp_sock.settimeout(0.25)
        self.tcp_port = int(self.tcp_sock.getsockname()[1])

        self.udp_sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        self.udp_sock.bind(("127.0.0.1", 0))
        self.udp_sock.settimeout(0.25)
        self.udp_port = int(self.udp_sock.getsockname()[1])

        self._tcp_thread = threading.Thread(target=self._serve_tcp, daemon=True)
        self._udp_thread = threading.Thread(target=self._serve_udp, daemon=True)

    def start(self) -> None:
        self._tcp_thread.start()
        self._udp_thread.start()

    def stop(self) -> None:
        self._stop.set()
        for s in (self.tcp_sock, self.udp_sock):
            try:
                s.close()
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
            t = threading.Thread(target=self._handle_tcp, args=(conn,), daemon=True)
            t.start()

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


class ManagedProcess:
    def __init__(self, name: str, cmd: List[str], env: Optional[Dict[str, str]] = None) -> None:
        self.name = name
        self.cmd = cmd
        self.env = env
        self.proc: Optional[subprocess.Popen[str]] = None
        self.log_file: Optional[Any] = None
        self.log_path: Optional[Path] = None

    def start(self, log_dir: Path) -> None:
        self.log_path = log_dir / f"{self.name}.log"
        self.log_file = open(self.log_path, "w", encoding="utf-8")
        proc_env = os.environ.copy()
        if self.env:
            proc_env.update(self.env)
        creationflags = 0
        if os.name == "nt":
            creationflags = getattr(subprocess, "CREATE_NEW_PROCESS_GROUP", 0)
        self.proc = subprocess.Popen(
            self.cmd,
            stdout=self.log_file,
            stderr=subprocess.STDOUT,
            text=True,
            env=proc_env,
            creationflags=creationflags,
        )

    def stop(self) -> None:
        if self.proc is not None and self.proc.poll() is None:
            self.proc.terminate()
            try:
                self.proc.wait(timeout=5.0)
            except subprocess.TimeoutExpired:
                self.proc.kill()
                try:
                    self.proc.wait(timeout=3.0)
                except subprocess.TimeoutExpired:
                    pass
        if self.log_file is not None:
            try:
                self.log_file.close()
            except OSError:
                pass
            self.log_file = None

    def tail(self, max_chars: int = 2000) -> str:
        if not self.log_path or not self.log_path.is_file():
            return ""
        text = self.log_path.read_text(encoding="utf-8", errors="replace")
        return text[-max_chars:]


def verify_port_mappings(
    ctrl_url: str,
    token: str,
    guest_id: str,
    host_id: str,
    echo: EchoServers,
) -> Dict[str, Any]:
    tcp_listen_port = pick_free_tcp_port()
    udp_listen_port = pick_free_udp_port()

    net_cfg = {
        "mode": "port_forward",
        "virtual_cidr": "10.3.2.0/24",
        "transport_pref": "ipv6_first",
        "udp_fec_k": 4,
        "dense_large_step_window": 256,
        "allow_relay": False,
        "members": [],
        "port_mappings": [
            {
                "id": "e2e-tcp-echo",
                "name": "E2E TCP Echo",
                "preset": None,
                "source_device_id": guest_id,
                "target_device_id": host_id,
                "proto": "tcp",
                "listen_addr": f"127.0.0.1:{tcp_listen_port}",
                "target_addr": f"127.0.0.1:{echo.tcp_port}",
                "enabled": True,
            },
            {
                "id": "e2e-udp-echo",
                "name": "E2E UDP Echo",
                "preset": None,
                "source_device_id": guest_id,
                "target_device_id": host_id,
                "proto": "udp",
                "listen_addr": f"127.0.0.1:{udp_listen_port}",
                "target_addr": f"127.0.0.1:{echo.udp_port}",
                "enabled": True,
            },
        ],
        "updated_at_unix": int(time.time()),
    }
    resp = http_json("PUT", f"{ctrl_url}/api/v1/network", payload=net_cfg, token=token)
    log(f"Pushed port_mappings to controller (pushed_to={resp.get('pushed_to')})")

    # Wait for TCP forwarder listener to come up and echo payload cleanly.
    tcp_payload = b"p2p-matrix-tcp-echo:" + secrets.token_bytes(1024)
    tcp_ok = False
    deadline = time.monotonic() + 15.0
    last_tcp_err: Optional[Exception] = None
    while time.monotonic() < deadline:
        try:
            with socket.create_connection(("127.0.0.1", tcp_listen_port), timeout=2.0) as s:
                s.settimeout(3.0)
                s.sendall(tcp_payload)
                received = bytearray()
                while len(received) < len(tcp_payload):
                    chunk = s.recv(4096)
                    if not chunk:
                        break
                    received.extend(chunk)
                if bytes(received) == tcp_payload:
                    tcp_ok = True
                    break
                raise RuntimeError(f"TCP echo mismatch: got {len(received)} bytes")
        except Exception as exc:  # noqa: BLE001
            last_tcp_err = exc
            time.sleep(0.2)
    if not tcp_ok:
        raise RuntimeError(f"TCP port mapping echo failed: {last_tcp_err}")

    # Verify UDP forwarder echo.
    udp_payload = b"p2p-matrix-udp-echo:" + secrets.token_bytes(512)
    udp_ok = False
    last_udp_err: Optional[Exception] = None
    deadline = time.monotonic() + 15.0
    while time.monotonic() < deadline:
        try:
            with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as s:
                s.settimeout(1.5)
                s.sendto(udp_payload, ("127.0.0.1", udp_listen_port))
                data, _ = s.recvfrom(65535)
                if data == udp_payload:
                    udp_ok = True
                    break
                raise RuntimeError(f"UDP echo mismatch: got {len(data)} bytes")
        except Exception as exc:  # noqa: BLE001
            last_udp_err = exc
            time.sleep(0.2)
    if not udp_ok:
        raise RuntimeError(f"UDP port mapping echo failed: {last_udp_err}")

    return {
        "tcp_echo_ok": True,
        "tcp_bytes": len(tcp_payload),
        "udp_echo_ok": True,
        "udp_bytes": len(udp_payload),
    }


def auth_headers(token: Optional[str], extra: Optional[Dict[str, str]] = None) -> Dict[str, str]:
    headers: Dict[str, str] = dict(extra or {})
    if token:
        headers["Authorization"] = f"Bearer {token}"
    return headers


def verify_file_manager(
    local_api: str, peer_id: str, host_root: Path, token: Optional[str] = None
) -> Dict[str, Any]:
    qp_peer = urllib.parse.quote(peer_id, safe="")

    # 1. list_roots
    roots_resp = http_json("GET", f"{local_api}/local-api/fs/roots?peer={qp_peer}", token=token)
    if not roots_resp.get("ok") or not roots_resp.get("roots"):
        raise RuntimeError(f"fs/roots failed: {roots_resp}")

    # 2. mkdir
    sub_dir = str(host_root / "matrix_sub")
    mkdir_resp = http_json(
        "POST",
        f"{local_api}/local-api/fs/mkdir",
        payload={"peer": peer_id, "path": sub_dir},
        token=token,
    )
    if not mkdir_resp.get("ok"):
        raise RuntimeError(f"fs/mkdir failed: {mkdir_resp}")

    # 3. upload 1 MiB random file
    data = secrets.token_bytes(1024 * 1024)
    expected_sha = hashlib.sha256(data).hexdigest()
    orig_path = str(host_root / "matrix_sub" / "payload.bin")
    renamed_path = str(host_root / "matrix_sub" / "payload-renamed.bin")
    qp_orig = urllib.parse.quote(orig_path, safe="")
    status, _, raw = http_request(
        "POST",
        f"{local_api}/local-api/fs/upload?peer={qp_peer}&path={qp_orig}",
        body=data,
        headers=auth_headers(token, {"Content-Type": "application/octet-stream"}),
        timeout=60.0,
    )
    if status != 200:
        raise RuntimeError(f"fs/upload failed ({status}): {raw.decode('utf-8', errors='replace')}")
    up_json = json.loads(raw.decode("utf-8"))
    if not up_json.get("ok") or up_json.get("sha256") != expected_sha:
        raise RuntimeError(f"fs/upload verification failed: {up_json}")

    # 4. list_dir
    qp_dir = urllib.parse.quote(sub_dir, safe="")
    list_resp = http_json(
        "GET", f"{local_api}/local-api/fs/list?peer={qp_peer}&path={qp_dir}", token=token
    )
    names = [e.get("name") for e in list_resp.get("entries", [])]
    if "payload.bin" not in names:
        raise RuntimeError(f"fs/list missing payload.bin: {names}")

    # 5. stat
    stat_resp = http_json(
        "GET", f"{local_api}/local-api/fs/stat?peer={qp_peer}&path={qp_orig}", token=token
    )
    entry = stat_resp.get("entry", {})
    if entry.get("size") != len(data):
        raise RuntimeError(f"fs/stat size mismatch: {entry}")

    # 6. rename
    ren_resp = http_json(
        "POST",
        f"{local_api}/local-api/fs/rename",
        payload={"peer": peer_id, "from": orig_path, "to": renamed_path},
        token=token,
    )
    if not ren_resp.get("ok"):
        raise RuntimeError(f"fs/rename failed: {ren_resp}")

    # 7. download and verify exact SHA-256
    qp_ren = urllib.parse.quote(renamed_path, safe="")
    dl_status, dl_headers, dl_bytes = http_request(
        "GET",
        f"{local_api}/local-api/fs/download?peer={qp_peer}&path={qp_ren}",
        headers=auth_headers(token),
        timeout=60.0,
    )
    if dl_status != 200:
        raise RuntimeError(
            f"fs/download failed ({dl_status}): {dl_bytes.decode('utf-8', errors='replace')}"
        )
    dl_sha = hashlib.sha256(dl_bytes).hexdigest()
    hdr_sha = dl_headers.get("x-content-sha256")
    if dl_sha != expected_sha or (hdr_sha and hdr_sha != expected_sha):
        raise RuntimeError(
            f"SHA-256 mismatch: expected={expected_sha}, got={dl_sha}, hdr={hdr_sha}"
        )

    # 8. delete
    del_resp = http_json(
        "POST",
        f"{local_api}/local-api/fs/delete",
        payload={"peer": peer_id, "path": renamed_path, "recursive": False},
        token=token,
    )
    if not del_resp.get("ok"):
        raise RuntimeError(f"fs/delete failed: {del_resp}")

    return {
        "ops_verified": [
            "list_roots",
            "mkdir",
            "upload_1mib",
            "list_dir",
            "stat",
            "rename",
            "download_sha256",
            "delete",
        ],
        "bytes": len(data),
        "sha256": expected_sha,
    }


def detect_peer_os(
    local_api: str,
    peer_id: str,
    *,
    token: Optional[str] = None,
    peer_meta: Optional[Dict[str, Any]] = None,
) -> str:
    """Determine remote peer OS from peer metadata or fs_roots (never local platform.system())."""
    if peer_meta and peer_meta.get("os"):
        return str(peer_meta["os"]).strip().lower()
    qp_peer = urllib.parse.quote(peer_id, safe="")
    try:
        roots_resp = http_json(
            "GET", f"{local_api}/local-api/fs/roots?peer={qp_peer}", token=token, timeout=10.0
        )
        roots = roots_resp.get("roots", []) if isinstance(roots_resp, dict) else []
        for root in roots:
            r = str(root).strip()
            if len(r) >= 2 and r[0].isalpha() and r[1] == ":":
                return "windows"
        if roots:
            return "linux"
    except Exception:  # noqa: BLE001
        pass
    return "unknown"


def verify_power_dry_run(
    local_api: str,
    peer_id: str,
    *,
    token: Optional[str] = None,
    peer_os: Optional[str] = None,
    peer_meta: Optional[Dict[str, Any]] = None,
) -> Dict[str, Any]:
    resolved_os = (peer_os or "").strip().lower() or detect_peer_os(
        local_api, peer_id, token=token, peer_meta=peer_meta
    )
    if resolved_os == "windows":
        is_win = True
    elif resolved_os in ("linux", "macos", "android", "unix"):
        is_win = False
    else:
        raise RuntimeError(
            f"Unable to determine remote peer OS for '{peer_id}' (got '{resolved_os}')"
        )
    cases = [
        ("reboot", 5, "shutdown /r /t 5" if is_win else "shutdown -r"),
        ("shutdown", 5, "shutdown /s /t 5" if is_win else "shutdown -h"),
        ("cancel", 0, "shutdown /a" if is_win else "shutdown -c"),
    ]
    results: Dict[str, Any] = {}
    for action, delay, expected_substr in cases:
        resp = http_json(
            "POST",
            f"{local_api}/local-api/power",
            payload={
                "peer": peer_id,
                "action": action,
                "delay_secs": delay,
                "confirm_token": f"ci-confirm-{action}",
            },
            token=token,
        )
        res = resp.get("result", {})
        if not resp.get("ok") or not res.get("accepted") or not res.get("dry_run"):
            raise RuntimeError(f"power {action} invalid response: {resp}")
        cmd_str = str(res.get("executed_command", ""))
        if expected_substr not in cmd_str:
            raise RuntimeError(
                f"power {action} command mismatch: expected '{expected_substr}' in '{cmd_str}'"
            )
        results[action] = cmd_str
    return results


def spawn_agent(
    procs: List[ManagedProcess],
    log_dir: Path,
    agent_bin: Path,
    *,
    name: str,
    ctrl_url: str,
    token: str,
    device_id: str,
    api_port: int,
    direct_bind: str,
    direct_peer: str,
    direct_role: str,
    direct_peer_id: str,
    fs_root: Optional[Path] = None,
    power_dry_run: bool = True,
) -> ManagedProcess:
    cmd = [
        str(agent_bin),
        "--controller",
        ctrl_url,
        "--token",
        token,
        "--device-id",
        device_id,
        "--name",
        device_id,
        "--local-api",
        f"127.0.0.1:{api_port}",
        "--direct-bind",
        direct_bind,
        "--direct-peer",
        direct_peer,
        "--direct-role",
        direct_role,
        "--direct-peer-id",
        direct_peer_id,
    ]
    if power_dry_run:
        cmd.append("--power-dry-run")
    if fs_root is not None:
        cmd.extend(["--fs-root", str(fs_root)])
    proc = ManagedProcess(name, cmd, env={"RUST_LOG": "info"})
    proc.start(log_dir)
    procs.append(proc)
    return proc


def run_local_matrix(args: argparse.Namespace) -> Dict[str, Any]:
    controller_bin = find_binary("p2p-controller", args.controller_bin)
    agent_bin = find_binary("p2p-agent", args.agent_bin)
    tmp_root = Path(tempfile.mkdtemp(prefix="p2p-matrix-"))
    log_dir = tmp_root / "logs"
    log_dir.mkdir(parents=True, exist_ok=True)
    host1_root = tmp_root / "host1_root"
    host1_root.mkdir(parents=True, exist_ok=True)
    host2_root = tmp_root / "host2_root"
    host2_root.mkdir(parents=True, exist_ok=True)

    procs: List[ManagedProcess] = []
    echo = EchoServers()
    started = time.monotonic()

    try:
        echo.start()

        ctrl_port = pick_free_tcp_port()
        ctrl_url = f"http://127.0.0.1:{ctrl_port}"
        token = f"ci-tok-{secrets.token_hex(12)}"
        db_path = tmp_root / "controller.db"

        log(f"Starting p2p-controller on {ctrl_url}")
        ctrl_proc = ManagedProcess(
            "controller",
            [
                str(controller_bin),
                "--listen",
                f"127.0.0.1:{ctrl_port}",
                "--db",
                str(db_path),
                "--master-token",
                token,
                "--public-url",
                ctrl_url,
            ],
            env={"RUST_LOG": "info"},
        )
        ctrl_proc.start(log_dir)
        procs.append(ctrl_proc)

        health = wait_for_http(f"{ctrl_url}/api/v1/health", timeout=20.0)
        if not health.get("ok") or health.get("relay_enabled") is not False:
            raise RuntimeError(f"Controller health invariant failed: {health}")
        log(f"Controller health OK: {health}")

        # Pair 1 (forward direction): host-01 <-> guest-01
        h1_udp = pick_free_udp_port()
        g1_udp = pick_free_udp_port()
        h1_api_port = pick_free_tcp_port()
        g1_api_port = pick_free_tcp_port()

        spawn_agent(
            procs,
            log_dir,
            agent_bin,
            name="host-01",
            ctrl_url=ctrl_url,
            token=token,
            device_id="host-01",
            api_port=h1_api_port,
            direct_bind=f"127.0.0.1:{h1_udp}",
            direct_peer=f"127.0.0.1:{g1_udp}",
            direct_role="host",
            direct_peer_id="guest-01",
            fs_root=host1_root,
        )
        spawn_agent(
            procs,
            log_dir,
            agent_bin,
            name="guest-01",
            ctrl_url=ctrl_url,
            token=token,
            device_id="guest-01",
            api_port=g1_api_port,
            direct_bind=f"127.0.0.1:{g1_udp}",
            direct_peer=f"127.0.0.1:{h1_udp}",
            direct_role="guest",
            direct_peer_id="host-01",
        )

        # Pair 2 (swapped/bidirectional roles): host-02 <-> guest-02
        h2_udp = pick_free_udp_port()
        g2_udp = pick_free_udp_port()
        h2_api_port = pick_free_tcp_port()
        g2_api_port = pick_free_tcp_port()

        spawn_agent(
            procs,
            log_dir,
            agent_bin,
            name="host-02",
            ctrl_url=ctrl_url,
            token=token,
            device_id="host-02",
            api_port=h2_api_port,
            direct_bind=f"127.0.0.1:{h2_udp}",
            direct_peer=f"127.0.0.1:{g2_udp}",
            direct_role="host",
            direct_peer_id="guest-02",
            fs_root=host2_root,
        )
        spawn_agent(
            procs,
            log_dir,
            agent_bin,
            name="guest-02",
            ctrl_url=ctrl_url,
            token=token,
            device_id="guest-02",
            api_port=g2_api_port,
            direct_bind=f"127.0.0.1:{g2_udp}",
            direct_peer=f"127.0.0.1:{h2_udp}",
            direct_role="guest",
            direct_peer_id="host-02",
        )

        g1_api = f"http://127.0.0.1:{g1_api_port}"
        g2_api = f"http://127.0.0.1:{g2_api_port}"
        h1_api = f"http://127.0.0.1:{h1_api_port}"
        h2_api = f"http://127.0.0.1:{h2_api_port}"

        log("Waiting for direct UDP tunnels (forward + reverse pairs)...")
        wait_for_peer_connected(g1_api, "host-01", token=token)
        wait_for_peer_connected(h1_api, "guest-01", token=token)
        wait_for_peer_connected(g2_api, "host-02", token=token)
        wait_for_peer_connected(h2_api, "guest-02", token=token)

        online_devices = wait_for_devices_online(
            ctrl_url, token, ["host-01", "guest-01", "host-02", "guest-02"]
        )
        log(f"All 4 agents online on controller: {online_devices}")

        devices_resp = http_json("GET", f"{ctrl_url}/api/v1/devices", token=token)
        device_items = devices_resp.get("devices", []) if isinstance(devices_resp, dict) else devices_resp
        device_meta = {d["device_id"]: d for d in device_items if isinstance(d, dict) and "device_id" in d}

        log("Verifying TCP + UDP echo port mapping over Pair 1...")
        pm_res = verify_port_mappings(ctrl_url, token, "guest-01", "host-01", echo)

        log("Verifying File Manager RPC E2E (1 MiB SHA-256) on Pair 1...")
        fs_res = verify_file_manager(g1_api, "host-01", host1_root, token=token)

        log("Verifying Power Control dry-run RPC E2E on Pair 1...")
        pw_res = verify_power_dry_run(
            g1_api, "host-01", token=token, peer_meta=device_meta.get("host-01")
        )

        log("Verifying reverse direction (Pair 2 swapped roles) FS + Power...")
        fs_rev_res = verify_file_manager(g2_api, "host-02", host2_root, token=token)
        pw_rev_res = verify_power_dry_run(
            g2_api, "host-02", token=token, peer_meta=device_meta.get("host-02")
        )

        elapsed = round(time.monotonic() - started, 3)
        return {
            "ok": True,
            "mode": "local-matrix",
            "os": platform.system().lower(),
            "arch": platform.machine(),
            "elapsed_secs": elapsed,
            "controller_health": health,
            "online_devices": online_devices,
            "bidirectional_pairs_verified": 2,
            "port_mappings": pm_res,
            "file_manager_forward": fs_res,
            "power_dry_run_forward": pw_res,
            "file_manager_reverse": fs_rev_res,
            "power_dry_run_reverse": pw_rev_res,
        }
    except Exception:
        for p in procs:
            tail = p.tail()
            if tail:
                print(f"--- tail({p.name}) ---\n{tail}\n--- end({p.name}) ---", file=sys.stderr)
        raise
    finally:
        echo.stop()
        for p in reversed(procs):
            p.stop()
        shutil.rmtree(tmp_root, ignore_errors=True)


def run_cross_peer(args: argparse.Namespace) -> Dict[str, Any]:
    agent_bin = find_binary("p2p-agent", args.agent_bin)
    tmp_root = Path(tempfile.mkdtemp(prefix="p2p-cross-"))
    log_dir = tmp_root / "logs"
    log_dir.mkdir(parents=True, exist_ok=True)
    host_root = tmp_root / "host_root"
    host_root.mkdir(parents=True, exist_ok=True)

    api_port = pick_free_tcp_port()
    local_api = f"http://127.0.0.1:{api_port}"
    peer_id = "cross-guest" if args.role == "host" else "cross-host"
    self_id = "cross-host" if args.role == "host" else "cross-guest"

    cmd = [
        str(agent_bin),
        "--device-id",
        self_id,
        "--name",
        self_id,
        "--local-api",
        f"127.0.0.1:{api_port}",
        "--direct-bind",
        args.direct_bind,
        "--direct-peer",
        args.direct_peer,
        "--direct-role",
        args.role,
        "--direct-peer-id",
        peer_id,
        "--psk",
        args.psk,
        "--power-dry-run",
    ]
    if args.token:
        cmd.extend(["--token", args.token])
    if args.role == "host":
        cmd.extend(["--fs-root", str(host_root)])

    api_token = args.token or None
    proc = ManagedProcess(f"cross-{args.role}", cmd, env={"RUST_LOG": "info"})
    try:
        proc.start(log_dir)
        wait_for_peer_connected(local_api, peer_id, timeout=args.timeout, token=api_token)
        result: Dict[str, Any] = {
            "ok": True,
            "mode": "cross-peer",
            "role": args.role,
            "os": platform.system().lower(),
            "peer_id": peer_id,
        }
        if args.role == "guest":
            peer_os = args.peer_os or detect_peer_os(local_api, peer_id, token=api_token)
            result["peer_os"] = peer_os
            result["power_dry_run"] = verify_power_dry_run(
                local_api, peer_id, token=api_token, peer_os=peer_os
            )
        return result
    finally:
        proc.stop()
        shutil.rmtree(tmp_root, ignore_errors=True)


def parse_args() -> argparse.Namespace:
    parser = argparse.ArgumentParser(description="p2p-remote-public cross-OS E2E matrix runner")
    parser.add_argument(
        "--mode",
        choices=("local-matrix", "cross-peer"),
        default="local-matrix",
        help="Execution mode",
    )
    parser.add_argument("--controller-bin", default=None, help="Path to p2p-controller binary")
    parser.add_argument("--agent-bin", default=None, help="Path to p2p-agent binary")
    parser.add_argument("--report", default=None, help="Write JSON summary report to this path")
    # cross-peer flags
    parser.add_argument("--role", choices=("host", "guest"), default="host")
    parser.add_argument("--direct-bind", default="0.0.0.0:19100")
    parser.add_argument("--direct-peer", default="127.0.0.1:19101")
    parser.add_argument("--psk", default="")
    parser.add_argument("--token", default=os.environ.get("P2P_MASTER_TOKEN", ""))
    parser.add_argument("--peer-os", default="", help="Remote peer OS hint for cross-peer mode")
    parser.add_argument("--timeout", type=float, default=30.0)
    return parser.parse_args()


def main() -> int:
    args = parse_args()
    if args.mode == "cross-peer":
        if not args.psk:
            raise ValueError("--psk is required in --mode cross-peer")
        report = run_cross_peer(args)
    else:
        report = run_local_matrix(args)

    encoded = json.dumps(report, indent=2, sort_keys=True)
    print(encoded)
    if args.report:
        out_path = Path(args.report)
        out_path.parent.mkdir(parents=True, exist_ok=True)
        out_path.write_text(encoded + "\n", encoding="utf-8")
        log(f"Wrote report to {out_path}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
