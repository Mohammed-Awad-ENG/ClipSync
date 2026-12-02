use std::{
    borrow::Cow,
    io::{Cursor, Read},
    sync::{Arc, Mutex},
};

use anyhow::Result;
use image::{ImageFormat, RgbaImage};
use tracing::{info, warn};
use wl_clipboard_rs::{
    copy::{MimeType as CopyMime, Options as CopyOptions, Source},
    paste::{get_contents, ClipboardType, Error as PasteError, MimeType as PasteMime, Seat},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClipboardItem {
    Text(String),
    Png(Vec<u8>),
}

pub trait ClipboardBackend: Send + Sync {
    fn name(&self) -> &'static str;
    fn read_current(&self) -> Result<Option<ClipboardItem>>;
    fn write_item(&self, item: &ClipboardItem) -> Result<()>;
}

pub struct WaylandClipboardBackend;

impl WaylandClipboardBackend {
    pub fn is_supported() -> bool {
        if std::env::var_os("WAYLAND_DISPLAY").is_none() {
            return false;
        }
        match get_contents(ClipboardType::Regular, Seat::Unspecified, PasteMime::Text) {
            Ok(_)
            | Err(PasteError::ClipboardEmpty)
            | Err(PasteError::NoMimeType)
            | Err(PasteError::NoSeats) => true,
            Err(_) => false,
        }
    }
}

impl ClipboardBackend for WaylandClipboardBackend {
    fn name(&self) -> &'static str {
        "wayland-data-control"
    }

    fn read_current(&self) -> Result<Option<ClipboardItem>> {
        // Respect Wayland password-manager hint so copied secrets are never synced.
        if let Ok((mut hint_pipe, _)) = get_contents(
            ClipboardType::Regular,
            Seat::Unspecified,
            PasteMime::Specific("x-kde-passwordManagerHint"),
        ) {
            let mut hint = Vec::new();
            if hint_pipe.read_to_end(&mut hint).is_ok()
                && String::from_utf8_lossy(&hint).trim() == "secret"
            {
                return Ok(None);
            }
        }

        match get_contents(
            ClipboardType::Regular,
            Seat::Unspecified,
            PasteMime::Specific("image/png"),
        ) {
            Ok((mut pipe, _)) => {
                let mut buf = Vec::new();
                pipe.read_to_end(&mut buf)?;
                if !buf.is_empty() {
                    return Ok(Some(ClipboardItem::Png(buf)));
                }
            }
            Err(PasteError::NoSeats | PasteError::ClipboardEmpty | PasteError::NoMimeType) => {}
            Err(e) => return Err(e.into()),
        }

        match get_contents(ClipboardType::Regular, Seat::Unspecified, PasteMime::Text) {
            Ok((mut pipe, _)) => {
                let mut buf = Vec::new();
                pipe.read_to_end(&mut buf)?;
                let text = String::from_utf8_lossy(&buf).into_owned();
                if !text.is_empty() {
                    return Ok(Some(ClipboardItem::Text(text)));
                }
                Ok(None)
            }
            Err(PasteError::NoSeats | PasteError::ClipboardEmpty | PasteError::NoMimeType) => {
                Ok(None)
            }
            Err(e) => Err(e.into()),
        }
    }

    fn write_item(&self, item: &ClipboardItem) -> Result<()> {
        let opts = CopyOptions::new();
        match item {
            ClipboardItem::Text(text) => {
                opts.copy(
                    Source::Bytes(text.as_bytes().to_vec().into_boxed_slice()),
                    CopyMime::Text,
                )?;
            }
            ClipboardItem::Png(png_bytes) => {
                opts.copy(
                    Source::Bytes(png_bytes.clone().into_boxed_slice()),
                    CopyMime::Specific("image/png".into()),
                )?;
            }
        }
        Ok(())
    }
}

