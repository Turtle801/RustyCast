#!/usr/bin/env python3
"""Essai de la diffusion avec le vrai client PC. À lancer sur le PC, ~75 s :
    python tests/diffusion.py <rustycast-pc.exe> [binaire du récepteur sur le ThinkPad] [--sans-ecran]
Ouvre une instance d'essai du récepteur (port 8789) sur le vrai écran : rien ne doit y jouer."""
import base64, json, os, socket, subprocess, sys, threading, time, urllib.error, urllib.request

IP, PORT, TOKEN = os.environ["RUSTYCAST_HOST"], 8789, "jeton-d-essai"
EXE, BIN = sys.argv[1], " ".join(sys.argv[2:]) or "/usr/local/lib/rustycast/rustycastd"
SSH = ["ssh", "-o", "BatchMode=yes", f"{os.environ['RUSTYCAST_SSH_USER']}@{IP}"]
YT = "https://www.youtube.com/watch?v=aqz-KE-bpKQ"
DISTANT = r'''
import hashlib,json,os,shutil,subprocess,sys,fcntl
NU="--sans-ecran" in sys.argv
if not NU and subprocess.run(["pgrep","-x","mpv"],stdout=subprocess.DEVNULL).returncode==0: sys.exit("OCCUPE")
R="/tmp/nc-diffusion"; shutil.rmtree(R,ignore_errors=True); os.makedirs(R+"/state")
json.dump([{"name":"essai","token_sha256":hashlib.sha256(b"jeton-d-essai").hexdigest()}],open(R+"/state/devices.json","w"))
open(R+"/c.toml","w").write(f'port=8789\nlight_after_secs=8\nstate_dir="{R}/state"\nruntime_dir="{R}/run"\n'+('video_output="null"\naudio_device="alsa/plughw:CARD=Intel,DEV=0"\n' if NU else ""))
p=subprocess.Popen([os.path.expanduser(sys.argv[1]),R+"/c.toml"],stdin=subprocess.DEVNULL,stderr=sys.stdout); print("PRET",flush=True)
sys.stdin.read(); p.terminate(); p.wait(15); shutil.rmtree(R); NU or fcntl.ioctl(open("/dev/fb0","wb"),0x4611,4)
'''
state, fails, power = {}, 0, []

def check(name, ok, info=""):
    global fails
    fails += not ok
    print("OK   " if ok else "ECHEC", name, info, flush=True)

def http(path, body, token=TOKEN):
    r = urllib.request.Request(f"http://{IP}:{PORT}/api/{path}", method="POST", data=json.dumps(body).encode(), headers={"Content-Type": "application/json"})
    if token: r.add_header("Authorization", "Bearer " + token)
    try:
        with urllib.request.urlopen(r, timeout=12) as a: return a.status
    except urllib.error.HTTPError as e: return e.code

def ws():
    s = socket.create_connection((IP, PORT)); f = s.makefile("rb")
    s.sendall(f"GET /api/ws HTTP/1.1\r\nHost: x\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Version: 13\r\n"
              f"Sec-WebSocket-Key: {base64.b64encode(os.urandom(16)).decode()}\r\nAuthorization: Bearer {TOKEN}\r\n\r\n".encode())
    while f.readline().strip(): pass
    while True:
        h = f.read(2)
        if len(h) < 2: return
        n = h[1] & 127
        if n == 126: n = int.from_bytes(f.read(2), "big")
        data = f.read(n)
        if h[0] & 15 == 1: new = json.loads(data); state.clear(); state.update(new); power.append(new["power"])

def listen(secs):
    """Écoute le son comme le ferait un téléphone, et compte les octets reçus."""
    s = socket.create_connection((IP, PORT)); f = s.makefile("rb")
    s.sendall(f"GET /api/sound HTTP/1.1\r\nHost: x\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Version: 13\r\n"
              f"Sec-WebSocket-Key: {base64.b64encode(os.urandom(16)).decode()}\r\nAuthorization: Bearer {TOKEN}\r\n\r\n".encode())
    while f.readline().strip(): pass
    d = b'{"device":"Essai"}'; s.sendall(bytes([0x81, 0x80 | len(d)]) + b"\0\0\0\0" + d)
    t, n, live = time.time(), 0, True
    while time.time() - t < secs:
        h = f.read(2); size = h[1] & 127
        if size == 126: size = int.from_bytes(f.read(2), "big")
        d = f.read(size)
        if h[0] & 15 == 2: n += len(d) - 8; live = live and d[:8] == bytes(8)
    s.close(); return n / secs, live

