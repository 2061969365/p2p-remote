#!/usr/bin/env python3
"""Export deterministic golden parity vectors from the p2p-repro Python oracle.

Pure Python stdlib only. Resolves all paths relative to this script.
"""

from __future__ import annotations

import json
import random
import socket
import struct
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO_ROOT = HERE.parents[2]
P2P_REPRO = REPO_ROOT / "p2p-repro"
if str(P2P_REPRO) not in sys.path:
    sys.path.insert(0, str(P2P_REPRO))

from punch.constants import (  # noqa: E402
    FIREWALL_ERRNOS,
    FIREWALL_ERRNOS_POSIX,
    FIREWALL_TARGETS,
    MAGIC_LEN,
    NAT_NAMES,
    REQUEST_MAGIC,
    RESPONSE_MAGIC,
    ROLE_TO_ICE_ROLE,
    TIMEOUTS_MS,
)
from punch.firewall import is_firewall_errno, normalize_firewall_errno  # noqa: E402
from punch.magic import is_request, is_response, response_for  # noqa: E402
from punch.modes import (  # noqa: E402
    ModePlan,
    build_mode_plan,
    predict_port,
    predict_port_window,
    select_mode,
)
from punch.nat import classify_candidates, classify_nat_with_multi_stun  # noqa: E402
from punch.stun import (  # noqa: E402
    ATTR_MAPPED_ADDRESS,
    ATTR_XOR_MAPPED_ADDRESS,
    BINDING_ERROR_RESPONSE,
    BINDING_REQUEST,
    BINDING_SUCCESS_RESPONSE,
    DEFAULT_STUN_SERVERS,
    FAMILY_IPV4,
    FAMILY_IPV6,
    MAGIC_COOKIE,
    MULTI_STUN_SERVERS,
    StunError,
    build_binding_request,
    parse_mapped_address,
)


def _export_constants() -> dict:
    return {
        "request_magic_hex": REQUEST_MAGIC.hex(),
        "response_magic_hex": RESPONSE_MAGIC.hex(),
        "magic_len": MAGIC_LEN,
        "nat_types": {str(k): v for k, v in NAT_NAMES.items()},
        "role_to_ice_role": dict(ROLE_TO_ICE_ROLE),
        "timeouts_ms": dict(TIMEOUTS_MS),
        "firewall_targets": [[ip, port] for ip, port in FIREWALL_TARGETS],
        "firewall_errnos_win32": sorted(FIREWALL_ERRNOS),
        "firewall_errnos_posix": sorted(FIREWALL_ERRNOS_POSIX),
        "default_stun_servers": list(DEFAULT_STUN_SERVERS),
        "multi_stun_servers": list(MULTI_STUN_SERVERS),
    }


def _export_magic() -> list[dict]:
    samples: list[tuple[str, bytes]] = [
        ("valid_request", REQUEST_MAGIC),
        ("valid_response", RESPONSE_MAGIC),
        ("empty", b""),
        ("short_3b", REQUEST_MAGIC[:3]),
        ("long_5b_request_prefix", REQUEST_MAGIC + b"\x00"),
        ("long_5b_response_prefix", RESPONSE_MAGIC + b"\x00"),
        ("request_with_1bit_flip", bytes([REQUEST_MAGIC[0] ^ 0x01]) + REQUEST_MAGIC[1:]),
        ("response_with_1bit_flip", RESPONSE_MAGIC[:3] + bytes([RESPONSE_MAGIC[3] ^ 0x01])),
        ("reversed_request", REQUEST_MAGIC[::-1]),
        ("zeros_4b", b"\x00\x00\x00\x00"),
        ("ff_4b", b"\xff\xff\xff\xff"),
        ("ascii_ping", b"PING"),
    ]
    out: list[dict] = []
    for name, raw in samples:
        resp = response_for(raw)
        out.append(
            {
                "name": name,
                "packet_hex": raw.hex(),
                "is_request": is_request(raw),
                "is_response": is_response(raw),
                "response_for_hex": resp.hex() if resp is not None else None,
            }
        )
    return out


