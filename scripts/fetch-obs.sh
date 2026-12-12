#!/usr/bin/env bash
# Download the OBS runtime RustLabs builds against.
#
# Windows: the headless runtime from libobs-builds, optionally merged with
#   obs-browser and CEF from the official OBS zip.
# Linux: the official OBS Studio Ubuntu 24.04 package, extracted into obs-dist.
set -euo pipefail

VERSION="32.1.0"
WITH_BROWSER=0
FORCE=0
TARGET_OS=""

usage() {
  cat <<'EOF'
Usage: scripts/fetch-obs.sh [--with-browser] [--force] [--linux|--windows] [version]

Windows downloads obs-build-<version> from libobs-rs/libobs-builds into
obs-dist/<version>. --with-browser also merges obs-browser and CEF from the
official OBS Studio zip, because the headless archive does not include them.

Linux downloads the official OBS Studio Ubuntu 24.04 package for the same
version and extracts it into obs-dist/<version>. The Linux package already
contains obs-browser and CEF, so --with-browser is a no-op there.
EOF
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --with-browser) WITH_BROWSER=1 ;;
    --force) FORCE=1 ;;
    --linux) TARGET_OS="linux" ;;
    --windows) TARGET_OS="windows" ;;
    -h|--help) usage; exit 0 ;;
    *) VERSION="$1" ;;
  esac
  shift
done

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
DEST="$ROOT/obs-dist/$VERSION"
CACHE="$ROOT/obs-dist/cache"
mkdir -p "$CACHE"

if [[ -z "$TARGET_OS" ]]; then
  if [[ "$(uname -s)" == "Linux" ]]; then
    TARGET_OS="linux"
  else
    TARGET_OS="windows"
  fi
fi

hash_file() {
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$1" | awk '{print $1}'
  elif command -v shasum >/dev/null 2>&1; then
    shasum -a 256 "$1" | awk '{print $1}'
  else
    python3 -c "import hashlib,sys; print(hashlib.sha256(open(sys.argv[1],'rb').read()).hexdigest())" "$1"
  fi
}

verify_sha() {
  local file="$1"
  local expected="$2"
  local actual
  actual="$(hash_file "$file")"
  actual="${actual,,}"
  expected="${expected,,}"
  if [[ "$actual" != "$expected" ]]; then
    echo "Checksum mismatch for $file" >&2
    echo "  expected $expected" >&2
    echo "  actual   $actual" >&2
    exit 1
  fi
}

download() {
  local url="$1"
  local dest="$2"
  echo "Downloading $url"
  curl -L --fail --retry 3 --retry-delay 2 -o "$dest" "$url"
}

fetch_linux() {
  if [[ "$VERSION" != "32.1.0" ]]; then
    echo "No Linux package URL is pinned for OBS $VERSION. Add one to scripts/fetch-obs.sh." >&2
    exit 1
  fi

  local expected_sha="89fa7657c56ffcc302ba75956eef1e7efaedd0e66ae2e2bd79170604d6c68800"
  local deb="$CACHE/OBS-Studio-${VERSION}-Ubuntu-24.04-x86_64.deb"
  local url="https://github.com/obsproject/obs-studio/releases/download/${VERSION}/OBS-Studio-${VERSION}-Ubuntu-24.04-x86_64.deb"
  local marker="$DEST/share/obs/libobs"

  if [[ -d "$marker" && "$FORCE" != 1 ]]; then
    echo "OBS $VERSION is already present at $DEST"
    trim_linux_libs
    patch_rpaths
    return
  fi

  download "$url" "$deb"
  verify_sha "$deb" "$expected_sha"

  local stage="$CACHE/obs-linux-${VERSION}"
  rm -rf "$stage"
  mkdir -p "$stage"
  extract_deb "$deb" "$stage"

  rm -rf "$DEST"
  mkdir -p "$DEST"
  cp -a "$stage/usr/local/." "$DEST/"

  # Point pkg-config at the fetched tree. The Rust build normally uses
  # LIBOBS_PATH, but this keeps the documented pkg-config fallback usable.
  local pc="$DEST/lib/x86_64-linux-gnu/pkgconfig/libobs.pc"
  if [[ -f "$pc" ]]; then
    sed -i "s|^prefix=.*|prefix=$DEST|" "$pc"
  fi

  printf '%s\n' "$VERSION" > "$DEST/.version"
  trim_linux_libs
  patch_rpaths
  echo "Extracted OBS $VERSION to $DEST"
  echo "The Linux package already includes obs-browser and CEF."
}

