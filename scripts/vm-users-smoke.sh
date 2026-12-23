#!/usr/bin/env bash
# Per-VM users smoke test (Linux, needs passwordless sudo).
#
# Runs the real helper as root with `[isolation] vm_users = true` and the
# daemon as the invoking (unprivileged) user, starts a small TCG VM with a
# pool disk on a backing file, an out-of-pool passthrough disk and a
# passthrough CD-ROM, and checks that:
#
#   - QEMU runs as the VM's own uid, not the daemon's;
#   - the daemon still reaches the QMP and VNC sockets QEMU created
#     (default ACL inheritance);
#   - every image has an ACL entry for the VM uid while it runs;
#   - force-stop works, and a hung QEMU is killed through the helper's
#     signal_vm (the daemon may not signal another uid);
#   - a second start works with the files QEMU created on the first run;
#   - the image grants are withdrawn once QEMU has exited;
#   - a passthrough file the daemon does not own and the VM cannot already
#     read is refused with a clear error.
#
# Usage: scripts/vm-users-smoke.sh [target-dir]   (default: target/debug)
# QEMU_UI_SMOKE_KVM=1 uses KVM instead of TCG: the daemon then runs with
# the kvm group (as the service unit gives it) and QEMU must keep it.
# Build first: cargo build -p qemu-ui-helper -p qemu-ui-daemon
set -euo pipefail

bin=${1:-target/debug}
bin=$(cd "$bin" && pwd)
helper=$bin/qemu-ui-helper
daemon=$bin/qemu-uid
for b in "$helper" "$daemon"; do
  [ -x "$b" ] || { echo "missing $b (build it first)" >&2; exit 2; }
done
for t in curl jq setfacl getfacl setpriv python3 qemu-img qemu-system-x86_64 sudo; do
  command -v "$t" >/dev/null || { echo "missing $t" >&2; exit 2; }
done
sudo -n true || { echo "needs passwordless sudo" >&2; exit 2; }

qemu=$(readlink -f "$(command -v qemu-system-x86_64)")
me=$(id -un)
myuid=$(id -u)
# Short: unix socket paths must stay under 108 bytes.
root=/tmp/qui-vmu-$$
data=$root/data
hstate=$root/helper
port=$((20000 + $$ % 20000))
base="http://127.0.0.1:$port/api/v1"
hpid=
dpid=

fail() { echo "FAIL: $*" >&2; dump; exit 1; }
dump() {
  echo "--- helper log" >&2; sudo -n tail -n 40 "$root/helper.log" >&2 || true
  echo "--- daemon log" >&2; tail -n 40 "$root/daemon.log" >&2 || true
  echo "--- run dir" >&2; getfacl -Rpn "$data/r" >&2 2>/dev/null || true; ls -laR "$data/r" >&2 2>/dev/null || true
}
cleanup() {
  local rc=$?
  set +e
  [ -n "$dpid" ] && sudo -n kill "$dpid" 2>/dev/null && wait "$dpid" 2>/dev/null
  sudo -n pkill -KILL -f "[q]emu-system-x86_64 .*$root" 2>/dev/null
  [ -n "$hpid" ] && sudo -n kill "$hpid" 2>/dev/null
  sleep 0.5
  sudo -n rm -rf "$root"
  exit "$rc"
}
trap cleanup EXIT

mkdir -p "$data" "$root/outside"
cat > "$root/helper.toml" <<EOF
daemon_user = "$me"

[isolation]
vm_users = true
vm_uid_base = 610000
vm_uid_count = 50
EOF
sudo -n chown root:root "$root/helper.toml"
sudo -n env RUST_LOG=info "$helper" --config "$root/helper.toml" --state-dir "$hstate" \
  >"$root/helper.log" 2>&1 &
hpid=$!
for _ in $(seq 50); do sudo -n test -S "$hstate/helper.sock" && break; sleep 0.2; done
sudo -n test -S "$hstate/helper.sock" || fail "helper did not start"

kvm_gid=$(getent group kvm | cut -d: -f3) || true
accel=tcg
groups=$(id -G | tr ' ' ,)
if [ "${QEMU_UI_SMOKE_KVM:-}" = 1 ]; then
  [ -n "$kvm_gid" ] && [ -c /dev/kvm ] || { echo "no /dev/kvm or kvm group" >&2; exit 2; }
  accel=kvm
  groups=$groups,$kvm_gid
