#!/bin/sh
set -eu

# Fail closed if accidentally launched as UID 0.
if [ "$(id -u)" -eq 0 ]; then
  echo "easyhub container refuses to run as root (UID 0)" >&2
  exit 1
fi

BIND_HOST="${EASYHUB_BIND_HOST:-127.0.0.1}"
DATA_DIR="${EASYHUB_DATA_DIR:-/var/lib/easyhub/data}"
HOME_DIR="${EASYHUB_HOME:-$DATA_DIR}"
CONFIG_DIR="${EASYHUB_CONFIG_DIR:-$DATA_DIR/config}"
RUNTIME_ROOT="${EASYHUB_RUNTIME_ROOT:-/var/lib/easyhub/runtime}"
EASYHUBD_BIN="${EASYHUBD_BIN:-/usr/local/bin/easyhubd}"

# Load token from secret file when EASYHUB_AUTH_TOKEN_FILE is configured.
if [ -n "${EASYHUB_AUTH_TOKEN_FILE:-}" ]; then
  if [ ! -f "$EASYHUB_AUTH_TOKEN_FILE" ] || [ ! -r "$EASYHUB_AUTH_TOKEN_FILE" ]; then
    echo "EASYHUB_AUTH_TOKEN_FILE is not a readable file: $EASYHUB_AUTH_TOKEN_FILE" >&2
    exit 1
  fi
  # Bound secret file reads (512-byte token max + trailing CRLF).
  token_bytes="$(wc -c < "$EASYHUB_AUTH_TOKEN_FILE" | tr -d '[:space:]')"
  if [ "$token_bytes" -gt 514 ]; then
    echo "EASYHUB_AUTH_TOKEN_FILE exceeds 512-byte token cap" >&2
    exit 1
  fi
  # Strip only a single trailing CR/LF; embedded newlines must remain so validation fails closed.
  raw_token="$(cat "$EASYHUB_AUTH_TOKEN_FILE")"
  EASYHUB_AUTH_TOKEN="${raw_token%$(printf '\r')}"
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
  token_len="$(printf '%s' "$token" | LC_ALL=C wc -c | tr -d '[:space:]')"
  if [ "$token_len" -lt 32 ] || [ "$token_len" -gt 512 ]; then
    return 1
  fi
  # Require printable non-whitespace ASCII only (0x21..=0x7E) including rejecting embedded newlines.
  bad_bytes="$(printf '%s' "$token" | LC_ALL=C tr -d '!-~' | LC_ALL=C wc -c | tr -d '[:space:]')"
  if [ "$bad_bytes" -ne 0 ]; then
    return 1
  fi
  return 0
}

# Fail-Closed: exposing the daemon outside loopback requires a strong auth token.
if ! is_loopback_host "$BIND_HOST"; then
  if ! validate_auth_token "${EASYHUB_AUTH_TOKEN:-}"; then
    echo "Refusing non-loopback bind ($BIND_HOST) without a valid EASYHUB_AUTH_TOKEN (32..=512 printable ASCII chars)" >&2
    exit 1
  fi
fi

export EASYHUB_BIND_HOST="$BIND_HOST"
export EASYHUB_HOME="$HOME_DIR"
export EASYHUB_DATA_DIR="$DATA_DIR"
export EASYHUB_CONFIG_DIR="$CONFIG_DIR"
export EASYHUB_RUNTIME_ROOT="$RUNTIME_ROOT"

if [ "$#" -eq 0 ]; then
  exec "$EASYHUBD_BIN" serve
fi

exec "$EASYHUBD_BIN" "$@"