def _export_classify_candidates() -> list[dict]:
    constants_path = P2P_REPRO / "constants.json"
    constants_data = json.loads(constants_path.read_text(encoding="utf-8"))
    cases: list[tuple[str, list[int], bool]] = []
    for idx, vec in enumerate(constants_data["test_vectors"]["classify_nat"]):
        name = vec.get("edge") or f"constants_json_{idx}"
        cases.append((name, list(vec["ports"]), bool(vec["single_nat_gate"])))

    extra_cases: list[tuple[str, list[int], bool]] = [
        ("empty_gate_true", [], True),
        ("single_port_zero_gate_true", [0], True),
        ("single_port_uint16_mask", [65536 + 40000], True),
        ("two_ports_equal_gate_false", [40000, 40000], False),
        ("two_ports_linear_step", [40000, 40001], True),
        ("three_ports_uint16_mask_linear", [40000, 65536 + 40002, 131072 + 40004], False),
        ("three_ports_wraparound_no_circular_mod", [65534, 65535, 0], False),
        ("three_ports_wraparound_sorted_gap", [65535, 0, 1], False),
        ("three_ports_step_1", [10000, 10001, 10002], False),
        ("three_ports_all_equal_four", [12345, 12345, 12345, 12345], False),
        ("four_ports_dup_breaks_step", [40000, 40000, 40002, 40004], False),
        ("four_ports_linear_step_5", [50015, 50000, 50010, 50005], False),
        ("four_ports_unsorted_random", [40000, 40003, 40001, 40008], False),
        ("three_ports_uint16_max_linear", [65531, 65533, 65535], False),
    ]
    cases.extend(extra_cases)

    out: list[dict] = []
    for name, ports, gate in cases:
        nat_type, port_step = classify_candidates(ports, single_nat_gate=gate)
        out.append(
            {
                "name": name,
                "ports": ports,
                "single_nat_gate": gate,
                "nat_type": nat_type,
                "port_step": port_step,
            }
        )
    return out


def _export_classify_nat_with_multi_stun() -> list[dict]:
    cases: list[tuple[str, list[int], list[tuple[str, int]] | None, bool]] = [
        ("eim_same_port_2_servers", [40000], [("198.51.100.1", 41234), ("198.51.100.1", 41234)], False),
        (
            "eim_same_port_3_servers",
            [40000, 40005],
            [("198.51.100.1", 41234), ("198.51.100.1", 41234), ("198.51.100.1", 41234)],
            False,
        ),
        (
            "edm_linear_step_1",
            [40000],
            [("198.51.100.1", 41000), ("198.51.100.1", 41001), ("198.51.100.1", 41002)],
            False,
        ),
        (
            "edm_linear_step_2",
            [40000],
            [("198.51.100.1", 41000), ("198.51.100.1", 41002), ("198.51.100.1", 41004)],
            False,
        ),
        (
            "edm_linear_step_5",
            [40000],
            [("198.51.100.1", 41000), ("198.51.100.1", 41005), ("198.51.100.1", 41010)],
            False,
        ),
        (
            "edm_linear_step_1024_boundary",
            [40000],
            [("198.51.100.1", 10000), ("198.51.100.1", 11024)],
            False,
        ),
        (
            "edm_step_gt_1024",
            [40000],
            [("198.51.100.1", 10000), ("198.51.100.1", 11025)],
            False,
        ),
        (
            "edm_negative_delta",
            [40000],
            [("198.51.100.1", 41004), ("198.51.100.1", 41002), ("198.51.100.1", 41000)],
            False,
        ),
        (
            "edm_random_unequal_deltas",
            [40000],
            [("198.51.100.1", 41000), ("198.51.100.1", 41002), ("198.51.100.1", 41007)],
            False,
        ),
        (
            "edm_multi_public_ip",
            [40000],
            [("198.51.100.1", 41000), ("198.51.100.2", 41000)],
            False,
        ),
        ("fallback_none_mappings_gate_true", [40000], None, True),
        ("fallback_empty_mappings_linear", [40000, 40002, 40004], [], False),
        ("fallback_single_mapping", [40000, 40003, 40006], [("198.51.100.1", 41000)], False),
        ("fallback_no_candidates", [], [("198.51.100.1", 41000)], False),
    ]
    out: list[dict] = []
    for name, primary_ports, mappings, gate in cases:
        nat_type, port_step, reason = classify_nat_with_multi_stun(
            primary_ports,
            same_socket_mappings=mappings,
            single_nat_gate=gate,
        )
        out.append(
            {
                "name": name,
                "primary_ports": primary_ports,
                "same_socket_mappings": [[ip, p] for ip, p in mappings] if mappings is not None else None,
                "single_nat_gate": gate,
                "nat_type": nat_type,
                "port_step": port_step,
                "reason": reason,
            }
        )
    return out


