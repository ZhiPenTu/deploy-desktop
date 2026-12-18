#!/usr/bin/env bash
set -euo pipefail

# Build a self-contained portable Linux AppImage and .deb (compatible with
# older glibc / WebKitGTK distros such as NFSDesktop 5.0 / Debian 11).
#
# Expected environment: Linux (e.g. Ubuntu 22.04 CI runner or Docker container)
# where the Tauri binary has already been compiled with WebKitGTK 4.1.

REPO_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
BINARY_PATH="${BINARY_PATH:-$REPO_ROOT/src-tauri/target/release/deploy-desktop}"
OUTPUT_DIR="${OUTPUT_DIR:-$REPO_ROOT/src-tauri/target/release/bundle/portable}"
ICON_PATH="${ICON_PATH:-$REPO_ROOT/src-tauri/icons/128x128.png}"
QUICK_SHARUN_URL="${QUICK_SHARUN_URL:-https://raw.githubusercontent.com/pkgforge-dev/Anylinux-AppImages/main/useful-tools/quick-sharun.sh}"
QUICK_SHARUN_SHA256="${QUICK_SHARUN_SHA256:-}"

if [ "$(uname -s)" != "Linux" ]; then
  echo "Error: build-linux-portable.sh must run on Linux." >&2
  exit 1
fi

if [ ! -x "$BINARY_PATH" ]; then
  echo "Error: compiled binary not found or not executable: $BINARY_PATH" >&2
  echo "Build it first with: npx tauri build --bundles none (or cargo build --release)" >&2
  exit 1
fi

if [ ! -f "$ICON_PATH" ]; then
  echo "Error: icon file not found: $ICON_PATH" >&2
  exit 1
fi

VERSION="${VERSION:-$(node -e "const fs=require('fs'); console.log(JSON.parse(fs.readFileSync(process.argv[1],'utf8')).version);" "$REPO_ROOT/src-tauri/tauri.conf.json")}"
UNAME_ARCH="$(uname -m)"
case "$UNAME_ARCH" in
  x86_64)  DEB_ARCH="amd64" ;;
  aarch64) DEB_ARCH="arm64" ;;
  *)       DEB_ARCH="$UNAME_ARCH" ;;
esac

WORK_DIR="$(mktemp -d "${TMPDIR:-/tmp}/deploy-desktop-portable.XXXXXX")"
trap 'rm -rf "$WORK_DIR"' EXIT
QUICK_SHARUN_CACHE="${QUICK_SHARUN_CACHE:-$WORK_DIR/quick-sharun.sh}"

APPDIR="$WORK_DIR/AppDir"
DESKTOP_FILE="$WORK_DIR/deploy-desktop.desktop"
APPIMAGE_STAGE="$WORK_DIR/appimage-out"
DEB_STAGE="$WORK_DIR/deb-pkg"

mkdir -p "$OUTPUT_DIR" "$APPIMAGE_STAGE"

cat > "$DESKTOP_FILE" <<'EOF'
[Desktop Entry]
Type=Application
Name=部署舱
Name[en]=DeployCabin
Comment=跨平台离线部署与镜像清单管理工具
Exec=deploy-desktop
Icon=deploy-desktop
Categories=Development;System;
Terminal=false
StartupWMClass=deploy-desktop
EOF

if [ ! -f "$QUICK_SHARUN_CACHE" ]; then
  echo "Downloading quick-sharun.sh..."
  curl -fsSL "$QUICK_SHARUN_URL" -o "$QUICK_SHARUN_CACHE"
  chmod +x "$QUICK_SHARUN_CACHE"
fi
if [ -n "$QUICK_SHARUN_SHA256" ]; then
  echo "$QUICK_SHARUN_SHA256  $QUICK_SHARUN_CACHE" | sha256sum -c -
fi

echo "Bundling self-contained runtime with sharun (version=$VERSION arch=$DEB_ARCH)..."
env \
  APPDIR="$APPDIR" \
  DESKTOP="$DESKTOP_FILE" \
  ICON="$ICON_PATH" \
  MAIN_BIN="deploy-desktop" \
  DEPLOY_GTK=1 \
  DEPLOY_OPENGL=1 \
  I_WANT_FAT_APPIMAGE=1 \
  STRACE_MODE=0 \
  OUTPUT_APPIMAGE=0 \
  sh "$QUICK_SHARUN_CACHE" "$BINARY_PATH"

