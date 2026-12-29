#!/usr/bin/env python3
"""Essai du mode fête, à lancer sur le PC, ~70 s : python tests/fete.py [binaire du récepteur] [dossier des captures] [--sans-ecran]
Ouvre une instance d'essai du récepteur (port 8789) sur le vrai écran : rien ne doit y jouer."""
import base64, json, os, socket, subprocess, sys, threading, time, urllib.error, urllib.request

IP, PORT, TOKEN = os.environ["RUSTYCAST_HOST"], 8789, "jeton-d-essai"
NU = "--sans-ecran" in sys.argv
ARGS = [a for a in sys.argv[1:] if a != "--sans-ecran"]
BIN, OUT = (ARGS + ["/usr/local/lib/rustycast/rustycastd"])[0], (ARGS + ["."] * 3)[1]
SSH = ["ssh", "-o", "BatchMode=yes", f"{os.environ['RUSTYCAST_SSH_USER']}@{IP}"]
V = [f"https://youtu.be/{i}" for i in ("aqz-KE-bpKQ", "_cMxraX_5RE", "eRsGyueVLvQ", "dQw4w9WgXcQ", "jNQXAC9IVRw", "9bZkp7q19f0", "kJQP7kiw5Fk")]
DISTANT = r"""
import hashlib,json,os,shutil,socket,subprocess,sys,fcntl,time
NU="--sans-ecran" in sys.argv
if not NU and subprocess.run(["pgrep","-x","mpv"],stdout=subprocess.DEVNULL).returncode==0: sys.exit("OCCUPE")
R="/tmp/nc-fete"; shutil.rmtree(R,ignore_errors=True); os.makedirs(R+"/state")
json.dump([{"name":"essai","token_sha256":hashlib.sha256(b"jeton-d-essai").hexdigest()}],open(R+"/state/devices.json","w"))
open(R+"/c.toml","w").write(f'port=8789\nlight_after_secs=6\nstate_dir="{R}/state"\nruntime_dir="{R}/run"\n'+('video_output="null"\naudio_device="alsa/plughw:CARD=Intel,DEV=0"\n' if NU else ""))
p=subprocess.Popen([os.path.expanduser(sys.argv[1]),R+"/c.toml"],stdin=subprocess.DEVNULL,stderr=open(R+"/log","w")); print("PRET",flush=True)
for l in sys.stdin:
    if NU: print("FAIT",oct(os.stat(R+"/state/wifi.json").st_mode & 0o777),flush=True); continue
    s=socket.socket(socket.AF_UNIX); s.settimeout(8); s.connect(R+"/run/mpv.sock")
    if l.strip()=="accueil":
        # mpv ne capture rien sans vidéo : un fond gris sous l'accueil.
        s.sendall(b'{"command":["loadfile","av://lavfi:color=c=0x202020:s=1920x1080:r=5"]}\n'); time.sleep(3)
    s.sendall((json.dumps({"command":["screenshot-to-file",R+"/"+l.strip()+".png","window"],"request_id":77})+"\n").encode())
    b=b""
    while b'"request_id":77' not in b: b+=s.recv(65536)
    if l.strip()=="accueil": s.sendall(b'{"command":["stop"]}\n')
    print("FAIT",oct(os.stat(R+"/state/wifi.json").st_mode & 0o777) if os.path.exists(R+"/state/wifi.json") else "-",flush=True)
p.terminate(); p.wait(15); NU or fcntl.ioctl(open("/dev/fb0","wb"),0x4611,4)
"""
state, fails = {}, 0

def check(name, ok, info=""):
    global fails
    fails += not ok
    print("OK   " if ok else "ECHEC", name, info, flush=True)

def http(path, body=None, token=TOKEN):
    r = urllib.request.Request(f"http://{IP}:{PORT}/{path}", data=None if body is None else json.dumps(body).encode(), headers={"Content-Type": "application/json"})
    if token: r.add_header("Authorization", "Bearer " + token)
    try:
        with urllib.request.urlopen(r, timeout=15) as a: return a.status, a.read().decode()
    except urllib.error.HTTPError as e: return e.code, e.read().decode()

def cmd(name, value=None): return http("api/command", {"cmd": name} if value is None else {"cmd": name, "value": value})[0]
def add(url, name="Léa"): return http(page, {"url": url, "name": name}, None)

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
        if h[0] & 15 == 1:
            new = json.loads(data); state.update(new)

def wait(what, cond, secs):
    t = time.time()
    while time.time() - t < secs:
        try:
            if cond(state): return check(what, True, f"({time.time()-t:.1f} s)")
        except (KeyError, TypeError, AttributeError): pass
        time.sleep(0.05)
    check(what, False, json.dumps(state)[:400])

def shot(name):
    far.stdin.write(name + "\n"); far.stdin.flush(); return far.stdout.readline().strip()