# libobs loads libobs-opengl.so and libobs-scripting.so with dlopen(). glibc
# caches LD_LIBRARY_PATH at process start, so changing it at runtime is too late.
# Giving libobs an $ORIGIN rpath makes those lookups independent of the launcher.
patch_rpaths() {
  if ! command -v patchelf >/dev/null 2>&1; then
    echo "patchelf is missing; libobs may not find libobs-opengl.so at runtime." >&2
    return 0
  fi
  local libs="$DEST/lib/x86_64-linux-gnu"
  for name in libobs.so.30 libobs-opengl.so.30 libobs-scripting.so.30 libobs-frontend-api.so.30; do
    if [[ -f "$libs/$name" ]]; then
      patchelf --set-rpath '$ORIGIN' "$libs/$name"
    fi
  done
  if [[ -f "$DEST/bin/obs-ffmpeg-mux" ]]; then
    patchelf --set-rpath '$ORIGIN/..' "$DEST/bin/obs-ffmpeg-mux"
  fi

  # Plugins are flat files, but some of them import libobs-frontend-api or
  # libobs-scripting. Keep those in a deps subdirectory so the OBS module
  # loader does not try to load them as plugins, and point every plugin's
  # RUNPATH there.
  local plugins="$libs/obs-plugins"
  if [[ -d "$plugins" ]]; then
    mkdir -p "$plugins/deps"
    for name in libobs.so.30 libobs-scripting.so.30 libobs-frontend-api.so.30; do
      if [[ -f "$libs/$name" ]]; then
        cp -a "$libs/$name" "$plugins/deps/$name"
      fi
    done
    while IFS= read -r plugin; do
      local rpath
      rpath="$(patchelf --print-rpath "$plugin")"
      case "$rpath" in
        *'$ORIGIN/deps'*) ;;
        *) patchelf --set-rpath "\$ORIGIN/deps${rpath:+:$rpath}" "$plugin" ;;
      esac
    done < <(find "$plugins" -maxdepth 1 -type f -name '*.so' -print)
  fi
}

# linuxdeploy scans every ELF file in the AppDir. Keep a flat library directory
# without the plugin tree so the AppImage build only sees libobs itself.
trim_linux_libs() {
  local libs="$DEST/lib/x86_64-linux-gnu"
  local slim="$DEST/lib/x86_64-linux-gnu-libs"
  [[ -d "$libs" ]] || return 0
  rm -rf "$slim"
  mkdir -p "$slim"
  find "$libs" -maxdepth 1 -name '*.so*' -exec cp -a {} "$slim"/ \;
}

extract_deb() {
  local deb="$1"
  local stage="$2"
  if command -v dpkg-deb >/dev/null 2>&1; then
    dpkg-deb -x "$deb" "$stage"
    return
  fi

  python3 - "$deb" "$stage" <<'PY'
import io
import sys
import tarfile

deb, stage = sys.argv[1], sys.argv[2]
data = open(deb, "rb").read()
if data[:8] != b"!<arch>\n":
    raise SystemExit("not a Debian package")

offset = 8
while offset < len(data):
    header = data[offset:offset + 60]
    offset += 60
    name = header[:16].decode("ascii").strip().rstrip("/")
    size = int(header[48:58].decode("ascii").strip())
    body = data[offset:offset + size]
    offset += size + (size % 2)
    if name.startswith("data.tar"):
        with tarfile.open(fileobj=io.BytesIO(body), mode="r:*") as archive:
            archive.extractall(stage)
        break
else:
    raise SystemExit("the package has no data archive")
PY
}