def wait(what, cond, secs):
    t = time.time()
    while time.time() - t < secs:
        try:
            if cond(state): return check(what, True, f"({time.time()-t:.1f} s)")
        except (KeyError, TypeError, AttributeError): pass
        time.sleep(0.05)
    check(what, False, json.dumps(state)[:300])

def cast(secs, fmt=("1920", "1080", "60")):
    return subprocess.Popen([EXE, "--mesure", f"{IP}:{PORT}", "0", *fmt, str(secs)], env={**os.environ, "RUSTYCAST_JETON": TOKEN}, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, encoding="utf-8")

def finish(p, secs=10):
    try: return p.communicate(timeout=secs)[0]
    except subprocess.TimeoutExpired: p.kill(); return "BLOQUE " + p.communicate()[0]

code = base64.b64encode(DISTANT.encode()).decode()
far = subprocess.Popen([*SSH, f"python3 -uc 'import base64;exec(base64.b64decode(\"{code}\"))' {BIN}"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True, encoding="utf-8")
if far.stdout.readline().strip() != "PRET": sys.exit("Le récepteur d'essai n'a pas démarré (projecteur utilisé ?)")
try:
    time.sleep(1.5); threading.Thread(target=ws, daemon=True).start()
    good = {"width": 1280, "height": 720, "fps": 60}
    check("diffusion sans jeton refusée", http("cast/start", good, None) == 401 == http("cast/stop", {}, "faux"))
    check("format impossible refusé", http("cast/start", {**good, "width": 4096}) == 400)
    wait("accueil", lambda s: s["playback"] == "idle", 8)
    http("play", {"url": YT}); wait("une vidéo joue", lambda s: s["playback"] == "playing" and s["position"] > 0.5, 60)

    p = cast(14); wait("la diffusion remplace la vidéo", lambda s: s["playback"] == "casting" and s["title"] == "Écran de Mesure", 10)
    time.sleep(4); power.clear()
    check("association refusée pendant la diffusion", http("pair/start", {}, None) == 409)
    sound = subprocess.run([*SSH, "cat /proc/asound/card0/pcm*p/sub0/status; for i in 1 2 3 4; do cat /proc/asound/card0/pcm*p/sub0/status | grep hw_ptr; sleep .5; done"], capture_output=True, text=True).stdout
    moves = [int(l.split(":")[1]) for l in sound.splitlines() if l.startswith("hw_ptr")]
    check("le son sort sans interruption", "RUNNING" in sound and moves[-1] - moves[1] > 48000, str(moves))
    rate, live = listen(2); check("un téléphone peut prendre le son de la diffusion", live and rate > 150_000, f"({rate/1000:.0f} ko/s, 192 attendus)")
    out = finish(p, 20); print(out)
    check("pas de veille pendant la diffusion", "light" not in power, str(set(power)))
    wait("fin de diffusion : retour à l'accueil", lambda s: s["playback"] == "idle" and not s["error"], 4)

    p = cast(30); wait("nouvelle diffusion", lambda s: s["playback"] == "casting", 10); time.sleep(1)
    http("cast/stop", {}); wait("arrêt depuis le téléphone", lambda s: s["playback"] == "idle", 4)
    out = finish(p); check("le PC est prévenu", "arrêtée depuis le récepteur" in out, out.splitlines()[-1])

    p = cast(30); wait("diffusion avant coupure", lambda s: s["playback"] == "casting", 10); time.sleep(1.5)
    p.kill(); p.communicate(); wait("PC coupé net : retour à l'accueil", lambda s: s["playback"] == "idle", 6); print("     ", state.get("error"))

    p = cast(40); wait("diffusion avant vidéo", lambda s: s["playback"] == "casting", 10); time.sleep(1)
    http("play", {"url": YT}); out = finish(p); check("une vidéo arrête la diffusion", "fin" in out, out.splitlines()[-1])
    wait("la vidéo joue", lambda s: s["playback"] == "playing" and s["position"] > 0.5, 60)
    http("command", {"cmd": "stop"}); wait("la veille revient ensuite", lambda s: s["power"] == "light", 14)
finally:
    print("--- journal"); print(far.communicate("", timeout=30)[0][-1500:])
print("ECHECS :", fails); sys.exit(bool(fails))
