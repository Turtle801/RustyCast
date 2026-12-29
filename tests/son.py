#!/usr/bin/env python3
"""Essai du son déporté, à lancer sur le PC, ~60 s : python tests/son.py <rustycast-pc.exe> [binaire du récepteur] [--sans-ecran]
Ouvre une instance d'essai (port 8789) sur le vrai écran, où rien ne doit jouer, ou sans écran et sur la prise casque. Le son de la vidéo d'essai
est une rampe : chaque échantillon dit sa propre position, comparée à l'image affichée au même instant."""
import base64, os, subprocess, sys
IP = os.environ["RUSTYCAST_HOST"]
EXE, BIN = sys.argv[1], " ".join(sys.argv[2:]) or "/usr/local/lib/rustycast/rustycastd"
DISTANT = r'''
import array,base64,fcntl,hashlib,http.server,json,os,shutil,socket,struct,subprocess,sys,threading,time,urllib.request
NU=len(sys.argv)>2; OUT="alsa/plughw:CARD=Intel,DEV=0" if NU else "alsa/hdmi:CARD=Intel,DEV=0"
if not NU and subprocess.run(["pgrep","-x","mpv"],stdout=subprocess.DEVNULL).returncode==0: sys.exit("OCCUPE")
R="/tmp/nc-son"; shutil.rmtree(R,ignore_errors=True); os.makedirs(R+"/state"); os.makedirs(R+"/web")
a=array.array("h",(v for i in range(48000*29) for v in (i//48,i//48))); open(R+"/r.raw","wb").write(a.tobytes())
subprocess.run(["ffmpeg","-v","error","-f","lavfi","-i","testsrc=s=1280x720:r=30:d=29","-f","s16le","-ar","48000","-ac","2","-i",R+"/r.raw","-c:v","libx264","-preset","ultrafast","-pix_fmt","yuv420p","-c:a","pcm_s16le",R+"/web/v.mkv"],check=True)
class H(http.server.SimpleHTTPRequestHandler):
    def __init__(s,*x): super().__init__(*x,directory=R+"/web")
    def log_message(s,*x): pass
w=http.server.ThreadingHTTPServer(("127.0.0.1",8098),H); threading.Thread(target=w.serve_forever,daemon=True).start()
json.dump([{"name":"essai","token_sha256":hashlib.sha256(b"jeton-d-essai").hexdigest()}],open(R+"/state/devices.json","w")); open(R+"/state/volume","w").write("100")
open(R+"/c.toml","w").write(f'port=8789\nlight_after_secs=60\nstate_dir="{R}/state"\nruntime_dir="{R}/run"\n'+(f'video_output="null"\naudio_device="{OUT}"\n' if NU else ""))
p=subprocess.Popen([os.path.expanduser(sys.argv[1]),R+"/c.toml"],stdin=subprocess.DEVNULL,stderr=open(R+"/log","w"))
fails=0
def check(n,ok,i=""):
    global fails; fails+=not ok; print("OK   " if ok else "ECHEC",n,i,flush=True)
def ws(path,token="jeton-d-essai"):
    s=socket.create_connection(("127.0.0.1",8789)); f=s.makefile("rb")
    s.sendall(f"GET /api/{path} HTTP/1.1\r\nHost: x\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: {base64.b64encode(os.urandom(16)).decode()}\r\nAuthorization: Bearer {token}\r\n\r\n".encode())
    l=f.readline()
    while f.readline().strip(): pass
    return s,f,l
def frame(f):
    h=f.read(2)
    if len(h)<2: return 8,b""
    n=h[1]&127
    if n==126: n=int.from_bytes(f.read(2),"big")
    return h[0]&15,f.read(n)
def say(s,v):
    d=json.dumps(v).encode(); s.sendall(bytes([0x81,0x80|len(d)])+b"\0\0\0\0"+d)
def post(path,b): urllib.request.urlopen(urllib.request.Request("http://127.0.0.1:8789/api/"+path,json.dumps(b).encode(),{"Content-Type":"application/json","Authorization":"Bearer jeton-d-essai"}))
def cmd(c,v=None): post("command",{"cmd":c} if v is None else {"cmd":c,"value":v})
state={}
def follow():
    s,f,_=ws("ws")
    while True:
        o,d=frame(f)
        if o==8: return
        if o==1: state.update(json.loads(d))
def wait(n,c,secs):
    t=time.time()
    while time.time()-t<secs:
        try:
            if c(state): return check(n,True,f"({time.time()-t:.1f} s)")
        except (KeyError,TypeError): pass
        time.sleep(.05)
    check(n,False,json.dumps(state)[:300])
def ears():
    out=[]
    for c in ("pcm3p","pcm0p"):
        try: out+=[l.split()[1] for l in open(f"/proc/asound/card0/{c}/sub0/status") if l.startswith("state")]
        except OSError: pass
    return out
try:
    time.sleep(2); threading.Thread(target=follow,daemon=True).start()
    check("son sans jeton refusé",b"401" in ws("sound","faux")[2])
    s,f,_=ws("sound"); say(s,{"device":"Essai"}); wait("l'appareil apparaît",lambda x:x["sound"]==["Essai"],3)
    blocks=[]; events=[]; off=[]
    def hear():
        while True:
            o,d=frame(f); t=time.monotonic()
            if o==8: events.append("fin"); return
            if o==2: blocks.append((struct.unpack("<Q",d[:8])[0]/1e6,struct.unpack("<h",d[8:10])[0],len(d)-8,t))
            elif o==1:
                v=json.loads(d); events.append(next(iter(v)))
                if "now" in v: off.append(((t+v["time"]/1e6)/2)-v["now"]/1e6)
    threading.Thread(target=hear,daemon=True).start()
    def tick():
        try:
            while True: say(s,{"time":int(time.monotonic()*1e6)}); time.sleep(.5)
        except OSError: pass
    threading.Thread(target=tick,daemon=True).start()
    post("play",{"url":"http://127.0.0.1:8098/v.mkv"}); wait("la vidéo joue",lambda x:x["playback"]=="playing" and x["position"]>=3,30)
    m=socket.socket(socket.AF_UNIX); m.connect(R+"/run/mpv.sock"); mf=m.makefile("rb")
    def ask(q):
        m.sendall((json.dumps({"command":["get_property",q],"request_id":9})+"\n").encode())
        while True:
            r=json.loads(mf.readline())
            if r.get("request_id")==9: return r.get("data"),time.monotonic()
    def sync(name):
        err=[]
        for _ in range(60):
            (v,t),(at,val,n,_)=ask("time-pos"),blocks[-1]
            if v: err.append((at+off[-1]-(t+val/1000-v))*1000)
            time.sleep(.04)
        err.sort(); mid=err[len(err)//2]
        check(name,-60<mid<60 and err[-3]-err[3]<100,f"(médiane {mid:.0f} ms, de {err[3]:.0f} à {err[-3]:.0f})")
        lead=sorted(b[0]+off[-1]-b[3] for b in blocks[-60:]); check("le son part en avance",lead[3]>.35,f"({lead[3]*1000:.0f} à {lead[-3]*1000:.0f} ms)")
    print("     début du son reçu à",blocks[0][1],"ms de la vidéo"); check("début du son complet",blocks[0][1]<100)
    sync("son à l'heure de l'image")
    gaps=[(b[0]-a[0]-a[2]/192000)*1000 for a,b in zip(blocks[-100:],blocks[-99:])]; check("horaires continus",max(map(abs,gaps))<5,f"({max(map(abs,gaps)):.1f} ms)")
    cmd("pause"); time.sleep(.5); check("la pause vide l'attente","flush" in events); n=len(blocks); time.sleep(.5); check("silence en pause",len(blocks)-n<4,str(len(blocks)-n)); cmd("resume"); time.sleep(2)
    sync("à l'heure après une pause"); print("PC",flush=True); sys.stdin.readline()
    wait("le PC s'ajoute",lambda x:"Mesure" in x["sound"],5); sys.stdin.readline()
    cmd("seek_to",2); time.sleep(2.5); sync("à l'heure après un saut")
    cmd("sound_home"); wait("son remis sur l'écran",lambda x:x["sound"]==[],3); check("l'appareil est prévenu","leave" in events,str(events[-3:])); time.sleep(1.5)
    check("mpv joue sur la vraie sortie",ask("audio-device")[0]==OUT and ask("audio-delay")[0]==0 and "RUNNING" in ears(),str(ears()))
    print("     avsync",ask("avsync")[0])
    blocks.clear(); off.clear(); s,f,_=ws("sound"); say(s,{"device":"Essai"}); threading.Thread(target=hear,daemon=True).start(); threading.Thread(target=tick,daemon=True).start()
    time.sleep(3); check("le son change d'appareil en pleine lecture",len(blocks)>100,f"({len(blocks)} blocs)")
    print("     ",{q:ask(q)[0] for q in ("audio-device","current-ao","audio-delay","time-pos","avsync","aid","core-idle","audio-pts")},ears())
    if len(blocks)>60: sync("à l'heure après ce changement")
finally:
    p.terminate(); p.wait(15); NU or fcntl.ioctl(open("/dev/fb0","wb"),0x4611,4); print(open(R+"/log").read()[-800:]); shutil.rmtree(R)
print("ECHECS :",fails,flush=True)
'''
code = base64.b64encode(DISTANT.encode()).decode()
far = subprocess.Popen(["ssh", "-o", "BatchMode=yes", f"{os.environ['RUSTYCAST_SSH_USER']}@{IP}", f"python3 -uc 'import sys,base64;exec(base64.b64decode(sys.stdin.readline()))' {BIN}"],
                       stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True, encoding="utf-8")
far.stdin.write(code + "\n"); far.stdin.flush()
bad = True
for line in far.stdout:
    if line.strip() == "PC":
        pc = subprocess.Popen([EXE, "--son", f"{IP}:8789", "8"], env={**os.environ, "RUSTYCAST_JETON": "jeton-d-essai"}, stdout=subprocess.PIPE, text=True, encoding="utf-8")
        far.stdin.write("\n"); far.stdin.flush()
        out = pc.communicate(timeout=20)[0]; print("     ", out.strip().replace("\n", "\n      "))
        far.stdin.write("\n"); far.stdin.flush()
    else:
        print(line, end="", flush=True)
        bad = bad and line.strip() != "ECHECS : 0"
sys.exit(bad)
