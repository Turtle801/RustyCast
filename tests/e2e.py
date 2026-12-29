#!/usr/bin/env python3
"""Essai de bout en bout du récepteur sur le ThinkPad, sans image ni son. ~90 s."""
import base64, hashlib, json, os, shutil, signal, socket, subprocess, sys, threading, time, urllib.error, urllib.request

PORT, ROOT, TOKEN = 8788, "/tmp/rustycast-e2e", "jeton-d-essai"
YT1, YT2 = "https://www.youtube.com/watch?v=aqz-KE-bpKQ", "https://www.youtube.com/watch?v=_cMxraX_5RE"
state, fails = {}, 0

def check(name, ok, info=""):
    global fails
    fails += not ok
    print("OK   " if ok else "ECHEC", name, info, flush=True)

def http(path, body=None, token=TOKEN):
    r = urllib.request.Request(f"http://127.0.0.1:{PORT}/api/{path}", method="GET" if body is None else "POST",
                               data=None if body is None else json.dumps(body).encode(), headers={"Content-Type": "application/json"})
    if token: r.add_header("Authorization", "Bearer " + token)
    try:
        with urllib.request.urlopen(r, timeout=8) as a: return a.status, a.read()
    except urllib.error.HTTPError as e: return e.code, e.read()

def cmd(name, value=None): return http("command", {"cmd": name} if value is None else {"cmd": name, "value": value})[0]

def ws():
    s = socket.create_connection(("127.0.0.1", PORT)); f = s.makefile("rb")
    s.sendall(f"GET /api/ws HTTP/1.1\r\nHost: x\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Version: 13\r\n"
              f"Sec-WebSocket-Key: {base64.b64encode(os.urandom(16)).decode()}\r\nAuthorization: Bearer {TOKEN}\r\n\r\n".encode())
    while f.readline().strip(): pass
    while True:
        h = f.read(2)
        if len(h) < 2: return
        n = h[1] & 127
        if n == 126: n = int.from_bytes(f.read(2), "big")
        data = f.read(n)
        if h[0] & 15 == 1: state.clear(); state.update(json.loads(data))

def wait(what, cond, secs):
    t = time.time()
    while time.time() - t < secs:
        try:
            if cond(state): check(what, True, f"({time.time()-t:.1f} s)"); return True
        except (KeyError, TypeError, AttributeError): pass
        time.sleep(0.1)
    check(what, False, json.dumps(state)[:400]); return False

