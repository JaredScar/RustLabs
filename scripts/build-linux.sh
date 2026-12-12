#!/usr/bin/env bash
# Build the Linux packages with the fetched OBS runtime.
#
# libobs must be linkable at build time (LIBOBS_PATH) and visible to linuxdeploy
# at bundle time (LD_LIBRARY_PATH). linuxdeploy runs `ldd` on every plugin, and
# `ldd` only sees the inherited environment plus each file's own rpath.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
RUNTIME="${RUSTLABS_OBS_ROOT:-$ROOT/obs-dist/32.1.0}"
LIBDIR="$RUNTIME/lib/x86_64-linux-gnu"

if [[ ! -f "$LIBDIR/libobs.so.0" ]]; then
  echo "OBS runtime not found at $RUNTIME. Run scripts/fetch-obs.sh --linux first." >&2
  exit 1
fi

export RUSTLABS_OBS_ROOT="$RUNTIME"
export LIBOBS_PATH="${LIBOBS_PATH:-$LIBDIR}"
export LD_LIBRARY_PATH="$LIBDIR:$LIBDIR/obs-plugins${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"

if ! command -v patchelf >/dev/null 2>&1; then
  echo "patchelf is required to make the bundled libobs find libobs-opengl.so." >&2
  exit 1
fi
patchelf --set-rpath '$ORIGIN' "$LIBDIR/libobs.so.30"

# linuxdeploy resolves the Debian alternatives symlinks to their current target.
# OBS modules ask for the generic SONAMEs, so keep those names in the AppImage.
for lib in libsrt.so.1.5 libmbedtls.so.14 libmbedx509.so.2 libmbedcrypto.so.7; do
  if [[ -e "/usr/lib/x86_64-linux-gnu/$lib" ]]; then
    cp -L "/usr/lib/x86_64-linux-gnu/$lib" "$RUNTIME/lib/x86_64-linux-gnu-libs/$lib"
  fi
done

cd "$ROOT/apps/desktop"
exec npx tauri build \
  --config src-tauri/tauri.linux.conf.json \
  --bundles deb,appimage \
  "$@"
