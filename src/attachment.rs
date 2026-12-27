//! Pictures and documents for a model to look at.

use crate::base64::base64;

/// The largest picture and the largest document, in bytes. Providers refuse much larger ones.
const PICTURE: usize = 5 * 1024 * 1024;
const DOCUMENT: usize = 20 * 1024 * 1024;

/// A picture in PNG, JPEG, GIF or WebP, or a PDF document.
#[derive(Clone, Debug, PartialEq)]
pub struct Attachment {
    pub(crate) media: String,
    pub(crate) data: String,
}

impl Attachment {
    /// Tells the format by the first bytes, and not by a file's name.
    pub fn new(bytes: &[u8]) -> Result<Attachment, String> {
        let media = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
            "image/png"
        } else if bytes.starts_with(b"\xff\xd8\xff") {
            "image/jpeg"
        } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
            "image/gif"
        } else if bytes.len() > 12 && bytes.starts_with(b"RIFF") && bytes[8..12] == *b"WEBP" {
            "image/webp"
        } else if bytes.starts_with(b"%PDF-") {
            "application/pdf"
        } else {
            return Err("the file isn't PNG, JPEG, GIF, WebP or PDF".to_string());
        };
        let most = if media == "application/pdf" { DOCUMENT } else { PICTURE };
        if bytes.len() > most {
            return Err(format!("the file has more than {} MB", most / 1024 / 1024));
        }
        Ok(Attachment { media: media.to_string(), data: base64(bytes) })
    }

    /// Reads a file.
    pub fn read(path: &str) -> Result<Attachment, String> {
        let bytes = std::fs::read(path).map_err(|error| format!("{}: {}", path, error))?;
        Attachment::new(&bytes).map_err(|why| format!("{}: {}", path, why))
    }
}

/// About how many tokens a file has at most, by its base64. A page of a PDF counts as a picture and as text. Pages are
/// taken as 50 KB each, since many files don't say how many there are without being unpacked.
pub(crate) fn tokens_of(media: &str, data: &str) -> u64 {
    if media == "application/pdf" { 8_000 * (1 + data.len() as u64 * 3 / 4 / 50_000) } else { 5_000 }
}
