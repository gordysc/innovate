#!/usr/bin/env bash
set -euo pipefail

# Captures screenshots for the documentation site from Innovate's demo scenes.
# Usage:
#   ./docs/scripts/screenshots.sh [path/to/innovate]
# When no binary is passed, runs `cargo run -p innovate --`.

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
OUT_DIR="$ROOT_DIR/docs/public/screenshots"
SIZE="1280x800"
SCALE="2"
QUALITY="84"

if [[ $# -gt 0 ]]; then
  BIN=("$1")
else
  BIN=(cargo run -p innovate --)
fi

SCENES=(
  overview
  palette-search
  projects
  resources-inspector
  resources-graph
  console
  logs-inspector
  trace-waterfall
  metrics-counter
  container-details
  container-stats
  container-terminal
  compose
  image-layers
  volume-details
  network-details
  settings
)

THEMES=(dark light)

if command -v cwebp >/dev/null 2>&1; then
  ENCODER="cwebp"
elif command -v magick >/dev/null 2>&1; then
  ENCODER="magick"
elif command -v ffmpeg >/dev/null 2>&1; then
  ENCODER="ffmpeg"
else
  echo "error: install cwebp, ImageMagick (magick), or ffmpeg to encode WebP screenshots" >&2
  exit 1
fi

mkdir -p "$OUT_DIR"
TMP_DIR="$(mktemp -d)"
trap 'rm -rf "$TMP_DIR"' EXIT

encode_webp() {
  local src="$1"
  local dst="$2"
  case "$ENCODER" in
    cwebp)
      cwebp -quiet -q "$QUALITY" -m 6 "$src" -o "$dst"
      ;;
    magick)
      magick "$src" -quality "$QUALITY" -define webp:method=6 "$dst"
      ;;
    ffmpeg)
      ffmpeg -loglevel error -y -i "$src" -c:v libwebp -quality "$QUALITY" -compression_level 6 "$dst"
      ;;
  esac
}

echo "Capturing ${#SCENES[@]} scenes x ${#THEMES[@]} themes (${SIZE} @${SCALE}x) using ${ENCODER}..."

for scene in "${SCENES[@]}"; do
  for theme in "${THEMES[@]}"; do
    png="$TMP_DIR/${scene}-${theme}.png"
    webp="$OUT_DIR/${scene}-${theme}.webp"
    "${BIN[@]}" --snap "$png" --scene "$scene" --theme "$theme" --size "$SIZE" --scale "$SCALE" --settle
    encode_webp "$png" "$webp"
    rm -f "$png"
  done
done

total_bytes=0
for f in "$OUT_DIR"/*.webp; do
  size=$(wc -c < "$f")
  total_bytes=$((total_bytes + size))
done
total_kb=$(( (total_bytes + 512) / 1024 ))
printf "Wrote %d files to %s (%d KB total)\n" $((${#SCENES[@]} * ${#THEMES[@]})) "$OUT_DIR" "$total_kb"
