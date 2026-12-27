//! Pictures for a model to look at.

use crate::base64::base64;

/// The largest picture, in bytes. Providers refuse much larger ones.
const LARGEST: usize = 5 * 1024 * 1024;

/// A picture in PNG, JPEG, GIF or WebP.
#[derive(Clone, Debug, PartialEq)]
pub struct Image {
    pub(crate) media: String,
    pub(crate) data: String,
}

impl Image {
    /// Tells the format by the first bytes, and not by a file's name.
    pub fn new(bytes: &[u8]) -> Result<Image, String> {
        let media = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
            "image/png"
        } else if bytes.starts_with(b"\xff\xd8\xff") {
            "image/jpeg"
        } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
            "image/gif"
        } else if bytes.len() > 12 && bytes.starts_with(b"RIFF") && bytes[8..12] == *b"WEBP" {
            "image/webp"
        } else {
            return Err("the picture isn't PNG, JPEG, GIF or WebP".to_string());
        };
        if bytes.len() > LARGEST {
            return Err("the picture has more than 5 MB".to_string());
        }
        Ok(Image { media: media.to_string(), data: base64(bytes) })
    }

    /// Reads a file.
    pub fn read(path: &str) -> Result<Image, String> {
        let bytes = std::fs::read(path).map_err(|error| format!("{}: {}", path, error))?;
        Image::new(&bytes).map_err(|why| format!("{}: {}", path, why))
    }
}
