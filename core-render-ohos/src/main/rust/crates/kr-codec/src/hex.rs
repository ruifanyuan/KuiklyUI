//! Lower / upper case hex rendering shared by the digest modules.

const LOWER: &[u8; 16] = b"0123456789abcdef";
const UPPER: &[u8; 16] = b"0123456789ABCDEF";

pub(crate) fn lower(bytes: &[u8]) -> String {
    render(bytes, LOWER)
}

pub(crate) fn upper(bytes: &[u8]) -> String {
    render(bytes, UPPER)
}

fn render(bytes: &[u8], digits: &[u8; 16]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(digits[(b >> 4) as usize] as char);
        out.push(digits[(b & 0x0F) as usize] as char);
    }
    out
}
