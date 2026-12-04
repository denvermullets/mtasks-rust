//! "Copy image": put a cached image file on the system clipboard (JRST-619).

use std::path::Path;

/// Decode `bytes` (PNG, JPEG, GIF, WebP or BMP) to RGBA pixels.
pub fn decode_rgba(bytes: &[u8]) -> Result<(usize, usize, Vec<u8>), String> {
    let img = image::load_from_memory(bytes).map_err(|e| e.to_string())?.to_rgba8();
    let (w, h) = img.dimensions();
    Ok((w as usize, h as usize, img.into_raw()))
}

/// Read and decode the image at `path` and place it on the clipboard.
/// Blocking: call it off the UI thread.
pub fn copy_image_file(path: &Path) -> Result<(), String> {
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let (width, height, rgba) = decode_rgba(&bytes)?;
    let mut cb = arboard::Clipboard::new().map_err(|e| e.to_string())?;
    cb.set_image(arboard::ImageData { width, height, bytes: rgba.into() })
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_a_png_to_rgba() {
        let png = crate::files::paste::encode_png(2, 1, &[255, 0, 0, 255, 0, 0, 255, 255]).unwrap();
        let (w, h, px) = decode_rgba(&png).unwrap();
        assert_eq!((w, h), (2, 1));
        assert_eq!(px, [255, 0, 0, 255, 0, 0, 255, 255]);
    }

    #[test]
    fn non_images_are_refused() {
        assert!(decode_rgba(b"not an image").is_err());
    }
}
