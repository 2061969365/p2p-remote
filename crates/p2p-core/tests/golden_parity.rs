//! Golden parity test suite verifying `p2p-core` against `tests/golden/vectors.json`.

use std::collections::HashSet;
use std::fs;
use std::path::Path;

use p2p_core::constants::{
    nat_name, role_to_ice_role, timeout_ms, DEFAULT_STUN_SERVERS, FIREWALL_ERRNOS_POSIX,
    FIREWALL_ERRNOS_WIN32, FIREWALL_TARGETS, MAGIC_LEN, MULTI_STUN_SERVERS, REQUEST_MAGIC,
    RESPONSE_MAGIC,
};
use p2p_core::firewall::{is_firewall_errno, normalize_firewall_errno};
use p2p_core::magic::{is_request, is_response, response_for};
use p2p_core::modes::{
    build_mode_plan, predict_port, predict_port_window, select_mode, ModePlan, PlanOptions,
    StdPortRng,
};
use p2p_core::nat::{classify_candidates, classify_nat_with_multi_stun};
use serde_json::Value;

fn load_vectors() -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/golden/vectors.json");
    let text = fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("failed to read {}: {e}", path.display()));
    serde_json::from_str(&text).expect("valid vectors.json")
}

fn decode_hex(s: &str) -> Vec<u8> {
    assert_eq!(s.len() % 2, 0, "hex string must have even length: {s}");
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).expect("valid hex byte"))
        .collect()
}

fn encode_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