fi
# setpriv (not plain exec): the daemon keeps the invoking user's ids and,
# for KVM, gets the kvm group without changing the account. umask 077 as
# the service unit sets it: the VM users get `x` on the daemon's
# directories, so nothing in them may be readable by others.
sudo -n setpriv --reuid="$myuid" --regid="$(id -g)" --groups="$groups" -- \
  /bin/sh -c 'umask 077 && exec "$0" "$@"' \
  env RUST_LOG=info "$daemon" --data-dir "$data" --listen "127.0.0.1:$port" \
  --qemu-dir "$(dirname "$qemu")" --helper-socket "$hstate/helper.sock" \
  </dev/null >"$root/daemon.log" 2>&1 &
dpid=$!
for _ in $(seq 300); do [ -s "$data/api-token" ] && curl -sf -o /dev/null -H "Authorization: Bearer $(cat "$data/api-token")" "$base/health" && break; sleep 0.2; done
token=$(cat "$data/api-token" 2>/dev/null) || fail "daemon did not start"
api() { # method path [json]
  local out code
  out=$(curl -s -w '\n%{http_code}' -X "$1" -H "Authorization: Bearer $token" \
    -H 'content-type: application/json' ${3:+--data "$3"} "$base$2")
  code=${out##*$'\n'}
  out=${out%$'\n'*}
  [[ $code == 2* ]] || { echo "$1 $2 -> $code: $out" >&2; return 1; }
  printf '%s' "$out"
}

for _ in $(seq 600); do
  c=$(api GET /host/capabilities) || true
  [ "$(jq -r '.scan.running' <<<"$c")" = false ] && [ "$(jq -r '.caps | type' <<<"$c")" = object ] && break
  sleep 0.5
done
jq -e '.caps.binaries | any(.arch == "x86_64")' <<<"$c" >/dev/null || fail "no x86_64 QEMU probed"

api PUT /settings/expert '{"enabled": true}' >/dev/null || fail "enabling expert mode"
pool=$(api GET /pools | jq -r '.[] | select(.name == "default") | .path')
[ -d "$pool" ] || fail "no default pool"
qemu-img create -q -f qcow2 "$pool/base.qcow2" 64M
qemu-img create -q -f qcow2 -b "$pool/base.qcow2" -F qcow2 "$pool/disk.qcow2"
outside=$root/outside/extra.raw
qemu-img create -q -f raw "$outside" 8M
iso=$root/outside/media.iso
head -c 1M /dev/zero >"$iso"
# Nothing readable by others: every access has to come from a grant.
chmod 600 "$pool/base.qcow2" "$pool/disk.qcow2" "$outside" "$iso"
chmod 700 "$root/outside" "$pool"
# Another user's world-readable file is used as it is, never changed.
shared=$root/outside/shared.iso
sudo -n install -o root -g root -m 0644 "$iso" "$shared"

spec=$(api GET "/vms/defaults?arch=x86_64&name=vmusers" | jq .spec) || fail "no defaults"
spec=$(jq --arg accel "$accel" --arg out "$outside" --arg iso "$iso" --arg shared "$shared" '
  .accel = $accel | .cpu.model = (if $accel == "kvm" then "host" else "qemu64" end) | .memory.size_mib = 128
  | .disks = [{image: {pool: "default", name: "disk.qcow2"}, bus: "virtio"}]
  | .passthrough = ["-drive", "file=\($out),format=raw,if=none,id=extra",
                    "-drive", "file=\($iso),format=raw,if=none,id=cd,readonly=on",
                    "-drive", "file=\($shared),format=raw,if=none,id=sh,readonly=on"]' <<<"$spec")
vm=$(api POST /vms "$(jq -n --argjson s "$spec" '{spec: $s}')" | jq -r .summary.id) \
  || fail "creating the VM"

state() { api GET "/vms/$vm" | jq -r '.summary.state'; }
wait_state() {
  for _ in $(seq 150); do [ "$(state)" = "$1" ] && return 0; sleep 0.2; done
  fail "VM did not reach $1 (is $(state))"
}
qemu_pid() { pgrep -f -n "[q]emu-system-x86_64 .*$vm" || true; }
has_acl() { getfacl -cpn "$1" 2>/dev/null | grep -q "^user:$2:"; }

check_running() {
  wait_state running
  pid=$(qemu_pid)
  [ -n "$pid" ] || fail "no QEMU process"
  quid=$(awk '/^Uid:/{print $2}' "/proc/$pid/status")
  [ "$quid" != "$myuid" ] && [ "$quid" -ge 610000 ] && [ "$quid" -lt 610050 ] \
    || fail "QEMU runs as uid $quid, not a per-VM uid"
  awk '/^Gid:/{print $2}' "/proc/$pid/status" | grep -qx "$quid" || fail "QEMU gid is not $quid"
  qgroups=$(awk '/^Groups:/{$1=""; print}' "/proc/$pid/status" | tr -d ' ')
  [ "$qgroups" = "$kvm_gid" ] || fail "QEMU has groups '$qgroups', want only kvm ('$kvm_gid')"
  echo "ok: QEMU $pid runs as per-VM uid $quid ($accel), groups: ${qgroups:-none}"
  # The VM's uid reaches its own files only, not the daemon's database.
  if sudo -n setpriv --reuid="$quid" --regid="$quid" --clear-groups \
      head -c1 "$data/qemu-ui.db" >/dev/null 2>&1; then
    fail "the VM's uid can read the daemon's database"
  fi
  echo "ok: the VM's uid cannot read the daemon's database"
  # QMP: the daemon reads state and pauses/resumes through it.
  api POST "/vms/$vm/actions/pause" '{}' >/dev/null || fail "pause over QMP"
  wait_state paused
  api POST "/vms/$vm/actions/resume" '{}' >/dev/null || fail "resume over QMP"
  wait_state running
  echo "ok: daemon drives QMP"
  # VNC: the socket QEMU created inherited the daemon's default ACL entry.
  vnc=$(find "$data/r" -name '*vnc*' -type s | head -n1)
  [ -n "$vnc" ] || fail "no VNC socket"
  banner=$(timeout 5 python3 -c 'import socket,sys; s=socket.socket(socket.AF_UNIX); s.connect(sys.argv[1]); print(s.recv(12).decode())' "$vnc") \
    || fail "daemon user cannot connect to $vnc"
  [[ $banner == RFB* ]] || fail "unexpected VNC banner '$banner'"
  echo "ok: daemon user reaches the VNC socket ($banner)"
  for f in "$pool/disk.qcow2" "$pool/base.qcow2" "$outside" "$iso"; do
    has_acl "$f" "$quid" || fail "$f has no ACL entry for uid $quid"
  done
  getfacl -cpn "$pool/base.qcow2" | grep -q "^user:$quid:r--" || fail "backing file is not read-only"
  getfacl -cpn "$iso" | grep -q "^user:$quid:r--" || fail "read-only passthrough is not read-only"
  getfacl -cpn "$shared" | grep -q "^user:[0-9]" && fail "another user's file was changed"
  echo "ok: images, backing file and passthrough files granted"
}

check_released() {
  for _ in $(seq 50); do has_acl "$pool/disk.qcow2" "$quid" || break; sleep 0.2; done
  for f in "$pool/disk.qcow2" "$pool/base.qcow2" "$outside" "$iso"; do
    has_acl "$f" "$quid" && fail "$f still grants uid $quid after exit"
  done
  echo "ok: grants withdrawn"
}

api POST "/vms/$vm/actions/start" '{}' >/dev/null || fail "start"
check_running
api POST "/vms/$vm/actions/force-stop" '{}' >/dev/null || fail "force-stop"
wait_state stopped
kill -0 "$pid" 2>/dev/null && fail "QEMU survived force-stop"
echo "ok: force-stop (QMP quit)"
check_released

api POST "/vms/$vm/actions/start" '{}' >/dev/null || fail "second start (files QEMU created last run)"
check_running
# A hung QEMU: QMP `quit` times out and the daemon, which may not signal
# another uid, has the helper kill it (signal_vm).
sudo -n kill -STOP "$pid"
api POST "/vms/$vm/actions/force-stop" '{}' >/dev/null || fail "force-stop of a hung QEMU"
wait_state stopped
kill -0 "$pid" 2>/dev/null && fail "hung QEMU survived force-stop"
sudo -n grep 'signal_vm' "$root/helper.log" | grep -q '"ok":true' || fail "signal_vm was not used"
echo "ok: hung QEMU killed through the helper's signal_vm"
check_released

# A file the daemon does not own and the VM uid cannot read: refused.
sudo -n install -o root -m 0600 /dev/null "$root/outside/secret.raw"
sudo -n truncate -s 1M "$root/outside/secret.raw"
spec=$(jq --arg f "$root/outside/secret.raw" '.passthrough += ["-drive", "file=\($f),format=raw,if=none,id=s"]' <<<"$spec")
api PUT "/vms/$vm" "$(jq -n --argjson s "$spec" '{spec: $s}')" >/dev/null || fail "updating the VM"
if err=$(api POST "/vms/$vm/actions/start" '{}' 2>&1); then
  sleep 2
  [ "$(state)" = running ] && fail "a root-only file was granted"
fi
grep -q "not owned by the daemon user" <<<"$err$(tail -n 50 "$root/daemon.log")" \
  || fail "no clear error for a foreign file: $err"
echo "ok: foreign file refused"

echo "PASS: per-VM users"
