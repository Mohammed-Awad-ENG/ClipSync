use std::io::Cursor;

use anyhow::Result;
use image::{imageops::FilterType, DynamicImage, ImageFormat};

pub fn png_to_webp(raw_img: &[u8], max_dim: u32, quality: f32) -> Result<Vec<u8>> {
    let img = image::load_from_memory(raw_img)?;
    let resized = resize_if_needed(img, max_dim);
    let rgba = resized.to_rgba8();
    let encoder = webp::Encoder::from_rgba(rgba.as_raw(), rgba.width(), rgba.height());
    let mem = encoder.encode(quality);
    Ok(mem.to_vec())
}

pub fn webp_to_png(webp_bytes: &[u8]) -> Result<Vec<u8>> {
    let img = image::load_from_memory_with_format(webp_bytes, ImageFormat::WebP)?;
    let mut out = Cursor::new(Vec::new());
    img.write_to(&mut out, ImageFormat::Png)?;
    Ok(out.into_inner())
}

fn resize_if_needed(img: DynamicImage, max_dim: u32) -> DynamicImage {
    let (w, h) = (img.width(), img.height());
    if w <= max_dim && h <= max_dim {
        return img;
    }
    img.resize(max_dim, max_dim, FilterType::Lanczos3)
}
