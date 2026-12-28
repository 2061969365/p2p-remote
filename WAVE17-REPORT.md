# Wave 17 Report — Deployment, Forced IPv4 Reconnect Proof & 5-Node Pure IPv4 Matrix

> **Security Hygiene**: Zero passwords, tokens, SSH keys, or raw personal WAN IPs are included in this report. Zero-Relay P2P (`allow_relay: false`) enforced throughout.

## 1. Commit & 4/4 GitHub Actions CI Gate

- **Branch / Commit**: `main` @ `be235cf` (`be235cffedf8acae9e49fea18ceab9f6c6ce3355`)
- **Android APK**: `dist/p2p-remote-android.apk`
  - **Size**: `38,954,051` bytes
  - **SHA-256**: `538a48c99f8ec07d5814a8755d843ed53025ed80825fc17d1ba97f0890581024`

| Workflow | Run ID | Status |
|---|---|---|
| CI Unit & Security | `52209474568` | **success** |
| Matrix Linux-Windows & TUN CI | `52209474546` | **success** |
| Android Emulator E2E | `52209474609` | **success** |
| Build All Targets (`workflow_dispatch` on `main`) | `52209525901` | **success** |

## 2. Production 3-Node Deployment Status

| Node | Binary SHA-256 | Status |
|---|---|---|
| OCI Controller (`<OCI_HOST>:18080`) | `d36b328c51e419949f1e48ecfc28e09a6234559aeb63e076c0dbba74554abf96` | `active`, `18080/udp` STUN bound, `/api/v1/health` = `{"ok":true,"relay_enabled":false,"protocol_version":1}`, `transport_pref: "ipv6_first"`, `allow_relay: false`, `allow_file_proxy: true`. |
| OneCloud ARMv7 (`onecloud-armv7`) | `19b734ea33ea2c988f35c4db71581315dcbd06bdc041029542384be3df0bd74e` | Deployed via in-memory `SSH_ASKPASS` (temp helper deleted), `p2p-agent.service` `active` (PID `7449`). |
| Local Windows (`win-home-host`) | agent: `123e6b25d82c47de37d7a1a2cf05451df86dfd3174bb93a957ad68ffea5233b1`<br>tray: `54c13422655538d3abe9fc55bc920a8d9dc5710d916595bddb1efac79c9b7ab4` | Running detached (PID `24420`), logging to `%LOCALAPPDATA%\P2PRemote\agent-wave17.log`. |

### Post-Wave 17 Production Health (Bonus Real-Phone Confirmation)

- `p2p-tray-windows-x86_64.exe --once`: **`green`** (`P2P Remote [OK] Direct | 2 peers | RTT 9.1/11.3ms`)
  - `win-home-host` → `onecloud-armv7`: **`connected`**, `punch_ipv4`, **`13.42 ms`**, **`0.0%` loss**, `tx/rx: 82016/128018` bytes, `0` retransmits.
  - `win-home-host` → `android-1aa16c3d` (real phone came online during run): **`connected`**, **`direct_lan`** (`10.22.200.185:59221`), **`9.082 ms`**, **`0.0%` loss**, `attempt_count: 1`.

## 3. Proof Test A — `win-home-host` ↔ `onecloud-armv7` Forced `ipv4_only`

Switched production OCI `18080` temporarily to `transport_pref: "ipv4_only"` (confirmed hot-reloaded on Windows via `ConfigPush`) and triggered cold restarts of `p2p-agent.service` on OneCloud, then restored `transport_pref: "ipv6_first"` (verified via `GET /api/v1/network`).

- **Log-verified fresh cold `punch_ipv4` establishments** (no 12,750-pkt flood, no handshake timeout):
  - Establishment 1 (`02:37:47` → `02:37:54`, **`7.1 s`**, `pair_count=3`, `timeout_s=16`): `punch_ipv4`, **`11.542 ms`**, **`0.0%` loss**, `attempt_count=1`.
  - Rapid restart transient (`02:39:14`–`02:40:11`): 4 consecutive `16 s` punch attempts timed out cleanly while `RandomSymmetric` port mapping rotated (including 1 stale `nat_type=unknown` offer).
  - Establishment 2 (`02:40:11` → `02:40:22`, **`11.0 s`**, `pair_count=3`, `timeout_s=16`): `punch_ipv4`, **`13.815 ms`**, **`0.0%` loss**, `attempt_count=2`.
- **Restore verified**: `GET /api/v1/network` → `transport_pref: "ipv6_first"`, `allow_relay: false`, `allow_file_proxy: true`.

## 4. Proof Test B — Ephemeral 5-Node Pure IPv4 Matrix (`live-punch-matrix.yml`)

- **Run ID**: `52211424484` (`run_label=wave17-ipv4`, `disable_ipv6=true`, `hold_secs=120`, `headSha=be235cf`)
- **Pre-flight on ephemeral OCI `18089`**:
  - `GET /api/v1/network` verified BEFORE dispatch: `allow_relay: false`, `allow_file_proxy: true`, `transport_pref: "ipv4_only"`, **`members`: `["01-gh-android", "02-gh-linux", "03-gh-windows", "04-onecloud", "05-win-home"]`** (all 5 explicitly registered).
  - Observed NAT types: `01-gh-android` (`Cone`), `02-gh-linux` (`RandomSymmetric`), `03-gh-windows` (`Cone`), `04-onecloud` (`LinearSymmetric` initially / `RandomSymmetric` during punch), `05-win-home` (`Cone`).
