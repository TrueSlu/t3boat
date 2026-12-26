#!/usr/bin/env bash
# Whether t3boat can still read a T3 Code release: runs two of its servers, one as this computer's
# and one as a machine's, in homes of their own, and reads them with t3boat's own code
# (`reads_a_real_t3`). Needs Node, cargo and bash; about 20 s once built.
#   check-t3.sh [version: latest (default), nightly, 0.1.17, ...]
set -euo pipefail

version="${1:-latest}"
cd "$(dirname "$0")/../src-tauri"
work="$(mktemp -d)"
servers=()
cleanup() {
  [ ${#servers[@]} = 0 ] || kill "${servers[@]}" 2>/dev/null || true
  wait 2>/dev/null || true
  rm -rf "$work"
}
trap cleanup EXIT

# Built first, so a slow build doesn't run with the servers up.
cargo test --lib --no-run
npm install --prefix "$work/t3" --no-audit --no-fund --silent "t3@$version"

# T3's CLI in one of the two homes.
for home in computer machine; do
  mkdir -p "$work/$home"
  cat >"$work/$home/t3" <<SH
#!/bin/sh
HOME="$work/$home" T3CODE_HOME="$work/$home/.t3" exec "$work/t3/node_modules/.bin/t3" "\$@"
SH
  chmod +x "$work/$home/t3"
done

# serve <home> <port>
serve() {
  "$work/$1/t3" serve --host 127.0.0.1 --port "$2" --no-browser >"$work/$1/log" 2>&1 &
  servers+=($!)
}
descriptor() { curl -sf -m 2 "http://localhost:$1/.well-known/t3/environment"; }
# until_ok <seconds> <what> <command...>
until_ok() {
  local seconds="$1" what="$2"
  shift 2
  for _ in $(seq "$seconds"); do
    "$@" >/dev/null && return
    sleep 1
  done
  echo "gave up waiting for $what" >&2
  tail -n 20 "$work"/*/log >&2
  exit 1
}

"$work/computer/t3" --version # downloads the release, once
"$work/machine/t3" --version
serve computer 47901
serve machine 47902
until_ok 60 "this computer's T3" descriptor 47901
until_ok 60 "the machine's T3" descriptor 47902

# The name `provision.sh` gives a machine shows while T3 runs.
settings="$work/machine/.t3/userdata/settings.json"
node -e '
  const fs = require("fs"), f = process.argv[1];
  const s = fs.existsSync(f) ? JSON.parse(fs.readFileSync(f, "utf8")) : {};
  fs.writeFileSync(f + ".new", JSON.stringify({ ...s, environmentName: "check-t3" }));
  fs.renameSync(f + ".new", f);
' "$settings"
named() { descriptor 47902 | grep -q '"label":"check-t3"'; }
until_ok 15 "the machine's name to show" named

CHECK_T3_CLI="$work/computer/t3" \
  T3CODE_HOME="$work/computer/.t3" \
  CHECK_T3_MACHINE=http://localhost:47902 \
  CHECK_T3_TOKEN="$("$work/machine/t3" auth session issue --token-only --ttl 1h --label check-t3)" \
  cargo test --lib t3check::tests::reads_a_real_t3 -- --exact --ignored --nocapture
echo "t3boat reads T3 $version"
