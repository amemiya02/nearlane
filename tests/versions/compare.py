"""Runs two versions of nearlaned and nearlane against each other, on this machine.

    compare.py check <old folder> <new folder>          do they understand each other, and does an upgrade keep everything?
    compare.py slow <old folder> <new folder>           do they cope with a network of 600 kB/s?
    compare.py bench <old folder> <new folder> [rounds]  which one is faster?

Each folder holds the two programs. The old ones may be as old as version 0.1.4. When measuring, the
versions take turns, so that whatever else the machine does hits both.
"""
import hashlib
import itertools
import json
import os
import pathlib
import re
import shutil
import socket
import statistics
import subprocess
import sys
import tempfile
import threading
import time

root = pathlib.Path(tempfile.mkdtemp(prefix="nearlane-"))
ports = itertools.count(54100)
running = []


class Node:
    """A device: the service and the command line that talks to it."""

    def __init__(self, name, programs):
        self.name, self.port = name, next(ports)
        self.home, self.socket = root / name, root / f"{self.port}.sock"
        (self.home / "Downloads").mkdir(parents=True)
        self.start(programs)

    def start(self, programs):
        self.programs = programs
        # Up to version 0.1.4, pairing did not keep the command waiting and guests had other names.
        self.is_old = "requests" not in subprocess.run([programs / "nearlane", "--help"], capture_output=True, text=True).stdout
        self.environment = os.environ | {"HOME": str(self.home), "RUST_LOG": "error"}
        start = time.perf_counter()
        self.service = subprocess.Popen(
            [programs / "nearlaned", "--data-dir", self.home / "data", "--ipc-path", self.socket, "--bind", "127.0.0.1",
             "--port", str(self.port), "--device-name", self.name, "--no-mdns"],
            env=self.environment, stdout=subprocess.DEVNULL, stderr=open(self.home / "log", "ab"))
        running.append(self.service)
        until(f"start of {self.name}", lambda: self.socket.exists() and self.run("status").returncode == 0, pause=0.002)
        self.start_time = time.perf_counter() - start

    def stop(self):
        """Returns the most memory in MiB and the processor time in seconds that the service has used."""
        self.service.terminate()
        _, _, usage = os.wait4(self.service.pid, 0)
        self.service.returncode = 0
        return usage.ru_maxrss / (2**20 if sys.platform == "darwin" else 2**10), usage.ru_utime + usage.ru_stime

    def command(self, *args):
        return [self.programs / "nearlane", "--ipc", self.socket, "--json", *map(str, args)]

    def run(self, *args):
        return subprocess.run(self.command(*args), capture_output=True, text=True, env=self.environment, timeout=200)

    def cli(self, *args):
        result = self.run(*args)
        assert result.returncode == 0, f"{self.name}: {args}: {result.stdout}{result.stderr}"
        return result.stdout

    def begin(self, *args):
        process = subprocess.Popen(self.command(*args), stdout=subprocess.PIPE, text=True, env=self.environment)
        running.append(process)
        return process

    @property
    def address(self):
        return f"127.0.0.1:{self.port}"

    @property
    def id(self):
        return re.search(r"[0-9a-f]{64}", self.cli("status")).group(0)

    def trusts(self, other):
        return other.id in self.cli("fleet", "list")

    def first_request(self):
        found = json.loads(self.cli(*(["guest", "list"] if self.is_old else ["requests"])))
        found = found if isinstance(found, list) else next(value for value in found.values() if isinstance(value, list))
        return found and (found[0].get("offer_id") or found[0].get("offer_id_hex") or found[0]["id"])

    def find(self, name):
        visible = lambda path: not any(part.startswith(".") for part in path.relative_to(self.home).parts)
        return next(filter(visible, self.home.rglob(name)), None)


def until(what, check, pause=0.05):
    end = time.time() + 60
    while time.time() < end:
        if result := check():
            return result
        time.sleep(pause)
    raise AssertionError(f"waited in vain for {what}")


def pair(joining, inviting):
    links = (re.search(r"nearlane://pair\?[^\s\"]+", line) for line in inviting.begin("pair", "open").stdout)
    link = next(filter(None, links)).group(0).replace("\\u0026", "&").split("&addrs=")[0]
    joining.cli("pair", "join", f"{link}&addrs={inviting.address}")
    until("both to trust each other", lambda: joining.trusts(inviting) and inviting.trusts(joining))


