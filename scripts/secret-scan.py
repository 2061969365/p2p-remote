#!/usr/bin/env python3
"""Standalone secret and sensitive-data scanner for p2p-remote-public.

Scans all tracked and non-ignored files in the repository (including itself,
and supporting UTF-8 as well as UTF-16LE/BE files) for:
  - Known denylisted personal values matched exclusively via SHA-256 digests
    (no plaintext personal secrets are stored in this scanner).
  - Generic secret patterns (private keys, GitHub tokens, AWS access keys,
    unredacted XML identifiers).

Exits non-zero if any hit is found.
"""

from __future__ import annotations

import hashlib
import os
import re
import subprocess
import sys
from pathlib import Path

# SHA-256 digests of denylisted literals (length, sha256_hex) -> rule_name.
HASHED_LITERALS_CASE: list[tuple[str, int, str]] = [
    ("hardcoded-secret", 12, "bc5b3fe32e23c4f97eea37e39f2fb9823c780c4bab8a1db14966aeac6cb284a2"),
]

HASHED_IPV4_LITERALS: dict[str, str] = {
    "099d9a4d5c7b9e04966051e82aea312779ba12c587136b84a5c970044a6c5ea0": "personal-ip-1",
    "ae8b994574df0b0f81b1d0bd36aeb22e6305764b9e07dac3038065ce11726a0e": "personal-ip-2",
    "2318fc7ccc9590bd8de2ae73b8424562ce8f9ea6d85f4fae1665fbb171db9a70": "personal-ip-3",
}

HASHED_IPV6_PREFIXES: list[tuple[str, int, str]] = [
    ("personal-ipv6-1", 9, "f89942dbbacd6816f740fa48884c99f43af46628d0565814158978c9e0829335"),
    ("personal-ipv6-2", 10, "9c875bf338027aa04f43fc32429b2f68234c6bb45add3b0c95b6a3446324db3c"),
]

HASHED_LITERALS_ICASE: list[tuple[str, int, str]] = [
    ("personal-handle", 12, "945b21636de230c355dcae58b0239eeb613cc33bfbf969ea346cde024eb5a5a7"),
    ("internal-signal-host", 13, "d8083ab38eb2d11646e3c314add4b89df8c12205c241447fe2c4299e2dda9708"),
]

CASE_MAP: dict[tuple[int, str], str] = {
    (length, digest): rule for rule, length, digest in HASHED_LITERALS_CASE
}
CASE_LENGTHS: tuple[int, ...] = tuple(sorted({length for _, length, _ in HASHED_LITERALS_CASE}))

ICASE_MAP: dict[tuple[int, str], str] = {
    (length, digest): rule for rule, length, digest in HASHED_LITERALS_ICASE
}
ICASE_LENGTHS: tuple[int, ...] = tuple(sorted({length for _, length, _ in HASHED_LITERALS_ICASE}))

IPV6_PREFIX_MAP: dict[tuple[int, str], str] = {
    (length, digest): rule for rule, length, digest in HASHED_IPV6_PREFIXES
}
IPV6_PREFIX_LENGTHS: tuple[int, ...] = tuple(sorted({length for _, length, _ in HASHED_IPV6_PREFIXES}))

IPV4_RE = re.compile(r"\b(?:\d{1,3}\.){3}\d{1,3}\b")
IPV6_RUN_RE = re.compile(r"[0-9a-fA-F:]{4,}")

PATTERNS: list[tuple[str, re.Pattern[str]]] = [
    ("private-key-header", re.compile(r"BEGIN[A-Z0-9 ]*PRIVATE KEY")),
    ("github-classic-token", re.compile(r"ghp_[A-Za-z0-9]{20,}")),
    ("github-fine-grained-token", re.compile(r"github[_]pat_")),
    ("aws-access-key", re.compile(r"\b(?:AKIA|ASIA)[0-9A-Z]{16}\b")),
    (
        "unredacted-xml-uniqueid",
        re.compile(
            r"<[u]niqueid>(?!\s*(?:REDACTED|EXAMPLE|0+)\s*</[u]niqueid>)[^<]+</[u]niqueid>",
            re.IGNORECASE,
        ),
    ),
    (
        "unredacted-xml-mac",
        re.compile(
            r"<[m]ac>(?!\s*(?:REDACTED|EXAMPLE|00:00:00:00:00:00)\s*</[m]ac>)[^<]+</[m]ac>",
            re.IGNORECASE,
        ),
    ),
    (
        "unredacted-xml-hostname",
        re.compile(
            r"<[h]ostname>(?!\s*(?:REDACTED|EXAMPLE|localhost)\s*</[h]ostname>)[^<]+</[h]ostname>",
            re.IGNORECASE,
        ),
    ),
]

SKIP_DIRS = {".git", "target", "node_modules", "build", ".gradle", "__pycache__"}