def _export_select_mode() -> list[dict]:
    pairs: list[tuple[int, int]] = [(l, r) for l in range(5) for r in range(5)]
    pairs.extend([(-1, 1), (99, 2), (99, 0)])
    return [
        {"local_nat": l, "remote_nat": r, "mode": select_mode(l, r)}
        for l, r in pairs
    ]


def _export_predict_port() -> list[dict]:
    cases: list[tuple[str, int, int, int]] = [
        ("basic_count_1", 40000, 2, 1),
        ("basic_count_30", 40000, 2, 30),
        ("basic_count_50", 40000, 2, 50),
        ("wraparound_exact_65536", 65530, 6, 1),
        ("wraparound_past_65536", 65530, 2, 5),
        ("wraparound_large_count", 65500, 2, 30),
        ("step_zero_count_1", 40000, 0, 1),
        ("step_zero_count_30", 40000, 0, 30),
        ("step_zero_count_50", 40000, 0, 50),
        ("negative_step", 40010, -2, 1),
        ("negative_step_wraparound", 5, -2, 5),
        ("count_zero", 40000, 5, 0),
    ]
    return [
        {
            "name": name,
            "remote_port": remote_port,
            "port_step": port_step,
            "count": count,
            "result": predict_port(remote_port, port_step, count),
        }
        for name, remote_port, port_step, count in cases
    ]


def _export_predict_port_window() -> list[dict]:
    cases: list[dict] = [
        {"name": "forward_basic_5", "base_port": 40000, "port_step": 2, "center_offset": 0, "radius": 0, "count": 5, "direction": "forward"},
        {"name": "forward_skip_port_zero", "base_port": 65532, "port_step": 2, "center_offset": 0, "radius": 0, "count": 5, "direction": "forward"},
        {"name": "forward_wraparound", "base_port": 65530, "port_step": 3, "center_offset": 0, "radius": 0, "count": 6, "direction": "forward"},
        {"name": "forward_step_zero", "base_port": 40000, "port_step": 0, "center_offset": 0, "radius": 0, "count": 5, "direction": "forward"},
        {"name": "forward_count_zero", "base_port": 40000, "port_step": 2, "center_offset": 0, "radius": 0, "count": 0, "direction": "forward"},
        {"name": "window_basic_r3", "base_port": 40000, "port_step": 2, "center_offset": 0, "radius": 3, "count": 50, "direction": "window"},
        {"name": "window_center_offset_30_r3", "base_port": 40000, "port_step": 2, "center_offset": 30, "radius": 3, "count": 50, "direction": "window"},
        {"name": "window_skip_port_zero", "base_port": 0, "port_step": 2, "center_offset": 0, "radius": 2, "count": 50, "direction": "window"},
        {"name": "window_wraparound", "base_port": 65534, "port_step": 2, "center_offset": 0, "radius": 3, "count": 50, "direction": "window"},
        {"name": "window_step_zero_fallback_to_1", "base_port": 40000, "port_step": 0, "center_offset": 0, "radius": 3, "count": 50, "direction": "window"},
        {"name": "window_step_zero_radius_zero", "base_port": 40000, "port_step": 0, "center_offset": 0, "radius": 0, "count": 50, "direction": "window"},
        {"name": "window_step_zero_radius_zero_base_zero", "base_port": 0, "port_step": 0, "center_offset": 0, "radius": 0, "count": 50, "direction": "window"},
    ]
    out: list[dict] = []
    for c in cases:
        ports = predict_port_window(
            c["base_port"],
            c["port_step"],
            center_offset=c["center_offset"],
            radius=c["radius"],
            count=c["count"],
            direction=c["direction"],
        )
        out.append({**c, "ports": ports})
    return out


