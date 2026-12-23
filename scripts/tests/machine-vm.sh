#!/usr/bin/env bash
# Test: the machine installer (deploy/machine/) in a real Debian VM, from the
# provider's user data to the reports of a locked machine.
# Usage: sudo scripts/tests/machine-vm.sh
#
# Linux, as root: it makes a tap device and firewall rules, and removes them.
# Needs KVM, qemu (system and utils), its network card's boot ROM (ipxe-qemu),
# xorriso, dnsmasq, nmap, ping, iptables, openssl, ssh-keygen, python3, sfdisk,
# and UEFI firmware on arm64.
# Variables:
#   MACHINE_PROGRAMS    directory with barking, barking-node, barking-gate and
#                       barking-agent, static, for this machine; without it
#                       they are built with Docker
#   MACHINE_IMAGE       Debian image already downloaded (its digest is checked)
#   MACHINE_VM_EMULATE  1: software emulation instead of KVM; slow
#   MACHINE_VM_TIMEOUT  seconds for the installation up to the first report
#                       after the restart (default 600, 2400 when emulated)
#   MACHINE_VM_KEEP     directory that keeps the consoles
set -euo pipefail

racine="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
# shellcheck source=scripts/release-lib.sh
. "$racine/scripts/release-lib.sh"
[ "$(uname -s)" = Linux ] || erreur "this test needs Linux (a privileged container will do)"
[ "$(id -u)" -eq 0 ] || erreur "this test needs root, for its network device"
[ -x "$racine/scripts/build-installer.sh" ] || erreur "scripts/build-installer.sh is missing"

image_date=20261217-2695
case "$(uname -m)" in
  x86_64)
    arch=x86_64 other=aarch64 debian=amd64
    image_sum=95353a3ba8480eb3560ccbb6cff82738d9d0fb066cc30fff9ce8d6978468f8cb82d5b935b8f150d3f481f33dba62be6b2236e7a79111e33569762269867a2e42
    qemu=(qemu-system-x86_64 -machine q35)
    emulated_cpu=max
    ;;
  aarch64)
    arch=aarch64 other=x86_64 debian=arm64
    image_sum=d9edec26f04bb196caa6d49e351be5b2b1e34db01cfb954b4a70da605b4c64e2128b7520c8ca25e226da2c504ca56c35df186c3ee62368aa62b5a615c283135c
    qemu=(qemu-system-aarch64 -machine virt -bios /usr/share/qemu-efi-aarch64/QEMU_EFI.fd)
    emulated_cpu=neoverse-n1
    ;;
  *) erreur "unsupported architecture" ;;
esac
if [ "${MACHINE_VM_EMULATE:-}" = 1 ]; then
  echo "software emulation, slow"
  qemu+=(-accel "tcg,thread=multi" -cpu "$emulated_cpu")
  limit="${MACHINE_VM_TIMEOUT:-2400}"
else
  [ -w /dev/kvm ] || erreur "no /dev/kvm: this test needs KVM (or MACHINE_VM_EMULATE=1, slow)"
  qemu+=(-accel kvm -cpu host)
  limit="${MACHINE_VM_TIMEOUT:-600}"
fi
for tool in "${qemu[0]}" qemu-img xorriso dnsmasq nmap ping iptables openssl ssh-keygen python3 curl sfdisk; do
  command -v "$tool" >/dev/null 2>&1 || erreur "$tool is required for this test"
done
rom=""
while IFS= read -r dir; do
  [ ! -e "$dir/efi-virtio.rom" ] || rom="$dir/efi-virtio.rom"
done < <("${qemu[0]}" -L help)
[ -n "$rom" ] || erreur "efi-virtio.rom (ipxe-qemu) is required for this test"

