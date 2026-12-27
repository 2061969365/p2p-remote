#!/usr/bin/env bash
set -euo pipefail

# One-line Linux installer for p2p-agent (x86_64, aarch64, armv7l/armhf).
# Usage:
#   curl -fsSL <base-url>/install.sh | sudo bash -s -- \
#     --controller https://controller.example.com \
#     --token <master-token> [--name my-node] [--base-url <release-url>] [--enable-tun]

CONTROLLER_URL=""
MASTER_TOKEN=""
DEVICE_NAME="$(hostname 2>/dev/null || echo 'linux-node')"
BASE_URL="https://github.com/example/p2p-remote/releases/latest/download"
ENABLE_TUN="false"
INSTALL_BIN="/usr/local/bin/p2p-agent"
CONFIG_DIR="/etc/p2p-remote"
CONFIG_FILE="${CONFIG_DIR}/agent.toml"
SERVICE_FILE="/etc/systemd/system/p2p-agent.service"

while [[ $# -gt 0 ]]; do
  case "$1" in
    --controller)
      CONTROLLER_URL="${2:-}"
      shift 2
      ;;
    --token)
      MASTER_TOKEN="${2:-}"
      shift 2
      ;;
    --name)
      DEVICE_NAME="${2:-}"
      shift 2
      ;;
    --base-url)
      BASE_URL="${2:-}"
      shift 2
      ;;
    --enable-tun)
      ENABLE_TUN="true"
      shift
      ;;
    -h|--help)
      sed -n '3,8p' "$0"
      exit 0
      ;;
    *)
      echo "Unknown option: $1" >&2
      exit 1
      ;;
  esac
done

if [[ -z "${CONTROLLER_URL}" || -z "${MASTER_TOKEN}" ]]; then
  echo "ERROR: --controller and --token are required." >&2
  exit 1
fi

RAW_ARCH="$(uname -m)"
case "${RAW_ARCH}" in
  x86_64|amd64)
    TARGET_ARCH="x86_64"
    ;;
  aarch64|arm64)
    TARGET_ARCH="aarch64"
    ;;
  armv7l|armv7|armhf)
    TARGET_ARCH="armv7"
    ;;
  *)
    echo "ERROR: Unsupported architecture: ${RAW_ARCH}" >&2
    exit 1
    ;;
esac

ARTIFACT="p2p-agent-linux-${TARGET_ARCH}"
TMP_DIR="$(mktemp -d)"
trap 'rm -rf "${TMP_DIR}"' EXIT

echo "==> Detected Linux architecture: ${RAW_ARCH} -> ${TARGET_ARCH}"
echo "==> Downloading ${BASE_URL}/${ARTIFACT}"
curl -fsSL "${BASE_URL}/${ARTIFACT}" -o "${TMP_DIR}/${ARTIFACT}"

if curl -fsSL "${BASE_URL}/SHA256SUMS.txt" -o "${TMP_DIR}/SHA256SUMS.txt" 2>/dev/null; then
  echo "==> Verifying SHA-256 checksum"
  (
    cd "${TMP_DIR}"
    EXPECTED="$(grep -E "  ${ARTIFACT}$" SHA256SUMS.txt | awk '{print $1}' | head -n1 || true)"
    if [[ -n "${EXPECTED}" ]]; then
      ACTUAL="$(sha256sum "${ARTIFACT}" | awk '{print $1}')"
      if [[ "${EXPECTED}" != "${ACTUAL}" ]]; then
        echo "ERROR: SHA-256 mismatch! expected=${EXPECTED} actual=${ACTUAL}" >&2
        exit 1
      fi
      echo "==> SHA-256 verified OK"
    else
      echo "==> Warning: ${ARTIFACT} not listed in SHA256SUMS.txt; skipping checksum check"
    fi
  )
else
  echo "==> Warning: SHA256SUMS.txt not available; skipping checksum check"
fi

install -d -m 0755 /usr/local/bin
install -m 0755 "${TMP_DIR}/${ARTIFACT}" "${INSTALL_BIN}"

install -d -m 0700 "${CONFIG_DIR}"
cat > "${CONFIG_FILE}" <<EOF
controller_url = "${CONTROLLER_URL}"
master_token = "${MASTER_TOKEN}"
device_name = "${DEVICE_NAME}"
role = "auto"
local_api_listen = "127.0.0.1:18800"
fs_enabled = true
fs_read_only = false
power_enabled = true
power_dry_run = false
tun_enabled = ${ENABLE_TUN}
EOF
chmod 0600 "${CONFIG_FILE}"

cat > "${SERVICE_FILE}" <<EOF
[Unit]
Description=p2p-remote headless node agent
After=network-online.target
Wants=network-online.target

[Service]
Type=simple
ExecStart=${INSTALL_BIN} --config ${CONFIG_FILE}
Restart=always
RestartSec=3
MemoryMax=64M
NoNewPrivileges=true

[Install]
WantedBy=multi-user.target
EOF

if command -v systemctl >/dev/null 2>&1; then
  echo "==> Enabling and starting p2p-agent.service"
  systemctl daemon-reload
  systemctl enable p2p-agent.service
  systemctl restart p2p-agent.service
  systemctl status --no-pager p2p-agent.service || true
else
  echo "==> systemd not detected; start manually with: ${INSTALL_BIN} --config ${CONFIG_FILE}"
fi

echo "==> p2p-agent installed successfully."
