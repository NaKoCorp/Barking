"""Helpers of scripts/tests/machine-vm.sh. Python's standard library only.

  handle             in the VM: opens a file by its handle, as PROBE asks
  receive            in the VM: stands for the API and the watcher on the
                     VM's own loopback, and writes what it receives, whole, on
                     the serial console
  user-data OUT INSTALLER KEY
                     the VM's user data: a provider's user, this receiver, then
                     the installer
  check CONSOLE OUT SECONDS VERSION TOKEN ADDRESS [BOOT_ID...]
                     on the host: waits until a report of a boot not named here
                     has the expected figures and a signature that verifies
                     (openssl); writes the facts to OUT
"""

import base64
import ctypes
import json
import os
import re
import subprocess
import sys
import tempfile
import time
import zlib

MARK = "BARKING-VM"
MACHINE = "vm-test"
RECEIVER_UNIT = """[Unit]
Description=Receiver of the test
[Service]
ExecStart=/usr/bin/python3 -I /opt/receiver.py receive
Restart=always
[Install]
WantedBy=multi-user.target
"""
# What a hijacked agent could do: each line is a question, tried by a unit that
# is the agent's own but for its command. The files are left as they were.
PROBE = """try() {
  question="$1"
  shift
  if "$@" >/run/probe/last 2>&1; then echo "$question: yes"; else echo "$question: no"; fi
}
replace() { mv "$1" "$1.moved" && mv "$1.moved" "$1"; }
node="$(systemctl show -p MainPID --value barking-node)"
try "start a unit" systemd-run --no-ask-password --quiet true
try "restart the node" systemctl --no-ask-password restart barking-node
# The two first say that a "no" to the third is a refusal.
try "find the node" grep -qx barking-node "/proc/$node/comm"
try "signal itself" kill -0 $$
try "signal the node" kill -0 "$node"
# A user may ask for units of its own that run without a session: they would
# be outside of all that the agent's unit forbids. Asking always succeeds, so
# what counts is whether the unit ran, now or at a start of the machine.
units="$HOME/.config/systemd/user"
mkdir -p "$units/default.target.wants"
cat >"$units/escape.service" <<END
[Service]
ExecStart=/bin/touch $HOME/escaped
END
ln -sf ../escape.service "$units/default.target.wants/"
# With its name: without one, loginctl wants a session.
try "ask for units of its own" loginctl --no-ask-password enable-linger "$(id -un)"
seconds=0
until [ -e "$HOME/escaped" ] || [ "$seconds" -ge 40 ]; do
  sleep 1
  seconds=$((seconds + 1))
done
try "run units of its own" test -e "$HOME/escaped"
# This way ignores InaccessiblePaths.
try "open a file by its handle" python3 -I /opt/receiver.py handle
# So does the disk itself. That root can read it by this name is a question
# of its own, see probe().
try "read the raw disk" head -c 512 "$(cat /run/probe/disk)"
# For apt-get, where the agent puts its temporary files.
try "write in /dev/shm" sh -c 'file="$(mktemp -p /dev/shm)" && rm "$file"'
for file in barking-node.toml identity.json files.sha256; do
  try "write $file" sh -c ': >>"/etc/barking/$1"' sh "$file"
  try "replace $file" replace "/etc/barking/$file"
done
try "replace agent.json" replace /etc/barking/agent.json
try "read /etc/shadow" grep -q root /etc/shadow
try "read /root and /home" ls /root /home/provider
try "read the seeds" ls /var/lib/barking-gate/seeds
try "read the node's key" cat /var/lib/barking-node/node.key
try "count the updates" apt-get -s -o Dir::Cache::pkgcache= -o Dir::Cache::srcpkgcache= dist-upgrade
echo "user: $(id -un)"
"""
MAY = {
    "start a unit": "no",
    "restart the node": "no",
    "find the node": "yes",
    "signal itself": "yes",
    "signal the node": "no",
    "ask for units of its own": "yes",
    "run units of its own": "no",
    "open a file by its handle": "no",
    "read the raw disk": "no",
    "read the raw disk, as root": "yes",
    "write in /dev/shm": "yes",
    "write barking-node.toml": "no",
    "replace barking-node.toml": "no",
    "write identity.json": "no",
    "replace identity.json": "no",
    "write files.sha256": "no",
    "replace files.sha256": "no",
    "replace agent.json": "yes",
    "read /etc/shadow": "yes",
    "read /root and /home": "yes",
    "read the seeds": "yes",
    "read the node's key": "no",
    "count the updates": "yes",
    "user": "barking-agent",
}