def _summarize_plan(plan: ModePlan) -> dict:
    return {
        "mode": plan.mode,
        "handler": plan.handler,
        "socket_count": plan.socket_count,
        "predicted_ports": list(plan.predicted_ports),
        "targets_count": len(plan.targets),
        "first_target": [plan.targets[0][0], plan.targets[0][1]] if plan.targets else None,
        "last_target": [plan.targets[-1][0], plan.targets[-1][1]] if plan.targets else None,
        "repost_ms": plan.repost_ms,
        "retry_ms": plan.retry_ms,
        "sleep_before_ms": plan.sleep_before_ms,
        "fallback_mode": plan.fallback_mode,
        "fallback_after_ms": plan.fallback_after_ms,
        "fallback_retry_ms": plan.fallback_retry_ms,
        "note": plan.note,
    }


def _export_mode_plans() -> list[dict]:
    seed = 1337
    linear_cands = [("10.0.0.2", 40000), ("10.0.0.2", 40002), ("10.0.0.2", 40004)]
    unsorted_linear_cands = [("10.0.0.9", 40004), ("10.0.0.2", 40000), ("10.0.0.7", 40002)]
    multi_ip_cands = [("10.0.0.2", 40000), ("10.0.0.3", 40001)]
    local_ip = "10.0.0.1"

    specs: list[dict] = []
    for mode in (0, 1):
        for epoch in (0, 5):
            for ice_role in (0, 1):
                specs.append(
                    {
                        "name": f"mode_{mode}_role_{ice_role}_epoch_{epoch}",
                        "mode": mode,
                        "local_ip": local_ip,
                        "remote_candidates": linear_cands,
                        "local_nat": 1,
                        "remote_nat": 1 if mode == 1 else 0,
                        "epoch": epoch,
                        "ice_role": ice_role,
                    }
                )
            specs.append(
                {
                    "name": f"mode_{mode}_role_none_epoch_{epoch}",
                    "mode": mode,
                    "local_ip": local_ip,
                    "remote_candidates": linear_cands,
                    "local_nat": 1,
                    "remote_nat": 1 if mode == 1 else 0,
                    "epoch": epoch,
                    "ice_role": None,
                    "check_variants": True,
                }
            )
    specs.append(
        {
            "name": "mode_1_role_unknown_2",
            "mode": 1,
            "local_ip": local_ip,
            "remote_candidates": linear_cands,
            "local_nat": 1,
            "remote_nat": 1,
            "epoch": 0,
            "ice_role": 2,
        }
    )

    specs.extend(
        [
            {"name": "mode_2_default", "mode": 2, "local_ip": local_ip, "remote_candidates": linear_cands, "local_nat": 1, "remote_nat": 2, "epoch": 0},
            {"name": "mode_2_unsorted", "mode": 2, "local_ip": local_ip, "remote_candidates": unsorted_linear_cands, "local_nat": 1, "remote_nat": 2, "epoch": 0},
            {"name": "mode_3_default", "mode": 3, "local_ip": local_ip, "remote_candidates": linear_cands, "local_nat": 2, "remote_nat": 1, "epoch": 0},
            {"name": "mode_4_default", "mode": 4, "local_ip": local_ip, "remote_candidates": multi_ip_cands, "local_nat": 1, "remote_nat": 3, "epoch": 0},
            {"name": "mode_5_default", "mode": 5, "local_ip": local_ip, "remote_candidates": linear_cands, "local_nat": 3, "remote_nat": 1, "epoch": 0},
            {"name": "mode_6_default", "mode": 6, "local_ip": local_ip, "remote_candidates": linear_cands, "local_nat": 2, "remote_nat": 2, "epoch": 0},
            {"name": "mode_7_default", "mode": 7, "local_ip": local_ip, "remote_candidates": multi_ip_cands, "local_nat": 2, "remote_nat": 3, "epoch": 0},
            {"name": "mode_8_default", "mode": 8, "local_ip": local_ip, "remote_candidates": multi_ip_cands, "local_nat": 3, "remote_nat": 2, "epoch": 0},
            {"name": "mode_9_default", "mode": 9, "local_ip": local_ip, "remote_candidates": multi_ip_cands, "local_nat": 3, "remote_nat": 3, "epoch": 0},
            {"name": "mode_10_default", "mode": 10, "local_ip": local_ip, "remote_candidates": linear_cands, "local_nat": 4, "remote_nat": 1, "epoch": 0},
            # Enhanced cases
            {
                "name": "mode_2_enhanced_c120_w16",
                "mode": 2,
                "local_ip": local_ip,
                "remote_candidates": linear_cands,
                "local_nat": 1,
                "remote_nat": 2,
                "epoch": 0,
                "predict_count": 120,
                "predict_window": 16,
            },
            {
                "name": "mode_3_enhanced_w16_s64",
                "mode": 3,
                "local_ip": local_ip,
                "remote_candidates": linear_cands,
                "local_nat": 2,
                "remote_nat": 1,
                "epoch": 0,
                "predict_window": 16,
                "extra_sockets": 64,
            },
            {
                "name": "mode_6_enhanced_w24_s64",
                "mode": 6,
                "local_ip": local_ip,
                "remote_candidates": linear_cands,
                "local_nat": 2,
                "remote_nat": 2,
                "epoch": 0,
                "predict_window": 24,
                "extra_sockets": 64,
            },
        ]
    )

    out: list[dict] = []
    for spec in specs:
        rng = random.Random(seed)
        kwargs: dict = {}
        if "ice_role" in spec:
            kwargs["ice_role"] = spec["ice_role"]
        if "predict_count" in spec:
            kwargs["predict_count"] = spec["predict_count"]
        if "predict_window" in spec:
            kwargs["predict_window"] = spec["predict_window"]
        if "extra_sockets" in spec:
            kwargs["extra_sockets"] = spec["extra_sockets"]
        plan = build_mode_plan(
            spec["mode"],
            spec["local_ip"],
            spec["remote_candidates"],
            spec["local_nat"],
            spec["remote_nat"],
            spec["epoch"],
            rng,
            **kwargs,
        )
        entry: dict = {
            "name": spec["name"],
            "rng_seed": seed,
            "input": {
                "mode": spec["mode"],
                "local_ip": spec["local_ip"],
                "remote_candidates": [[ip, p] for ip, p in spec["remote_candidates"]],
                "local_nat": spec["local_nat"],
                "remote_nat": spec["remote_nat"],
                "epoch": spec["epoch"],
                **kwargs,
            },
            "expected": _summarize_plan(plan),
        }
        if spec.get("check_variants"):
            # Verify to_dict() is non-recursive and record both variants
            _ = json.dumps(plan.to_dict())
            assert plan.variants is not None
            entry["variants_non_recursive"] = True
            entry["variants"] = {
                str(role): _summarize_plan(variant)
                for role, variant in plan.variants.items()
            }
        out.append(entry)
    return out


