#!/usr/bin/env bash
# Installation locale sur un récepteur dédié Debian 13.
set -euo pipefail
cd "$(dirname "$0")"
case "$(uname -m)" in
  x86_64) arch=amd64; ytdlp=yt-dlp_linux; nodearch=x64 ;;
  aarch64) arch=arm64; ytdlp=yt-dlp_linux_aarch64; nodearch=arm64 ;;
  *) echo "Architecture non prise en charge. Utilise Linux 64 bits AMD64 ou ARM64."; exit 1 ;;
esac
. /etc/os-release
[[ "${VERSION_ID:-}" == 13 && ( "$ID" == debian || "$ID" == raspbian ) ]] || { echo "Debian 13 ou Raspberry Pi OS 13 en 64 bits requis."; exit 1; }
[[ -d /run/systemd/system ]] || { echo "systemd doit être actif."; exit 1; }
[[ -f rustycastd && "$(cat architecture)" == "$arch" ]] || { echo "Télécharge la version $arch dans Releases."; exit 1; }
printf 'RustyCast · %s · %s\n' "$PRETTY_NAME" "$arch"
for output in /sys/class/drm/card*-*/status; do
  [[ -f "$output" ]] && echo "$output : $(cat "$output")"
done
if command -v aplay >/dev/null; then aplay -L | grep -E '^(hdmi|sysdefault|plughw):' || true; fi
if [[ "${1:-}" == --check ]]; then
  echo "Archive et architecture vérifiées. Aucun changement."
  exit 0
fi
if [[ "${1:-}" != --install ]]; then
  echo "Utilise --check ou --install. L’installation ajoute des paquets et démarre en console au prochain redémarrage."
  exit 0
fi
[[ "$EUID" == 0 ]] || { echo "Exécute --install dans un terminal root."; exit 1; }
if systemctl is-active --quiet rustycast.service || systemctl is-enabled --quiet novacast.service 2>/dev/null || systemctl is-active --quiet novacast.service; then
  echo "Un récepteur existe déjà. Aucun arrêt automatique. Consulte la procédure de mise à jour."
  exit 1
fi
if getent passwd rustycast >/dev/null && [[ "$(getent passwd rustycast | cut -d: -f6)" != /var/lib/rustycast ]]; then
  echo "Le compte rustycast existe déjà avec un autre dossier."; exit 1
fi
apt-get update
apt-get install -y --no-install-recommends ca-certificates curl xz-utils mpv ffmpeg alsa-utils avahi-daemon ethtool fonts-dejavu-core libgl1-mesa-dri
tmp="$(mktemp -d)"
trap 'rm -rf -- "$tmp"' EXIT
fetch() { curl --fail --silent --show-error --location --retry 3 --proto '=https' --proto-redir '=https' "$1" -o "$2"; }
verified() {
  local url="$1" file="$2" list="$3" hash
  fetch "$url/$list" "$tmp/sums"
  hash="$(awk -v f="$file" '$2==f || $2=="*"f {print $1}' "$tmp/sums")"
  [[ "$hash" =~ ^[0-9a-fA-F]{64}$ ]] || { echo "Empreinte absente pour $file"; exit 1; }
  fetch "$url/$file" "$tmp/$file"
  (cd "$tmp" && printf '%s  %s\n' "$hash" "$file" | sha256sum -c -)
}
verified 'https://github.com/yt-dlp/yt-dlp/releases/latest/download' "$ytdlp" SHA2-256SUMS
nodebase=https://nodejs.org/dist/latest-v24.x
fetch "$nodebase/SHASUMS256.txt" "$tmp/nodesums"
nodefile="$(awk -v suffix="-linux-$nodearch.tar.xz" 'index($2,suffix) {print $2; exit}' "$tmp/nodesums")"
[[ "$nodefile" =~ ^node-v24\.[0-9]+\.[0-9]+-linux-(x64|arm64)\.tar\.xz$ ]] || exit 1
verified "$nodebase" "$nodefile" SHASUMS256.txt
tar -xJf "$tmp/$nodefile" -C "$tmp" --strip-components=2 "${nodefile%.tar.xz}/bin/node"
bin=/usr/local/lib/rustycast
install -d -m755 "$bin" /var/lib/rustycast-install /etc/avahi/services
if ! id rustycast >/dev/null 2>&1; then
  useradd --system --home-dir /var/lib/rustycast --no-create-home --shell /usr/sbin/nologin rustycast
fi
for grp in audio video render; do getent group "$grp" >/dev/null || groupadd --system "$grp"; done
install -m755 rustycastd "$bin/rustycastd"
install -m755 "$tmp/$ytdlp" "$bin/yt-dlp"
install -m755 "$tmp/node" "$bin/node"
if [[ ! -e /etc/rustycast.toml ]]; then
  device="$(aplay -L | awk '/^hdmi:CARD=/{print $1;exit}')"
  if [[ ! "$device" =~ ^hdmi:CARD=[A-Za-z0-9_-]+,DEV=[0-9]+$ ]]; then device=default; fi
  cp rustycast.toml "$tmp/config"
  printf '\naudio_device = "alsa/%s"\nnode = "%s/node"\n' "$device" "$bin" >> "$tmp/config"
  install -m644 "$tmp/config" /etc/rustycast.toml
fi
install -m644 rustycast.service /etc/systemd/system/rustycast.service
install -m644 avahi-rustycast.service /etc/avahi/services/rustycast.service
install -m644 60-rustycast.rules.udev /etc/udev/rules.d/60-rustycast.rules
udevadm control --reload
[[ -s /var/lib/rustycast-install/default-target ]] || systemctl get-default > /var/lib/rustycast-install/default-target
systemctl daemon-reload
systemctl enable avahi-daemon.service rustycast.service
systemctl set-default multi-user.target
echo "Installation terminée. Redémarre la machine quand tu es prêt. Configuration dans /etc/rustycast.toml."

