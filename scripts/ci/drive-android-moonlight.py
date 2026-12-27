#!/usr/bin/env python3
"""Drive Moonlight Android on an emulator alongside P2pE2eInstrumentedTest.

Stdlib-only cross-platform Python 3 script.
Reads LIVE_TEST_CONTROLLER_URL, LIVE_TEST_TOKEN, TARGET_PEER, PIN_REMOTE_PATH
from environment variables (never printed or persisted verbatim).
"""

from __future__ import annotations

import argparse
import json
import os
import re
import subprocess
import sys
import time
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path
from typing import Any, Callable

LOGCAT_KEEP_RE = re.compile(
    r"Limelight|RtspConnection|NvConnection|ENet|VideoDecoder|MediaCodec|"
    r"AudioRenderer|ControlStream|P2pNative|error|Error|Exception|FPS|frame|connected",
    re.IGNORECASE,
)
IPV4_RE = re.compile(r"\b(?:\d{1,3}\.){3}\d{1,3}\b")
BOUNDS_RE = re.compile(r"\[(\d+),(\d+)\]\[(\d+),(\d+)\]")
PIN_RE = re.compile(r"\b(\d{4})\b")


def sanitize_text(text: str, controller_url: str, token: str) -> str:
    out = text
    if token:
        out = out.replace(token, "[REDACTED_TOKEN]")
    if controller_url:
        out = out.replace(controller_url, "[REDACTED_URL]")
    # Preserve loopback 127.0.0.1 in logs while redacting other IPv4 addresses.
    def _mask_ip(match: re.Match[str]) -> str:
        ip = match.group(0)
        if ip.startswith("127.") or ip == "0.0.0.0":
            return ip
        return "[REDACTED_IP]"

    out = IPV4_RE.sub(_mask_ip, out)
    return out


def run_adb(args: list[str], timeout: int = 30, check: bool = False) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        ["adb", *args],
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
        timeout=timeout,
        check=check,
    )


def screencap(out_path: Path) -> bool:
    try:
        proc = subprocess.run(
            ["adb", "exec-out", "screencap", "-p"],
            capture_output=True,
            timeout=20,
            check=False,
        )
        if proc.returncode == 0 and proc.stdout:
            out_path.write_bytes(proc.stdout)
            return True
    except Exception:
        pass
    return False


def get_screen_size() -> tuple[int, int]:
    try:
        proc = run_adb(["shell", "wm", "size"], timeout=10)
        m = re.search(r"(\d+)x(\d+)", proc.stdout or "")
        if m:
            return int(m.group(1)), int(m.group(2))
    except Exception:
        pass
    return 1080, 1920


def normalize_ui_nodes(raw_nodes: list[Any]) -> list[dict[str, Any]]:
    normalized: list[dict[str, Any]] = []
    for item in raw_nodes:
        if not isinstance(item, dict):
            continue
        try:
            left = int(item.get("left", 0))
            top = int(item.get("top", 0))
            right = int(item.get("right", 0))
            bottom = int(item.get("bottom", 0))
        except Exception:
            continue
        normalized.append(
            {
                "text": str(item.get("text") or ""),
                "desc": str(item.get("desc") or ""),
                "id": str(item.get("id") or ""),
                "class": str(item.get("cls") or item.get("class") or ""),
                "clickable": bool(item.get("clickable", False)),
                "enabled": bool(item.get("enabled", True)),
                "bounds": f"[{left},{top}][{right},{bottom}]",
                "left": left,
                "top": top,
                "right": right,
                "bottom": bottom,
            }
        )
    return normalized