code = base64.b64encode(DISTANT.encode()).decode()
far = subprocess.Popen([*SSH, f"python3 -uc 'import base64;exec(base64.b64decode(\"{code}\"))' {BIN}" + " --sans-ecran" * NU], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True, encoding="utf-8")
if far.stdout.readline().strip() != "PRET": sys.exit("Le récepteur d'essai n'a pas démarré (projecteur utilisé ?)")
try:
    time.sleep(1.5); threading.Thread(target=ws, daemon=True).start()
    wait("accueil", lambda s: s["playback"] == "idle" and s["party"] is None, 8)
    check("réglages réservés aux appareils associés", {http(p, b, None)[0] for p, b in (("api/wifi", None), ("api/wifi", {"ssid": "x"}), ("api/command", {"cmd": "party", "value": True}))} == {401})
    check("sans fête, pas d'invité", http("api/fete/x", None, None)[0] == 404)
    check("nom du Wi-Fi proposé", len(json.loads(http("api/wifi")[1])["ssid"]) > 0)
    check("mauvais mot de passe Wi-Fi refusé", http("api/wifi", {"ssid": "Chez;Nova", "password": "court"})[0] == 400)
    http("api/wifi", {"ssid": "Chez;Nova", "password": "secret:de fete"})
    cmd("party", True); wait("fête ouverte", lambda s: s["party"]["qr"] and s["wifi"] == "Chez;Nova", 5)
    check("mot de passe jamais renvoyé", "secret" not in json.dumps(state) + http("api/wifi")[1])
    url = state["party"]["url"]; page = "api" + url.split(f":{PORT}")[1]
    print("    ", url)
    time.sleep(1); info = shot("accueil"); check("mot de passe lisible par le service seul", info == "FAIT 0o600", info)
    s, html = http(url.split(f":{PORT}/")[1], None, None); check("page des invités", s == 200 and "Ajoute ta musique" in html)
    check("mauvais code refusé", http(page + "x", {"url": V[0]}, None)[0] == 404)
    check("autre site refusé", add("https://example.com/v.mp4")[0] == 400)
    check("vidéo inexistante refusée", add("https://youtu.be/aaaaaaaaaaa")[0] == 404)
    time.sleep(7); check("les QR codes gardent l'écran allumé", state["power"] == "active")
    s, r = add("Regarde https://youtu.be/aqz-KE-bpKQ?si=x"); check("première musique lancée", s == 200 and json.loads(r)["waiting"] == 0, r)
    check("doublon refusé", add(V[0])[0] == 409)
    got = [add(v, n) for v, n in zip(V[1:7], ("Tom", "", "Zoé", "Tom", "Tom", "Tom"))]
    check("cinq en attente par invité, pas plus", [g[0] for g in got] == [200] * 5 + [409], got[-1][1])
    wait("prénoms visibles dans l'appli", lambda s: [q["by"] for q in s["queue"]] == ["Tom", "", "Zoé", "Tom", "Tom"], 3)
    check("adresse de l'invité jamais montrée", "from" not in state["queue"][0])
    q = json.loads(http(page, None, None)[1]); check("liste vue par les invités", len(q["queue"]) == 5 and q["queue"][0]["by"] == "Tom", q["queue"][0]["title"])
    ids = [i["id"] for i in state["queue"]]
    cmd("move", {"id": ids[3], "to": 0}); wait("déplacer", lambda s: [i["id"] for i in s["queue"]] == [ids[3], *ids[:3], ids[4]], 3)
    cmd("remove", ids[4]); wait("retirer", lambda s: len(s["queue"]) == 4, 3)
    wait("la musique joue", lambda s: s["playback"] == "playing" and s["position"] >= 1, 45)
    time.sleep(1); shot("coin")
    cmd("party_qr", False); wait("QR codes masqués", lambda s: s["party"]["qr"] is False, 3); time.sleep(1); shot("sans")
    cmd("stop"); wait("arrêt : la liste reste", lambda s: s["playback"] == "idle" and len(s["queue"]) == 4, 3)
    cmd("play_now", ids[1]); wait("lire maintenant", lambda s: s["playback"] == "loading" and [i["id"] for i in s["queue"]] == [ids[3], ids[0], ids[2]], 3)
    wait("puis ça joue", lambda s: s["playback"] == "playing" and s["position"] >= 1, 45)
    cmd("party", False); wait("fête terminée", lambda s: s["party"] is None and len(s["queue"]) == 3, 3)
    check("ancien QR refusé", add(V[5])[0] == 404)
    http("api/wifi", {"ssid": ""}); wait("Wi-Fi retiré", lambda s: s["wifi"] is None, 3)
    cmd("sleep"); wait("veille", lambda s: s["power"] == "light", 5)
finally:
    far.stdin.close(); far.wait(25)
    if os.path.exists(OUT + "/accueil.png"): os.remove(OUT + "/accueil.png")
    subprocess.run(["scp", "-q", "-o", "BatchMode=yes", f"{os.environ['RUSTYCAST_SSH_USER']}@{IP}:/tmp/nc-fete/*.png", OUT])
    print(subprocess.run([*SSH, "tail -5 /tmp/nc-fete/log; rm -r /tmp/nc-fete"], capture_output=True, text=True, encoding="utf-8").stdout)
NU or check("capture de l'accueil", os.path.exists(OUT + "/accueil.png"))
print("ECHECS :", fails); sys.exit(bool(fails))