shutil.rmtree(ROOT, ignore_errors=True); os.makedirs(ROOT + "/state")
json.dump([{"name": "essai", "token_sha256": hashlib.sha256(TOKEN.encode()).hexdigest()}], open(ROOT + "/state/devices.json", "w"))
open(ROOT + "/c.toml", "w").write(f'port={PORT}\nvideo_output="null"\ncurl="{ROOT}/curl"\naudio_device="null"\nlight_after_secs=12\nstate_dir="{ROOT}/state"\nruntime_dir="{ROOT}/run"\n')
# Faux curl : quand « refuse » existe, le prochain lien demandé est refusé pour toujours, comme le fait parfois YouTube.
open(ROOT + "/curl", "w").write(f"""#!/bin/bash
u="${{@: -1}}"
mv {ROOT}/refuse {ROOT}/pris 2>/dev/null && echo "$u" >> {ROOT}/deny
grep -qxF -- "$u" {ROOT}/deny 2>/dev/null && exit 22
exec curl "$@"
""")
os.chmod(ROOT + "/curl", 0o755)
def refuse_next(): open(ROOT + "/refuse", "w").close()
p = subprocess.Popen([os.path.expanduser("/usr/local/lib/rustycast/rustycastd"), ROOT + "/c.toml"], stderr=open(ROOT + "/log", "w"))
try:
    time.sleep(1.5)
    print(http("info", token=None)[1].decode())
    for path, body in (("play", {"url": YT1}), ("queue", {"url": YT1}), ("command", {"cmd": "stop"}), ("ws", None)):
        check(f"{path} sans jeton refusé", http(path, body, None)[0] == 401 == http(path, body, "faux")[0])
    check("lien file:// refusé", http("play", {"url": "file:///etc/passwd"})[0] == 400)
    check("commande inconnue refusée", http("command", {"cmd": "rm"})[0] == 422)
    http("pair/start", {}, None)
    codes = [http("pair/finish", {"code": "abc"}, None)[0] for _ in range(6)]
    check("5 mauvais codes bloquent", codes == [403] * 4 + [429] * 2, str(codes))
    threading.Thread(target=ws, daemon=True).start()
    wait("accueil", lambda s: s["playback"] == "idle", 5)

    refuse_next(); http("play", {"url": YT1})
    if wait("YouTube démarre malgré un premier lien refusé", lambda s: s["playback"] == "playing" and s["position"] >= 1, 60): print("    ", state["title"], state["duration"])
    a, t = state["position"], time.time(); time.sleep(10); d = state["position"] - a
    check("lecture à vitesse réelle", d >= 9, f"({d:.0f} s de vidéo en {time.time()-t:.0f} s)")
    cmd("seek_to", 400); wait("saut à 400 s puis lecture", lambda s: s["position"] >= 402 and s["playback"] == "playing", 15)
    refuse_next(); cmd("seek_to", 200); time.sleep(1)
    wait("lien refusé en pleine lecture : reprise au même endroit", lambda s: 201 <= s["position"] < 215 and s["playback"] == "playing", 30)
    cmd("pause"); wait("pause", lambda s: s["playback"] == "paused", 3)
    cmd("toggle"); wait("reprise", lambda s: s["playback"] == "playing", 3)
    cmd("volume", 33); wait("volume", lambda s: s["volume"] == 33, 3)
    http("queue", {"url": YT2, "title": "Sprite"}); wait("file d'attente", lambda s: [q["title"] for q in s["queue"]] == ["Sprite"], 3)
    pos = state["position"]; subprocess.run(["pkill", "-9", "-f", ROOT + "/run/mpv.sock"])
    wait("mpv tué : arrêt détecté", lambda s: s["playback"] == "loading", 4)
    # YouTube refuse parfois deux liens de suite : le second passe par le mode lent.
    wait("mpv tué : la lecture reprend au même endroit", lambda s: s["playback"] == "playing" and pos <= s["position"] < pos + 15, 45)
    time.sleep(3); cmd("next"); wait("vidéo suivante", lambda s: s["title"].startswith("Sprite") and s["playback"] == "playing" and not s["queue"], 60)
    a = state["position"]; time.sleep(8); d = state["position"] - a; check("1080p à vitesse réelle", d >= 7, f"({d:.0f} s en 8 s)")
    http("play", {"url": "https://example.com/"}); wait("page sans vidéo : erreur claire", lambda s: s["playback"] == "idle" and s["error"], 45); print("    ", state["error"])
    wait("veille légère automatique", lambda s: s["power"] == "light", 16)
    check("mpv est arrêté en veille", subprocess.run(["pgrep", "-f", ROOT + "/run/mpv.sock"], capture_output=True).returncode == 1)
    cmd("wake"); wait("réveil", lambda s: s["power"] == "active", 8)
    print("mémoire de rustycastd :", next(l for l in open(f"/proc/{p.pid}/status") if l.startswith("VmRSS")).split(None, 1)[1].strip())
    p.send_signal(signal.SIGTERM); check("arrêt propre", p.wait(8) == 0)
    check("volume mémorisé", open(ROOT + "/state/volume").read() == "33")
    n = open(ROOT + "/log").read().count("lien refusé"); check("les refus ont bien été vus", n >= 2, f"({n})")
finally:
    if p.poll() is None: p.terminate(); p.wait(8)
    print("--- journal"); print(open(ROOT + "/log").read()[-1500:])
print("ECHECS :", fails); sys.exit(bool(fails))