def dump_ui_nodes(save_path: Path | None = None, timeout_secs: float = 5.0) -> list[dict[str, Any]] | None:
    req_path = "/sdcard/Download/ui-dump.req"
    json_paths = (
        "/sdcard/Download/ui-dump.json",
        "/sdcard/Android/data/com.p2premote.app/files/ui-dump.json",
    )
    try:
        run_adb(["shell", "rm", "-f", *json_paths], timeout=10)
        run_adb(["shell", "touch", req_path], timeout=10)
        deadline = time.time() + timeout_secs
        while time.time() < deadline:
            for candidate in json_paths:
                proc = run_adb(["shell", "cat", candidate], timeout=10)
                if proc.returncode != 0:
                    continue
                raw = (proc.stdout or "").strip()
                if not raw.startswith("["):
                    continue
                try:
                    parsed = json.loads(raw)
                except Exception:
                    continue
                if isinstance(parsed, list):
                    nodes = normalize_ui_nodes(parsed)
                    if save_path is not None:
                        save_path.write_text(json.dumps(nodes, indent=2), encoding="utf-8")
                    return nodes
            time.sleep(0.15)
    except Exception:
        return None
    return None


def parse_bounds_center(bounds_str: str) -> tuple[int, int] | None:
    m = BOUNDS_RE.search(bounds_str or "")
    if not m:
        return None
    x1, y1, x2, y2 = (int(m.group(1)), int(m.group(2)), int(m.group(3)), int(m.group(4)))
    if x2 <= x1 or y2 <= y1:
        return None
    return (x1 + x2) // 2, (y1 + y2) // 2


def tap(x: int, y: int) -> None:
    run_adb(["shell", "input", "tap", str(x), str(y)], timeout=10)


def find_node(nodes: list[dict[str, Any]], predicate: Callable[[dict[str, Any]], bool]) -> dict[str, Any] | None:
    for node in nodes:
        if predicate(node):
            return node
    return None


def upload_pin(controller_url: str, token: str, target_peer: str, remote_path: str, pin: str) -> tuple[bool, int, str]:
    clean_base = controller_url.rstrip("/")
    q_peer = urllib.parse.quote(target_peer, safe="")
    q_path = urllib.parse.quote(remote_path, safe="")
    url = f"{clean_base}/api/v1/proxy-fs/upload?device={q_peer}&path={q_path}"
    req = urllib.request.Request(
        url,
        data=pin.encode("utf-8"),
        method="POST",
        headers={
            "Authorization": f"Bearer {token}",
            "Content-Type": "application/octet-stream",
        },
    )
    try:
        with urllib.request.urlopen(req, timeout=20) as resp:
            return True, resp.status, "ok"
    except urllib.error.HTTPError as exc:
        return False, exc.code, f"http_{exc.code}"
    except Exception as exc:
        return False, 0, sanitize_text(str(exc), controller_url, token)[:160]


def read_remote_json(device_path: str) -> dict[str, Any] | None:
    proc = run_adb(["shell", "cat", device_path], timeout=10)
    if proc.returncode != 0:
        return None
    raw = proc.stdout.strip()
    if not raw.startswith("{"):
        return None
    try:
        return json.loads(raw)
    except Exception:
        return None


