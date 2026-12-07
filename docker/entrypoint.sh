#!/bin/sh
set -eu

# Fail closed if accidentally launched as UID 0.
if [ "$(id -u)" -eq 0 ]; then
  echo "easyhub container refuses to run as root (UID 0)" >&2
  exit 1
fi

BIND_HOST="${EASYHUB_BIND_HOST:-127.0.0.1}"
DATA_DIR="${EASYHUB_DATA_DIR:-/var/lib/easyhub/data}"
RUNTIME_DIR="${EASYHUB_RUNTIME_DIR:-/var/lib/easyhub/runtime}"
EASYHUBD_BIN="${EASYHUBD_BIN:-/usr/local/bin/easyhubd}"

# Load token from secret file when EASYHUB_AUTH_TOKEN_FILE is configured.
if [ -n "${EASYHUB_AUTH_TOKEN_FILE:-}" ]; then
  if [ ! -r "$EASYHUB_AUTH_TOKEN_FILE" ]; then
    echo "EASYHUB_AUTH_TOKEN_FILE is not readable: $EASYHUB_AUTH_TOKEN_FILE" >&2
    exit 1
  fi
  EASYHUB_AUTH_TOKEN="$(tr -d '\r\n' < "$EASYHUB_AUTH_TOKEN_FILE")"
  export EASYHUB_AUTH_TOKEN
fi

is_loopback_host() {
  case "$1" in
    127.0.0.1|::1|"[::1]"|localhost)
      return 0
      ;;
    *)
      return 1
      ;;
  esac
}

validate_auth_token() {
  token="$1"
  if [ -z "$token" ]; then
    return 1
  fi
  if [ "${#token}" -lt 32 ]; then
    return 1
  fi
  # Reject ASCII whitespace or control characters in bearer tokens.
  if printf '%s' "$token" | LC_ALL=C grep -q '[[:space:][:cntrl:]]'; then
    return 1
  fi
  return 0
}

# Fail-Closed: exposing the daemon outside loopback requires a strong auth token.
if ! is_loopback_host "$BIND_HOST"; then
  if ! validate_auth_token "${EASYHUB_AUTH_TOKEN:-}"; then
    echo "Refusing non-loopback bind ($BIND_HOST) without a valid EASYHUB_AUTH_TOKEN (>= 32 non-whitespace chars)" >&2
    exit 1
  fi
fi

export EASYHUB_BIND_HOST="$BIND_HOST"
export EASYHUB_DATA_DIR="$DATA_DIR"
export EASYHUB_RUNTIME_DIR="$RUNTIME_DIR"

if [ "$#" -eq 0 ]; then
  exec "$EASYHUBD_BIN" serve
fi

exec "$EASYHUBD_BIN" "$@"
