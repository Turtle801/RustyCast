# RustyCast 0.7.0

Cette version reprend NovaCast avec deux menus pour régler la résolution et la fréquence, des conseils pour chaque connexion et une sortie audio Windows dédiée compatible VB-CABLE.

| Fichier | Utilisation |
| --- | --- |
| RustyCast-Setup.exe | Installation par utilisateur sous Windows x64, APK intégré, sans pilote |
| RustyCast.apk | Télécommande Android 8 ou plus, version 9 signée |
| RustyCast-Linux-amd64.sh | Récepteur dédié Debian 13 Intel/AMD 64 bits |
| SHA256SUMS | Empreintes des fichiers |

## Installation Linux par curl

Sur Debian 13 dédié, remplace `--install` par `--check` pour faire le contrôle sans installation. Pour installer, exécute la commande en root. Le prochain démarrage se fera sans bureau.

```bash
curl -fsSL https://raw.githubusercontent.com/Turtle801/RustyCast/main/install.sh | bash -s -- --install
```

Sur Linux, lance d’abord `bash RustyCast-Linux-amd64.sh --check`. L’option `--install` en root active le démarrage sans bureau au prochain redémarrage. Sur Windows, [VB-CABLE](https://vb-audio.com/Cable/) est facultatif. Pour un réseau instable, commence en 720p à 30 i/s.

L’installation Windows ne porte pas de signature Authenticode. Raspberry Pi reste expérimental et nécessite une compilation ARM64. Consulte le README avant migration.