# Avoid blank-window / EGL crashes on older kernels and domestic GPUs
# (e.g. NFSDesktop 5.0 kernel 5.4 with Zhaoxin/JM/etc. GPUs).
if ! grep -q '^WEBKIT_DISABLE_DMABUF_RENDERER=' "$APPDIR/.env" 2>/dev/null; then
  printf '\nWEBKIT_DISABLE_DMABUF_RENDERER=1\n' >> "$APPDIR/.env"
fi
if ! grep -q '^LIBGL_ALWAYS_SOFTWARE=' "$APPDIR/.env" 2>/dev/null; then
  printf 'LIBGL_ALWAYS_SOFTWARE=1\n' >> "$APPDIR/.env"
fi
# Prevent host-only GTK3 modules (e.g. xapp-gtk3-module on NFSDesktop) from
# interfering with the bundled GTK3 runtime.
if ! grep -q '^GTK3_MODULES=' "$APPDIR/.env" 2>/dev/null; then
  printf 'GTK3_MODULES=\n' >> "$APPDIR/.env"
fi

# Verify GTK3 input method modules were bundled (required for fcitx/ibus typing)
if [ -d "$APPDIR/lib/gtk-3.0/3.0.0/immodules" ]; then
  echo "Bundled GTK3 immodules:"
  ls "$APPDIR/lib/gtk-3.0/3.0.0/immodules"
fi

# 1. Build self-contained .deb package installed under /opt/deploycabin
echo "Building self-contained .deb package..."
mkdir -p \
  "$DEB_STAGE/DEBIAN" \
  "$DEB_STAGE/opt/deploycabin" \
  "$DEB_STAGE/usr/bin" \
  "$DEB_STAGE/usr/share/applications" \
  "$DEB_STAGE/usr/share/icons/hicolor/128x128/apps"

cp -a "$APPDIR/." "$DEB_STAGE/opt/deploycabin/"

cat > "$DEB_STAGE/usr/bin/deploy-desktop" <<'EOF'
#!/bin/sh
exec /opt/deploycabin/AppRun "$@"
EOF
chmod 0755 "$DEB_STAGE/usr/bin/deploy-desktop"

sed 's|^Exec=.*|Exec=/usr/bin/deploy-desktop|' "$DESKTOP_FILE" \
  > "$DEB_STAGE/usr/share/applications/deploy-desktop.desktop"
cp "$ICON_PATH" "$DEB_STAGE/usr/share/icons/hicolor/128x128/apps/deploy-desktop.png"

INSTALLED_KB="$(du -sk "$DEB_STAGE/opt" "$DEB_STAGE/usr" | awk '{s+=$1} END {print s}')"

cat > "$DEB_STAGE/DEBIAN/control" <<EOF
Package: deploy-desktop
Version: ${VERSION}
Section: devel
Priority: optional
Architecture: ${DEB_ARCH}
Installed-Size: ${INSTALLED_KB}
Depends: libc6
Maintainer: deploy-desktop contributors
Description: DeployCabin portable offline deployment console
 Self-contained Linux build bundling glibc and WebKitGTK 4.1 runtime
 for compatibility with NFSDesktop 5.0, Debian 11, and other Linux distros.
EOF

DEB_OUT="$OUTPUT_DIR/DeployCabin_${VERSION}_${DEB_ARCH}_portable.deb"
# Use xz compression for compatibility with Debian 11 / NFSDesktop 5.0 dpkg
# (Ubuntu 22.04 dpkg-deb defaults to zstd which Debian 11 dpkg rejects).
dpkg-deb -Zxz --root-owner-group --build "$DEB_STAGE" "$DEB_OUT"

# 2. Build portable single-file AppImage from the same AppDir
echo "Building portable AppImage..."
env \
  APPDIR="$APPDIR" \
  DESKTOP="$DESKTOP_FILE" \
  ICON="$ICON_PATH" \
  MAIN_BIN="deploy-desktop" \
  OUTPATH="$APPIMAGE_STAGE" \
  sh "$QUICK_SHARUN_CACHE" --make-appimage

GENERATED_APPIMAGE="$(find "$APPIMAGE_STAGE" -maxdepth 1 -type f -name '*.AppImage' | head -n 1)"
if [ -z "$GENERATED_APPIMAGE" ]; then
  echo "Error: quick-sharun did not produce an AppImage in $APPIMAGE_STAGE" >&2
  exit 1
fi

APPIMAGE_OUT="$OUTPUT_DIR/DeployCabin_${VERSION}_${DEB_ARCH}_portable.AppImage"
mv -f "$GENERATED_APPIMAGE" "$APPIMAGE_OUT"
chmod 0755 "$APPIMAGE_OUT"

echo "Portable Linux packages built successfully:"
ls -lh "$DEB_OUT" "$APPIMAGE_OUT"
