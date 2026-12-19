#!/usr/bin/env bash
# Smoke-test a built Nexus: start `nexus serve` against a throwaway config folder and home,
# check it answers /healthz, that its token file is private, that /mcp wants the token and
# that it never prints the token. Touches nothing outside one temporary folder.
#
#   packaging/smoke-test.sh PATH_TO_NEXUS_PROGRAM
#   packaging/smoke-test.sh PATH_TO_UNPACKED_BUNDLE_FOLDER
set -euo pipefail

target="${1:?usage: smoke-test.sh PATH_TO_NEXUS_PROGRAM_OR_BUNDLE_FOLDER}"
if [ -d "$target" ]; then
  found="$(find "$target" -type f -name nexus -perm -u+x | head -n1)"
  [ -n "$found" ] || { echo "no 'nexus' program under $target" >&2; exit 1; }
  target="$found"
fi
[ -x "$target" ] || { echo "$target is not a program" >&2; exit 1; }

tmp="$(mktemp -d)"
pid=""
cleanup() {
  [ -z "$pid" ] || kill "$pid" 2>/dev/null || true
  [ -n "$tmp" ] && [ -d "$tmp" ] && rm -rf "${tmp:?}"
}
trap cleanup EXIT

mkdir -p "$tmp/home"
export NEXUS_CONFIG_DIR="$tmp/config"
export HOME="$tmp/home" XDG_CONFIG_HOME="$tmp/home/.config" XDG_DATA_HOME="$tmp/home/.local/share"

"$target" serve > "$tmp/out.txt" 2>&1 &
pid=$!

fail() { echo "FAIL: $1" >&2; echo "--- output ---" >&2; cat "$tmp/out.txt" >&2; exit 1; }

mode_of() { stat -c '%a' "$1" 2>/dev/null || stat -f '%Lp' "$1"; }

file="$NEXUS_CONFIG_DIR/local-server.json"
port=""
for _ in $(seq 1 150); do
  kill -0 "$pid" 2>/dev/null || fail "nexus serve exited early"
  if [ -f "$file" ]; then
    port="$(sed -n 's/.*"port": *\([0-9]*\).*/\1/p' "$file" | head -n1)"
    if [ -n "$port" ] && curl -fsS --max-time 2 "http://127.0.0.1:$port/healthz" > "$tmp/health.json" 2>/dev/null; then
      break
    fi
  fi
  port=""
  sleep 0.2
done
[ -n "$port" ] || fail "no answer from /healthz in 30 seconds"

grep -q '"service":"nexus-http"' "$tmp/health.json" || fail "/healthz did not answer like Nexus: $(cat "$tmp/health.json")"
[ "$(mode_of "$file")" = "600" ] || fail "local-server.json is mode $(mode_of "$file"), not 600"
[ "$(mode_of "$NEXUS_CONFIG_DIR")" = "700" ] || fail "the config folder is mode $(mode_of "$NEXUS_CONFIG_DIR"), not 700"

token="$(sed -n 's/.*"token": *"\([0-9a-f]*\)".*/\1/p' "$file" | head -n1)"
[ "${#token}" = "64" ] || fail "the token is not 64 hex characters"
sleep 0.5
if grep -q "$token" "$tmp/out.txt"; then fail "nexus serve printed its token"; fi

status="$(curl -s -o /dev/null -w '%{http_code}' --max-time 3 -X POST -H 'Content-Type: application/json' -d '{}' "http://127.0.0.1:$port/mcp")"
[ "$status" = "401" ] || fail "/mcp without a token answered $status, not 401"

echo "ok: $target answered /healthz on port $port; token file is private; /mcp wants the token"