def _pack_attr(attr_type: int, value: bytes) -> bytes:
    pad = (4 - (len(value) % 4)) % 4
    return struct.pack("!HH", attr_type, len(value)) + value + (b"\x00" * pad)


def _encode_addr_attr(ip: str, port: int, *, family: int, xor: bool, txid: bytes) -> bytes:
    if family == FAMILY_IPV4:
        addr = socket.inet_pton(socket.AF_INET, ip)
        if xor:
            key = struct.pack("!I", MAGIC_COOKIE)
            addr = bytes(a ^ b for a, b in zip(addr, key))
            port ^= (MAGIC_COOKIE >> 16) & 0xFFFF
        return struct.pack("!BBH", 0, FAMILY_IPV4, port) + addr
    if family == FAMILY_IPV6:
        addr = socket.inet_pton(socket.AF_INET6, ip)
        if xor:
            key = struct.pack("!I", MAGIC_COOKIE) + txid
            addr = bytes(a ^ b for a, b in zip(addr, key))
            port ^= (MAGIC_COOKIE >> 16) & 0xFFFF
        return struct.pack("!BBH", 0, FAMILY_IPV6, port) + addr
    raise ValueError(f"unsupported family: {family}")


def _build_stun_response(
    msg_type: int,
    cookie: int,
    txid: bytes,
    attrs_bytes: bytes,
    msg_len_override: int | None = None,
) -> bytes:
    msg_len = len(attrs_bytes) if msg_len_override is None else msg_len_override
    return struct.pack("!HHI", msg_type, msg_len, cookie) + txid + attrs_bytes


