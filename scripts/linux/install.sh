#!/bin/sh
set -eu

# One-line Linux installer for p2p-agent (x86_64, aarch64, armv7l/armhf).
# Usage:
#   curl -fsSL https://raw.githubusercontent.com/2061969365/p2p-remote/main/scripts/linux/install.sh | sh -s -- \
#     --controller https://controller.example.com \
#     --token <master-token> [--name my-node] [--base-url <release-url>] [--enable-tun]

CONTROLLER_URL="${P2P_CONTROLLER:-}"
MASTER_TOKEN="${P2P_TOKEN:-}"
DEVICE_NAME="$(hostname 2>/dev/null || printf '%s' 'linux-node')"
BASE_URL="${P2P_BASE_URL:-}"
DEFAULT_GITHUB_BASE_URL="https://github.com/2061969365/p2p-remote/releases/latest/download"
LOCAL_API_LISTEN="127.0.0.1:18800"
ENABLE_TUN="false"
INSTALL_BIN="/usr/local/bin/p2p-agent"
CONFIG_DIR="/etc/p2p-remote"
CONFIG_FILE="${CONFIG_DIR}/agent.toml"
SERVICE_FILE="/etc/systemd/system/p2p-agent.service"

if [ "$(id -u)" -ne 0 ]; then
  if command -v sudo >/dev/null 2>&1; then
    SUDO="sudo"
  else
    echo "ERROR: root privileges or sudo are required." >&2
    exit 1
  fi
else
  SUDO=""
fi

escape_toml() {
  printf '%s' "$1" | awk '
    BEGIN { ORS = "" }
    {
      if (NR > 1) {
        printf "\\n"
      }
      line = $0
      gsub(/\\/, "\\\\", line)
      gsub(/"/, "\\\"", line)
      gsub(/\r/, "\\r", line)
      gsub(/\t/, "\\t", line)
      printf "%s", line
    }
  '
}

usage() {
  sed -n '3,8p' "$0" 2>/dev/null || echo "Usage: install.sh --controller <url> --token <master-token> [--name <name>] [--base-url <url>] [--enable-tun]"
}

while [ "$#" -gt 0 ]; do
  case "$1" in
    --controller)
      if [ "$#" -lt 2 ]; then
        echo "ERROR: --controller requires a value." >&2
        exit 1
      fi
      CONTROLLER_URL="$2"
      shift 2
      ;;
    --token)
      if [ "$#" -lt 2 ]; then
        echo "ERROR: --token requires a value." >&2
        exit 1
      fi
      MASTER_TOKEN="$2"
      shift 2
      ;;
    --name)
      if [ "$#" -lt 2 ]; then
        echo "ERROR: --name requires a value." >&2
        exit 1
      fi
      DEVICE_NAME="$2"
      shift 2
      ;;
    --base-url)
      if [ "$#" -lt 2 ]; then
        echo "ERROR: --base-url requires a value." >&2
        exit 1
      fi
      BASE_URL="$2"
      shift 2
      ;;
    --enable-tun)
      ENABLE_TUN="true"
      shift
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "Unknown option: $1" >&2
      exit 1
      ;;
  esac
done

if [ -z "${CONTROLLER_URL}" ] || [ -z "${MASTER_TOKEN}" ]; then
  echo "ERROR: --controller and --token (or P2P_CONTROLLER / P2P_TOKEN) are required." >&2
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
trap 'rm -rf "${TMP_DIR}"' EXIT INT TERM

echo "==> Detected Linux architecture: ${RAW_ARCH} -> ${TARGET_ARCH}"
DOWNLOADED=0
if [ -z "${BASE_URL}" ]; then
  CTRL_DOWNLOAD_URL="${CONTROLLER_URL%/}/api/v1/releases/download/linux-${TARGET_ARCH}/agent"
  echo "==> Downloading ${ARTIFACT} from controller (${CTRL_DOWNLOAD_URL})"
  if curl -fsSL -H "Authorization: Bearer ${MASTER_TOKEN}" "${CTRL_DOWNLOAD_URL}" -o "${TMP_DIR}/${ARTIFACT}"; then
    DOWNLOADED=1
  else
    echo "==> Warning: controller download failed; falling back to GitHub Releases"
    BASE_URL="${DEFAULT_GITHUB_BASE_URL}"
  fi
fi

