#!/usr/bin/env bash
# Exercise the real native installer and installed binary in a disposable
# prefix. Do not install a system unit or change machine/user configuration.
set -euo pipefail
repo=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
binary=$(realpath "${1:?usage: bash tests/native-install-smoke.sh RELEASE_BINARY EXPECTED_VERSION}")
version=${2:?expected version}
tmp=$(mktemp -d /tmp/lvyou-native.XXXXXXXX)
prefix=$tmp/install
config=$prefix/etc/env
data=$prefix/data
program=$prefix/bin/lvyou-smsweb-rust
unit=$prefix/systemd/lvyou-smsweb.service
pid=
cleanup() {
  if [[ -n "$pid" ]]; then kill "$pid" 2>/dev/null || true; wait "$pid" 2>/dev/null || true; fi
  rm -rf "$tmp"
}
trap cleanup EXIT

install_binary() {
  bash "$repo/deploy/install.sh" --source "$repo" --prefix "$prefix" --binary "$@"
}

install_binary "$binary"
cmp "$binary" "$program"
[[ $(stat -c '%a' "$config") == 600 ]]
[[ $(stat -c '%a' "$data") == 700 ]]
[[ $(stat -c '%a' "$unit") == 644 ]]
grep -Fxq "BMDB=$data/data.db" "$config"
grep -Fxq 'BMUIPASS=' "$config"
if grep -Eq '^BMSETUPMODE[[:space:]]*=' "$config"; then
  echo 'A new native configuration must not set a setup mode implicitly' >&2
  exit 1
fi
grep -Fxq "ExecStart=$program" "$unit"
grep -Fxq "EnvironmentFile=$config" "$unit"
grep -Fxq "ReadWritePaths=$data" "$unit"

# Save a test-only mode that avoids exposing an unclaimed account on a runner.
port=$(python3 - <<'PY'
import socket
with socket.socket() as sock:
    sock.bind(("127.0.0.1", 0))
    print(sock.getsockname()[1])
PY
)
printf '\n# native smoke fixture settings\nBMSETUPMODE=code\nSERVER_PORT=%s\n' "$port" >> "$config"
cp "$config" "$tmp/config-before"
touch "$data/retained-user-file"
start_local() {
  env -i PATH="$PATH" BMCONFIG="$config" "$program" >"$tmp/service.log" 2>&1 &
  pid=$!
  local url="http://127.0.0.1:$port"
  local ready=false
  for ((try=0; try<60; try++)); do
    if curl --noproxy '*' -fsS --max-time 1 "$url/api/health" >"$tmp/health" 2>/dev/null; then ready=true; break; fi
    if ! kill -0 "$pid" 2>/dev/null; then break; fi
    sleep 0.25
  done
  if [[ "$ready" != true ]]; then cat "$tmp/service.log" >&2; return 1; fi
  jq -e --arg expected "$version" '.version==$expected and .status=="ok" and .db=="ok"' "$tmp/health"
  curl --noproxy '*' -fsS --max-time 2 "$url/api/setup/status" |
    jq -e --arg expected "$version" '.version==$expected and .required==true and .code_required==true and .mode=="code"'
  curl --noproxy '*' -fsS --max-time 2 "$url/" >"$tmp/index"
  grep -Eq '<script[^>]+src="/static/assets/' "$tmp/index"
  kill "$pid"
  wait "$pid" || true
  pid=
}
start_local
test -s "$data/data.db"
cp "$data/data.db" "$tmp/database-before"

assert_unchanged() {
  cmp "$1" "$program"
  cmp "$config" "$tmp/config-before"
  cmp "$data/data.db" "$tmp/database-before"
  test -f "$data/retained-user-file"
}

reject_fixture() {
  local fixture=$1 message=$2
  if install_binary "$fixture" >"$tmp/rejected.log" 2>&1; then
    echo "Installer unexpectedly accepted: $message" >&2
    exit 1
  fi
  assert_unchanged "$binary"
}

# Header preflight must reject invalid inputs without executing them or touching
# the original program, configuration or database.
printf '#!/bin/sh\nexit 0\n' >"$tmp/invalid"
head -c 16 "$binary" >"$tmp/truncated"
cp "$binary" "$tmp/wrong-machine"
# Linux ELF e_machine is at byte offset 18 in both ELF32 and ELF64. Zero is
# EM_NONE, not any supported CPU, regardless of the binary’s endianness.
printf '\000\000' | dd of="$tmp/wrong-machine" bs=1 seek=18 conv=notrunc status=none
chmod 755 "$tmp/invalid" "$tmp/truncated" "$tmp/wrong-machine"
reject_fixture "$tmp/invalid" 'non-ELF input'
reject_fixture "$tmp/truncated" 'truncated ELF header'
reject_fixture "$tmp/wrong-machine" 'unsupported ELF machine'

