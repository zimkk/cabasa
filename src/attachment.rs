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

/// The pages of a PDF, or a guess by its size if it is packed so that they can't be counted.
fn pages_of(bytes: &[u8]) -> u64 {
    let mut count = 0;
    for name in [&b"/Type /Page"[..], &b"/Type/Page"[..]] {
        // `/Pages` is a list of them.
        let is_page = |at: usize| bytes[at..].starts_with(name) && bytes.get(at + name.len()) != Some(&b's');
        count += (0..bytes.len()).filter(|at| bytes[*at] == b'/' && is_page(*at)).count() as u64;
    }
    if count > 0 { count } else { bytes.len() as u64 / 20_000 + 1 }
}

/// About how many tokens a file has at most, by its base64. A page of a PDF counts as a picture and as text.
pub(crate) fn tokens_of(media: &str, data: &str) -> u64 {
    if media == "application/pdf" { 6_000 * pages_of(&crate::base64::bytes_of(data)) } else { 5_000 }
}

#[test]
fn pages_are_counted() {
    let page = "<< /Type /Page >> <</Type/Page/Parent 1>> << /Type /Pages >>";
    let data = crate::base64::base64(page.as_bytes());
    assert_eq!(crate::base64::bytes_of(&data), page.as_bytes());
    assert_eq!(tokens_of("application/pdf", &data), 12_000);
    assert_eq!(pages_of(&[0; 50_000]), 3);
}
