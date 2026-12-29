# Publier RustyCast sur GitHub

## Première publication avec les fichiers fournis

Ouvre PowerShell 7 dans le dossier **RustyCast** situé à côté de **Release**. Git et GitHub CLI sont nécessaires. Remplace TON_COMPTE par ton identifiant GitHub.

Si tu pars du ZIP, initialise d’abord Git dans le dossier des sources uniquement. Ignore cette étape si tu utilises le dépôt local déjà initialisé.

```powershell
git init -b main
git add .
git update-index --chmod=+x android/gradlew scripts/package-linux.sh deploy/install.sh deploy/uninstall.sh
git commit -m "RustyCast 0.7.0"
```

Vérifie les empreintes, la branche et l’état du dépôt sans contacter GitHub.

```powershell
.\scripts\github.ps1 -Repo TON_COMPTE/RustyCast -ReleaseDir ..\Release -CheckOnly
```

Relis les fichiers et les notes de version. Choisis une licence avant publication si tu souhaites autoriser la redistribution. Aucune licence n’est imposée ici. Ne publie jamais de clé, de configuration personnelle ou de pilote VB-CABLE.

**La commande suivante rend le dépôt public immédiatement.** Seule la release reste en brouillon. Pour un dépôt vide déjà créé, notamment privé, omets `-CreatePublic`. Si nécessaire, connecte GitHub CLI avec `gh auth login`.

```powershell
.\scripts\github.ps1 -Repo TON_COMPTE/RustyCast -ReleaseDir ..\Release -CreatePublic
```

Contrôle les résultats dans Actions, puis ouvre Releases et vérifie le brouillon avant de le publier. Le script pousse main et le tag de version. Il ne force aucune réécriture de l’historique.

## Reconstruire les fichiers

Pour les versions suivantes, mets à jour les versions du PC, du récepteur et de l’application, augmente versionCode, actualise les fichiers Cargo.lock et RELEASE.md. Utilise le même commit pour tous les binaires. Les commandes suivantes partent de la racine des sources.

### Debian 13 ou Raspberry Pi OS 13 en 64 bits

Prévois Rust stable récent, un compilateur C, Python 3, mpv, FFmpeg, curl et les outils ALSA. Compile nativement sur chaque architecture.

```bash
cargo test --locked --manifest-path common/Cargo.toml
cargo test --locked --manifest-path receiver/Cargo.toml
cargo build --release --locked --manifest-path receiver/Cargo.toml
python3 tests/mobile.py ./receiver/target/release/rustycastd
bash scripts/package-linux.sh "$(dpkg --print-architecture)"
```

Récupère les scripts produits dans `dist`. Le workflow GitHub Actions utilise aussi des [machines Linux x64 et ARM64](https://docs.github.com/en/actions/reference/runners/github-hosted-runners). Télécharge les artefacts du bon commit et extrais les fichiers .sh dans le même dossier dist sur Windows. Vérifie chaque script avec --check sur la cible puis teste HDMI et ALSA avant d’annoncer un matériel compatible.

### Windows et Android

Prévois Rust MSVC x64, les outils de compilation Visual C++, le SDK Windows, .NET Framework 4, JDK 21 et le SDK Android 37. Le script Android utilise le JBR d’Android Studio si JAVA_HOME est absent. Configure ANDROID_HOME.

Pour une signature locale, définis RUSTYCAST_SIGNING_PROPERTIES vers un fichier Java Properties privé hors dépôt, par défaut `~/.rustycast/keystore.properties`. Les champs sont `file` (chemin absolu du magasin avec barres obliques), `password` (même mot de passe pour la clé et le magasin) et `alias` (sinon RUSTYCAST_KEY_ALIAS ou rustycast). Conserve la même clé pour les mises à jour. La CI Android produit une compilation de débogage sans clé de publication.

```powershell
$env:CARGO_TARGET_DIR = "$env:TEMP\rc7"
$env:RUSTYCAST_DIR = "$PWD\dist\local"
cargo test --locked --manifest-path pc/Cargo.toml
cargo build --release --locked --manifest-path pc/Cargo.toml
.\android\publier-apk.ps1
.\scripts\package-windows.ps1 -Client "$env:CARGO_TARGET_DIR\release\rustycast-pc.exe" -ApkDir "$env:RUSTYCAST_DIR\apk"
.\scripts\checksums.ps1
```

Arrête-toi si une étape échoue. Le script de vérification des empreintes attend les trois fichiers principaux et inclut le script arm64 s’il existe. Utilise ensuite github.ps1 sans -ReleaseDir pour prendre les fichiers de dist. Les empreintes détectent les erreurs de copie et ne remplacent pas une signature de l’éditeur.
