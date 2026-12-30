//! Private Shell-to-picker stream. Each frame has a four-byte tag, two
//! little-endian dimensions and tightly packed native Cairo ARGB32 pixels.
pub const TAG: &[u8; 4] = b"A5FR";

pub fn valid_size(w: i32, h: i32) -> bool {
    (1..=32767).contains(&w)
        && (1..=32767).contains(&h)
        && i64::from(w) * i64::from(h) <= 64 * 1024 * 1024
}
