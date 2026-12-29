# Protocole RustyCast v1

HTTP + WebSocket, port **8787**, JSON en UTF-8. Découverte mDNS : `_novacast._tcp`.

Toutes les routes sauf `info` et `pair/*` exigent `Authorization: Bearer <jeton>` (WebSocket compris), sinon `401`.
Erreur : `{"error":{"code":"unauthorized","message":"Texte affichable"}}`.

| Route | Corps | Réponse |
|---|---|---|
| `GET /api/info` | | `{"name","version","mac":"00:24:…"\|null,"wol_ready":bool}` |
| `POST /api/pair/start` | | `204`, le code à 6 chiffres s'affiche sur l'écran (2 min, 5 essais) |
| `POST /api/pair/finish` | `{"code":"123456","device":"Mon tél"}` | `{"token":"…"}`, ou `403 invalid_code`, `410 no_code`, `429 locked` |
| `POST /api/play` | `{"url":"https://…","title":"…"?}` | `202`, remplace la lecture en cours |
| `POST /api/queue` | idem | `202`, ajoute à la file (lit tout de suite si rien ne joue) |
| `POST /api/command` | voir plus bas | `202` |
| `GET /api/ws` | | WebSocket : un message d'état complet à chaque changement |

## Commandes
`{"cmd":"toggle"}`, `pause`, `resume`, `next`, `stop`, `sleep`, `wake`,
`{"cmd":"seek_by","value":-10}`, `{"cmd":"seek_to","value":93.5}`, `{"cmd":"volume","value":0..100}`,
`{"cmd":"remove","value":<id d'un élément de la file>}`, `{"cmd":"move","value":{"id":3,"to":0}}`, `{"cmd":"play_now","value":<id>}`,
`{"cmd":"sound_home"}` (remet le son sur l'écran), `{"cmd":"party","value":true}`, `{"cmd":"party_qr","value":false}`.

## État
```json
{"power":"active|light|deep","playback":"idle|loading|playing|paused|casting","title":"…","url":"…",
 "position":12.0,"duration":213.0,"live":false,"volume":70,
 "queue":[{"id":3,"url":"…","title":"…","by":"Léa"}],"error":null,
 "party":{"url":"http://…:8787/fete/<code>","qr":true},"wifi":"Nom du Wi-Fi","sound":["Mon tél"]}
```
`title`, `url`, `duration` et `error` peuvent être `null`. `light` : écran éteint, toujours joignable.
`deep` : la machine s'endort, il faut un paquet magique vers `mac` pour la réveiller.

`by` : prénom de l'invité, `""` s'il n'en a pas donné, `null` pour un ajout fait par un appareil associé.
`party` et `wifi` peuvent être `null`. `sound` : appareils qui jouent le son à la place de l'écran, vide sinon.

## Mode fête

| Requête | Accès | Réponse |
|---|---|---|
| `GET /api/wifi` | jeton | `{"ssid":"…","saved":bool}` : le Wi-Fi des invités, sinon celui du récepteur |
| `POST /api/wifi` | jeton | `{"ssid":"…","password":"…"}` : `204` ou `400 bad_wifi`. Un nom vide le retire |
| `GET /fete/<code>` | libre | la page des invités |
| `GET /api/fete/<code>` | code | `{"current":"…","queue":[{"title","by"}]}` ou `404 no_party` |
| `POST /api/fete/<code>` | code | `{"url":"…","name":"…"}` : `{"title":"…","waiting":2}`, `400 bad_url`, `404 no_video`, `409 refused` |

- Le code change à chaque fête et cesse de marcher à la fin. Un invité ne peut qu'ajouter des vidéos YouTube, 5 en attente au plus par téléphone.
- Pendant une fête, `stop` garde la file. La mise en veille termine la fête.
- Avec les QR codes affichés, pas de veille pendant 4 h après le dernier ajout.
- Le mot de passe du Wi-Fi est gardé dans `/var/lib/rustycast/wifi.json` (0600). Il n'est jamais renvoyé, mais le QR code le contient.

## Son sur un autre appareil

`GET /api/sound` (WebSocket, jeton requis). Le son quitte l'écran dès qu'un appareil est là, et y revient au départ du dernier.

1. L'appareil envoie `{"device":"Mon tél"}` sous 5 s, puis `{"time":<son horloge, µs>}` environ chaque seconde. Sans nouvelle pendant 6 s, il est considéré parti.
2. Le récepteur répond `{"time":<la même>,"now":<horloge du récepteur, µs>}` : l'aller-retour le plus rapide donne l'écart des horloges.
3. Le son arrive en messages binaires : 8 octets (entier petit-boutiste, heure de lecture en µs du récepteur) puis du PCM 16 bits stéréo 48 kHz, volume déjà appliqué. Une heure à `0` veut dire « dès que possible » (diffusion d'un écran).
4. `{"flush":true}` : vider l'attente (pause, saut). `{"leave":true}` : le son revient sur l'écran, ne pas se reconnecter.

Le son part 0,7 s avant l'image, ce qui laisse le temps au réseau et à une enceinte Bluetooth.

## Diffusion d'un écran

| Requête (jeton requis) | Corps | Réponse |
|---|---|---|
| `POST /api/cast/start` | `{"width":1920,"height":1080,"fps":60,"device":"BUREAU"}` (ou 1280x720, 60 i/s au plus) | `{"port":…,"key":"64 caractères hexa"}`, ou `400 bad_format`, `503 no_screen` |
| `POST /api/cast/stop` | vide | `202` |

- La diffusion remplace la lecture. L'état devient `casting`, avec le titre « Écran de … ».
- Le PC envoie ensuite en UDP sur `port`. Chaque paquet est chiffré et authentifié (ChaCha20-Poly1305) avec `key`, valable pour cette seule diffusion. Le format est dans `common/src/packet.rs`.
- Image : H.264 sans image B, une image complète à la demande du récepteur (`need_key`). Son : PCM 48 kHz stéréo 16 bits, par 5 ms.
- Fin : paquet `Bye`, `cast/stop`, lancement d'une vidéo, ou 3 s de silence.
- `POST /api/pair/start` rend `409 casting` pendant une diffusion.

## Mises à jour servies par le PC

HTTP, port **8790**, découverte mDNS `_novacast-pc._tcp`. Refuse toute adresse hors du réseau local.

| Requête | Jeton | Réponse |
|---|---|---|
| `GET /api/info` | non | `{"name":"BUREAU","id":"…","version":"…"}` |
| `POST /api/pair/start`, `POST /api/pair/finish` | non | comme le récepteur ; le code s'affiche dans la fenêtre du PC |
| `GET /api/apk` | oui | `{"version_code":2,"version_name":"0.2.0","size":…,"sha256":"…"}` ou `404 no_apk` |
| `GET /api/apk/file` | oui | le fichier |

`android/publier-apk.ps1` compile, signe et publie dans `C:\Users\<nom>\.rustycast\apk`.

## Musique, médias locaux et Nouvel An (récepteur et Android 0.5.1)

Les nouvelles routes utilisent le jeton du récepteur. Les clients précédents ignorent les nouveaux champs.

- POST /api/media?kind=audio&title=...&artist=... reçoit le fichier brut. Les paramètres sont encodés en UTF-8 dans l’URL. Les types acceptés sont audio, video et image. Le titre est obligatoire, l’artiste facultatif. Réponse 202 pour un ajout à la file avec démarrage au repos, 409 pendant une diffusion PC ou si la file est pleine, 413 au-delà de 512 Mio et 415 pour un format non reconnu. Huit fichiers locaux simultanés maximum. La photo reste 15 secondes. Le récepteur retire les fichiers après lecture ou retrait de la file. Une panne brutale peut laisser des fichiers mobile-*.media dans le dossier d’état.
- L’état inclut artist et cover_id, nuls si indisponibles. L’URL rustycast:local identifie les fichiers reçus, sans exposer de chemin. GET /api/cover/{id} fournit le JPEG carré du morceau actuel ou 404. La pochette vient du fichier ou de la miniature YouTube. L’extraction nécessite ffmpeg. L’analyse musicale utilise 24 fréquences du flux ALSA stéréo à 48 kHz. La détection YouTube dépend des métadonnées et de la catégorie.
- Pendant une fête, POST /api/command avec {"cmd":"new_year","value":{"year":2027,"always":false}} vise le 1er janvier de l’année choisie à 00 h 00, heure du récepteur. true affiche en permanence, false affiche à partir de deux heures avant minuit. L’état party.new_year reprend ces paramètres. Pour désactiver, envoyer {"cmd":"new_year","value":null}. La veille automatique reste suspendue pendant le mode Nouvel An. Les dix dernières secondes et les trente premières secondes de l’année sont en plein écran. Le partage d’écran PC direct utilise sa propre sortie vidéo et ne montre pas ces superpositions.
- Essai isolé sur Linux avec python3 tests/mobile.py ./deploy/rustycastd (ffmpeg et ffprobe nécessaires). Aucun son ni image sur le projecteur.

## Depuis le téléphone (0.6.0, Android versionCode 7)

Dans « Diffuser depuis le téléphone », choisir « Diffuser le son d’une appli » (Android 10 minimum) ou « Envoyer un fichier ». La seconde option conserve la file et le choix de fichiers de la version 0.5.1.

Le direct nécessite une lecture et une file vides. Sélectionner une appli, autoriser la capture Android à chaque session puis lancer la musique dans cette appli. La capture utilise AudioPlaybackCapture avec le seul UID sélectionné. Aucun micro, aucune trame vidéo, aucun fichier audio enregistré. Le son local peut rester audible. Les sources qui refusent la capture restent silencieuses. La sortie audio déportée du récepteur est respectée, sauf le retour sur le téléphone émetteur qui est arrêté avant la diffusion. Le bouton « Arrêter la diffusion audio », la notification et la commande stop terminent le direct.

L’accès aux notifications est facultatif. Il permet à MediaSessionManager de consulter la session multimédia de l’appli sélectionnée. Seuls son titre, son artiste, sa position, sa durée, son état de pause et son illustration intégrée sont utilisés. Si absents, le récepteur indique le nom de l’appli et affiche le spectre du son. Le contrôle de lecture reste dans l’appli source.

GET /api/phone ouvre un WebSocket avec jeton. L’émetteur envoie le nom de l’appli en texte, le récepteur répond ready ou busy. Chaque message binaire commence par un octet de type. 0 précède 1 920 octets PCM S16_LE stéréo 48 kHz (10 ms). 1 précède un JPEG de 128 Kio maximum. Les messages texte JSON contiennent title, artist, duration et position en secondes, paused et changed (nouveau morceau). Après 6 s sans premier bloc ou 3 s sans nouveau bloc, le récepteur coupe le direct. L’état publié indique playback=casting, live=true, url=rustycast:phone. L’API de pochette reste protégée par jeton. Le transport WebSocket local utilise le même HTTP sans TLS que le son déporté.

## Android 0.6.1 (versionCode 8)

Pendant le partage du son d’une appli ou l’écoute sur le téléphone, les touches de volume pilotent le volume multimédia Android. Le curseur dans RustyCast reste lié au récepteur. Les autres appareils associés conservent leurs commandes.

Dans « Diffuser le son d’une appli », « Paramètre restreint ? » ouvre l’aide et la fiche système de RustyCast. L’accès aux notifications est sensible et facultatif. Android seul décide de sa disponibilité. Une fois autorisé, RustyCast consulte en priorité la session en lecture de l’appli sélectionnée. L’affichage dépend des métadonnées fournies par cette appli. Le récepteur 0.6.0 reste compatible.
