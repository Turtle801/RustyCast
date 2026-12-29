"""Essai isolé sur Linux. python3 mobile.py ./rustycastd"""
import base64, datetime, hashlib, io, json, os, pathlib, secrets, socket, subprocess, sys, tempfile, time, urllib.error, urllib.request, wave

token = secrets.token_hex(24)
with socket.socket() as sock:
    sock.bind(("127.0.0.1", 0))
    port = sock.getsockname()[1]

def send(path, data, key=token):
    req = urllib.request.Request(f"http://127.0.0.1:{port}/api/{path}", data,
        {"Authorization":"Bearer "+key, "Content-Type":"application/json"})
    try:
        with urllib.request.urlopen(req,timeout=4) as resp:
            return resp.status
    except urllib.error.HTTPError as e:
        return e.code

def cmd(name, value=None):
    assert send("command", json.dumps(dict(cmd=name,value=value)).encode()) == 202

def phone(key=token):
    s=socket.create_connection(("127.0.0.1",port),timeout=4)
    s.sendall(f"GET /api/phone HTTP/1.1\r\nHost: localhost\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: {base64.b64encode(os.urandom(16)).decode()}\r\nAuthorization: Bearer {key}\r\n\r\n".encode())
    f=s.makefile("rb")
    first=f.readline()
    if key!=token:
        assert b"401" in first
        f.close()
        s.close()
        return
    assert b"101" in first
    while f.readline().strip():pass
    def push(data):
        code=130
        if isinstance(data,str):
            code=129
            data=data.encode()
        n=len(data)
        mask=os.urandom(4)
        head=bytes([code,128+n]) if n<126 else bytes([code,254])+n.to_bytes(2,"big")
        s.sendall(head+mask+bytes(v^mask[i%4] for i,v in enumerate(data)))
    push("Lecteur mobile")
    n=f.read(2)[1]&127
    answer=f.read(n)
    f.close()
    return s,push,answer

def state():
    with socket.create_connection(("127.0.0.1",port),timeout=3) as s:
        s.sendall(f"GET /api/ws HTTP/1.1\r\nHost: localhost\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: {base64.b64encode(os.urandom(16)).decode()}\r\nAuthorization: Bearer {token}\r\n\r\n".encode())
        f=s.makefile("rb")
        while f.readline().strip(): pass
        while True:
            op,n=f.read(2)
            n=n&127
            if n==126: n=int.from_bytes(f.read(2),"big")
            data=f.read(n)
            if op&15==1:return json.loads(data)

def wait(pred):
    for i in range(60):
        st=state()
        if pred(st):return
        time.sleep(.1)
    raise AssertionError(st)

