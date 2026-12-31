#!/usr/bin/env python3
"""Generate unified latest.json + android-latest.json manifests and publish releases to VPS."""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import shutil
import subprocess
import sys
import tempfile
from datetime import datetime, timezone
from pathlib import Path
from typing import Any

TARGET_FILE_MAP = [
    ("windows-x86_64", "agent", "p2p-agent-windows-x86_64.exe"),
    ("windows-x86_64", "tray", "p2p-tray-windows-x86_64.exe"),
    ("windows-x86_64", "wintun", "wintun.dll"),
    ("linux-x86_64", "agent", "p2p-agent-linux-x86_64"),
    ("linux-aarch64", "agent", "p2p-agent-linux-aarch64"),
    ("linux-armv7", "agent", "p2p-agent-linux-armv7"),
]

ANDROID_APK_MAP = {
    "arm64-v8a": "p2p-remote-android-arm64-v8a.apk",
    "armeabi-v7a": "p2p-remote-android-armeabi-v7a.apk",
    "x86_64": "p2p-remote-android-x86_64.apk",
}


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as fh:
        for chunk in iter(lambda: fh.read(1024 * 1024), b""):
            h.update(chunk)
    return h.hexdigest()


def find_artifact(artifacts_dir: Path, filename: str) -> Path | None:
    direct = artifacts_dir / filename
    if direct.is_file():
        return direct
    for p in artifacts_dir.rglob(filename):
        if p.is_file():
            return p
    return None


def build_manifests(
    artifacts_dir: Path,
    version: str,
    android_version_code: int,
    release_notes: str = "",
) -> tuple[dict[str, Any], dict[str, Any] | None, list[Path]]:
    now_iso = datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
    targets: dict[str, Any] = {}
    collected_files: list[Path] = []

    for target_key, component, filename in TARGET_FILE_MAP:
        found = find_artifact(artifacts_dir, filename)
        if not found:
            continue
        collected_files.append(found)
        entry = {
            "filename": filename,
            "sha256": sha256_file(found),
            "size_bytes": found.stat().st_size,
            "url": f"/api/v1/releases/download/{target_key}/{component}",
        }
        t_obj = targets.setdefault(
            target_key,
            {
                "version": version,
                "published_at": now_iso,
                "changelog": release_notes or f"P2P Remote v{version}",
                "artifacts": {},
            },
        )
        t_obj["artifacts"][component] = entry

    android_apks: dict[str, Any] = {}
    abi_downloads: dict[str, str] = {}
    abi_sha256: dict[str, str] = {}
    abi_sizes: dict[str, int] = {}
    for abi, filename in ANDROID_APK_MAP.items():
        found = find_artifact(artifacts_dir, filename)
        if not found:
            continue
        collected_files.append(found)
        digest = sha256_file(found)
        size = found.stat().st_size
        android_apks[abi] = {
            "filename": filename,
            "sha256": digest,
            "size_bytes": size,
            "url": f"/api/v1/releases/download/android-apk/{abi}",
        }
        abi_downloads[abi] = f"/api/v1/releases/android/latest.apk?abi={abi}"
        abi_sha256[abi] = digest
        abi_sizes[abi] = size

    android_manifest: dict[str, Any] | None = None
    if android_apks:
        notes = release_notes or f"P2P Remote v{version}"
        targets["android-apk"] = {
            "version": version,
            "version_code": android_version_code,
            "published_at": now_iso,
            "changelog": notes,
            "artifacts": android_apks,
        }
        primary_abi = "arm64-v8a" if "arm64-v8a" in android_apks else next(iter(android_apks))
        android_manifest = {
            "available": True,
            "version_code": android_version_code,
            "version_name": version,
            "changelog": notes,
            "download_url": abi_downloads[primary_abi],
            "sha256": abi_sha256[primary_abi],
            "file_size": abi_sizes[primary_abi],
            "published_at": now_iso,
            "force": False,
            "abi_downloads": abi_downloads,
            "abi_sha256": abi_sha256,
            "abi_sizes": abi_sizes,
        }

    unified_manifest = {
        "schema_version": 1,
        "generated_at": now_iso,
        "targets": targets,
    }
    return unified_manifest, android_manifest, collected_files


def main() -> int:
    parser = argparse.ArgumentParser(description="Build latest.json and publish P2P Remote releases to VPS.")
    parser.add_argument("--artifacts-dir", required=True, type=Path, help="Directory containing built binaries/APKs")
    parser.add_argument("--version", required=True, help="Release semver (e.g. 0.2.20)")
    parser.add_argument("--android-version-code", type=int, default=40, help="Android versionCode")
    parser.add_argument("--release-notes", default="", help="Optional release notes text")
    parser.add_argument("--out-dir", type=Path, default=None, help="Write staged files + manifests locally")
    parser.add_argument("--ssh-host", default="", help="Optional SSH host alias (e.g. oci-vps) to upload to")
    parser.add_argument("--remote-dir", default="/opt/p2p-remote/releases", help="Remote releases directory on VPS")
    parser.add_argument("--dry-run", action="store_true", help="Print generated manifest JSON without uploading")
    args = parser.parse_args()

    unified, android_legacy, files = build_manifests(
        args.artifacts_dir,
        args.version.lstrip("vV"),
        args.android_version_code,
        args.release_notes,
    )

    if not files:
        print(f"ERROR: no recognized release artifacts found under {args.artifacts_dir}", file=sys.stderr)
        return 1

    print(f"Discovered {len(files)} artifact(s) for v{args.version.lstrip('vV')}:")
    for f in files:
        print(f"  - {f.name} ({f.stat().st_size} bytes)")

    if args.out_dir:
        args.out_dir.mkdir(parents=True, exist_ok=True)
        for f in files:
            dst = args.out_dir / f.name
            if f.resolve() != dst.resolve():
                shutil.copy2(f, dst)
        (args.out_dir / "latest.json").write_text(json.dumps(unified, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
        if android_legacy:
            (args.out_dir / "android-latest.json").write_text(
                json.dumps(android_legacy, indent=2, ensure_ascii=False) + "\n", encoding="utf-8"
            )
        print(f"Wrote staged release directory to {args.out_dir}")

    if args.dry_run or not args.ssh_host:
        print(json.dumps(unified, indent=2, ensure_ascii=False))
        return 0

    with tempfile.TemporaryDirectory(prefix="p2p-publish-") as tmp:
        stage = Path(tmp)
        for f in files:
            shutil.copy2(f, stage / f.name)
        (stage / "latest.json").write_text(json.dumps(unified, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
        if android_legacy:
            (stage / "android-latest.json").write_text(
                json.dumps(android_legacy, indent=2, ensure_ascii=False) + "\n", encoding="utf-8"
            )

        remote_tmp = f"{args.remote_dir.rstrip('/')}/.staging-{os.getpid()}"
        subprocess.run(
            ["ssh", args.ssh_host, f"mkdir -p {args.remote_dir} {remote_tmp}"],
            check=True,
        )
        upload_paths = [str(p) for p in stage.iterdir()]
        subprocess.run(
            ["scp", *upload_paths, f"{args.ssh_host}:{remote_tmp}/"],
            check=True,
        )
        subprocess.run(
            [
                "ssh",
                args.ssh_host,
                f"mv -f {remote_tmp}/* {args.remote_dir}/ && rmdir {remote_tmp}",
            ],
            check=True,
        )
        print(f"Atomically published {len(upload_paths)} files to {args.ssh_host}:{args.remote_dir}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
