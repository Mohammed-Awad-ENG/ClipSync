<div align="center">
  <img src="crates/clipsync-linux/packaging/icons/256x256/apps/clipsync.png" alt="ClipSync Logo" width="128" height="128" />
  <h1>ClipSync</h1>
  <p><strong>Fast, end-to-end encrypted cross-platform clipboard synchronization between Linux & Android.</strong></p>

  <p>
    <a href="https://github.com/Mohammed-Awad-ENG/ClipSync/releases/latest"><img src="https://img.shields.io/github/v/release/Mohammed-Awad-ENG/ClipSync?style=flat-square&color=f97316" alt="Latest Release" /></a>
    <a href="https://github.com/Mohammed-Awad-ENG/ClipSync/actions"><img src="https://img.shields.io/github/actions/workflow/status/Mohammed-Awad-ENG/ClipSync/rust.yml?style=flat-square&label=Rust%20CI" alt="Rust CI" /></a>
    <a href="https://github.com/Mohammed-Awad-ENG/ClipSync/actions"><img src="https://img.shields.io/github/actions/workflow/status/Mohammed-Awad-ENG/ClipSync/android.yml?style=flat-square&label=Android%20CI" alt="Android CI" /></a>
    <img src="https://img.shields.io/badge/Linux-Wayland%20%26%20X11-1d4ed8?style=flat-square" alt="Wayland & X11" />
    <img src="https://img.shields.io/badge/Android-8.0%2B-3ddc84?style=flat-square" alt="Android 8.0+" />
    <img src="https://img.shields.io/badge/License-MIT-blue?style=flat-square" alt="MIT License" />
  </p>
</div>

---

## Highlights

- **End-to-End Encrypted**: Zero-knowledge architecture using **X25519** pairing with 6-digit SAS verification (after a 6-character relay pairing code), **HKDF-SHA256** key hierarchy, **Ed25519** device authentication, and **AES-256-GCM** payload encryption.
- **LAN-First + Relay Fallback**: Discovers your paired device automatically over local Wi-Fi via **mDNS** and connects directly over **TLS-pinned WebSockets** (port `8765`), seamlessly falling back to an encrypted relay when away from home.
- **Universal Linux Display Support**: Auto-detects **Wayland** (`wl-clipboard-rs` `wlr-data-control` for Hyprland, Sway, KDE Plasma) and **X11 / XWayland / GNOME** (`arboard`) at runtime, paired with a native **GTK4** interface and **SNI system tray**.
- **Rich Text & Image Sync**: Sends compressed UTF-8 text and WebP-encoded images. Includes Android **Share Sheet** support (single & multiple images + selected text) and an in-app **Send Image to PC** picker.
- **Per-Device Controls**: Independently toggle **Send text from this laptop** / **Send text from this phone**, image syncing, theme mode, and always-on connectivity from the app, notification shade, tray, or Android Quick Settings Tile.

---

## Architecture

```mermaid
flowchart LR
    PC["Linux Desktop (GTK4 + Tray)<br/>Wayland data-control / X11"]
    Phone["Android App (Compose + Service)<br/>Share Sheet + Quick Settings Tile"]
    LAN["Direct LAN WS-TLS (:8765)<br/>mDNS + Cert Pinning"]
    Relay["Zero-Knowledge WebSocket Relay<br/>Encrypted Catch-up Buffer"]

    PC <-->|"Preferred (Same Wi-Fi)"| LAN
    LAN <-->|"Preferred (Same Wi-Fi)"| Phone
    PC <-.->|"Fallback (Remote / Cellular)"| Relay
    Relay <-.->|"Fallback (Remote / Cellular)"| Phone
```

---

## Download & Install

