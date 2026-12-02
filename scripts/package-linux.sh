#!/usr/bin/env bash
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
VERSION="${1:-$(grep -m1 '^version' "$REPO_ROOT/Cargo.toml" | sed -E 's/.*"([^"]+)".*/\1/')}"
DIST_DIR="${DIST_DIR:-$REPO_ROOT/dist}"
TARGET_DIR="${TARGET_DIR:-$REPO_ROOT/target/release}"

BIN_LINUX="$TARGET_DIR/clipsync"
BIN_RELAY="$TARGET_DIR/clipsync-relay"
PKG_DIR="$REPO_ROOT/crates/clipsync-linux"

if [[ ! -x "$BIN_LINUX" ]]; then
  echo "Error: missing release binary at $BIN_LINUX" >&2
  exit 1
fi

rm -rf "$DIST_DIR"
mkdir -p "$DIST_DIR"

echo "==> Packaging portable Linux tarball (all distros, Wayland + X11)..."
STAGE_TAR="$DIST_DIR/clipsync-v${VERSION}-linux-x86_64"
mkdir -p "$STAGE_TAR/icons"
cp "$BIN_LINUX" "$STAGE_TAR/clipsync"
chmod +x "$STAGE_TAR/clipsync"
cp "$REPO_ROOT/scripts/install-linux.sh" "$STAGE_TAR/install.sh"
chmod +x "$STAGE_TAR/install.sh"
cp "$PKG_DIR/assets/clipsync.desktop" "$STAGE_TAR/clipsync.desktop"
cp "$PKG_DIR/systemd/clipsync.service" "$STAGE_TAR/clipsync.service"
cp "$PKG_DIR/packaging/clipsync.svg" "$STAGE_TAR/clipsync.svg"
cp -r "$PKG_DIR/packaging/icons/"* "$STAGE_TAR/icons/"
cp "$REPO_ROOT/README.md" "$STAGE_TAR/README.md"
tar -C "$DIST_DIR" -czf "$DIST_DIR/ClipSync-v${VERSION}-linux-x86_64.tar.gz" "clipsync-v${VERSION}-linux-x86_64"
rm -rf "$STAGE_TAR"

if [[ -x "$BIN_RELAY" ]]; then
  echo "==> Packaging relay binary tarball..."
  STAGE_RELAY="$DIST_DIR/clipsync-relay-v${VERSION}-linux-x86_64"
  mkdir -p "$STAGE_RELAY"
  cp "$BIN_RELAY" "$STAGE_RELAY/clipsync-relay"
  chmod +x "$STAGE_RELAY/clipsync-relay"
  cp "$REPO_ROOT/README.md" "$STAGE_RELAY/README.md"
  tar -C "$DIST_DIR" -czf "$DIST_DIR/clipsync-relay-v${VERSION}-linux-x86_64.tar.gz" "clipsync-relay-v${VERSION}-linux-x86_64"
  rm -rf "$STAGE_RELAY"
fi

if command -v dpkg-deb >/dev/null 2>&1; then
  echo "==> Packaging Debian/Ubuntu .deb..."
  DEB_ROOT="$DIST_DIR/deb_root"
  mkdir -p \
    "$DEB_ROOT/DEBIAN" \
    "$DEB_ROOT/usr/bin" \
    "$DEB_ROOT/usr/share/applications" \
    "$DEB_ROOT/usr/lib/systemd/user"
  cp "$BIN_LINUX" "$DEB_ROOT/usr/bin/clipsync"
  chmod 0755 "$DEB_ROOT/usr/bin/clipsync"
  sed 's|^Exec=clipsync|Exec=/usr/bin/clipsync|' "$PKG_DIR/assets/clipsync.desktop" \
    > "$DEB_ROOT/usr/share/applications/clipsync.desktop"
  sed 's|%h/.cargo/bin/clipsync|/usr/bin/clipsync|' "$PKG_DIR/systemd/clipsync.service" \
    > "$DEB_ROOT/usr/lib/systemd/user/clipsync.service"
  for s in 48 128 256 512; do
    mkdir -p "$DEB_ROOT/usr/share/icons/hicolor/${s}x${s}/apps"
    cp "$PKG_DIR/packaging/icons/${s}x${s}/apps/clipsync.png" \
      "$DEB_ROOT/usr/share/icons/hicolor/${s}x${s}/apps/clipsync.png"
  done
  cat > "$DEB_ROOT/DEBIAN/control" <<EOF
Package: clipsync
Version: ${VERSION}
Section: utils
Priority: optional
Architecture: amd64
Maintainer: Mohammed-Awad-ENG <clipsync@users.noreply.github.com>
Depends: libgtk-4-1, libc6 (>= 2.35)
Recommends: xdg-desktop-portal
Description: Fast end-to-end encrypted clipboard sync for Wayland and X11
 ClipSync synchronizes text and images between Linux (Wayland data-control
 and X11) and Android with LAN direct WS-TLS and zero-knowledge relay fallback.
EOF
  cat > "$DEB_ROOT/DEBIAN/postinst" <<'EOF'
#!/bin/sh
set -e
command -v gtk-update-icon-cache >/dev/null 2>&1 && gtk-update-icon-cache -f -t /usr/share/icons/hicolor >/dev/null 2>&1 || true
command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database /usr/share/applications >/dev/null 2>&1 || true
EOF
  chmod 0755 "$DEB_ROOT/DEBIAN/postinst"
  dpkg-deb --root-owner-group --build "$DEB_ROOT" "$DIST_DIR/clipsync_${VERSION}_amd64.deb"
  rm -rf "$DEB_ROOT"
fi

if command -v rpmbuild >/dev/null 2>&1; then
  echo "==> Packaging Fedora/RHEL/openSUSE .rpm..."
  RPM_TOP="$DIST_DIR/rpmbuild"
  mkdir -p "$RPM_TOP"/{BUILD,RPMS,SOURCES,SPECS,SRPMS}
  SRC_RPM="$RPM_TOP/SOURCES/clipsync-${VERSION}"
  mkdir -p "$SRC_RPM/icons"
  cp "$BIN_LINUX" "$SRC_RPM/clipsync"
  sed 's|^Exec=clipsync|Exec=/usr/bin/clipsync|' "$PKG_DIR/assets/clipsync.desktop" \
    > "$SRC_RPM/clipsync.desktop"
  sed 's|%h/.cargo/bin/clipsync|/usr/bin/clipsync|' "$PKG_DIR/systemd/clipsync.service" \
    > "$SRC_RPM/clipsync.service"
  cp -r "$PKG_DIR/packaging/icons/"* "$SRC_RPM/icons/"
  tar -C "$RPM_TOP/SOURCES" -czf "$RPM_TOP/SOURCES/clipsync-${VERSION}.tar.gz" "clipsync-${VERSION}"
  rm -rf "$SRC_RPM"

  cat > "$RPM_TOP/SPECS/clipsync.spec" <<EOF
%global debug_package %{nil}
Name:           clipsync
Version:        ${VERSION}
Release:        1
Summary:        Fast end-to-end encrypted clipboard sync for Wayland and X11
License:        MIT
Source0:        clipsync-%{version}.tar.gz
Requires:       gtk4

%description
ClipSync synchronizes text and images between Linux (Wayland data-control
and X11) and Android with automatic LAN direct WS-TLS and relay fallback.

%prep
%setup -q

%install
install -Dm0755 clipsync %{buildroot}/usr/bin/clipsync
install -Dm0644 clipsync.desktop %{buildroot}/usr/share/applications/clipsync.desktop
install -Dm0644 clipsync.service %{buildroot}/usr/lib/systemd/user/clipsync.service
for s in 48 128 256 512; do
  install -Dm0644 "icons/\${s}x\${s}/apps/clipsync.png" "%{buildroot}/usr/share/icons/hicolor/\${s}x\${s}/apps/clipsync.png"
done

%post
command -v gtk-update-icon-cache >/dev/null 2>&1 && gtk-update-icon-cache -f -t /usr/share/icons/hicolor >/dev/null 2>&1 || true
command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database /usr/share/applications >/dev/null 2>&1 || true

%files
/usr/bin/clipsync
/usr/share/applications/clipsync.desktop
/usr/lib/systemd/user/clipsync.service
/usr/share/icons/hicolor/*/apps/clipsync.png
EOF
  rpmbuild --define "_topdir $RPM_TOP" -bb "$RPM_TOP/SPECS/clipsync.spec"
  find "$RPM_TOP/RPMS" -name '*.rpm' -exec cp {} "$DIST_DIR/clipsync-${VERSION}-1.x86_64.rpm" \;
  rm -rf "$RPM_TOP"
fi

if command -v appimagetool >/dev/null 2>&1; then
  echo "==> Packaging universal AppImage..."
  APPDIR="$DIST_DIR/ClipSync.AppDir"
  mkdir -p "$APPDIR/usr/bin" "$APPDIR/usr/share/applications" "$APPDIR/usr/share/icons/hicolor/256x256/apps"
  cp "$BIN_LINUX" "$APPDIR/usr/bin/clipsync"
  chmod +x "$APPDIR/usr/bin/clipsync"
  cp "$PKG_DIR/assets/clipsync.desktop" "$APPDIR/clipsync.desktop"
  cp "$PKG_DIR/assets/clipsync.desktop" "$APPDIR/usr/share/applications/clipsync.desktop"
  cp "$PKG_DIR/packaging/icons/256x256/apps/clipsync.png" "$APPDIR/clipsync.png"
  cp "$PKG_DIR/packaging/icons/256x256/apps/clipsync.png" "$APPDIR/.DirIcon"
  cp "$PKG_DIR/packaging/icons/256x256/apps/clipsync.png" "$APPDIR/usr/share/icons/hicolor/256x256/apps/clipsync.png"

  if command -v linuxdeploy >/dev/null 2>&1; then
    if command -v linuxdeploy-plugin-gtk.sh >/dev/null 2>&1; then
      DEPLOY_GTK_VERSION=4 NO_STRIP=1 APPIMAGE_EXTRACT_AND_RUN=1 \
        linuxdeploy --appdir "$APPDIR" --executable "$APPDIR/usr/bin/clipsync" --plugin gtk
    else
      NO_STRIP=1 APPIMAGE_EXTRACT_AND_RUN=1 \
        linuxdeploy --appdir "$APPDIR" --executable "$APPDIR/usr/bin/clipsync"
    fi
  fi

  cat > "$APPDIR/AppRun" <<'EOF'
#!/usr/bin/env bash
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
export PATH="$HERE/usr/bin:$PATH"
export LD_LIBRARY_PATH="$HERE/usr/lib:${LD_LIBRARY_PATH:-}"
export XDG_DATA_DIRS="$HERE/usr/share:${XDG_DATA_DIRS:-/usr/local/share:/usr/share}"
if [[ -d "$HERE/apprun-hooks" ]]; then
  for hook in "$HERE/apprun-hooks/"*.sh; do
    [[ -f "$hook" ]] && source "$hook"
  done
fi
exec "$HERE/usr/bin/clipsync" "$@"
EOF
  chmod +x "$APPDIR/AppRun"
  ARCH=x86_64 appimagetool "$APPDIR" "$DIST_DIR/ClipSync-v${VERSION}-linux-x86_64.AppImage"
  rm -rf "$APPDIR"
fi

ls -lh "$DIST_DIR"