def content(path):
    if path.is_file():
        return hashlib.sha256(path.read_bytes()).hexdigest()
    return {str(p.relative_to(path)): p.is_file() and hashlib.sha256(p.read_bytes()).hexdigest() for p in path.rglob("*")}


def send(sender, receiver, path):
    """Between own devices. This form of the command works with every version."""
    sender.cli("send", "--to", receiver.address, "--fleet-spki", receiver.id, path)


# --- check


def folder(name):
    path = root / name
    (path / "inner/empty").mkdir(parents=True)
    for i in range(300):
        (path / f"{i}.txt").write_bytes(os.urandom(i * 7))
    (path / "inner/设计 é.bin").write_bytes(os.urandom(700_000))
    return path


def big_file(name, mebibytes):
    path = root / name
    with open(path, "wb") as file:
        for _ in range(mebibytes):
            file.write(os.urandom(2**20))
    return path


def arrives(sender, receiver, path, strangers=False):
    if strangers:
        sender.begin("send", "--to", receiver.address, path)
        request = until("a request", receiver.first_request)
        receiver.cli(*(["guest", "accept"] if receiver.is_old else ["accept"]), request)
    else:
        send(sender, receiver, path)
    until(f"{path.name} to arrive", lambda: (found := receiver.find(path.name)) and content(found) == content(path))


def check(old, new):
    a, b = Node("a", old), Node("b", old)

    def upgrade():
        before = a.id
        a.stop()
        a.start(new)
        assert a.id == before, "it is another device now"
        assert a.trusts(b), "it forgot an own device"
        assert json.loads(a.cli("history"))[0]["status"] == "completed", "it forgot a transfer"

    c, d, e, f = Node("c", new), Node("d", old), Node("e", new), Node("f", old)
    steps = {
        "old pairs with old": lambda: pair(a, b),
        "old sends to old": lambda: arrives(a, b, folder("one")),
        "an upgrade keeps everything": upgrade,
        "after the upgrade: new sends a folder to old": lambda: arrives(a, b, folder("two")),
        "after the upgrade: old sends a folder to new": lambda: arrives(b, a, folder("three")),
        "after the upgrade: new sends a big file to old": lambda: arrives(a, b, big_file("four", 23)),
        "after the upgrade: old sends a big file to new": lambda: arrives(b, a, big_file("five", 23)),
        "old joins new": lambda: pair(d, c),
        "old sends to the new device it joined": lambda: arrives(d, c, folder("six")),
        "new joins old": lambda: pair(e, f),
        "new sends to the old device it joined": lambda: arrives(e, f, big_file("seven", 23)),
        "a new stranger sends to old": lambda: arrives(c, f, folder("eight"), strangers=True),
        "an old stranger sends to new": lambda: arrives(d, e, folder("nine"), strangers=True),
    }
    for name, step in steps.items():
        print(name, end=" … ", flush=True)
        step()
        print("ok", flush=True)


# --- slow


def slow_network(to, bytes_per_second):
    """Returns the address of a relay that passes packets on no faster than this, and drops what waits too long."""
    outside, inside = (socket.socket(socket.AF_INET, socket.SOCK_DGRAM) for _ in range(2))
    outside.bind(("127.0.0.1", 0))
    inside.connect(("127.0.0.1", to))
    sender = []

    def forward():
        free_at = 0
        while True:
            packet, address = outside.recvfrom(65536)
            sender[:] = [address]
            now = time.monotonic()
            if free_at - now > 0.2:
                continue
            free_at = max(free_at, now) + len(packet) / bytes_per_second
            time.sleep(max(0, free_at - now))
            try:
                inside.send(packet)
            except ConnectionRefusedError:
                return  # The receiver has stopped.

    def back():
        while True:
            try:
                packet = inside.recv(65536)
            except ConnectionRefusedError:
                continue  # The receiver has stopped.
            outside.sendto(packet, sender[0])

    for work in (forward, back):
        threading.Thread(target=work, daemon=True).start()
    return "127.0.0.1:%d" % outside.getsockname()[1]