def _export_stun() -> dict:
    fixed_txid = bytes.fromhex("0102030405060708090a0b0c")
    other_txid = bytes.fromhex("ff02030405060708090a0b0c")
    req = build_binding_request(fixed_txid)

    valid_specs: list[tuple[str, bytes, bytes | None]] = [
        (
            "ipv4_xor_mapped",
            _build_stun_response(
                BINDING_SUCCESS_RESPONSE,
                MAGIC_COOKIE,
                fixed_txid,
                _pack_attr(ATTR_XOR_MAPPED_ADDRESS, _encode_addr_attr("203.0.113.42", 54321, family=FAMILY_IPV4, xor=True, txid=fixed_txid)),
            ),
            fixed_txid,
        ),
        (
            "ipv6_xor_mapped",
            _build_stun_response(
                BINDING_SUCCESS_RESPONSE,
                MAGIC_COOKIE,
                fixed_txid,
                _pack_attr(ATTR_XOR_MAPPED_ADDRESS, _encode_addr_attr("2001:db8::42", 45678, family=FAMILY_IPV6, xor=True, txid=fixed_txid)),
            ),
            fixed_txid,
        ),
        (
            "ipv4_mapped_fallback",
            _build_stun_response(
                BINDING_SUCCESS_RESPONSE,
                MAGIC_COOKIE,
                fixed_txid,
                _pack_attr(ATTR_MAPPED_ADDRESS, _encode_addr_attr("198.51.100.7", 34567, family=FAMILY_IPV4, xor=False, txid=fixed_txid)),
            ),
            fixed_txid,
        ),
        (
            "precedence_xor_wins_over_mapped",
            _build_stun_response(
                BINDING_SUCCESS_RESPONSE,
                MAGIC_COOKIE,
                fixed_txid,
                _pack_attr(ATTR_MAPPED_ADDRESS, _encode_addr_attr("198.51.100.7", 11111, family=FAMILY_IPV4, xor=False, txid=fixed_txid))
                + _pack_attr(ATTR_XOR_MAPPED_ADDRESS, _encode_addr_attr("203.0.113.99", 22222, family=FAMILY_IPV4, xor=True, txid=fixed_txid)),
            ),
            fixed_txid,
        ),
    ]
    valid_responses: list[dict] = []
    for name, raw, exp_txid in valid_specs:
        ip, port = parse_mapped_address(raw, expected_txid=exp_txid)
        valid_responses.append(
            {
                "name": name,
                "expected_txid_hex": exp_txid.hex() if exp_txid is not None else None,
                "response_hex": raw.hex(),
                "expected_ip": ip,
                "expected_port": port,
            }
        )

    malformed_specs: list[tuple[str, bytes, bytes | None]] = [
        ("too_short_19b", b"\x00" * 19, fixed_txid),
        (
            "wrong_type_request",
            _build_stun_response(BINDING_REQUEST, MAGIC_COOKIE, fixed_txid, b""),
            fixed_txid,
        ),
        (
            "error_response",
            _build_stun_response(BINDING_ERROR_RESPONSE, MAGIC_COOKIE, fixed_txid, b""),
            fixed_txid,
        ),
        (
            "bad_cookie",
            _build_stun_response(BINDING_SUCCESS_RESPONSE, 0xDEADBEEF, fixed_txid, b""),
            fixed_txid,
        ),
        (
            "wrong_length",
            _build_stun_response(
                BINDING_SUCCESS_RESPONSE,
                MAGIC_COOKIE,
                fixed_txid,
                _pack_attr(ATTR_XOR_MAPPED_ADDRESS, _encode_addr_attr("203.0.113.42", 54321, family=FAMILY_IPV4, xor=True, txid=fixed_txid)),
                msg_len_override=4,
            ),
            fixed_txid,
        ),
        (
            "missing_attr",
            _build_stun_response(BINDING_SUCCESS_RESPONSE, MAGIC_COOKIE, fixed_txid, b""),
            fixed_txid,
        ),
        (
            "unknown_family",
            _build_stun_response(
                BINDING_SUCCESS_RESPONSE,
                MAGIC_COOKIE,
                fixed_txid,
                _pack_attr(ATTR_XOR_MAPPED_ADDRESS, struct.pack("!BBH", 0, 0x03, 1234) + b"\x01\x02\x03\x04"),
            ),
            fixed_txid,
        ),
        (
            "wrong_txid",
            _build_stun_response(
                BINDING_SUCCESS_RESPONSE,
                MAGIC_COOKIE,
                other_txid,
                _pack_attr(ATTR_XOR_MAPPED_ADDRESS, _encode_addr_attr("203.0.113.42", 54321, family=FAMILY_IPV4, xor=True, txid=other_txid)),
            ),
            fixed_txid,
        ),
    ]
    malformed_responses: list[dict] = []
    for name, raw, exp_txid in malformed_specs:
        try:
            parse_mapped_address(raw, expected_txid=exp_txid)
            raise AssertionError(f"Expected StunError for malformed case {name!r}")
        except StunError as exc:
            malformed_responses.append(
                {
                    "name": name,
                    "expected_txid_hex": exp_txid.hex() if exp_txid is not None else None,
                    "response_hex": raw.hex(),
                    "error": str(exc),
                }
            )

    return {
        "binding_request": {
            "txid_hex": fixed_txid.hex(),
            "packet_hex": req.hex(),
        },
        "valid_responses": valid_responses,
        "malformed_responses": malformed_responses,
    }


def _export_firewall() -> list[dict]:
    codes: list[object] = [
        10054,
        10060,
        10061,
        104,
        110,
        111,
        0,
        1,
        10051,
        10065,
        113,
        None,
        True,
        False,
        "10054",
        "bad",
    ]
    return [
        {
            "input": code,
            "normalized": normalize_firewall_errno(code),
            "is_firewall": is_firewall_errno(code),
        }
        for code in codes
    ]


def main() -> None:
    vectors = {
        "schema_version": 1,
        "oracle": "p2p-repro",
        "constants": _export_constants(),
        "magic": _export_magic(),
        "classify_candidates": _export_classify_candidates(),
        "classify_nat_with_multi_stun": _export_classify_nat_with_multi_stun(),
        "select_mode": _export_select_mode(),
        "predict_port": _export_predict_port(),
        "predict_port_window": _export_predict_port_window(),
        "mode_plans": _export_mode_plans(),
        "stun": _export_stun(),
        "firewall": _export_firewall(),
    }
    out_path = HERE / "vectors.json"
    out_path.write_text(json.dumps(vectors, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    print(f"Wrote {out_path.name} ({out_path.stat().st_size} bytes)")


if __name__ == "__main__":
    main()