pub fn should_skip_clipboard_targets(targets: &[(&str, &[u8])]) -> bool {
    for &(name, val) in targets {
        let lower_name = name.trim().to_ascii_lowercase();
        let val_str = String::from_utf8_lossy(val).trim().to_ascii_lowercase();
        if lower_name == "x-kde-passwordmanagerhint" && val_str == "secret" {
            return true;
        }
        if (lower_name == "clipboard_manager_hint" || lower_name == "x-password-manager-hint")
            && (val_str == "secret" || val_str == "1" || val_str == "true")
        {
            return true;
        }
    }
    false
}

fn x11_read_selection_target(
    conn: &x11rb::rust_connection::RustConnection,
    win: u32,
    clipboard_atom: u32,
    target_atom: u32,
    prop_atom: u32,
) -> Option<Vec<u8>> {
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::{AtomEnum, ConnectionExt, EventMask, PropMode};
    use x11rb::protocol::Event;

    let _ = conn.delete_property(win, prop_atom);
    conn.convert_selection(
        win,
        clipboard_atom,
        target_atom,
        prop_atom,
        x11rb::CURRENT_TIME,
    )
    .ok()?;
    conn.flush().ok()?;

    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(120);
    while std::time::Instant::now() < deadline {
        while let Ok(Some(ev)) = conn.poll_for_event() {
            if let Event::SelectionNotify(notify) = ev {
                if notify.property == x11rb::NONE {
                    return None;
                }
                let reply = conn
                    .get_property(false, win, prop_atom, AtomEnum::ANY, 0, 1024 * 64)
                    .ok()?
                    .reply()
                    .ok()?;
                let _ = conn.delete_property(win, prop_atom);
                return Some(reply.value);
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let _ = conn.change_window_attributes(
        win,
        &x11rb::protocol::xproto::ChangeWindowAttributesAux::new().event_mask(EventMask::NO_EVENT),
    );
    let _ = conn.change_property(PropMode::REPLACE, win, prop_atom, AtomEnum::ANY, 8, 0, &[]);
    None
}

fn x11_clipboard_is_secret() -> bool {
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::{ConnectionExt, CreateWindowAux, WindowClass};

    let Ok((conn, screen_num)) = x11rb::connect(None) else {
        return false;
    };
    let screen = &conn.setup().roots[screen_num];
    let Ok(win) = conn.generate_id() else {
        return false;
    };
    if conn
        .create_window(
            x11rb::COPY_DEPTH_FROM_PARENT,
            win,
            screen.root,
            0,
            0,
            1,
            1,
            0,
            WindowClass::INPUT_ONLY,
            0,
            &CreateWindowAux::new(),
        )
        .is_err()
    {
        return false;
    }

    let result = (|| {
        let clip_atom = conn
            .intern_atom(false, b"CLIPBOARD")
            .ok()?
            .reply()
            .ok()?
            .atom;
        let targets_atom = conn.intern_atom(false, b"TARGETS").ok()?.reply().ok()?.atom;
        let prop_atom = conn
            .intern_atom(false, b"CLIPSYNC_SEL_PROP")
            .ok()?
            .reply()
            .ok()?
            .atom;

        let targets_raw =
            x11_read_selection_target(&conn, win, clip_atom, targets_atom, prop_atom)?;
        let mut collected: Vec<(String, Vec<u8>)> = Vec::new();
        for chunk in targets_raw.as_chunks::<4>().0 {
            let atom = u32::from_ne_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
            if let Ok(cookie) = conn.get_atom_name(atom) {
                if let Ok(name_reply) = cookie.reply() {
                    let name = String::from_utf8_lossy(&name_reply.name).into_owned();
                    let lower = name.trim().to_ascii_lowercase();
                    if lower == "x-kde-passwordmanagerhint"
                        || lower == "clipboard_manager_hint"
                        || lower == "x-password-manager-hint"
                    {
                        if let Some(val) =
                            x11_read_selection_target(&conn, win, clip_atom, atom, prop_atom)
                        {
                            collected.push((name, val));
                        }
                    }
                }
            }
        }
        let refs: Vec<(&str, &[u8])> = collected
            .iter()
            .map(|(n, v)| (n.as_str(), v.as_slice()))
            .collect();
        Some(should_skip_clipboard_targets(&refs))
    })()
    .unwrap_or(false);

    let _ = conn.destroy_window(win);
    let _ = conn.flush();
    result
}

pub struct ArboardClipboardBackend {
    cb: Mutex<arboard::Clipboard>,
}

impl ArboardClipboardBackend {
    pub fn try_new() -> Result<Self> {
        Ok(Self {
            cb: Mutex::new(arboard::Clipboard::new()?),
        })
    }
}

impl ClipboardBackend for ArboardClipboardBackend {
    fn name(&self) -> &'static str {
        "x11-xwayland-arboard"
    }

    fn read_current(&self) -> Result<Option<ClipboardItem>> {
        if x11_clipboard_is_secret() {
            return Ok(None);
        }
        let mut cb = self.cb.lock().unwrap();
        if let Ok(img) = cb.get_image() {
            if let Some(rgba) =
                RgbaImage::from_raw(img.width as u32, img.height as u32, img.bytes.into_owned())
            {
                let mut png_buf = Cursor::new(Vec::new());
                rgba.write_to(&mut png_buf, ImageFormat::Png)?;
                return Ok(Some(ClipboardItem::Png(png_buf.into_inner())));
            }
        }
        if let Ok(text) = cb.get_text() {
            if !text.is_empty() {
                return Ok(Some(ClipboardItem::Text(text)));
            }
        }
        Ok(None)
    }

    fn write_item(&self, item: &ClipboardItem) -> Result<()> {
        let mut cb = self.cb.lock().unwrap();
        match item {
            ClipboardItem::Text(text) => cb.set_text(text.clone())?,
            ClipboardItem::Png(png_bytes) => {
                let img = image::load_from_memory_with_format(png_bytes, ImageFormat::Png)?;
                let rgba = img.to_rgba8();
                cb.set_image(arboard::ImageData {
                    width: rgba.width() as usize,
                    height: rgba.height() as usize,
                    bytes: Cow::Owned(rgba.into_raw()),
                })?;
            }
        }
        Ok(())
    }
}

#[derive(Default, Clone)]
pub struct MemoryClipboardBackend {
    inner: Arc<Mutex<Option<ClipboardItem>>>,
}

impl ClipboardBackend for MemoryClipboardBackend {
    fn name(&self) -> &'static str {
        "memory-mock"
    }

    fn read_current(&self) -> Result<Option<ClipboardItem>> {
        Ok(self.inner.lock().unwrap().clone())
    }

    fn write_item(&self, item: &ClipboardItem) -> Result<()> {
        *self.inner.lock().unwrap() = Some(item.clone());
        Ok(())
    }
}

pub fn create_default_backend() -> Box<dyn ClipboardBackend> {
    if WaylandClipboardBackend::is_supported() {
        info!("detected Wayland data-control support (Hyprland/Sway/KDE)");
        return Box::new(WaylandClipboardBackend);
    }
    match ArboardClipboardBackend::try_new() {
        Ok(b) => {
            info!("using X11/XWayland arboard clipboard backend (GNOME/X11 compatible)");
            Box::new(b)
        }
        Err(e) => {
            warn!(
                "arboard clipboard unavailable ({}), falling back to wayland-data-control",
                e
            );
            Box::new(WaylandClipboardBackend)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::should_skip_clipboard_targets;

    #[test]
    fn test_should_skip_clipboard_targets() {
        assert!(!should_skip_clipboard_targets(&[
            ("UTF8_STRING", b"hello"),
            ("text/plain", b"hello"),
        ]));
        assert!(should_skip_clipboard_targets(&[
            ("UTF8_STRING", b"my-password"),
            ("x-kde-passwordManagerHint", b"secret"),
        ]));
        assert!(should_skip_clipboard_targets(&[(
            "CLIPBOARD_MANAGER_HINT",
            b"secret"
        )]));
        assert!(should_skip_clipboard_targets(&[(
            "x-password-manager-hint",
            b"1"
        )]));
        assert!(!should_skip_clipboard_targets(&[(
            "x-kde-passwordManagerHint",
            b"public"
        )]));
    }
}