fetch_windows() {
  if [[ "$VERSION" == "32.1.0" ]]; then
    EXPECTED_BUILD_SHA="ddf0f46f5a62d42f23703859d6237789eb2b7e2131a019f408fb45d983eb4b75"
    EXPECTED_OFFICIAL_SHA="7c742f250dc1355ca4a7ccfbcd07a1b63f53ea46f4e052bce2426d8d324ee90d"
  else
    EXPECTED_BUILD_SHA=""
    EXPECTED_OFFICIAL_SHA=""
  fi

  find_7z() {
    if command -v 7z >/dev/null 2>&1; then
      command -v 7z
      return
    fi
    local candidate
    for candidate in \
      "/c/Program Files/7-Zip/7z.exe" \
      "/mnt/c/Program Files/7-Zip/7z.exe" \
      "/c/Program Files/7-Zip/7z"
    do
      if [[ -x "$candidate" ]]; then
        echo "$candidate"
        return
      fi
    done
    echo "7z was not found. Install 7-Zip and retry." >&2
    exit 1
  }

  local SEVEN
  SEVEN="$(find_7z)"

  local BUILD_URL="https://github.com/libobs-rs/libobs-builds/releases/download/obs-build-${VERSION}/obs-build.7z"
  local SHA_URL="https://github.com/libobs-rs/libobs-builds/releases/download/obs-build-${VERSION}/obs-build.sha256"
  local ARCHIVE="$CACHE/obs-build-${VERSION}.7z"
  local SHA_FILE="$CACHE/obs-build-${VERSION}.sha256"

  if [[ ! -f "$DEST/obs.dll" || "$FORCE" == 1 ]]; then
    download "$BUILD_URL" "$ARCHIVE"
    download "$SHA_URL" "$SHA_FILE"
    local published
    published="$(tr -d '[:space:]' < "$SHA_FILE" | head -c 64)"
    verify_sha "$ARCHIVE" "$published"
    if [[ -n "$EXPECTED_BUILD_SHA" ]]; then
      verify_sha "$ARCHIVE" "$EXPECTED_BUILD_SHA"
    fi
    rm -rf "$DEST"
    mkdir -p "$DEST"
    "$SEVEN" x -y "-o$DEST" "$ARCHIVE" >/dev/null
    printf '%s\n' "$VERSION" > "$DEST/.version"
    echo "Extracted headless OBS $VERSION to $DEST"
  else
    echo "Headless OBS $VERSION already present at $DEST"
  fi

  if [[ "$WITH_BROWSER" == 1 && ( ! -f "$DEST/obs-plugins/64bit/obs-browser.dll" || "$FORCE" == 1 ) ]]; then
    if [[ -z "$EXPECTED_OFFICIAL_SHA" ]]; then
      echo "No pinned checksum for the official OBS $VERSION zip. Add one before merging the browser plugin." >&2
      exit 1
    fi
    local OFFICIAL="$CACHE/OBS-Studio-${VERSION}-Windows-x64.zip"
    local OFFICIAL_URL="https://github.com/obsproject/obs-studio/releases/download/${VERSION}/OBS-Studio-${VERSION}-Windows-x64.zip"
    if [[ ! -f "$OFFICIAL" || "$FORCE" == 1 ]]; then
      download "$OFFICIAL_URL" "$OFFICIAL"
    fi
    verify_sha "$OFFICIAL" "$EXPECTED_OFFICIAL_SHA"
    local STAGE="$CACHE/official-${VERSION}"
    rm -rf "$STAGE"
    mkdir -p "$STAGE"
    "$SEVEN" x -y "-o$STAGE" "$OFFICIAL" \
      "obs-plugins/64bit/obs-browser.dll" \
      "obs-plugins/64bit/obs-browser-page.exe" \
      "obs-plugins/64bit/libcef.dll" \
      "obs-plugins/64bit/chrome_elf.dll" \
      "obs-plugins/64bit/chrome_100_percent.pak" \
      "obs-plugins/64bit/chrome_200_percent.pak" \
      "obs-plugins/64bit/resources.pak" \
      "obs-plugins/64bit/v8_context_snapshot.bin" \
      "obs-plugins/64bit/locales" \
      "data/obs-plugins/obs-browser" >/dev/null
    mkdir -p "$DEST/obs-plugins/64bit" "$DEST/data/obs-plugins"
    cp -f "$STAGE/obs-plugins/64bit/obs-browser.dll" \
          "$STAGE/obs-plugins/64bit/obs-browser-page.exe" \
          "$STAGE/obs-plugins/64bit/libcef.dll" \
          "$STAGE/obs-plugins/64bit/chrome_elf.dll" \
          "$STAGE/obs-plugins/64bit/chrome_100_percent.pak" \
          "$STAGE/obs-plugins/64bit/chrome_200_percent.pak" \
          "$STAGE/obs-plugins/64bit/resources.pak" \
          "$STAGE/obs-plugins/64bit/v8_context_snapshot.bin" \
          "$DEST/obs-plugins/64bit/"
    rm -rf "$DEST/obs-plugins/64bit/locales"
    cp -a "$STAGE/obs-plugins/64bit/locales" "$DEST/obs-plugins/64bit/locales"
    rm -rf "$DEST/data/obs-plugins/obs-browser"
    cp -a "$STAGE/data/obs-plugins/obs-browser" "$DEST/data/obs-plugins/obs-browser"
    "$SEVEN" x -y "-o$STAGE" "$OFFICIAL" \
      "bin/64bit/obs-frontend-api.dll" \
      "bin/64bit/Qt6Core.dll" \
      "bin/64bit/Qt6Gui.dll" \
      "bin/64bit/Qt6Widgets.dll" \
      "bin/64bit/Qt6Network.dll" \
      "bin/64bit/Qt6Svg.dll" \
      "bin/64bit/Qt6Xml.dll" \
      "bin/64bit/platforms" \
      "bin/64bit/imageformats" \
      "bin/64bit/iconengines" >/dev/null
    cp -f "$STAGE/bin/64bit/obs-frontend-api.dll" "$STAGE"/bin/64bit/Qt6*.dll "$DEST/"
    mkdir -p "$DEST/platforms" "$DEST/imageformats" "$DEST/iconengines"
    cp -f "$STAGE/bin/64bit/platforms/"* "$DEST/platforms/"
    cp -f "$STAGE/bin/64bit/imageformats/"* "$DEST/imageformats/"
    cp -f "$STAGE/bin/64bit/iconengines/"* "$DEST/iconengines/"
    # obs-browser imports libcef by name. The Windows loader looks next to the
    # executable, which is where the headless runtime keeps obs.dll.
    for name in libcef.dll chrome_elf.dll icudtl.dat resources.pak \
      chrome_100_percent.pak chrome_200_percent.pak v8_context_snapshot.bin; do
      if [[ ! -e "$DEST/$name" ]]; then
        ln "$DEST/obs-plugins/64bit/$name" "$DEST/$name" 2>/dev/null || cp -f "$DEST/obs-plugins/64bit/$name" "$DEST/$name"
      fi
    done
    if [[ ! -e "$DEST/locales" ]]; then
      if command -v powershell.exe >/dev/null 2>&1; then
        MSYS_NO_PATHCONV=1 powershell.exe -NoProfile -Command "New-Item -ItemType Junction -Path '$DEST/locales' -Target '$DEST/obs-plugins/64bit/locales' | Out-Null"
      else
        cp -a "$DEST/obs-plugins/64bit/locales" "$DEST/locales"
      fi
    fi
    echo "Merged obs-browser, CEF, and the Qt libraries it imports into $DEST"
  elif [[ "$WITH_BROWSER" == 1 ]]; then
    echo "obs-browser is already merged into $DEST"
  fi
}

if [[ "$TARGET_OS" == "linux" ]]; then
  fetch_linux
else
  fetch_windows
fi
