#!/usr/bin/env python3
"""Drives the test mirror for an on-device run: seeds state, then streams live updates.
usage: stdb-device-driver.py seed | stream <seconds> <per_second> | link <player> | grant <viewer> <owner> <level|none>"""
import hashlib, hmac, json, os, sys, time, urllib.request

URL = os.environ.get("STDB_URL", "http://127.0.0.1:3000")
DB = os.environ.get("STDB_DB", "tol-mirror-test")
TOKEN = open(os.path.join(os.path.dirname(__file__), "..", ".spacetime", "owner.token")).read().strip()
SECRET = os.environ.get("STDB_LINK_SECRET", "dev-only-link-secret-0123456789abcdef0123")
assert "test" in DB
ANN, BOB = "00000000-0000-4000-8000-000000000001", "00000000-0000-4000-8000-000000000002"

def call(topic, key, payload):
    req = urllib.request.Request(f"{URL}/v1/database/{DB}/call/apply_outbox_event",
        data=json.dumps([topic, key, json.dumps(payload)]).encode(),
        headers={"Authorization": f"Bearer {TOKEN}", "Content-Type": "application/json"})
    urllib.request.urlopen(req).read()

def state(entity, id_, data, op="upsert"):
    v = int(time.time() * 1e6)
    call(f"state.{entity}", f"drv:{entity}:{id_}:{v}:{os.urandom(3).hex()}",
         {"entity": entity, "op": op, "id": id_, "version": v, "data": data})

def link(player):
    exp = 4_000_000_000
    mac = hmac.new(SECRET.encode(), f"{player}|{exp}".encode(), hashlib.sha256).hexdigest()
    print(player, exp, mac)

cmd = sys.argv[1]
if cmd == "seed":
    for q, r in [(0, 0), (1, 0), (0, 1)]:
        state("tile", f"{q},{r}", {"q": q, "r": r, "owner": ANN, "kingdom": None, "tile_class": "homeland"})
    state("tile", "5,5", {"q": 5, "r": 5, "owner": BOB, "kingdom": None, "tile_class": "frontier"})
    state("building", "00000000-0000-4000-8000-000000000010", {"owner": ANN, "q": 0, "r": 0, "kind": 1, "level": 1})
    state("building", "00000000-0000-4000-8000-000000000020", {"owner": BOB, "q": 5, "r": 5, "kind": 2, "level": 1})
    state("army", "00000000-0000-4000-8000-000000000011", {"owner": ANN, "q": 0, "r": 0, "status": "idle", "dest_q": None, "dest_r": None, "spearmen": 5, "archers": 0, "cavalry": 0})
    state("army", "00000000-0000-4000-8000-000000000021", {"owner": BOB, "q": 5, "r": 5, "status": "idle", "dest_q": None, "dest_r": None, "spearmen": 3, "archers": 0, "cavalry": 0})
elif cmd == "seed_near":
    # entities around the client's drawn area (centre tile 8,8) for the live-render check
    now = int(time.time() * 1e6)
    b = lambda n, owner, q, r, kind, level=1, st="built", since=0, until=0: state("building", f"00000000-0000-4000-8000-0000000001{n:02x}", {"owner": owner, "q": q, "r": r, "kind": kind, "level": level, "state": st, "since_us": since, "until_us": until})
    a = lambda n, owner, q, r, dq, dr, sp, ar, cv: state("army", f"00000000-0000-4000-8000-0000000002{n:02x}", {"owner": owner, "q": q, "r": r, "status": "moving" if dq is not None else "idle", "dest_q": dq, "dest_r": dr, "spearmen": sp, "archers": ar, "cavalry": cv})
    b(1, ANN, 6, 9, 0); b(2, ANN, 8, 9, 1); b(3, ANN, 10, 8, 2); b(4, ANN, 7, 7, 4, 3); b(5, ANN, 9, 6, 5)
    b(6, BOB, 11, 10, 3); b(7, BOB, 5, 6, 6)
    # the other states: a build 20% done (foundation), one 70% done (frame), burning, broken, burnt
    b(8, ANN, 9, 8, 0, st="constructing", since=now - 12_000_000, until=now + 48_000_000)
    b(9, ANN, 7, 10, 1, st="constructing", since=now - 70_000_000, until=now + 30_000_000)
    b(10, ANN, 11, 8, 4, st="fire"); b(11, ANN, 6, 8, 3, st="broken"); b(12, ANN, 10, 10, 6, st="burnt")
    a(1, ANN, 8, 7, None, None, 8, 0, 0)       # spearmen standing
    a(2, ANN, 7, 8, 9, 10, 0, 0, 6)            # cavalry moving down-right
    a(3, ANN, 9, 10, 7, 10, 0, 7, 0)           # archers moving left-down
    a(4, BOB, 10, 7, 11, 5, 5, 0, 0)           # ally spearmen moving up-right
    state("grant", f"{ANN}:{BOB}", {"viewer": ANN, "owner": BOB, "level": "full"})
elif cmd == "stream":
    secs, rate = float(sys.argv[2]), float(sys.argv[3])
    end, i = time.time() + secs, 0
    while time.time() < end:
        t0 = time.time()
        state("tile", f"{100 + i},9", {"q": 100 + i, "r": 9, "owner": BOB, "kingdom": None, "tile_class": "frontier"})
        i += 1
        time.sleep(max(0, 1 / rate - (time.time() - t0)))
    print("streamed", i)
elif cmd == "link":
    link(sys.argv[2])
elif cmd == "grant":
    viewer, owner, level = sys.argv[2:5]
    gid = f"{viewer}:{owner}"
    if level == "none":
        state("grant", gid, None, op="delete")
    else:
        state("grant", gid, {"viewer": viewer, "owner": owner, "level": level})