def _sha256_hex(value: str) -> str:
    return hashlib.sha256(value.encode("utf-8")).hexdigest()


def _looks_like_utf16(sample: bytes) -> str | None:
    """Detect BOM-less UTF-16LE/BE text samples."""
    if len(sample) < 4:
        return None
    even_sample = sample[::2]
    odd_sample = sample[1::2]
    if not even_sample or not odd_sample:
        return None
    even_nulls = even_sample.count(0) / len(even_sample)
    odd_nulls = odd_sample.count(0) / len(odd_sample)
    if odd_nulls >= 0.30 and even_nulls <= 0.05:
        return "utf-16-le"
    if even_nulls >= 0.30 and odd_nulls <= 0.05:
        return "utf-16-be"
    return None


def decode_text_bytes(data: bytes) -> str | None:
    """Decode UTF-8 or UTF-16LE/BE bytes; return None for binary content."""
    if data.startswith(b"\xef\xbb\xbf"):
        return data[3:].decode("utf-8", errors="replace")
    if data.startswith(b"\xff\xfe\x00\x00") or data.startswith(b"\x00\x00\xfe\xff"):
        return None
    if data.startswith(b"\xff\xfe"):
        return data[2:].decode("utf-16-le", errors="replace")
    if data.startswith(b"\xfe\xff"):
        return data[2:].decode("utf-16-be", errors="replace")

    sample = data[:4096]
    if b"\x00" in sample:
        utf16_enc = _looks_like_utf16(sample)
        if utf16_enc is None:
            return None
        try:
            text = data.decode(utf16_enc, errors="strict")
        except UnicodeDecodeError:
            return None
        if "\x00" in text:
            return None
        return text

    return data.decode("utf-8", errors="replace")


def list_files(repo_root: Path) -> list[Path]:
    """Return tracked + untracked non-ignored files via git, with os.walk fallback."""
    try:
        res = subprocess.run(
            ["git", "-C", str(repo_root), "ls-files", "--cached", "--others", "--exclude-standard"],
            capture_output=True,
            text=True,
            check=True,
        )
        files = []
        for line in res.stdout.splitlines():
            line = line.strip()
            if not line:
                continue
            p = repo_root / line
            if p.is_file():
                files.append(p)
        return files
    except (OSError, subprocess.CalledProcessError):
        files = []
        for dirpath, dirnames, filenames in os.walk(repo_root):
            dirnames[:] = [d for d in dirnames if d not in SKIP_DIRS]
            for fn in filenames:
                files.append(Path(dirpath) / fn)
        return files


def scan_line_hashes(line: str) -> list[str]:
    hits: list[str] = []

    for match in IPV4_RE.finditer(line):
        rule = HASHED_IPV4_LITERALS.get(_sha256_hex(match.group(0)))
        if rule:
            hits.append(rule)

    for match in IPV6_RUN_RE.finditer(line):
        token = match.group(0).lower()
        tlen = len(token)
        for plen in IPV6_PREFIX_LENGTHS:
            if tlen >= plen:
                for i in range(tlen - plen + 1):
                    rule = IPV6_PREFIX_MAP.get((plen, _sha256_hex(token[i : i + plen])))
                    if rule:
                        hits.append(rule)

    n = len(line)
    for length in CASE_LENGTHS:
        if n >= length:
            for i in range(n - length + 1):
                rule = CASE_MAP.get((length, _sha256_hex(line[i : i + length])))
                if rule:
                    hits.append(rule)

    lower = line.lower()
    nl = len(lower)
    for length in ICASE_LENGTHS:
        if nl >= length:
            for i in range(nl - length + 1):
                rule = ICASE_MAP.get((length, _sha256_hex(lower[i : i + length])))
                if rule:
                    hits.append(rule)

    return hits


def scan_file(path: Path, repo_root: Path) -> list[tuple[str, int, str]]:
    hits: list[tuple[str, int, str]] = []
    try:
        data = path.read_bytes()
    except OSError:
        return hits
    text = decode_text_bytes(data)
    if text is None:
        return hits
    rel = path.relative_to(repo_root).as_posix()
    for lineno, line in enumerate(text.splitlines(), 1):
        for rule in scan_line_hashes(line):
            hits.append((rel, lineno, rule))
        for rule, regex in PATTERNS:
            if regex.search(line):
                hits.append((rel, lineno, rule))
    return hits


def main() -> int:
    repo_root = Path(__file__).resolve().parent.parent
    files = list_files(repo_root)
    all_hits: list[tuple[str, int, str]] = []
    for path in files:
        all_hits.extend(scan_file(path, repo_root))

    if all_hits:
        print(f"secret-scan: {len(all_hits)} hit(s) found:", file=sys.stderr)
        for rel, lineno, rule in all_hits:
            print(f"  {rel}:{lineno}: [{rule}]", file=sys.stderr)
        return 1

    print(f"secret-scan: 0 hits across {len(files)} file(s).")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