def main() -> int:
    parser = argparse.ArgumentParser(description="Drive Moonlight Android on emulator over P2P tunnel")
    parser.add_argument("--out-dir", default="moonlight-artifacts", help="Directory for screenshots, logs, and summary JSON")
    parser.add_argument("--ready-timeout", type=int, default=180, help="Seconds to wait for p2p-tunnel-ready.json")
    parser.add_argument("--stream-secs", type=int, default=20, help="Seconds to stream after launching Desktop")
    args = parser.parse_args()

    out_dir = Path(args.out_dir)
    out_dir.mkdir(parents=True, exist_ok=True)

    controller_url = os.environ.get("LIVE_TEST_CONTROLLER_URL", "").strip()
    token = os.environ.get("LIVE_TEST_TOKEN", "").strip()
    target_peer = os.environ.get("TARGET_PEER", "02-win-home").strip()
    pin_remote_path = os.environ.get("PIN_REMOTE_PATH", r"C:\Temp\wave13-pin\moonlight-pin.txt").strip()

    summary: dict[str, Any] = {
        "target_peer": target_peer,
        "ready_timeout_secs": args.ready_timeout,
        "stream_secs": args.stream_secs,
        "steps": {},
        "tunnel_ready": None,
        "tunnel_final": None,
        "pin_uploaded": False,
        "logcat_matched_lines": 0,
    }
    raw_logcat_path = out_dir / "moonlight-logcat-raw.txt"
    sanitized_logcat_path = out_dir / "moonlight-logcat.txt"
    logcat_proc: subprocess.Popen[bytes] | None = None
    raw_logcat_fh = None

    try:
        # 1. Wait for /sdcard/Download/p2p-tunnel-ready.json (ready == true).
        deadline = time.time() + args.ready_timeout
        ready_data: dict[str, Any] | None = None
        while time.time() < deadline:
            candidate = read_remote_json("/sdcard/Download/p2p-tunnel-ready.json")
            if candidate is None:
                candidate = read_remote_json("/sdcard/Android/data/com.p2premote.app/files/p2p-tunnel-ready.json")
            if candidate is not None and candidate.get("ready") is True:
                ready_data = candidate
                break
            time.sleep(2)

        screencap(out_dir / "01-tunnel-ready.png")
        summary["tunnel_ready"] = ready_data
        summary["steps"]["tunnel_ready"] = {"ok": ready_data is not None}
        if ready_data is None:
            print("[driver] Tunnel did not report ready=true within timeout", file=sys.stderr)
            return 1

        # 2. Clear logcat and start background capture.
        run_adb(["logcat", "-c"], timeout=10)
        raw_logcat_fh = open(raw_logcat_path, "wb")
        logcat_proc = subprocess.Popen(
            ["adb", "logcat", "-v", "time"],
            stdout=raw_logcat_fh,
            stderr=subprocess.DEVNULL,
        )

        # 3. Launch Moonlight Android.
        start_proc = run_adb(["shell", "am", "start", "-n", "com.limelight/.PcView"], timeout=20)
        if start_proc.returncode != 0 or "Error" in start_proc.stdout or "Error" in start_proc.stderr:
            run_adb(["shell", "monkey", "-p", "com.limelight", "1"], timeout=20)
        time.sleep(4)
        screencap(out_dir / "02-moonlight-launched.png")
        summary["steps"]["launch_moonlight"] = {"ok": True}

        # 4. Click + / "Add PC manually" and enter 127.0.0.1:47989.
        screen_w, screen_h = get_screen_size()
        add_ok = False
        nodes = dump_ui_nodes(out_dir / "ui-02-launched.json")
        if nodes is not None:
            add_node = find_node(
                nodes,
                lambda a: (
                    "add" in a.get("id", "").lower()
                    or "add" in a.get("desc", "").lower()
                    or "add pc" in a.get("text", "").lower()
                    or a.get("text", "").strip() == "+"
                ),
            )
            if add_node is None:
                # Fallback: top-right clickable node (x > width*0.75 and y < height*0.18).
                best: tuple[int, int, int] | None = None
                for a in nodes:
                    if not a.get("clickable"):
                        continue
                    c = parse_bounds_center(a.get("bounds", ""))
                    if c is None:
                        continue
                    cx, cy = c
                    if cx > screen_w * 0.75 and cy < screen_h * 0.18:
                        score = cx - cy
                        if best is None or score > best[0]:
                            best = (score, cx, cy)
                if best is not None:
                    tap(best[1], best[2])
                    add_ok = True
            else:
                center = parse_bounds_center(add_node.get("bounds", ""))
                if center is not None:
                    tap(center[0], center[1])
                    add_ok = True

        time.sleep(1.5)
        if add_ok:
            dlg_nodes = dump_ui_nodes(out_dir / "ui-02b-add-dialog.json")
            if dlg_nodes is not None:
                edit_node = find_node(
                    dlg_nodes,
                    lambda a: "edittext" in a.get("class", "").lower(),
                )
                if edit_node is not None:
                    edit_center = parse_bounds_center(edit_node.get("bounds", ""))
                    if edit_center is not None:
                        tap(edit_center[0], edit_center[1])
                        time.sleep(0.4)
            run_adb(["shell", "input", "text", "127.0.0.1:47989"], timeout=15)
            time.sleep(0.6)
            dlg_nodes_after = dump_ui_nodes(out_dir / "ui-02c-add-dialog-filled.json") or dlg_nodes
            tapped_ok = False
            if dlg_nodes_after is not None:
                ok_node = find_node(
                    dlg_nodes_after,
                    lambda a: (
                        "button1" in a.get("id", "").lower()
                        or a.get("text", "").strip().lower() in {"ok", "add", "confirm"}
                    ),
                )
                if ok_node is not None:
                    center = parse_bounds_center(ok_node.get("bounds", ""))
                    if center is not None:
                        tap(center[0], center[1])
                        tapped_ok = True
            if not tapped_ok:
                run_adb(["shell", "input", "keyevent", "66"], timeout=10)
        summary["steps"]["add_pc_manual"] = {"ok": add_ok}

        # 5. Wait up to 25s for PC card/entry to appear and tap it.
        pc_center: tuple[int, int] | None = None
        pc_deadline = time.time() + 25
        while time.time() < pc_deadline:
            time.sleep(2)
            nodes = dump_ui_nodes(out_dir / "ui-03-pc-list.json")
            if nodes is None:
                continue
            node = find_node(
                nodes,
                lambda a: (
                    (
                        "127.0.0.1" in a.get("text", "")
                        or "pc_name" in a.get("id", "").lower()
                        or "grid_text" in a.get("id", "").lower()
                        or "grid_image" in a.get("id", "").lower()
                    )
                    and "alert" not in a.get("id", "").lower()
                ),
            )
            if node is not None:
                pc_center = parse_bounds_center(node.get("bounds", ""))
                if pc_center is not None:
                    break

        screencap(out_dir / "03-moonlight-pc-added.png")
        summary["steps"]["pc_card_visible"] = {"ok": pc_center is not None}

        if pc_center is not None:
            tap(pc_center[0], pc_center[1])
            # 6. Poll UI tree up to 20s for a 4-digit pairing PIN.
            pin_found: str | None = None
            pin_deadline = time.time() + 20
            while time.time() < pin_deadline:
                time.sleep(1.5)
                nodes = dump_ui_nodes(out_dir / "ui-04-pin.json")
                if nodes is None:
                    continue
                for node in nodes:
                    txt = node.get("text", "")
                    if not txt:
                        continue
                    if "pin" in txt.lower() or "pair" in txt.lower() or "enter" in txt.lower() or PIN_RE.fullmatch(txt.strip()):
                        m = PIN_RE.search(txt)
                        if m:
                            pin_found = m.group(1)
                            break
                if pin_found:
                    break

            screencap(out_dir / "04-moonlight-pin-dialog.png")
            summary["steps"]["pin_detected"] = {"ok": pin_found is not None}

            if pin_found and controller_url and token:
                up_ok, up_code, up_msg = upload_pin(
                    controller_url=controller_url,
                    token=token,
                    target_peer=target_peer,
                    remote_path=pin_remote_path,
                    pin=pin_found,
                )
                summary["pin_uploaded"] = up_ok
                summary["steps"]["pin_upload"] = {"ok": up_ok, "http_status": up_code, "detail": up_msg}

            # 7. Wait up to 30s for pairing dialog to dismiss and App Grid to appear.
            desktop_center: tuple[int, int] | None = None
            apps_deadline = time.time() + 30
            while time.time() < apps_deadline:
                time.sleep(2)
                nodes = dump_ui_nodes(out_dir / "ui-05-apps.json")
                if nodes is None:
                    continue
                # First try exact known app names.
                app_node = find_node(
                    nodes,
                    lambda a: any(
                        name in a.get("text", "").lower()
                        for name in ("desktop", "low latency desktop", "steam")
                    ),
                )
                if app_node is None:
                    # Fallback: if pairing dialog is gone, pick first grid tile in AppView.
                    has_pin_dialog = find_node(
                        nodes,
                        lambda a: "pin" in a.get("text", "").lower() and "pairing" in a.get("text", "").lower(),
                    ) is not None
                    if not has_pin_dialog:
                        app_node = find_node(
                            nodes,
                            lambda a: (
                                "appview" in a.get("id", "").lower()
                                or "grid_text" in a.get("id", "").lower()
                            )
                            and a.get("text", "").strip() != ""
                            and "127.0.0.1" not in a.get("text", ""),
                        )
                if app_node is not None:
                    desktop_center = parse_bounds_center(app_node.get("bounds", ""))
                    if desktop_center is not None:
                        break

            screencap(out_dir / "05-moonlight-paired-apps.png")
            summary["steps"]["apps_visible"] = {"ok": desktop_center is not None}

            # 8. Tap Desktop / first app tile and stream for stream_secs.
            if desktop_center is not None:
                tap(desktop_center[0], desktop_center[1])
                t5 = min(5, max(1, args.stream_secs))
                time.sleep(t5)
                screencap(out_dir / "06-moonlight-stream-t5.png")
                t15_wait = max(0, min(15, args.stream_secs) - t5)
                if t15_wait > 0:
                    time.sleep(t15_wait)
                screencap(out_dir / "07-moonlight-stream-t15.png")
                rem = max(0, args.stream_secs - t5 - t15_wait)
                if rem > 0:
                    time.sleep(rem)
                summary["steps"]["stream_launched"] = {"ok": True, "duration_secs": args.stream_secs}
                run_adb(["shell", "input", "keyevent", "4"], timeout=10)
            else:
                summary["steps"]["stream_launched"] = {"ok": False, "reason": "no_app_tile_found"}
        else:
            summary["steps"]["pin_detected"] = {"ok": False, "reason": "pc_card_not_found"}
            summary["steps"]["apps_visible"] = {"ok": False, "reason": "pc_card_not_found"}
            summary["steps"]["stream_launched"] = {"ok": False, "reason": "pc_card_not_found"}

        return 0
    finally:
        # Signal instrumented test to shut down cleanly and collect final stats.
        try:
            run_adb(["shell", "touch", "/sdcard/Download/moonlight-done.flag"], timeout=10)
        except Exception:
            pass
        time.sleep(4)
        final_data = read_remote_json("/sdcard/Download/p2p-tunnel-final.json")
        if final_data is None:
            final_data = read_remote_json("/sdcard/Android/data/com.p2premote.app/files/p2p-tunnel-final.json")
        summary["tunnel_final"] = final_data

        # Stop logcat capture, redact, and delete raw logcat.
        if logcat_proc is not None:
            try:
                logcat_proc.terminate()
                logcat_proc.wait(timeout=5)
            except Exception:
                try:
                    logcat_proc.kill()
                except Exception:
                    pass
        if raw_logcat_fh is not None:
            try:
                raw_logcat_fh.close()
            except Exception:
                pass

        matched_lines: list[str] = []
        if raw_logcat_path.is_file():
            try:
                text = raw_logcat_path.read_text(encoding="utf-8", errors="replace")
                for line in text.splitlines():
                    if LOGCAT_KEEP_RE.search(line):
                        matched_lines.append(sanitize_text(line, controller_url, token))
                sanitized_logcat_path.write_text("\n".join(matched_lines) + ("\n" if matched_lines else ""), encoding="utf-8")
            finally:
                try:
                    raw_logcat_path.unlink(missing_ok=True)
                except Exception:
                    pass
        summary["logcat_matched_lines"] = len(matched_lines)

        summary_path = out_dir / "moonlight-summary.json"
        summary_path.write_text(json.dumps(summary, indent=2), encoding="utf-8")
        print(f"[driver] Wrote {summary_path} (matched logcat lines: {len(matched_lines)})")


if __name__ == "__main__":
    raise SystemExit(main())
