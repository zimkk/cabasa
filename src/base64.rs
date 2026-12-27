//! Bytes as text, for headers and pictures.

pub fn base64(bytes: &[u8]) -> String {
    const LETTERS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for group in bytes.chunks(3) {
        let mut bits: u32 = 0;
        for i in 0..3 {
            bits = bits << 8 | (if i < group.len() { group[i] } else { 0 }) as u32;
        }
        for i in 0..4 {
            if i <= group.len() {
                out.push(LETTERS[(bits >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}