host=203.0.113.1
guest=203.0.113.2
tap=barking-vm
mac=52:54:00:62:6b:01
tmp="$(mktemp -d "${TMPDIR:-/tmp}/barking-machine-vm.XXXXXX")"
children=()
vm=""
cleanup() {
  local code=$? console
  set +e
  if [ "$code" -ne 0 ]; then
    for console in "$tmp"/*.console; do
      [ -e "$console" ] || continue
      echo "--- end of $(basename "$console")"
      grep -av '^BARKING-VM' "$console" | tail -n 60
    done >&2
  fi
  {
    [ -z "${MACHINE_VM_KEEP:-}" ] || cp "$tmp"/*.console "$tmp"/*.json "$MACHINE_VM_KEEP/"
    [ -z "$vm" ] || { kill "$vm"; wait "$vm"; }
    [ "${#children[@]}" -eq 0 ] || kill "${children[@]}"
    umount "$tmp/disk"
    iptables -t nat -D POSTROUTING -s "$host/24" ! -o "$tap" -j MASQUERADE
    iptables -D FORWARD -i "$tap" -j ACCEPT
    iptables -D FORWARD -o "$tap" -j ACCEPT
    ip link del "$tap"
    rm -rf "$tmp"
  } 2>/dev/null
}
trap cleanup EXIT

ok() { echo "ok   $1"; }
echec() { echo "FAIL $1" >&2; exit 1; }

# --- The programs, the installer and the image.
version="$(version_du_workspace "$racine")"
programs="${MACHINE_PROGRAMS:-}"
target="$arch-unknown-linux-musl"
if [ -z "$programs" ]; then
  # The build image of the releases, but quick builds: this test is not about
  # the programs. One build each, as scripts/repro-build.sh does.
  programs="$tmp/programs"
  mkdir "$programs"
  docker build -q -f "$racine/docker/repro.Dockerfile" -t barking-machine-vm-build "$racine/docker"
  docker run --rm -v "$racine:/build:ro" -v "$programs:/out" -w /build \
    -e "TARGET=$target" -e CARGO_TARGET_DIR=/tmp/target -e CARGO_PROFILE_DEV_DEBUG=false \
    -e CARGO_PROFILE_DEV_STRIP=symbols -e "RUSTFLAGS=-C target-feature=+crt-static" \
    barking-machine-vm-build sh -ec '
      for p in barking-node barking-gate barking-agent barking-cli; do
        cargo build --locked -p "$p" --target "$TARGET"
      done
      cd "/tmp/target/$TARGET/debug"
      cp barking barking-node barking-gate barking-agent /out/'
fi

www="$tmp/www"
mkdir "$www"
for p in barking-node barking-gate barking-agent; do
  cp "$programs/$p" "$www/$p-$version-$target"
  echo "not for this test" > "$www/$p-$version-$other-unknown-linux-musl"
done
(cd "$www" && sha256sum barking-* > SHA256SUMS)

token="vm-test-$(openssl rand -hex 16)"
"$racine/scripts/build-installer.sh" --version "$version" --sums "$www/SHA256SUMS" \
  --out "$tmp/install.sh" --base-url "http://$host:8000"
sed -i -e "s|@ENROL_TOKEN@|$token|" -e 's|@API_URL@|http://127.0.0.1:8080/api|' "$tmp/install.sh"

ssh-keygen -q -t ed25519 -N '' -f "$tmp/ssh"
python3 "$racine/scripts/tests/machine-vm.py" user-data "$tmp/user-data" "$tmp/install.sh" "$(cat "$tmp/ssh.pub")"
printf 'instance-id: barking-vm\nlocal-hostname: barking-vm\n' > "$tmp/meta-data"
xorriso -as mkisofs -quiet -V cidata -J -r -o "$tmp/seed.iso" "$tmp/user-data" "$tmp/meta-data" 2>/dev/null

image="${MACHINE_IMAGE:-}"
if [ -z "$image" ]; then
  image="$tmp/debian.qcow2"
  curl -fsSL --retry 5 -o "$image" \
    "https://cloud.debian.org/images/cloud/trixie/$image_date/debian-13-genericcloud-$debian-$image_date.qcow2"
fi
echo "$image_sum  $image" | sha512sum -c --quiet -

# --- The network: public addresses for the VM alone, DHCP and DNS from here.
ip tuntap add dev "$tap" mode tap
ip addr add "$host/24" dev "$tap"
ip link set "$tap" up
[ "$(cat /proc/sys/net/ipv4/ip_forward)" = 1 ] || echo 1 > /proc/sys/net/ipv4/ip_forward
iptables -t nat -A POSTROUTING -s "$host/24" ! -o "$tap" -j MASQUERADE
iptables -I FORWARD -i "$tap" -j ACCEPT
iptables -I FORWARD -o "$tap" -j ACCEPT
dnsmasq --keep-in-foreground --conf-file=/dev/null --user=root --bind-interfaces \
  --interface="$tap" --except-interface=lo --dhcp-range="$guest,$guest,12h" \
  --dhcp-host="$mac,$guest" --dhcp-leasefile="$tmp/leases" --log-facility="$tmp/dnsmasq.log" &
children+=($!)
python3 -m http.server 8000 --bind "$host" --directory "$www" >"$tmp/http.log" 2>&1 &
children+=($!)

# --- The machine.
start() { # $1 = disk (made from the image if new), $2 = console
  [ -e "$1" ] || qemu-img create -q -f qcow2 -F qcow2 -b "$(realpath "$image")" "$1" 10G
  : > "$2"
  "${qemu[@]}" -smp 4 -m 2048 -display none -no-user-config \
    -drive "file=$1,if=virtio,format=qcow2" \
    -drive "file=$tmp/seed.iso,if=virtio,format=raw,readonly=on" \
    -netdev "tap,id=net,ifname=$tap,script=no,downscript=no" \
    -device "virtio-net-pci,netdev=net,mac=$mac" -device virtio-rng-pci \
    -serial "file:$2" -monitor "unix:$tmp/monitor,server,nowait" &
  vm=$!
}
wait_off() { # $1 = seconds; the VM must turn itself off
  local end=$((SECONDS + $1))
  while kill -0 "$vm" 2>/dev/null; do
    [ "$SECONDS" -lt "$end" ] || return 1
    sleep 1
  done
  wait "$vm" || return 1
  vm=""
}
power_button() {
  python3 -c '
import socket, sys
s = socket.socket(socket.AF_UNIX)
s.connect(sys.argv[1])
s.recv(4096)
s.sendall(b"system_powerdown\n")
s.recv(4096)' "$tmp/monitor"
  wait_off "$limit" || echec "the machine turns off when asked"
}
report() { python3 "$racine/scripts/tests/machine-vm.py" check "$@"; }
absent() { # $1 = text that must not be in the file $2, $3 = what it means
  if grep -aqF -- "$1" "$2"; then echec "$3"; fi
}
banner="barking: installing"

# --- A program that is not the one of the release: the machine turns off, and
# turns off again if somebody starts it.
agent="$www/barking-agent-$version-$target"
mv "$agent" "$tmp/agent"
echo "another program" > "$agent"
start "$tmp/refused.qcow2" "$tmp/refused.console"
wait_off "$limit" || echec "a wrong digest turns the machine off"
grep -aqF "$banner" "$tmp/refused.console" || echec "the installer ran (wrong digest)"
grep -aqF "failed while installing the programs" "$tmp/refused.console" \
  || echec "the console says where the installation failed"
absent "BARKING-VM" "$tmp/refused.console" "a machine that failed sends nothing"
ok "a wrong digest turns the machine off"
start "$tmp/refused.qcow2" "$tmp/refused-again.console"
wait_off "$limit" || echec "a machine whose installation failed does not stay on"
absent "login:" "$tmp/refused-again.console" "no login prompt after a failure"
ok "it turns off again when it is started again"
mv "$tmp/agent" "$agent"

# --- The real installation.
began=$SECONDS
start "$tmp/machine.qcow2" "$tmp/machine.console"
report "$tmp/machine.console" "$tmp/first.json" "$limit" "$version" "$token" "$guest" \
  || echec "a good report after the restart"
ok "a good report after the restart ($((SECONDS - began)) s)"
grep -aqF "$banner" "$tmp/machine.console" || echec "the installer's first line is on the console"

identifier() { python3 -c 'import json, sys; print(json.load(open(sys.argv[1]))["enrolment"][sys.argv[2]])' "$tmp/first.json" "$1"; }
gate_id="$(identifier gate_id)"
"$programs/barking" gate-keys "$guest:4435" "$gate_id" > "$tmp/keys" || echec "the gate gives its keys on UDP 4435"
grep -qF '"day"' "$tmp/keys" || echec "the gate gives its keys on UDP 4435"
ok "the gate gives its keys on UDP 4435"
# A node has no such keys. It says so after it has proved its identity: another
# program, or none, gives another message.
if "$programs/barking" gate-keys "$guest:4433" "$(identifier node_id)" >"$tmp/node" 2>&1 \
  || ! grep -qF 'request not supported by this node' "$tmp/node"; then
  cat "$tmp/node" >&2
  echec "the node answers on UDP 4433"
fi
ok "the node answers on UDP 4433"

# nmap's 1,000 most common ports hold port 22. "filtered": no answer at all.
nmap -n -Pn -sS -T4 --top-ports 1000 -oG "$tmp/scan" "$guest" >/dev/null
nmap -n -Pn -sS -p 22 -oG "$tmp/scan22" "$guest" >/dev/null
grep -qF 'Ignored State: filtered (1000)' "$tmp/scan" \
  || { cat "$tmp/scan" >&2; echec "the 1,000 most common TCP ports do not answer"; }
grep -qF '22/filtered/tcp' "$tmp/scan22" || { cat "$tmp/scan22" >&2; echec "TCP 22 does not answer"; }
# The machine was there to answer.
ping -c 1 -W 5 "$guest" >/dev/null || echec "the machine answers a ping"
ok "TCP 22 and the 1,000 most common TCP ports do not answer"

# --- A second start with the same user data.
power_button
first_boot="$(python3 -c 'import json, sys; print(json.load(open(sys.argv[1]))["boot"])' "$tmp/first.json")"
start "$tmp/machine.qcow2" "$tmp/second.console"
end=$((SECONDS + limit))
until
  # The enrolment is on the first console.
  cat "$tmp/machine.console" "$tmp/second.console" > "$tmp/both"
  report "$tmp/both" "$tmp/second.json" 5 "$version" "$token" "$guest" "$first_boot" 2>"$tmp/why"
do
  [ "$SECONDS" -lt "$end" ] || { cat "$tmp/why" >&2; echec "a good report after a second start"; }
done
absent "$banner" "$tmp/second.console" "a second start does not run the installer again"
ok "a second start does not run the installer again"
# This image does show one until the installer locks it: cloud-init runs the
# installer after the getty has started. Without this, the absence of a prompt,
# here and after the failure above, would prove nothing. Either console will do:
# the kernel may write in the middle of one.
grep -aqF "barking-vm login:" "$tmp/refused.console" "$tmp/machine.console" \
  || echec "the image shows a login prompt before it is locked"
absent "login:" "$tmp/second.console" "no login prompt on the console"
ok "no login prompt on the console"
power_button

# --- What is left on the disk, read from outside.
qemu-img convert -O raw "$tmp/machine.qcow2" "$tmp/machine.raw"
offset="$(sfdisk -J "$tmp/machine.raw" | python3 -c '
import json, sys
partitions = json.load(sys.stdin)["partitiontable"]["partitions"]
print(max(partitions, key=lambda p: p["size"])["start"] * 512)')"
disk="$tmp/disk"
mkdir "$disk"
mount -o "ro,loop,offset=$offset" "$tmp/machine.raw" "$disk"
[ -s "$disk/etc/barking/files.sha256" ] || echec "the disk is the machine's"
left="$(grep -rlaF --devices=skip -e "$token" "$disk" || true)"
[ -z "$left" ] || echec "the token is still in: $left"
for console in "$tmp"/*.console; do
  grep -av BARKING-VM "$console" > "$tmp/console" || true
  absent "$token" "$tmp/console" "the token is not on the console"
done
ok "the token is nowhere on the disk nor on the console"
grep -q '^provider:' "$disk/etc/passwd" || echec "the provider's user exists"
open="$(awk -F: '$2 !~ /^[!*]/ {print $1}' "$disk/etc/shadow")"
[ -z "$open" ] || echec "accounts with a password: $open"
open="$(awk -F: '$7 != "/usr/sbin/nologin" {print $1}' "$disk/etc/passwd")"
[ -z "$open" ] || echec "accounts with a shell: $open"
[ -z "$(find "$disk/etc/sudoers.d" -mindepth 1)" ] || echec "/etc/sudoers.d is empty"
[ -z "$(find "$disk/root" "$disk/home" -name 'authorized_keys*')" ] || echec "no authorized_keys"
[ ! -e "$disk/usr/sbin/sshd" ] || echec "no SSH server"
[ "$(stat -c %a "$disk/etc/barking/agent.json")" = 600 ] || echec "agent.json is 0600"
ok "every account is locked, the provider's included"

echo "OK: a hosted machine installs and locks itself"
