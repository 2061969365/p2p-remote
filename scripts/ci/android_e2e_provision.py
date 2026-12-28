#!/usr/bin/env python3
"""Provision the host-side rules for the Android background/Doze E2E workflow.

The Android service runs in direct-peer mode and exposes two local forwarders:
  rule_idx 0 -> tcp:47989
  rule_idx 1 -> udp:47999

`SessionManager` assigns host rule indices with `stable_rule_idx`, an FNV-1a
hash modulo 0xFFFD.  These two IDs are chosen so their stable indices are
exactly 0 and 1.  The rules are self-rules on the host (source == target), so
the host does not attempt controller-side punching to a phantom peer while
still populating `host_rule_map` for the accepted direct tunnel.
"""

from __future__ import annotations

import json
import os
import sys
import time
import urllib.error
import urllib.request


BASE = os.environ.get("CONTROLLER_URL", "").rstrip("/")
TOKEN = os.environ.get("MASTER_TOKEN", "")
HOST_ID = os.environ.get("HOST_DEVICE_ID", "ci-linux-host")
TCP_PORT = int(os.environ.get("PROBE_TCP_PORT", "47989"))
UDP_PORT = int(os.environ.get("PROBE_UDP_PORT", "47999"))


def fnv_stable_rule_idx(rule_id: str) -> int:
    value = 0xCBF29CE484222325
    for byte in rule_id.encode("utf-8"):
        value ^= byte
        value = (value * 0x100000001B3) & ((1 << 64) - 1)
    return value % 0xFFFD


TCP_RULE_ID = "wave20-direct-38259"
UDP_RULE_ID = "wave20-direct-41399"


def request(method: str, path: str, body: dict | None = None) -> object:
    data = None
    headers = {"Authorization": f"Bearer {TOKEN}"}
    if body is not None:
        data = json.dumps(body).encode("utf-8")
        headers["Content-Type"] = "application/json"
    req = urllib.request.Request(BASE + path, data=data, headers=headers, method=method)
    with urllib.request.urlopen(req, timeout=15) as resp:
        raw = resp.read()
        return json.loads(raw.decode("utf-8")) if raw else None


def wait_for_host(timeout: float = 90.0) -> None:
    deadline = time.time() + timeout
    last = "no response"
    while time.time() < deadline:
        try:
            devices = request("GET", "/api/v1/devices")
            if isinstance(devices, list):
                match = [d for d in devices if d.get("device_id") == HOST_ID]
                if match and match[0].get("online"):
                    return
                last = f"host online={bool(match and match[0].get('online'))}"
        except (OSError, urllib.error.URLError, json.JSONDecodeError) as exc:
            last = str(exc)
        time.sleep(0.5)
    raise SystemExit(f"host {HOST_ID} did not register online: {last}")


def main() -> int:
    if not BASE or not TOKEN:
        raise SystemExit("CONTROLLER_URL and MASTER_TOKEN are required")
    if fnv_stable_rule_idx(TCP_RULE_ID) != 0 or fnv_stable_rule_idx(UDP_RULE_ID) != 1:
        raise SystemExit("rule IDs no longer hash to direct-forwarder indices 0 and 1")

    wait_for_host()
    config = request("GET", "/api/v1/network")
    if not isinstance(config, dict):
        raise SystemExit("controller returned an unexpected network config")

    config["allow_relay"] = False
    config["allow_file_proxy"] = False
    config["transport_pref"] = "ipv4_only"
    config["mode"] = "port_forward"
    config["port_mappings"] = [
        {
            "id": TCP_RULE_ID,
            "name": "wave20 background TCP probe",
            "preset": None,
            "source_device_id": HOST_ID,
            "target_device_id": HOST_ID,
            "proto": "tcp",
            "listen_addr": f"127.0.0.1:{TCP_PORT}",
            "target_addr": f"127.0.0.1:{TCP_PORT}",
            "enabled": True,
        },
        {
            "id": UDP_RULE_ID,
            "name": "wave20 background UDP probe",
            "preset": None,
            "source_device_id": HOST_ID,
            "target_device_id": HOST_ID,
            "proto": "udp",
            "listen_addr": f"127.0.0.1:{UDP_PORT}",
            "target_addr": f"127.0.0.1:{UDP_PORT}",
            "enabled": True,
        },
    ]

    members = [
        m for m in config.get("members", []) if m.get("device_id") != HOST_ID
    ]
    members.append(
        {
            "device_id": HOST_ID,
            "name": HOST_ID,
            "virtual_ip": None,
            "shared_routes": [],
            "role_hint": None,
        }
    )
    config["members"] = members

    request("PUT", "/api/v1/network", config)
    # The ConfigPush is delivered over the host agent's WebSocket.  Give it a
    # moment to build host_rule_map before the Android direct session starts.
    time.sleep(2.0)
    print(
        f"provisioned host={HOST_ID} tcp_rule={TCP_RULE_ID} udp_rule={UDP_RULE_ID}",
        flush=True,
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