#[test]
fn constants_parity() {
    let v = load_vectors();
    let c = &v["constants"];

    assert_eq!(
        encode_hex(&REQUEST_MAGIC),
        c["request_magic_hex"].as_str().unwrap()
    );
    assert_eq!(
        encode_hex(&RESPONSE_MAGIC),
        c["response_magic_hex"].as_str().unwrap()
    );
    assert_eq!(MAGIC_LEN, c["magic_len"].as_u64().unwrap() as usize);

    for (k, val) in c["nat_types"].as_object().unwrap() {
        let code: i32 = k.parse().unwrap();
        assert_eq!(nat_name(code), val.as_str().unwrap(), "nat_types[{code}]");
    }

    for (role, expected) in c["role_to_ice_role"].as_object().unwrap() {
        assert_eq!(
            role_to_ice_role(role),
            expected.as_i64().unwrap() as i32,
            "role_to_ice_role({role})"
        );
    }

    for (key, expected) in c["timeouts_ms"].as_object().unwrap() {
        assert_eq!(
            timeout_ms(key),
            Some(expected.as_u64().unwrap()),
            "timeout_ms({key})"
        );
    }

    let fw_targets: Vec<(&str, u16)> = c["firewall_targets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|arr| (arr[0].as_str().unwrap(), arr[1].as_u64().unwrap() as u16))
        .collect();
    assert_eq!(FIREWALL_TARGETS, fw_targets.as_slice());

    let fw_win32: Vec<i32> = c["firewall_errnos_win32"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_i64().unwrap() as i32)
        .collect();
    assert_eq!(FIREWALL_ERRNOS_WIN32, fw_win32.as_slice());

    let fw_posix: Vec<i32> = c["firewall_errnos_posix"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_i64().unwrap() as i32)
        .collect();
    assert_eq!(FIREWALL_ERRNOS_POSIX, fw_posix.as_slice());

    let default_stun: Vec<&str> = c["default_stun_servers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_str().unwrap())
        .collect();
    assert_eq!(DEFAULT_STUN_SERVERS, default_stun.as_slice());

    let multi_stun: Vec<&str> = c["multi_stun_servers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_str().unwrap())
        .collect();
    assert_eq!(MULTI_STUN_SERVERS, multi_stun.as_slice());
}

#[test]
fn magic_parity() {
    let v = load_vectors();
    for case in v["magic"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let bytes = decode_hex(case["packet_hex"].as_str().unwrap());
        assert_eq!(
            is_request(&bytes),
            case["is_request"].as_bool().unwrap(),
            "magic[{name}].is_request"
        );
        assert_eq!(
            is_response(&bytes),
            case["is_response"].as_bool().unwrap(),
            "magic[{name}].is_response"
        );
        let expected_resp = case["response_for_hex"]
            .as_str()
            .map(|h| encode_hex(&decode_hex(h)));
        let actual_resp = response_for(&bytes).map(|r| encode_hex(&r));
        assert_eq!(actual_resp, expected_resp, "magic[{name}].response_for");
    }
}

#[test]
fn classify_candidates_parity() {
    let v = load_vectors();
    for case in v["classify_candidates"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let ports: Vec<i32> = case["ports"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p.as_i64().unwrap() as i32)
            .collect();
        let gate = case["single_nat_gate"].as_bool().unwrap();
        let expected = (
            case["nat_type"].as_i64().unwrap() as i32,
            case["port_step"].as_i64().unwrap() as i32,
        );
        assert_eq!(
            classify_candidates(&ports, gate),
            expected,
            "classify_candidates[{name}]"
        );
    }
}

#[test]
fn classify_nat_with_multi_stun_parity() {
    let v = load_vectors();
    for case in v["classify_nat_with_multi_stun"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let primary_ports: Vec<i32> = case["primary_ports"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p.as_i64().unwrap() as i32)
            .collect();
        let mappings: Option<Vec<(String, i32)>> =
            case["same_socket_mappings"].as_array().map(|arr| {
                arr.iter()
                    .map(|item| {
                        (
                            item[0].as_str().unwrap().to_string(),
                            item[1].as_i64().unwrap() as i32,
                        )
                    })
                    .collect()
            });
        let gate = case["single_nat_gate"].as_bool().unwrap();
        let expected = (
            case["nat_type"].as_i64().unwrap() as i32,
            case["port_step"].as_i64().unwrap() as i32,
            case["reason"].as_str().unwrap(),
        );
        assert_eq!(
            classify_nat_with_multi_stun(&primary_ports, mappings.as_deref(), gate),
            expected,
            "classify_nat_with_multi_stun[{name}]"
        );
    }
}

#[test]
fn select_mode_parity() {
    let v = load_vectors();
    for case in v["select_mode"].as_array().unwrap() {
        let local_nat = case["local_nat"].as_i64().unwrap() as i32;
        let remote_nat = case["remote_nat"].as_i64().unwrap() as i32;
        let expected = case["mode"].as_i64().unwrap() as i32;
        assert_eq!(
            select_mode(local_nat, remote_nat),
            expected,
            "select_mode({local_nat}, {remote_nat})"
        );
    }
}

#[test]
fn predict_port_parity() {
    let v = load_vectors();
    for case in v["predict_port"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let remote_port = case["remote_port"].as_i64().unwrap() as i32;
        let port_step = case["port_step"].as_i64().unwrap() as i32;
        let count = case["count"].as_i64().unwrap() as i32;
        let expected = case["result"].as_u64().unwrap() as u16;
        assert_eq!(
            predict_port(remote_port, port_step, count),
            expected,
            "predict_port[{name}]"
        );
    }
}

#[test]
fn predict_port_window_parity() {
    let v = load_vectors();
    for case in v["predict_port_window"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let base_port = case["base_port"].as_i64().unwrap() as i32;
        let port_step = case["port_step"].as_i64().unwrap() as i32;
        let center_offset = case["center_offset"].as_i64().unwrap() as i32;
        let radius = case["radius"].as_u64().unwrap() as usize;
        let count = case["count"].as_u64().unwrap() as usize;
        let direction = case["direction"].as_str().unwrap();
        let expected: Vec<u16> = case["ports"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p.as_u64().unwrap() as u16)
            .collect();
        let actual = predict_port_window(
            base_port,
            port_step,
            center_offset,
            radius,
            count,
            direction,
        )
        .unwrap_or_else(|e| panic!("predict_port_window[{name}] failed: {e}"));
        assert_eq!(actual, expected, "predict_port_window[{name}]");
    }
}

fn assert_plan_matches(label: &str, actual: &ModePlan, expected: &Value) {
    assert_eq!(
        actual.mode,
        expected["mode"].as_i64().unwrap() as i32,
        "{label}.mode"
    );
    assert_eq!(
        actual.handler,
        expected["handler"].as_str().unwrap(),
        "{label}.handler"
    );
    assert_eq!(
        actual.socket_count,
        expected["socket_count"].as_u64().unwrap() as usize,
        "{label}.socket_count"
    );
    let expected_pred: Vec<u16> = expected["predicted_ports"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p.as_u64().unwrap() as u16)
        .collect();
    assert_eq!(
        actual.predicted_ports, expected_pred,
        "{label}.predicted_ports"
    );
    assert_eq!(
        actual.targets.len(),
        expected["targets_count"].as_u64().unwrap() as usize,
        "{label}.targets_count"
    );
    assert_eq!(
        actual.repost_ms,
        expected["repost_ms"].as_u64().unwrap(),
        "{label}.repost_ms"
    );
    assert_eq!(
        actual.retry_ms,
        expected["retry_ms"].as_u64().unwrap(),
        "{label}.retry_ms"
    );
    assert_eq!(
        actual.sleep_before_ms,
        expected["sleep_before_ms"].as_u64().unwrap(),
        "{label}.sleep_before_ms"
    );
    assert_eq!(
        actual.fallback_mode,
        expected["fallback_mode"].as_i64().map(|x| x as i32),
        "{label}.fallback_mode"
    );
    assert_eq!(
        actual.fallback_after_ms,
        expected["fallback_after_ms"].as_u64(),
        "{label}.fallback_after_ms"
    );
    let actual_fb_retry = actual.fallback.as_ref().and_then(|fb| {
        if fb.retry_ms != 0 {
            Some(fb.retry_ms)
        } else {
            None
        }
    });
    assert_eq!(
        actual_fb_retry,
        expected["fallback_retry_ms"].as_u64(),
        "{label}.fallback_retry_ms"
    );
    assert_eq!(
        actual.note,
        expected["note"].as_str().unwrap(),
        "{label}.note"
    );

    if actual.random_ports.is_empty() {
        let first_expected = expected["first_target"].as_array().map(|a| {
            (
                a[0].as_str().unwrap().to_string(),
                a[1].as_u64().unwrap() as u16,
            )
        });
        let last_expected = expected["last_target"].as_array().map(|a| {
            (
                a[0].as_str().unwrap().to_string(),
                a[1].as_u64().unwrap() as u16,
            )
        });
        assert_eq!(
            actual.targets.first().cloned(),
            first_expected,
            "{label}.first_target"
        );
        assert_eq!(
            actual.targets.last().cloned(),
            last_expected,
            "{label}.last_target"
        );
    } else {
        // Non-deterministic across PRNGs (Python MT19937 vs Rust StdRng):
        // verify uniqueness and target IP matching.
        let unique: HashSet<u16> = actual.random_ports.iter().copied().collect();
        assert_eq!(
            unique.len(),
            actual.random_ports.len(),
            "{label}.random_ports must be unique"
        );
        if let Some(first_expected) = expected["first_target"].as_array() {
            assert_eq!(
                actual.targets.first().map(|(ip, _)| ip.as_str()),
                Some(first_expected[0].as_str().unwrap()),
                "{label}.first_target.ip"
            );
        }
        if let Some(last_expected) = expected["last_target"].as_array() {
            assert_eq!(
                actual.targets.last().map(|(ip, _)| ip.as_str()),
                Some(last_expected[0].as_str().unwrap()),
                "{label}.last_target.ip"
            );
        }
    }
}

#[test]
fn mode_plans_parity() {
    let v = load_vectors();
    for case in v["mode_plans"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let seed = case["rng_seed"].as_u64().unwrap();
        let input = &case["input"];

        let mode = input["mode"].as_i64().unwrap() as i32;
        let local_ip = input["local_ip"].as_str().unwrap();
        let remote_candidates: Vec<(String, i32)> = input["remote_candidates"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| {
                (
                    item[0].as_str().unwrap().to_string(),
                    item[1].as_i64().unwrap() as i32,
                )
            })
            .collect();
        let local_nat = input["local_nat"].as_i64().unwrap() as i32;
        let remote_nat = input["remote_nat"].as_i64().unwrap() as i32;
        let epoch = input["epoch"].as_i64().unwrap() as i32;

        let opts = PlanOptions {
            ice_role: input
                .get("ice_role")
                .and_then(|x| x.as_i64())
                .map(|x| x as i32),
            port_step: input.get("port_step").and_then(|x| x.as_i64()).unwrap_or(0) as i32,
            predict_count: input
                .get("predict_count")
                .and_then(|x| x.as_u64())
                .map(|x| x as usize),
            predict_window: input
                .get("predict_window")
                .and_then(|x| x.as_u64())
                .unwrap_or(0) as usize,
            extra_sockets: input
                .get("extra_sockets")
                .and_then(|x| x.as_u64())
                .map(|x| x as usize),
        };

        let mut rng = StdPortRng::from_seed(seed);
        let plan = build_mode_plan(
            mode,
            local_ip,
            &remote_candidates,
            local_nat,
            remote_nat,
            epoch,
            &mut rng,
            &opts,
        );

        assert_plan_matches(name, &plan, &case["expected"]);

        if let Some(variants_expected) = case.get("variants").and_then(|x| x.as_object()) {
            let variants = plan
                .variants
                .as_ref()
                .unwrap_or_else(|| panic!("{name}: expected variants map"));
            // Serialization must not recurse (variants_non_recursive).
            let _json = serde_json::to_string(&plan)
                .unwrap_or_else(|e| panic!("{name}: ModePlan serialization failed: {e}"));
            for (role_str, var_exp) in variants_expected {
                let role: i32 = role_str.parse().unwrap();
                let var_plan = variants
                    .get(&role)
                    .unwrap_or_else(|| panic!("{name}: missing variant {role}"));
                assert!(
                    var_plan.variants.is_none(),
                    "{name}.variants[{role}] must not nest variants"
                );
                assert_plan_matches(&format!("{name}.variants[{role}]"), var_plan, var_exp);
            }
        }
    }
}

#[test]
fn firewall_parity() {
    let v = load_vectors();
    for case in v["firewall"].as_array().unwrap() {
        let input = &case["input"];
        let expected_norm = case["normalized"].as_i64().map(|x| x as i32);
        let expected_fw = case["is_firewall"].as_bool().unwrap();

        if let Some(code) = input.as_i64() {
            let code_i32 = code as i32;
            assert_eq!(
                normalize_firewall_errno(code_i32),
                expected_norm,
                "normalize_firewall_errno({code_i32})"
            );
            assert_eq!(
                is_firewall_errno(code_i32),
                expected_fw,
                "is_firewall_errno({code_i32})"
            );
        } else if let Some(s) = input.as_str() {
            match s.parse::<i32>() {
                Ok(code_i32) => {
                    assert_eq!(normalize_firewall_errno(code_i32), expected_norm);
                    assert_eq!(is_firewall_errno(code_i32), expected_fw);
                }
                Err(_) => {
                    assert_eq!(expected_norm, None);
                    assert!(!expected_fw);
                }
            }
        } else {
            // null / bool vectors represent non-integer inputs in Python.
            assert_eq!(expected_norm, None);
            assert!(!expected_fw);
        }
    }
}