with tempfile.TemporaryDirectory() as tmp:
    root=pathlib.Path(tmp)
    (root/"devices.json").write_text(json.dumps([{"name":"test","token_sha256":hashlib.sha256(token.encode()).hexdigest()}]))
    config=root/"test.toml"
    config.write_text(f'port={port}\nvideo_output="null"\naudio_device="null"\nstate_dir="{tmp}"\nruntime_dir="{tmp}"\n')
    p=subprocess.Popen([sys.argv[1],str(config)])
    try:
        time.sleep(1)
        assert p.poll() is None
        path="media?kind=audio&title=Essai&artist=Nova"
        assert send(path,b"","bad")==401
        assert send(path,b"#EXTM3U\nfile:///etc/hosts")==415
        cmd("party",True)
        y=datetime.date.today().year+1
        cmd("new_year",dict(year=y,always=True))
        wait(lambda s:s["party"] and s["party"]["new_year"]==dict(year=y,always=True))
        sound=io.BytesIO()
        with wave.open(sound,"wb") as w:
            w.setparams((2,2,48000,0,"NONE",""))
            w.writeframes(bytes(192000*18))
        # Fichier silencieux avec pochette intégrée. Aucun accès à une bibliothèque musicale.
        sample_path=str(root/"test.flac")
        subprocess.run(["ffmpeg","-v","error","-f","wav","-i","pipe:0","-f","lavfi","-i","color=orange:s=256x256:d=0.04","-map","0:a","-map","1:v","-c:a","flac","-c:v","png","-threads","1","-disposition:v","attached_pic",sample_path],input=sound.getvalue(),check=True)
        length=subprocess.check_output(["ffprobe","-v","error","-show_entries","format=duration","-of","csv=p=0",sample_path])
        assert float(length)>17,length
        assert send(path,pathlib.Path(sample_path).read_bytes())==202
        wait(lambda s:s.get("cover_id") is not None)
        def fetch_cover(key):
            req=urllib.request.Request(f"http://127.0.0.1:{port}/api/cover/{state()['cover_id']}",headers={"Authorization":"Bearer "+key})
            try:
                with urllib.request.urlopen(req,timeout=3) as res:return res.read()
            except urllib.error.HTTPError as error:return error.code
        assert fetch_cover("invalide")==401
        jpeg=fetch_cover(token)
        assert jpeg.startswith(b"\xff\xd8")
        phone("interdit")
        busy,_,answer=phone()
        assert answer==b"busy"
        busy.close()
        assert state()["title"]=="Essai"
        assert next(root.glob("cover-*.bgra")).stat().st_size==384*384*4
        print("OK pochette intégrée, JPEG privé et calque du projecteur")
        wait(lambda s:s["artist"]=="Nova" and s["playback"]=="playing" and s["position"]>=1)
        cmd("pause")
        wait(lambda s:s["playback"]=="paused")
        def sample(kind):
            return subprocess.check_output(["ffmpeg","-v","error","-f","lavfi","-i","color=blue:s=64x64:r=10:d=3","-threads","1"]+kind+["-"])
        assert send("media?kind=image&title=Photo", sample(["-frames:v","1","-c:v","png","-f","image2pipe"]))==202
        assert send("media?kind=video&title=Video", sample(["-c:v","libx264","-f","matroska"]))==202
        wait(lambda s:s["playback"]=="paused" and len(s["queue"])==2)
        cmd("new_year",None)
        wait(lambda s:s["party"]["new_year"] is None)
        cmd("next")
        wait(lambda s:s["title"]=="Photo" and s["playback"]=="playing" and not s["artist"])
        cmd("next")
        wait(lambda s:s["title"]=="Video" and s["playback"]=="playing")
        wait(lambda s:s["playback"]=="idle")
        assert not list(root.glob("mobile-*.media"))
        assert not list(root.glob("cover-*.bgra"))
        print("OK accès, fête, décompte, son, pause, file, photo, vidéo et nettoyage")
        live,push,answer=phone()
        assert answer==b"ready"
        push(json.dumps(dict(title="Premier",artist="Nova",position=24,duration=120,changed=True)))
        push(bytes([1])+jpeg)
        pcm=bytes(1921)
        for i in range(100):
            push(pcm)
            time.sleep(.01)
        wait(lambda s:s["playback"]=="casting" and s["live"] and s["title"]=="Premier" and s["artist"]=="Nova" and s["position"]==24 and s["duration"]==120 and s["cover_id"] is not None)
        assert fetch_cover(token).startswith(b"\xff\xd8")
        push(json.dumps(dict(title="Second",artist="Nova et Lune",changed=True)))
        wait(lambda s:s["title"]=="Second" and s["cover_id"] is None)
        cmd("stop")
        wait(lambda s:s["playback"]=="idle")
        live.close()
        live,push,answer=phone()
        assert answer==b"ready"
        push(pcm)
        live.close()
        wait(lambda s:s["playback"]=="idle")
        print("OK flux Android, refus si occupé, pochette, changement de titre, arrêt et déconnexion")
    finally:
        p.terminate()
        p.wait(8)