if [ "${DOWNLOADED}" -ne 1 ]; then
  BASE_URL="${BASE_URL%/}"
  echo "==> Downloading ${BASE_URL}/${ARTIFACT}"
  curl -fsSL "${BASE_URL}/${ARTIFACT}" -o "${TMP_DIR}/${ARTIFACT}"

  if curl -fsSL "${BASE_URL}/SHA256SUMS.txt" -o "${TMP_DIR}/SHA256SUMS.txt" 2>/dev/null; then
    echo "==> Verifying SHA-256 checksum"
    EXPECTED="$(awk -v name="${ARTIFACT}" '$2 == name || $2 == "*" name { print $1; exit }' "${TMP_DIR}/SHA256SUMS.txt")"
    if [ -n "${EXPECTED}" ]; then
      ACTUAL="$(sha256sum "${TMP_DIR}/${ARTIFACT}" | awk '{ print $1 }')"
      if [ "${EXPECTED}" != "${ACTUAL}" ]; then
        echo "ERROR: SHA-256 mismatch! expected=${EXPECTED} actual=${ACTUAL}" >&2
        exit 1
      fi
      echo "==> SHA-256 verified OK"
    else
      echo "==> Warning: ${ARTIFACT} not listed in SHA256SUMS.txt; skipping checksum check"
    fi
  else
    echo "==> Warning: SHA256SUMS.txt not available; skipping checksum check"
  fi
fi

$SUDO install -d -m 0755 /usr/local/bin
$SUDO install -m 0755 "${TMP_DIR}/${ARTIFACT}" "${INSTALL_BIN}"

resolve_device_id() {
  existing_id=""
  if $SUDO test -f "${CONFIG_FILE}" 2>/dev/null; then
    existing_id="$($SUDO cat "${CONFIG_FILE}" 2>/dev/null | awk '
      /^[[:space:]]*\[/ { exit }
      /^[[:space:]]*device_id[[:space:]]*=/ {
        sub(/^[^=]*=[[:space:]]*/, "")
        if (substr($0, 1, 1) == "\"") {
          sub(/^"/, ""); sub(/".*$/, "")
          print; exit
        } else if (substr($0, 1, 1) == "\x27") {
          sub(/^\x27/, ""); sub(/\x27.*$/, "")
          print; exit
        }
      }
    ' || true)"
  fi
  if [ -n "${existing_id}" ]; then
    printf '%s' "${existing_id}"
    return
  fi

  companion_file="${CONFIG_DIR}/device_id"
  if $SUDO test -f "${companion_file}" 2>/dev/null; then
    existing_id="$($SUDO cat "${companion_file}" 2>/dev/null | awk 'NF { gsub(/^[[:space:]]+|[[:space:]]+$/, ""); print; exit }' || true)"
  fi
  if [ -n "${existing_id}" ]; then
    printf '%s' "${existing_id}"
    return
  fi

  hex12="$(od -An -tx1 -N6 /dev/urandom 2>/dev/null | tr -d ' \t\r\n' || true)"
  if [ "${#hex12}" -lt 12 ] && [ -r /proc/sys/kernel/random/uuid ]; then
    hex12="$(tr -d '-' < /proc/sys/kernel/random/uuid | cut -c1-12)"
  fi
  if [ "${#hex12}" -lt 12 ]; then
    hex12="$(awk 'BEGIN { srand(); printf "%06x%06x", int(rand()*16777216), int(rand()*16777216) }')"
  fi
  printf 'node-%s' "$(printf '%s' "${hex12}" | cut -c1-12)"
}

DEVICE_ID="$(resolve_device_id)"
ESC_CONTROLLER="$(escape_toml "${CONTROLLER_URL}")"
ESC_TOKEN="$(escape_toml "${MASTER_TOKEN}")"
ESC_DEVICE_ID="$(escape_toml "${DEVICE_ID}")"
ESC_NAME="$(escape_toml "${DEVICE_NAME}")"
ESC_LOCAL_API="$(escape_toml "${LOCAL_API_LISTEN}")"

TMP_CONFIG="${TMP_DIR}/agent.toml"
cat > "${TMP_CONFIG}" <<EOF
controller_url = "${ESC_CONTROLLER}"
master_token = "${ESC_TOKEN}"
device_id = "${ESC_DEVICE_ID}"
device_name = "${ESC_NAME}"
role = "auto"
local_api_listen = "${ESC_LOCAL_API}"
fs_enabled = true
fs_read_only = false
power_enabled = true
power_dry_run = false
tun_enabled = ${ENABLE_TUN}
EOF

$SUDO install -d -m 0700 "${CONFIG_DIR}"
$SUDO install -m 0600 "${TMP_CONFIG}" "${CONFIG_FILE}"

TMP_SERVICE="${TMP_DIR}/p2p-agent.service"
cat > "${TMP_SERVICE}" <<EOF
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

$SUDO install -m 0644 "${TMP_SERVICE}" "${SERVICE_FILE}"

if command -v systemctl >/dev/null 2>&1; then
  echo "==> Enabling and starting p2p-agent.service"
  $SUDO systemctl daemon-reload
  $SUDO systemctl enable p2p-agent.service
  $SUDO systemctl restart p2p-agent.service
  $SUDO systemctl status --no-pager p2p-agent.service || true
else
  echo "==> systemd not detected; start manually with: ${INSTALL_BIN} --config ${CONFIG_FILE}"
fi

echo "==> p2p-agent installed successfully."
