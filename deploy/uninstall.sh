#!/usr/bin/env bash
set -euo pipefail
[[ "$EUID" == 0 ]] || { echo "Exécute ce script en root."; exit 1; }
if systemctl is-active --quiet rustycast.service; then
    echo "Vérifie la lecture puis arrête volontairement le service avant de retirer RustyCast."; exit 1
fi
[[ -s /var/lib/rustycast-install/default-target ]] || { echo "Aucune installation reconnue."; exit 1; }
systemctl disable rustycast.service
systemctl set-default "$(cat /var/lib/rustycast-install/default-target)"
rm -f -- /etc/systemd/system/rustycast.service /etc/avahi/services/rustycast.service /etc/udev/rules.d/60-rustycast.rules
rm -f -- /usr/local/lib/rustycast/{rustycastd,yt-dlp,node} /var/lib/rustycast-install/default-target
systemctl daemon-reload
udevadm control --reload
echo "Configuration, compte système, paquets et appareils associés conservés. Redémarre quand tu es prêt."

