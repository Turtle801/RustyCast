#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
arch="${1:?Indique amd64 ou arm64}"
bin="${2:-receiver/target/release/rustycastd}"
out="${3:-dist}"
case "$arch" in amd64) machine=62;; arm64) machine=183;; *) exit 2;; esac
[[ "$(od -An -tu2 -j18 -N2 "$bin" | tr -d ' ')" == "$machine" ]] || { echo "Architecture incorrecte";exit 1; }
mkdir -p "$out"
tmp="$(mktemp -d)"
trap 'rm -rf -- "$tmp"' EXIT
cp deploy/* "$tmp/"
cp "$bin" "$tmp/rustycastd"
printf '%s\n' "$arch" > "$tmp/architecture"
tar -C "$tmp" -czf "$tmp.tgz" .
file="$out/RustyCast-Linux-$arch.sh"
{
  echo '#!/usr/bin/env bash'
  echo 'set -euo pipefail'
  echo 'dir="$(mktemp -d)"'
  echo "trap 'rm -rf -- \"\$dir\"' EXIT"
  echo 'sed "1,/^__RUSTYCAST__$/d" "$0" | base64 -d > "$dir/payload.tgz"'
  echo "echo '$(sha256sum "$tmp.tgz" | cut -d' ' -f1)  payload.tgz' | (cd \"\$dir\" && sha256sum -c -)"
  echo 'tar -xzf "$dir/payload.tgz" -C "$dir"'
  echo 'bash "$dir/install.sh" "$@"'
  echo 'exit 0'
  echo '__RUSTYCAST__'
  base64 "$tmp.tgz"
} > "$file"
rm -f -- "$tmp.tgz"
chmod +x "$file"
echo "$file"