Grab the package for your platform from [**GitHub Releases**](https://github.com/Mohammed-Awad-ENG/ClipSync/releases/latest):

| Platform / Distro | Display / Arch | Package | Install Command |
| :--- | :--- | :--- | :--- |
| **Android** | Android 8.0+ (Universal) | `ClipSync-vX.Y.Z-android.apk` | Download and install APK |
| **Linux (Universal)** | Wayland & X11 · `x86_64` | `ClipSync-vX.Y.Z-linux-x86_64.AppImage` | `chmod +x ClipSync-*.AppImage && ./ClipSync-*.AppImage` |
| **Debian / Ubuntu / Mint / Pop!_OS** | Wayland & X11 · `amd64` | `clipsync_X.Y.Z_amd64.deb` | `sudo apt install ./clipsync_*.deb` |
| **Fedora / RHEL / openSUSE** | Wayland & X11 · `x86_64` | `clipsync-X.Y.Z-1.x86_64.rpm` | `sudo dnf install ./clipsync-*.rpm` |
| **Arch / Nix / Void / Any Distro** | Wayland & X11 · `x86_64` | `ClipSync-vX.Y.Z-linux-x86_64.tar.gz` | `tar xzf ClipSync-*.tar.gz && cd clipsync-* && ./install.sh` |
| **Self-Hosted Relay** | `x86_64` | `clipsync-relay-vX.Y.Z-linux-x86_64.tar.gz` | Run `./clipsync-relay --bind 0.0.0.0:8443 --tls-mode proxy` |

> [!TIP]
> Linux packages work out of the box on both **Wayland** (Hyprland, Sway, KDE, GNOME) and **X11** sessions—ClipSync picks the best clipboard backend automatically at startup.

---

## Quick Start

### 1. Pair Your Phone & PC
1. Open **ClipSync** on Linux (or run `clipsync pair` in a terminal) to display your pairing QR code.
2. Open **ClipSync** on Android → **Pair** tab → **Scan QR Code** (or enter the 6-character code for remote SAS pairing).
3. Ensure port `8765/tcp` is open on your Linux firewall for direct LAN sync (`scripts/install-linux.sh` configures `firewalld` / `ufw` automatically).

### 2. Daily Usage
- **Always-On Sync**: Toggle sync anytime from the Linux system tray, Android persistent notification, Quick Settings Tile, or either app's status screen.
- **Send Images from Android → PC**: Use Android's **Share** menu from your gallery/browser and choose **ClipSync** (supports single or multiple images), or tap **Send Image to PC** inside the app.
- **Control Outgoing Text**: Disable **"Send copied text from this laptop"** or **"Send text from this phone"** in Settings if you only want one-way text sync or image-only sharing.

### 3. Linux CLI Commands
```bash
clipsync            # Launch GTK4 desktop window + system tray
clipsync daemon     # Run headless background sync daemon
clipsync toggle     # Pause / resume always-on connectivity
clipsync status     # Print connection state (LAN / Relay / Disabled)
clipsync push       # Push current clipboard immediately
clipsync pair       # Print pairing QR code (add --remote for SAS session)
```

---

## Workspace Layout

| Component | Description |
| :--- | :--- |
| [`crates/clipsync-proto`](crates/clipsync-proto) | Shared binary framing, HKDF-SHA256 keys, Ed25519 auth, X25519 + SAS pairing, AES-256-GCM AEAD, gzip compression, and dedup. |
| [`crates/clipsync-relay`](crates/clipsync-relay) | Stateless zero-knowledge WebSocket relay (`/ws`, `/pair`, `/healthz`, `/metrics`) with bounded catch-up buffering and `Dockerfile`. |
| [`crates/clipsync-linux`](crates/clipsync-linux) | Linux GTK4 app & daemon (`wl-clipboard-rs` Wayland + `arboard` X11, `ksni` SNI tray with embedded pixmap, `mdns-sd` + `tokio-rustls` LAN server). |
| [`clipsync-android`](clipsync-android) | Android Jetpack Compose (Material 3) app (`ClipSyncService`, Quick Settings Tile, `NsdManager` + pinned LAN TLS, Share Sheet, `FileProvider`). |
| [`docs/protocol-test-vectors.json`](docs/protocol-test-vectors.json) | Cross-language cryptographic test vectors verified by both `cargo test` and `./gradlew testDebugUnitTest`. |

---

## Building from Source

### Prerequisites
- **Linux**: Rust 1.80+, `libgtk-4-dev` (Debian/Ubuntu) or `gtk4-devel` (Fedora), `pkg-config`
- **Android**: JDK 17 & Android SDK (`compileSdk 36`)

### Linux Client & Relay
```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build --release --package clipsync-linux --package clipsync-relay

# Optional: install binary, desktop entry, icons, systemd service & firewall rule
./scripts/install-linux.sh
```

### Self-Hosted Relay via Docker
```bash
docker build -f crates/clipsync-relay/Dockerfile -t clipsync-relay .
docker run -p 8443:8443 clipsync-relay --bind 0.0.0.0:8443 --tls-mode proxy
```

### Android App
```bash
cd clipsync-android
./gradlew testDebugUnitTest assembleDebug
```
Output APK: `clipsync-android/app/build/outputs/apk/debug/app-debug.apk`

---

## License

MIT — see [Cargo.toml](Cargo.toml).
