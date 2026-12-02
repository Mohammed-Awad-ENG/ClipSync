#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
if [[ -d "$SCRIPT_DIR/../crates/clipsync-linux" ]]; then
  BUNDLE_MODE="repo"
  REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
  ASSET_DIR="$REPO_ROOT/crates/clipsync-linux"
else
  BUNDLE_MODE="tarball"
  ASSET_DIR="$SCRIPT_DIR"
fi

BIN_SRC="${1:-}"
if [[ -z "$BIN_SRC" ]]; then
  if [[ "$BUNDLE_MODE" == "tarball" && -x "$SCRIPT_DIR/clipsync" ]]; then
    BIN_SRC="$SCRIPT_DIR/clipsync"
  elif [[ "$BUNDLE_MODE" == "repo" && -x "$REPO_ROOT/target/release/clipsync" ]]; then
    BIN_SRC="$REPO_ROOT/target/release/clipsync"
  elif [[ "$BUNDLE_MODE" == "repo" && -x "$REPO_ROOT/target/debug/clipsync" ]]; then
    BIN_SRC="$REPO_ROOT/target/debug/clipsync"
  fi
fi

if [[ -z "$BIN_SRC" || ! -x "$BIN_SRC" ]]; then
  if [[ "$BUNDLE_MODE" == "repo" ]]; then
    echo "Building clipsync..."
    cargo build --release --package clipsync-linux --manifest-path "$REPO_ROOT/Cargo.toml"
    BIN_SRC="$REPO_ROOT/target/release/clipsync"
  else
    echo "Error: clipsync binary not found in $SCRIPT_DIR" >&2
    exit 1
  fi
fi

echo "Installing binary to ~/.local/bin/clipsync..."
mkdir -p \
  "$HOME/.local/bin" \
  "$HOME/.local/share/applications" \
  "$HOME/.local/share/icons/hicolor" \
  "$HOME/.config/systemd/user"

cp "$BIN_SRC" "$HOME/.local/bin/clipsync"
chmod +x "$HOME/.local/bin/clipsync"

DESKTOP_SRC="$ASSET_DIR/assets/clipsync.desktop"
[[ -f "$SCRIPT_DIR/clipsync.desktop" ]] && DESKTOP_SRC="$SCRIPT_DIR/clipsync.desktop"
sed "s|^Exec=clipsync|Exec=$HOME/.local/bin/clipsync|" "$DESKTOP_SRC" \
  > "$HOME/.local/share/applications/clipsync.desktop"

SERVICE_SRC="$ASSET_DIR/systemd/clipsync.service"
[[ -f "$SCRIPT_DIR/clipsync.service" ]] && SERVICE_SRC="$SCRIPT_DIR/clipsync.service"
sed "s|%h/.cargo/bin/clipsync|$HOME/.local/bin/clipsync|" "$SERVICE_SRC" \
  > "$HOME/.config/systemd/user/clipsync.service"

ICON_SRC_ROOT="$ASSET_DIR/packaging/icons"
[[ -d "$SCRIPT_DIR/icons" ]] && ICON_SRC_ROOT="$SCRIPT_DIR/icons"
if [[ -d "$ICON_SRC_ROOT" ]]; then
  for s in 48 128 256 512; do
    if [[ -f "$ICON_SRC_ROOT/${s}x${s}/apps/clipsync.png" ]]; then
      mkdir -p "$HOME/.local/share/icons/hicolor/${s}x${s}/apps"
      cp "$ICON_SRC_ROOT/${s}x${s}/apps/clipsync.png" \
        "$HOME/.local/share/icons/hicolor/${s}x${s}/apps/clipsync.png"
    fi
  done
  if [[ ! -f "$HOME/.local/share/icons/hicolor/index.theme" && -f /usr/share/icons/hicolor/index.theme ]]; then
    cp /usr/share/icons/hicolor/index.theme "$HOME/.local/share/icons/hicolor/index.theme"
  fi
  command -v gtk-update-icon-cache >/dev/null 2>&1 && \
    gtk-update-icon-cache -f -t "$HOME/.local/share/icons/hicolor" >/dev/null 2>&1 || true
fi

command -v update-desktop-database >/dev/null 2>&1 && \
  update-desktop-database "$HOME/.local/share/applications" >/dev/null 2>&1 || true

echo "Configuring firewall for LAN sync (port 8765/tcp) if needed..."
if command -v firewall-cmd >/dev/null 2>&1 && systemctl is-active --quiet firewalld; then
  sudo firewall-cmd --add-port=8765/tcp || true
  sudo firewall-cmd --add-port=8765/tcp --permanent 2>/dev/null || \
    echo "Note: firewalld permanent config skipped (check 'sudo firewall-offline-cmd --check-config')."
elif command -v ufw >/dev/null 2>&1 && sudo ufw status | grep -q "Status: active"; then
  sudo ufw allow 8765/tcp comment "ClipSync LAN"
fi

echo "ClipSync installed! Launch 'ClipSync' from your app menu or run: ~/.local/bin/clipsync"