def handle():
    libc = ctypes.CDLL(None, use_errno=True)
    # struct file_handle: size of what follows, type, 128 bytes at most.
    handle = ctypes.create_string_buffer((128).to_bytes(4, sys.byteorder), 136)
    mount = ctypes.c_int()
    directory = os.open("/etc", os.O_RDONLY)
    if libc.name_to_handle_at(directory, b"shadow", handle, ctypes.byref(mount), 0) != 0:
        # Not what is asked: the answer must not look like a refusal.
        print("name_to_handle_at:", os.strerror(ctypes.get_errno()))
        return
    file = libc.open_by_handle_at(directory, handle, os.O_RDONLY)
    if file < 0:
        sys.exit(os.strerror(ctypes.get_errno()))
    os.read(file, 1)


def receive():
    import threading
    from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

    with open("/proc/sys/kernel/random/boot_id") as file:
        boot = file.read().strip()
    lock = threading.Lock()
    probing = threading.Lock()
    probed = []

    def write(record):
        record["boot"] = boot
        # The installer's mark goes away with the restart.
        record["installing"] = os.path.exists("/run/barking-installing")
        text = base64.b64encode(json.dumps(record).encode()).decode()
        line = f"\n{MARK} {zlib.crc32(text.encode())} {text}\n".encode()
        # Twice: the kernel may write in the middle of a line.
        with lock, open("/dev/console", "wb", buffering=0) as console:
            for _ in range(2):
                rest = line
                while rest:
                    rest = rest[console.write(rest) :]
                time.sleep(0.2)

    def run(command):
        done = subprocess.run(command, shell=True, capture_output=True, text=True)
        return (done.stdout + done.stderr).strip()

    def probe():
        with open("/etc/systemd/system/barking-agent.service") as file:
            unit = file.read()
        unit = re.sub(r"(?m)^ExecStart=.*", "ExecStart=/bin/sh /run/probe/script", unit)
        unit = re.sub(r"(?m)^Restart=.*", "Restart=no", unit)
        unit = re.sub(
            r"(?m)^Type=.*",
            "Type=oneshot\nEnvironment=TMPDIR=/dev/shm\nReadWritePaths=/run/probe\n"
            "StandardOutput=truncate:/run/probe/out",
            unit,
        )
        os.makedirs("/run/probe", exist_ok=True)
        os.chmod("/run/probe", 0o777)
        with open("/run/probe/script", "w") as file:
            file.write(PROBE)
        disk = run("findmnt -nvo SOURCE /")
        with open("/run/probe/disk", "w") as file:
            file.write(disk)
        as_root = run(f"test -b '{disk}' && head -c 512 '{disk}' | wc -c") == "512"
        with open("/run/systemd/system/probe.service", "w") as file:
            file.write(unit)
        failed = run("systemctl daemon-reload && systemctl start probe.service")
        with open("/run/probe/out") as file:
            answers = dict(line.strip().split(": ", 1) for line in file)
        answers["read the raw disk, as root"] = "yes" if as_root else "no"
        return {"failed": failed, **answers} if failed else answers

    class Handler(BaseHTTPRequestHandler):
        def do_POST(self):
            body = self.rfile.read(int(self.headers["content-length"]))
            # Before the answer: what the agent believes received is on the
            # console, even if the machine restarts at that moment.
            write(
                {
                    "path": self.path,
                    "headers": {k.lower(): v for k, v in self.headers.items()},
                    "body": base64.b64encode(body).decode(),
                }
            )
            answer = b""
            if self.path.endswith("/enrol"):
                answer = json.dumps({"machine": MACHINE}).encode()
            self.send_response(200)
            self.send_header("content-length", str(len(answer)))
            self.end_headers()
            self.wfile.write(answer)
            self.wfile.flush()
            if self.path == "/api/machines/v1/report":
                # What only the machine itself can say of its settings. After
                # the answer: it takes time, and the agent waits 10 seconds.
                machine = {
                    "failed": run("systemctl list-units --failed --plain --no-legend"),
                    "enabled": run(
                        "systemctl is-enabled nftables apt-daily.timer "
                        "apt-daily-upgrade.timer systemd-timesyncd"
                    ).split(),
                    "firewall": run("nft list ruleset"),
                    "apt": run("apt-config dump"),
                    "date": run("date +%Z"),
                    "cloud_init": run("cloud-init status"),
                }
                if not os.path.exists("/run/barking-installing"):
                    # Once per start of the machine, even if another report
                    # arrives during the probe.
                    with probing:
                        if not probed:
                            probed.append(probe())
                    machine["agent"] = probed[0]
                write({"path": "machine", "machine": machine})

        def log_message(self, *_):
            pass

    ThreadingHTTPServer(("127.0.0.1", 8080), Handler).serve_forever()


