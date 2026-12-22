"""Writes one snapshot for every state of the interface.

Run a debug build with NEARLANE_FIXTURE=<file> to see it without an engine.
"""
import json
import pathlib
import time

now = int(time.time() * 1000)
here = pathlib.Path(__file__).parent


def device(id, name, trusted=True, online=True, address="192.168.1.20:53318"):
    return {"id": id, "name": name, "trusted": trusted, "online": online, "address": address if online else None}


def transfer(id, status, direction="send", kind="files", peer=("mac", "Studio Mac"), items=("Report.pdf",), done=0, total=0,
             rate=0, minutes=5, **more):
    return {
        "id": id, "direction": direction, "kind": kind, "peer_id": peer[0], "peer_name": peer[1], "trusted": True,
        "status": status, "error": None, "items": list(items), "entries_done": len(items) if status == "completed" else 0,
        "entries_total": len(items), "bytes_done": done, "bytes_total": total, "bytes_per_sec": rate, "rejected": 0,
        "skipped": 0, "saved": [], "code": None, "can_retry": False, "created_at_ms": now - minutes * 60000,
        "updated_at_ms": now, **more,
    }


def approval(id, kind, peer="Alex’s Pixel", items=(), total=0, **more):
    return {
        "id": id, "kind": kind, "peer_name": peer, "code": "482917", "items": list(items), "entries_total": len(items),
        "bytes_total": total, "has_executable": False, "text": None, "expires_at_ms": now + 50000 * 60, **more,
    }


def error(code):
    return {"code": code, "detail": ""}


base = {
    "revision": 1, "version": "0.2.0",
    "this_device": {
        "id": "me", "name": "MacBook Pro", "visibility": "everyone", "receive_dir": str(pathlib.Path.home() / "Downloads/Nearlane"),
        "port": 53318, "addresses": [{"interface": "en0", "ip": "192.168.1.12"}], "vpn_active": False, "discovery_error": None,
    },
    "devices": [], "approvals": [], "transfers": [], "texts": [], "pairing": {"invitation": None, "attempt": None},
}
mine = [device("mac", "Studio Mac"), device("phone", "iPhone"), device("pad", "iPad", online=False)]
nearby = [device("pixel", "Alex’s Pixel", trusted=False)]
history = [
    transfer("r1", "completed", "receive", peer=("phone", "iPhone"), items=["IMG_2041.HEIC", "IMG_2042.HEIC", "IMG_2043.HEIC"],
             total=18_400_000, saved=["/tmp/IMG_2041.HEIC"]),
    transfer("t1", "completed", "receive", "text", peer=("phone", "iPhone"), items=[], total=31),
    transfer("s1", "completed", items=["Keynote.key"], total=248_000_000, minutes=90),
]
texts = [{"id": "t1", "peer_name": "iPhone", "text": "https://developer.apple.com/design/", "received_at_ms": now}]


def write(name, **changes):
    snapshot = json.loads(json.dumps(base | changes))
    (here / f"{name}.json").write_text(json.dumps(snapshot, ensure_ascii=False, indent=1), encoding="utf-8")


write("empty")
write("normal", devices=mine + nearby, transfers=history, texts=texts)
write("busy", devices=mine + nearby, texts=texts, transfers=[
    transfer("a", "transferring", items=["Footage", "Notes.md", "Cover.psd"], done=1_240_000_000, total=4_800_000_000, rate=112_000_000),
    transfer("b", "waiting", peer=("pixel", "Alex’s Pixel"), items=["Contract.pdf"], total=420_000, code="482917", trusted=False),
    transfer("c", "queued", peer=("pad", "iPad"), items=["Slides.pdf"], total=9_000_000),
    transfer("d", "finishing", "receive", peer=("phone", "iPhone"), items=["Backup.zip"], done=900_000_000, total=900_000_000),
] + history)
write("questions", devices=mine + nearby, transfers=history, texts=texts, approvals=[
    approval("q1", "files", items=["Setup.exe", "Readme.txt"], total=48_000_000, has_executable=True),
    approval("q2", "text", peer="Sam", text="The guest Wi-Fi password is on the back of the door."),
    approval("q3", "pairing", peer="Kitchen iPad"),
])
write("no-code", devices=mine + nearby, texts=texts, transfers=[
    transfer("b", "waiting", peer=("pixel", "Alex’s Pixel"), items=["Contract.pdf"], total=420_000, trusted=False),
] + history, approvals=[approval("q1", "files", items=["IMG_2041.HEIC", "IMG_2042.HEIC"], total=6_200_000, code="")])
write("problems", devices=[device("mac", "Studio Mac", online=False)], transfers=[
    transfer("f1", "failed", items=["Archive.zip"], total=80_000_000, error=error("insufficient_space"), can_retry=True),
    transfer("f2", "cancelled", items=["Movie.mov"], total=2_000_000_000, can_retry=True),
    transfer("f3", "completed", "receive", items=["Project"], total=5_000_000, rejected=3, saved=["/tmp/Project"]),
    transfer("f4", "completed", items=["Library"], total=5_000_000, skipped=1),
    transfer("f5", "queued", items=["Notes.txt"], total=5000, error=error("unreachable")),
], this_device=base["this_device"] | {"discovery_error": error("not_permitted")})
write("offline", devices=[device("mac", "Studio Mac", online=False)], this_device=base["this_device"] | {"addresses": []})
long = "Конференц-зал на третьем этаже — 三楼会议室的公用电脑 (do not unplug, ask reception first) 🖥️"
write("extreme", devices=[device(f"d{i}", long if i % 3 == 0 else f"Device {i}", trusted=i < 14, online=i % 4 != 1) for i in range(40)],
      transfers=[transfer(f"x{i}", ["completed", "failed", "queued", "transferring"][i % 4], ["send", "receive"][i % 2], peer=(f"d{i % 40}", long),
                          items=[("very-long-file-name-" * 12) + ".tar.gz"] * (1 + i % 3), done=10**14, total=7 * 10**14, rate=1000,
                          error=error("connection_lost") if i % 4 == 1 else None) for i in range(300)],
      approvals=[approval("q1", "files", peer=long, items=["名字特别长的文件" * 20 + ".zip"] * 40, total=9 * 10**15)],
      this_device=base["this_device"] | {"name": long})
invitation = {"uri": "nearlane://pair?v=1&spki=" + "A" * 43 + "&token=" + "B" * 22 + "&addrs=192.168.1.12:53318", "expires_at_ms": now + 3600_000}
write("pair-show", devices=mine, transfers=history, texts=texts, pairing={"invitation": invitation, "attempt": None})
for status, code, err in [("comparing", "482917", None), ("waiting", "482917", None), ("paired", None, None), ("failed", None, error("pairing_expired"))]:
    write(f"pair-{status}", devices=mine, transfers=history, texts=texts,
          pairing={"invitation": None, "attempt": {"peer_name": "Studio PC", "code": code, "status": status, "error": err}})
