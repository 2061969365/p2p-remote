#!/usr/bin/env python3
"""Loopback mock Sunshine server for the Android background/Doze E2E workflow.

The host agent forwards the two self-rules provisioned by
scripts/ci/android_e2e_provision.py to 127.0.0.1:47989 (TCP) and
127.0.0.1:47999 (UDP).  The Android emulator probes those ports through the
encrypted tunnel while the app is backgrounded and in Doze.
"""

from __future__ import annotations

import os
import socket
import threading
import time


TCP_PORT = int(os.environ.get("MOCK_SUNSHINE_TCP_PORT", "47989"))
UDP_PORT = int(os.environ.get("MOCK_SUNSHINE_UDP_PORT", "47999"))


def serve_tcp() -> None:
    srv = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    srv.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    srv.bind(("127.0.0.1", TCP_PORT))
    srv.listen(64)
    while True:
        conn, _addr = srv.accept()
        threading.Thread(target=echo_tcp, args=(conn,), daemon=True).start()


def echo_tcp(conn: socket.socket) -> None:
    try:
        while True:
            data = conn.recv(4096)
            if not data:
                break
            conn.sendall(data)
    except OSError:
        pass
    finally:
        try:
            conn.close()
        except OSError:
            pass


def serve_udp() -> None:
    sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    sock.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    sock.bind(("127.0.0.1", UDP_PORT))
    while True:
        data, addr = sock.recvfrom(65535)
        sock.sendto(data, addr)


def main() -> None:
    threading.Thread(target=serve_tcp, daemon=True).start()
    threading.Thread(target=serve_udp, daemon=True).start()
    print(
        f"mock-sunshine ready tcp=127.0.0.1:{TCP_PORT} udp=127.0.0.1:{UDP_PORT}",
        flush=True,
    )
    while True:
        time.sleep(3600)


if __name__ == "__main__":
    main()