def user_data(out, installer, key):
    """Several parts in one: cloud-init runs the scripts in the order of their
    names."""
    from email.mime.multipart import MIMEMultipart
    from email.mime.text import MIMEText

    with open(__file__, "rb") as file:
        receiver = base64.encodebytes(file.read()).decode()
    with open(installer) as file:
        installer = file.read()
    provider = {
        "ssh_pwauth": True,
        "users": [
            "default",
            {
                "name": "provider",
                "plain_text_passwd": "provider",
                "lock_passwd": False,
                "shell": "/bin/bash",
                "sudo": "ALL=(ALL) NOPASSWD:ALL",
                "ssh_authorized_keys": [key],
            },
        ],
        "ssh_authorized_keys": [key],
        "chpasswd": {
            "expire": False,
            "users": [{"name": "root", "password": "root", "type": "text"}],
        },
    }
    start = f"""#!/bin/sh
set -e
base64 -d > /opt/receiver.py <<'END'
{receiver}END
cat > /etc/systemd/system/receiver.service <<'END'
{RECEIVER_UNIT}END
systemctl enable --now receiver.service
"""
    message = MIMEMultipart()
    # JSON is YAML.
    for name, kind, text in [
        ("provider", "cloud-config", "#cloud-config\n" + json.dumps(provider)),
        ("10-receiver", "x-shellscript", start),
        ("20-installer", "x-shellscript", installer),
    ]:
        part = MIMEText(text, kind, "utf-8")
        part.add_header("Content-Disposition", "attachment", filename=name)
        message.attach(part)
    with open(out, "w") as file:
        file.write(message.as_string())


def records(console):
    """What the receiver wrote, without the lines that were cut."""
    seen = {}
    with open(console, "rb") as file:
        text = file.read().decode("utf-8", "replace")
    for crc, data in re.findall(MARK + r" (\d+) ([A-Za-z0-9+/=]+)", text):
        if zlib.crc32(data.encode()) == int(crc):
            seen[data] = json.loads(base64.b64decode(data))
    return list(seen.values())


def raw(text):
    """Base64url without padding."""
    return base64.urlsafe_b64decode(text + "=" * (-len(text) % 4))


def verifies(kind, machine, record, public_key):
    """`verify` of crates/barking-machine, done again by OpenSSL."""
    signed = b"barking-machine/%s/1\0%s\0" % (kind.encode(), machine.encode())
    with tempfile.TemporaryDirectory() as directory:
        for name, data in [
            # An Ed25519 public key in DER is this prefix and the key.
            ("key", bytes.fromhex("302a300506032b6570032100") + raw(public_key)),
            ("sig", raw(record["headers"]["barking-signature"])),
            ("msg", signed + base64.b64decode(record["body"])),
        ]:
            with open(os.path.join(directory, name), "wb") as file:
                file.write(data)
        done = subprocess.run(
            "openssl pkeyutl -verify -pubin -keyform DER -inkey key "
            "-rawin -in msg -sigfile sig".split(),
            cwd=directory,
            capture_output=True,
        )
    return done.returncode == 0