# ELF loaders ignore tail bytes: distinct runnable fixtures exercise replacement
# without making CI obtain two other release binaries.
for n in 1 2; do
  cp "$binary" "$tmp/replacement-$n"
  chmod 755 "$tmp/replacement-$n"
  printf '\nLVYOU_NATIVE_INSTALL_TEST_FIXTURE_%s\n' "$n" >>"$tmp/replacement-$n"
done

mkdir "$prefix/.install.lock"
reject_fixture "$tmp/replacement-1" 'prefix with an existing install lock'
grep -Fq '安装锁' "$tmp/rejected.log"
test -d "$prefix/.install.lock"
rmdir "$prefix/.install.lock"

# Force the same second deterministically; contents prove both backups survive.
mkdir "$tmp/fixed-clock"
printf '#!/bin/sh\nprintf "20261223000000\\n"\n' >"$tmp/fixed-clock/date"
chmod 755 "$tmp/fixed-clock/date"
PATH="$tmp/fixed-clock:$PATH" install_binary "$tmp/replacement-1"
assert_unchanged "$tmp/replacement-1"
PATH="$tmp/fixed-clock:$PATH" install_binary "$tmp/replacement-2"
assert_unchanged "$tmp/replacement-2"
shopt -s nullglob
backups=("$program".prev.20261223000000.*)
[[ ${#backups[@]} == 2 ]]
if cmp -s "$binary" "${backups[0]}"; then
  first=${backups[0]} second=${backups[1]}
else
  first=${backups[1]} second=${backups[0]}
fi
cmp "$binary" "$first"
cmp "$tmp/replacement-1" "$second"

# Existing env stays untouched when an optional external frontend is installed.
mkdir "$tmp/external-static"
printf '<!doctype html><title>Native installer test fixture</title>\n' >"$tmp/external-static/index.html"
PATH="$tmp/fixed-clock:$PATH" install_binary "$tmp/replacement-2" --static "$tmp/external-static" >"$tmp/static.log"
cmp "$tmp/external-static/index.html" "$prefix/share/static/index.html"
grep -Fq '手工核对并设置 BMSTATIC=' "$tmp/static.log"
assert_unchanged "$tmp/replacement-2"
after=("$program".prev.*)
[[ ${#after[@]} == 2 ]]
cmp "$binary" "$first"
cmp "$tmp/replacement-1" "$second"
# A fresh optional static install must not leave a config pointing at an
# unpublished static tree when the final binary rename is refused.
fail_prefix=$tmp/fail-fresh
mkdir "$tmp/fail-publish"
cat >"$tmp/fail-publish/mv" <<'SH'
#!/usr/bin/env bash
if [[ ${!#} == "$LVYOU_FAIL_DEST" ]]; then
  printf 'native smoke: injected binary publication failure\n' >&2
  exit 73
fi
exec "$LVYOU_REAL_MV" "$@"
SH
chmod 755 "$tmp/fail-publish/mv"
real_mv=$(command -v mv)
if PATH="$tmp/fail-publish:$PATH" LVYOU_REAL_MV="$real_mv" \
    LVYOU_FAIL_DEST="$fail_prefix/bin/lvyou-smsweb-rust" bash "$repo/deploy/install.sh" \
    --source "$repo" --prefix "$fail_prefix" --binary "$binary" --static "$tmp/external-static" \
    >"$tmp/fail-fresh.log" 2>&1; then
  echo 'Installer unexpectedly succeeded after binary publication failure' >&2
  exit 1
fi
grep -Fq 'native smoke: injected binary publication failure' "$tmp/fail-fresh.log"
for rel in etc/env share/static bin/lvyou-smsweb-rust .install.lock; do
  [[ ! -e "$fail_prefix/$rel" && ! -L "$fail_prefix/$rel" ]]
done
bash "$repo/deploy/install.sh" --source "$repo" --prefix "$fail_prefix" --binary "$binary"
cmp "$binary" "$fail_prefix/bin/lvyou-smsweb-rust"
if grep -Eq '^BMSTATIC[[:space:]]*=' "$fail_prefix/etc/env"; then
  echo 'Standard retry unexpectedly activated an external static override' >&2
  exit 1
fi

start_local
echo "Native installer smoke passed ($version)"
