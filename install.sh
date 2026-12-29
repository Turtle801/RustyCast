#!/usr/bin/env bash
# Ne lancer le téléchargement qu’une fois le script entièrement reçu.
rustycast_install() (
    set -euo pipefail
    case "${1:---check}" in
        --check|--install) mode=${1:---check} ;;
        *) echo "Options disponibles : --check ou --install" >&2; exit 2 ;;
    esac
    if [[ "$mode" == --install && "$EUID" != 0 ]]; then
        echo "Relance cette commande dans un terminal root sur le récepteur dédié." >&2
        exit 1
    fi
    case "$(uname -sm)" in
        'Linux x86_64') arch=amd64 ;;
        'Linux aarch64') arch=arm64 ;;
        *) echo "Un récepteur Linux AMD64 ou ARM64 est nécessaire." >&2; exit 1 ;;
    esac
    file="RustyCast-Linux-$arch.sh"
    base=https://github.com/Turtle801/RustyCast/releases/latest/download
    tmp=$(mktemp -d)
    trap 'rm -rf -- "$tmp"' EXIT
    cd "$tmp"
    download() {
        curl -fsSL --retry 3 --connect-timeout 15 --proto '=https' --proto-redir '=https' "$base/$1" -o "$1"
    }
    download SHA256SUMS
    hash=$(awk -v f="$file" '$2 == f {print $1}' SHA256SUMS)
    if [[ ! "$hash" =~ ^[0-9a-f]{64}$ ]]; then
        echo "Version $arch indisponible ou empreinte invalide dans la dernière release." >&2
        exit 1
    fi
    download "$file"
    printf '%s  %s\n' "$hash" "$file" | sha256sum --check -
    bash "$file" "$mode" </dev/null
)
rustycast_install "$@"
