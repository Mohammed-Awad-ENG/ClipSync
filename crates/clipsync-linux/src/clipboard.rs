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
