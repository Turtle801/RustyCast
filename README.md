# RustyCast

Diffuse l’écran de ton PC ou lance un média depuis Android sur une TV, un moniteur ou un vidéoprojecteur HDMI. Un ordinateur Linux branché à l’écran reçoit le contenu. La télécommande et la diffusion fonctionnent sur le réseau local, sans compte RustyCast.

## Installation rapide avec curl

Sur une machine dédiée sous **Debian 13** ou **Raspberry Pi OS Lite 64 bits Trixie**, vérifie d’abord la compatibilité sans modifier la machine. Il faut Bash et curl. Le script détecte AMD64 ou ARM64 et contrôle le SHA-256 du paquet de la [dernière version](https://github.com/Turtle801/RustyCast/releases/latest). Si le paquet correspondant manque, il s’arrête.

```bash
curl -fsSL https://raw.githubusercontent.com/Turtle801/RustyCast/main/install.sh | bash -s -- --check
```

Dans un **terminal root**, lance l’installation uniquement sur une machine libre. Elle installe les dépendances et active le démarrage sans interface de bureau. Redémarre ensuite quand tu es prêt. Un service NovaCast actif ou activé bloque l’installation pour protéger l’existant.

```bash
curl -fsSL https://raw.githubusercontent.com/Turtle801/RustyCast/main/install.sh | bash -s -- --install
```

[Voir le script curl](https://raw.githubusercontent.com/Turtle801/RustyCast/main/install.sh) · [Télécharger le client Windows](https://github.com/Turtle801/RustyCast/releases/latest/download/RustyCast-Setup.exe) · [Télécharger l’APK](https://github.com/Turtle801/RustyCast/releases/latest/download/RustyCast.apk)

## Que peut-on faire ?

- Partager un écran Windows jusqu’en 1080p à 60 images par seconde.
- Lancer YouTube ou un lien web, gérer la file et mettre l’écran en veille.
- Envoyer un fichier Android ou partager le son d’une application compatible. Le lecteur musical affiche la pochette, les artistes et la progression selon les informations disponibles.
- Écouter le son du récepteur sur le PC ou le téléphone et ajuster la synchronisation avec une enceinte Bluetooth.
- Ouvrir le mode fête, partager un QR code avec les invités et afficher un décompte du Nouvel An.

## Quelle machine brancher en HDMI ?

| Matériel | Système et configuration | État |
| --- | --- | --- |
| Mini-PC ou ancien portable Intel/AMD 64 bits | Debian 13, idéalement 4 cœurs, 4 Go de RAM, 16 Go libres, circuit graphique Intel compatible KMS | Choix conseillé. Tests du récepteur sur ThinkPad SL500 sous Debian 13, sans affichage pour cette version |
| [Raspberry Pi 5](https://www.raspberrypi.com/products/raspberry-pi-5/) | 4 Go ou plus, Raspberry Pi OS Lite 64 bits Trixie, micro-HDMI, alimentation adaptée et refroidissement | Expérimental, commencer en 720p à 30 i/s |
| [Raspberry Pi 4](https://www.raspberrypi.com/products/raspberry-pi-4-model-b/specifications/) | 4 Go conseillés, même système et câble | Expérimental, performances à mesurer en 720p |

Ces valeurs sont des recommandations. Le récepteur nécessite systemd, une sortie audio ALSA et un affichage DRM/KMS utilisable sans bureau. Le partage d’écran utilise le décodage H.264 logiciel et nécessite un plan vidéo compatible YUYV. Une prise HDMI seule ne garantit pas la compatibilité. Prévoir de la place pour les médias temporaires. Les systèmes 32 bits et le Pi Zero ne sont pas ciblés.

**Pour un Raspberry Pi**, vérifie que `uname -m` affiche `aarch64`. Utilise le [paquet ARM64 expérimental](https://github.com/Turtle801/RustyCast/releases/latest/download/RustyCast-Linux-arm64.sh) ou [compile-le sur la machine](docs/Publication.md). La version amd64 ne fonctionne pas sur Pi. Les tests sur carte réelle restent à faire.

**Pour envoyer le contenu**, prévois Windows 10 récent ou 11 x64 avec DirectX 11, capture Windows et encodeur H.264 matériel Media Foundation. La télécommande fonctionne à partir d’Android 8. Le partage audio des applications demande Android 10 ou plus et l’autorisation de capture. Certaines applications bloquent la capture. L’accès facultatif aux notifications permet de récupérer des informations musicales.

## Première installation

Dans **Releases**, télécharge les fichiers adaptés et compare leurs empreintes avec `SHA256SUMS`. Sous Windows, utilise `Get-FileHash .\RustyCast-Setup.exe`. Sous Linux, utilise `sha256sum RustyCast-Linux-amd64.sh`.

### 1. Récepteur Linux

Branche l’écran et le réseau. Sur une machine Debian 13 dédiée, lance d’abord le contrôle sans installation.

```bash
bash RustyCast-Linux-amd64.sh --check
```

**L’installation active le démarrage en console sans bureau graphique au prochain redémarrage.** Elle installe des paquets, dont mpv, FFmpeg et Avahi, télécharge yt-dlp et Node.js avec contrôle des empreintes et active le service RustyCast. Une connexion Internet est nécessaire. Dans le terminal root de la machine dédiée, exécute ensuite cette commande.

```bash
bash RustyCast-Linux-amd64.sh --install
```

Redémarre quand la machine est libre. Vérifie le service avec `systemctl status rustycast` et les journaux avec `journalctl -u rustycast -b`. Si le son sort au mauvais endroit, repère la sortie HDMI avec `aplay -L`, puis adapte `audio_device` dans `/etc/rustycast.toml`. Redémarre le service uniquement hors lecture.

### 2. Windows et Android

Lance **RustyCast-Setup.exe** sur le PC. L’installation se fait pour ton compte dans `%LOCALAPPDATA%\Programs\RustyCast`. L’exécutable Windows ne porte pas de signature Authenticode. L’installateur contient aussi l’APK pour les mises à jour locales.

Sur le téléphone, ouvre **RustyCast.apk** depuis la release. Sélectionne le récepteur depuis chaque appareil et saisis le code à six chiffres affiché sur l’écran. Le code est valable deux minutes. Si la recherche échoue, vérifie que les appareils sont sur le même réseau et que le point d’accès autorise les échanges entre clients.

### 3. Image et stabilité

<img src="docs/windows.png" width="330" alt="Fenêtre Windows avec le choix de l’écran, de la résolution et de la fréquence">

Choisis **Résolution** et **Fréquence** avant de diffuser. Survole les options pour lire les conseils. Le client mémorise le choix.

| Image | Fréquence | Vidéo maximale | Quand la choisir |
| --- | --- | --- | --- |
| 1080p | 60 i/s | 8 Mbit/s | Ethernet ou très bon Wi-Fi 5 GHz, réglage initial |
| 1080p | 30 i/s | 5 Mbit/s | Wi-Fi moyen, textes et présentations |
| 720p | 60 i/s | 6 Mbit/s | Mouvements rapides, réseau stable |
| 720p | 30 i/s | 3 Mbit/s | Wi-Fi faible ou saccades |

Ajoute environ 1,54 Mbit/s pour le son stéréo PCM à 48 kHz, plus les en-têtes réseau. En cas de pertes, le débit vidéo peut diminuer. Privilégie Ethernet côté récepteur.

### 4. Envoyer le son du PC

Pour envoyer le son au récepteur HDMI tout en gardant tes autres sorties audio disponibles, installe [VB-CABLE depuis VB-Audio](https://vb-audio.com/Cable/) selon les instructions de l’éditeur. Le pilote est optionnel et distribué séparément.

1. Dans **Paramètres → Système → Son → Sortie**, ouvre les propriétés de **CABLE Input** de VB-Audio. Choisis la sortie stéréo et laisse les autres périphériques inchangés.
2. Renomme cette sortie **RustyCast Output Audio**. Le client reconnaît aussi son nom d’origine.
3. Lance le partage d’écran et sélectionne cette sortie dans Windows ou dans le mélangeur de l’application à diffuser. Pour écouter localement, sélectionne à nouveau ton casque ou tes haut-parleurs.

**Si le PC devient silencieux après l’installation**, vérifie la sortie par défaut. Le câble virtuel transmet le son au récepteur uniquement pendant la diffusion. Sans sortie dédiée, RustyCast copie la sortie par défaut.

## Réseau et confidentialité

Utilise un réseau privé de confiance. La découverte passe par mDNS, le récepteur utilise le port TCP 8787 et le PC le port TCP 8790 pour les mises à jour locales. Autorise également les flux UDP de diffusion. Ne redirige aucun port vers Internet. Les commandes HTTP et WebSocket utilisent des jetons d’association et circulent en clair. Le flux UDP de partage d’écran est chiffré. Le mode fête donne un accès limité aux invités via le lien temporaire. Les liens externes et YouTube nécessitent Internet.

## Mise à jour et migration

L’identifiant Android et les noms de découverte mDNS de NovaCast sont conservés pour la compatibilité. Windows utilise un nouveau dossier `%USERPROFILE%\.rustycast` et demande une nouvelle association. Un seul serveur de mises à jour PC peut écouter sur 8790 à la fois.

L’installateur Linux refuse de remplacer un service RustyCast actif ou un service NovaCast actif ou activé. Pour migrer, attends la fin de toute lecture, sauvegarde la configuration et les données, puis arrête et désactive volontairement l’ancien service. Pour actualiser RustyCast, sauvegarde aussi le binaire et arrête le service hors lecture avant de relancer l’installation. La configuration existante de RustyCast est conservée. Le script `deploy/uninstall.sh` s’exécute en root après arrêt du service. Il restaure la cible de démarrage et conserve les données.

[Compilation et publication](docs/Publication.md) · [Protocole](PROTOCOL.md) · [Notes de version](RELEASE.md)