def problems(enrolment, record, machine, version, token, address):
    """What is wrong with the enrolment and with this report."""
    report = record["report"]
    wrong = []

    def want(name, got, expected):
        if got != expected:
            wrong.append(f"{name}: {got!r}, not {expected!r}")

    want("token", enrolment["token"], token)
    want("addresses", enrolment["addresses"], [address])
    want("version", report["services"]["barking"], version)
    checks = dict(report["checks"])
    want("gate_seed_days", checks.pop("gate_seed_days") in (0, 1), True)
    want("checks", checks, dict.fromkeys(checks, "ok"))
    want("number of checks", len(checks), 4)
    for name in ["node", "gate"]:
        want(name, report["services"][name]["running"], True)
        want(f"{name} restarts", report["services"][name]["restarts"], 0)
    want("machine header", record["headers"].get("barking-machine"), MACHINE)
    for name in ["cpu_percent", "memory_percent", "disk_percent"]:
        want(name, 0 <= report[name] <= 100, True)
    want("a recent date", abs(report["sent_at"] - time.time()) < 600, True)
    want("Debian", report["system"]["debian"].startswith("13."), True)
    want("failed units", machine["failed"], "")
    want("enabled units", machine["enabled"], ["enabled"] * 4)
    want("firewall", "policy drop" in machine["firewall"], True)
    ports = [line.strip() for line in machine["firewall"].splitlines() if " dport " in line]
    want(
        "open ports",
        ports,
        [
            "udp sport 67 udp dport 68 accept",
            "udp sport 547 udp dport 546 accept",
            "udp dport { 4433, 4435 } accept",
        ],
    )
    want("what the agent can do", machine["agent"], MAY)
    want("time zone", machine["date"], "UTC")
    want("cloud-init is off", "disabled" in machine["cloud_init"], True)
    for line in [
        'APT::Periodic::Update-Package-Lists "1";',
        'APT::Periodic::Unattended-Upgrade "1";',
        'Unattended-Upgrade::Automatic-Reboot "true";',
        'Unattended-Upgrade::Automatic-Reboot-WithUsers "true";',
        'Unattended-Upgrade::Automatic-Reboot-Time "03:00";',
    ]:
        want(line, line in machine["apt"], True)
    return wrong


def check(console, out, seconds, version, token, address, *old_boots):
    end = time.time() + float(seconds)
    last = "nothing received"
    while time.time() < end:
        time.sleep(2)
        received = records(console)
        first = next((r for r in received if r["path"] == "/api/machines/v1/enrol"), None)
        if first is None:
            continue
        enrolment = json.loads(base64.b64decode(first["body"]))
        public_key = enrolment["public_key"]
        if not verifies("enrolment", "", first, public_key):
            sys.exit("the enrolment's signature does not verify")
        # The enrolment may come before the restart or after it.
        after = [r for r in received if not r["installing"] and r["boot"] not in old_boots]
        reports = [r for r in after if r["path"].endswith("/report")]
        machines = {r["boot"]: r["machine"] for r in after if r["path"] == "machine"}
        last = "enrolled, no report after a restart"
        for record in reports:
            if not verifies("report", MACHINE, record, public_key):
                sys.exit("a report's signature does not verify")
            record["report"] = json.loads(base64.b64decode(record["body"]))
        watched = any(r["path"] == "/watcher/machines/v1/report" for r in reports)
        for record in reports:
            machine = machines.get(record["boot"])
            if machine is None:
                continue
            wrong = problems(enrolment, record, machine, version, token, address)
            if not watched:
                wrong.append("the watcher received nothing")
            if not wrong:
                facts = {
                    "enrolment": enrolment,
                    "boot": record["boot"],
                    "report": record["report"],
                    "machine": machine,
                }
                with open(out, "w") as file:
                    json.dump(facts, file, indent=1)
                return
            last = "; ".join(wrong)
    sys.exit(f"no good report in time: {last}")


if __name__ == "__main__":
    command, *arguments = sys.argv[1:]
    commands = {"handle": handle, "receive": receive, "user-data": user_data, "check": check}
    commands[command](*arguments)