- **GitHub Job Conclusions**:
  - `Live Matrix Android API 34 (wave17-ipv4)`: **success** (**4/4 peers connected `punch_ipv4`!**)
  - `Live Matrix Windows (wave17-ipv4)`: **success** (**4/4 peers connected `punch_ipv4`!**)
  - `Live Matrix Linux (wave17-ipv4)`: **failure** (sole failure: `02-gh-linux ↔ 04-onecloud` double-`RandomSymmetric` NAT; plus post-exit `502` probing `03-gh-windows`)

### All 10 Physical Pairs Result Matrix

| Pair | Connected | Path Kind | RTT (ms) | TTC (s) | Loss (%) | Direct FS | Proxy FS |
|---|---|---|---:|---:|---:|---|---|
| `01-gh-android ↔ 02-gh-linux` | **Yes** | `punch_ipv4` | `60.85` | `4.0` | `0.0` | **PASS** (`65KB`, `1.13s`) | n/a |
| `01-gh-android ↔ 03-gh-windows` | **Yes** | `punch_ipv4` | `1.56–3.16` | `2.0` | `0.0` | **PASS** (`65KB`, `0.21s`) | n/a |
| `01-gh-android ↔ 04-onecloud` | **Yes** | `punch_ipv4` | `229.95–230.95` | `5.0` | `0.0` | **PASS** (`65KB`, `3.77s`) | **PASS** (`32KB` + Range 206, `4.87s`) |
| `01-gh-android ↔ 05-win-home` | **Yes** | `punch_ipv4` | `235.12–235.54` | `2.0` | `0.0` | **PASS** (`65KB`, `4.34s`) | **PASS** (`32KB` + Range 206, `2.54s`) |
| `02-gh-linux ↔ 03-gh-windows` | **Yes** | `punch_ipv4` | `61.10–61.57` | `4.0` | `0.1–0.2` | Windows→Linux **PASS** (`256KB`, `2.22s`); Linux→Windows `502` post-exit | n/a |
| `02-gh-linux ↔ 05-win-home` | **Yes** | `punch_ipv4` | `186.20–188.72` | `7.0` | `0.0` | **PASS** (`256KB` + Range 206, `7.19s`) | n/a |
| `03-gh-windows ↔ 04-onecloud` | **Yes** | `punch_ipv4` | `226.05–226.28` | `30.4` | `0.0` | **PASS** (`256KB` + Range 206, `7.31s`) | n/a |
| `03-gh-windows ↔ 05-win-home` | **Yes** | `punch_ipv4` | `225.70–226.33` | `2.0` | `0.0` | **PASS** (`256KB` + Range 206, `7.08s`) | n/a |
| `04-onecloud ↔ 05-win-home` | **Yes** | `punch_ipv4` | `14.28–14.38` | — | `0.0` | Verified in Wave 15/16 | n/a |
| `02-gh-linux ↔ 04-onecloud` | **No** | `punching_ipv4` | — | timeout | — | `peer_not_connected` | n/a |

**Headline**: **9 / 10 physical pairs (`90%`) connected directly via pure IPv4 hole-punching (`allow_relay: false`) across 5 nodes in 3 regions**, including:
- `01-gh-android ↔ 04-onecloud` (**`5.0 s`, `230 ms`, `0.0%` loss, Direct FS + Proxy FS PASS**)
- `03-gh-windows ↔ 04-onecloud` (**`30.4 s`, `226 ms`, `0.0%` loss, Direct FS 256KB PASS**)
- `01-gh-android ↔ 05-win-home` (**`2.0 s`, `235 ms`, `0.0%` loss, Direct FS + Proxy FS PASS**)
- `02-gh-linux ↔ 05-win-home` (**`7.0 s`, `187 ms`, `0.0%` loss, Direct FS 256KB PASS**)
- `03-gh-windows ↔ 05-win-home` (**`2.0 s`, `226 ms`, `0.0%` loss, Direct FS 256KB PASS**)

### Failure Detail (`02-gh-linux ↔ 04-onecloud`)

- Both endpoints were classified as **`RandomSymmetric`** during the punch window — the single theoretical limit of pure UDP hole-punching with zero relay (`allow_relay: false`).
- Sample sanitized log line from `04-onecloud`:
  ```
  WARN p2p_agent::session_manager: PunchEngine did not establish bidirectional IPv4 pinhole; failing immediately peer=02-gh-linux target=<GH_LINUX_WAN>:9947
  ```
- Additionally, `02-gh-linux` probed `03-gh-windows` Direct FS/power after `03-gh-windows` had already completed and shut down (`HTTP 502`).

### Mandatory Cleanup Verification

- Temp `05-win-home` (`18809`) & `%TEMP%\wave17-win`: **stopped / deleted**
- Temp `04-onecloud` (`18809`) & `/tmp/wave17-onecloud`: **stopped / deleted**
- Ephemeral OCI `18089` controller & temp `18089/tcp`, `18089/udp` iptables rules: **stopped / removed** (`NO_18089_IPTABLES`)
- GitHub Secrets `LIVE_TEST_CONTROLLER_URL` & `LIVE_TEST_TOKEN`: **deleted** (`gh secret list` empty)
- Production OCI `18080`: `active`, `/api/v1/health` `ok: true`, `relay_enabled: false`
- Production Windows `18800`: tray **`green`** (`Direct | 2 peers | RTT 9.1/11.3ms`)