def slow(old, new):
    path = big_file("big", 24)
    for version, programs in ("old", old), ("new", new):
        a, b = Node("a", programs), Node("b", programs)
        pair(a, b)
        start = time.perf_counter()
        sent = a.run("send", "--to", slow_network(b.port, 600_000), "--fleet-spki", b.id, path)
        took = time.perf_counter() - start
        arrived = (found := b.find("big")) and content(found) == content(path)
        assert not arrived or took > 40, "it found a way around the slow network"
        print(f"{version}: {'arrived' if arrived else 'FAILED'} after {took:.0f} s", "" if arrived else sent.stdout)
        a.stop(), b.stop()
        shutil.rmtree(a.home), shutil.rmtree(b.home)


# --- bench


def bench(old, new, rounds=3):
    small = root / "small"
    for i in range(100):
        (small / str(i)).mkdir(parents=True)
        for j in range(100):
            (small / str(i) / str(j)).write_bytes(os.urandom(4096))
    big, tiny = big_file("big", 1024), root / "tiny"
    tiny.write_bytes(os.urandom(1024))
    measured = {}

    def note(what, version, value):
        measured.setdefault(what, {}).setdefault(version, []).append(value)

    def measure(version, programs):
        def session(work):
            a, b = Node("a", programs), Node("b", programs)
            note("first start, ms", version, a.start_time * 1000)
            pair(a, b)
            work(a, b)
            used = a.stop(), b.stop()
            shutil.rmtree(a.home), shutil.rmtree(b.home)
            return used

        def timed(path, copies=1):
            def work(a, b):
                for _ in range(copies):
                    start = time.perf_counter()
                    send(a, b, path)
                    took.append(time.perf_counter() - start)
                if copies == 1:
                    assert content(b.find(path.name)) == content(path)
            took = []
            return took, session(work)

        start = time.perf_counter()
        shutil.copytree(small, root / "copy", copy_function=shutil.copyfile)
        note("the same files copied on disk, s", version, time.perf_counter() - start)
        shutil.rmtree(root / "copy")
        (seconds,), ((sender, cpu_a), (receiver, cpu_b)) = timed(small)
        note("10,000 files of 4 KiB, s", version, seconds)
        note("  processor time, s", version, cpu_a + cpu_b)
        note("  most memory, sender, MiB", version, sender)
        note("  most memory, receiver, MiB", version, receiver)
        (seconds,), ((sender, cpu_a), (receiver, cpu_b)) = timed(big)
        note("a file of 1 GiB, s", version, seconds)
        note("   processor time, s", version, cpu_a + cpu_b)
        note("   most memory, sender, MiB", version, sender)
        note("   most memory, receiver, MiB", version, receiver)
        for seconds in timed(tiny, 50)[0]:
            note("a file of 1 KiB, ms", version, seconds * 1000)

        def idle(a, _):
            for _ in range(4):
                a.stop()
                a.start(programs)
                note("start, ms", version, a.start_time * 1000)
            note("memory at rest, MiB", version, a.stop()[0])
            a.start(programs)

        session(idle)

    for i in range(rounds):
        for version, programs in [("old", old), ("new", new)][:: -1 if i % 2 else 1]:
            measure(version, programs)
    print(f"{'':34}{'old p50':>10}{'p99':>10}{'new p50':>10}{'p99':>10}{'old/new':>10}{'values':>8}")
    for what, versions in measured.items():
        old, new = sorted(versions["old"]), sorted(versions["new"])
        p50s = statistics.median(old), statistics.median(new)
        p99s = (values[int(len(values) * 0.99)] for values in (old, new))
        row = [value for pair_ in zip(p50s, p99s) for value in pair_] + [p50s[0] / p50s[1]]
        print(f"{what:34}" + "".join(f"{value:10.1f}" for value in row) + f"{len(new):8}")


if __name__ == "__main__":
    command, old, new, *rest = sys.argv[1:]
    try:
        {"check": check, "slow": slow, "bench": bench}[command](
            pathlib.Path(old).resolve(), pathlib.Path(new).resolve(), *map(int, rest))
    finally:
        for process in running:
            if process.poll() is None:
                process.kill()
        shutil.rmtree(root, ignore_errors=True)
