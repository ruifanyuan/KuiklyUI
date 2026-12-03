//! UTF-8 / UTF-16 / UTF-32 conversion migrated from `utils/KRUtfUtil.h/.cpp`.
//!
//! The C++ code is built on simdutf 9.3.0 and the replacement rules below
//! are the ones simdutf implements:
//!
//! * UTF-8 -> UTF-16 / UTF-32: every maximal ill-formed subpart (WHATWG /
//!   Unicode recommended practice) becomes exactly one U+FFFD.
//! * UTF-16 -> UTF-8: every unpaired surrogate code unit becomes exactly one
//!   U+FFFD; valid pairs decode.
//! * UTF-32 -> UTF-8: a surrogate or a value above U+10FFFF becomes U+FFFD.
//!
//! Strict decoding mirrors simdutf's `*_with_errors` entry points and
//! reports the offset of the first ill-formed sequence instead of throwing.

use std::fmt;

const REPLACEMENT: u32 = 0xFFFD;

/// Strict UTF-16 decoding found an unpaired surrogate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Utf16Error {
    /// Index of the surrogate code unit in the input.
    pub position: usize,
}

impl fmt::Display for Utf16Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "unpaired surrogate at code unit {}", self.position)
    }
}

impl std::error::Error for Utf16Error {}

/// Failure modes of [`decode_into`].
///
/// C++ returned `SIZE_MAX` for every failure; the reason is kept here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecodeError {
    /// `output.len() < input.len()` (the C++ `capacity < bytes` check).
    CapacityTooSmall,
    /// Strict mode: an ill-formed UTF-8 sequence starts at `position`.
    Malformed {
        /// Byte offset of the lead byte of the first ill-formed sequence.
        position: usize,
    },
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::CapacityTooSmall => f.write_str("output buffer smaller than the input"),
            Self::Malformed { position } => {
                write!(f, "ill-formed UTF-8 sequence at byte {position}")
            }
        }
    }
}

impl std::error::Error for DecodeError {}

/// Result of [`scan_utf8_boundary`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Utf8BoundaryInfo {
    /// Bytes before the first NUL.
    pub length: usize,
    /// Longest prefix that does not cut a multi-byte sequence short.
    pub boundary: usize,
}

/// Decodes UTF-8 bytes into UTF-16, replacing each maximal ill-formed
/// subpart with one U+FFFD (`ToUTF16`).
pub fn to_utf16(input: &[u8]) -> Vec<u16> {
    let mut out = Vec::with_capacity(input.len());
    transcode(input, false, &mut |cp| push_utf16(&mut out, cp));
    out
}

/// Encodes UTF-16 code units into UTF-8 (`ToUTF8`).
///
/// With `strict == false` every unpaired surrogate becomes U+FFFD. With
/// `strict == true` the first unpaired surrogate is reported instead of
/// the C++ `std::invalid_argument`.
pub fn to_utf8(input: &[u16], strict: bool) -> Result<String, Utf16Error> {
    let mut out = String::with_capacity(input.len() * 3);
    let mut i = 0;
    while i < input.len() {
        let unit = input[i];
        let cp = if is_high_surrogate(unit) && i + 1 < input.len() && is_low_surrogate(input[i + 1])
        {
            let pair =
                0x10000 + ((u32::from(unit) - 0xD800) << 10) + (u32::from(input[i + 1]) - 0xDC00);
            i += 1;
            pair
        } else if is_surrogate(unit) {
            if strict {
                return Err(Utf16Error { position: i });
            }
            REPLACEMENT
        } else {
            u32::from(unit)
        };
        push_scalar(&mut out, cp);
        i += 1;
    }
    Ok(out)
}

/// Decodes UTF-8 bytes into UTF-32 code points, replacing each maximal
/// ill-formed subpart with one U+FFFD (`ToUTF32`). Never fails.
pub fn to_utf32(input: &[u8]) -> Vec<u32> {
    let mut out = Vec::with_capacity(input.len());
    transcode(input, false, &mut |cp| out.push(cp));
    out
}

/// Encodes UTF-32 code points into UTF-8 (`ToUTF8(const std::u32string&)`).
/// A surrogate or a value above U+10FFFF becomes U+FFFD. Never fails.
pub fn utf32_to_utf8(input: &[u32]) -> String {
    let mut out = String::with_capacity(input.len() * 4);
    for &cp in input {
        push_scalar(&mut out, cp);
    }
    out
}

/// Measures a NUL-terminated UTF-8 string (`ScanUTF8Boundary`).
///
/// A NUL byte ends the scan, matching `const char *`; an empty slice yields
/// `{length: 0, boundary: 0}`, which is also what the C++ returned for null.
pub fn scan_utf8_boundary(input: &[u8]) -> Utf8BoundaryInfo {
    let length = input.iter().position(|&b| b == 0).unwrap_or(input.len());
    let mut lead_offset = None;
    let mut lead_length = 0;
    let mut trailing_continuations = 0;
    for (offset, &byte) in input[..length].iter().enumerate() {
        if byte & 0xC0 == 0x80 {
            trailing_continuations += 1;
        } else {
            lead_offset = Some(offset);
            lead_length = if byte < 0x80 {
                1
            } else if byte < 0xE0 {
                2
            } else if byte < 0xF0 {
                3
            } else {
                4
            };
            trailing_continuations = 0;
        }
    }
    let boundary = match lead_offset {
        Some(offset) if trailing_continuations + 1 < lead_length => offset,
        _ => length,
    };
    Utf8BoundaryInfo { length, boundary }
}

/// Length of the longest prefix of `input` that does not cut a multi-byte
/// sequence short (`UTF8BoundaryLength`). See [`scan_utf8_boundary`].
pub fn utf8_boundary_length(input: &[u8]) -> usize {
    scan_utf8_boundary(input).boundary
}

/// UTF-16 unit count of `input` after replacement (`UTF16Length`); equal to
/// `to_utf16(input).len()`.
pub fn utf16_length(input: &[u8]) -> usize {
    let mut units = 0;
    transcode(input, false, &mut |cp| units += utf16_units(cp));
    units
}

/// Decodes UTF-8 bytes into `output` without allocating (`DecodeInto`).
///
/// Returns the number of UTF-16 units written; no terminator is added.
/// `output.len()` must be at least `input.len()`, as in the C++. In strict
/// mode the first ill-formed sequence is reported; the output may then hold
/// a partial prefix. Mapping from C++: `SIZE_MAX` becomes `Err`, a null
/// pointer is not representable (an empty input is `Ok(0)`).
pub fn decode_into(input: &[u8], output: &mut [u16], strict: bool) -> Result<usize, DecodeError> {
    if input.is_empty() {
        return Ok(0);
    }
    if output.len() < input.len() {
        return Err(DecodeError::CapacityTooSmall);
    }
    let mut written = 0;
    let (_, error) = transcode(input, strict, &mut |cp| {
        if cp < 0x10000 {
            output[written] = cp as u16;
            written += 1;
        } else {
            let offset = cp - 0x10000;
            output[written] = (0xD800 + (offset >> 10)) as u16;
            output[written + 1] = (0xDC00 + (offset & 0x3FF)) as u16;
            written += 2;
        }
    });
    match error {
        Some(position) => Err(DecodeError::Malformed { position }),
        None => Ok(written),
    }
}

fn is_high_surrogate(unit: u16) -> bool {
    (0xD800..=0xDBFF).contains(&unit)
}

fn is_low_surrogate(unit: u16) -> bool {
    (0xDC00..=0xDFFF).contains(&unit)
}

fn is_surrogate(unit: u16) -> bool {
    (0xD800..=0xDFFF).contains(&unit)
}

fn utf16_units(cp: u32) -> usize {
    if cp < 0x10000 {
        1
    } else {
        2
    }
}

fn push_utf16(out: &mut Vec<u16>, cp: u32) {
    if cp < 0x10000 {
        out.push(cp as u16);
    } else {
        let offset = cp - 0x10000;
        out.push((0xD800 + (offset >> 10)) as u16);
        out.push((0xDC00 + (offset & 0x3FF)) as u16);
    }
}

/// Appends the UTF-8 encoding of `cp`; a non-scalar value becomes U+FFFD.
fn push_scalar(out: &mut String, cp: u32) {
    out.push(char::from_u32(cp).unwrap_or('\u{FFFD}'));
}

/// Scalar UTF-8 decoder with the simdutf 9.3.0 replacement rules.
///
/// Emits code points to `emit` and returns `(code points, first error)`.
/// The second element is only ever `Some` in strict mode, where it is the
/// byte offset of the lead byte of the first ill-formed sequence.
fn transcode(input: &[u8], strict: bool, emit: &mut dyn FnMut(u32)) -> (usize, Option<usize>) {
    let mut written = 0;
    // Continuation bytes still expected, bytes consumed so far, and the
    // accepted range of the next byte (narrowed after E0 / ED / F0 / F4).
    let mut needed = 0;
    let mut seen = 0;
    let mut cp: u32 = 0;
    let mut lo: u8 = 0x80;
    let mut hi: u8 = 0xBF;
    let mut lead = 0;
    let mut i = 0;
    while i < input.len() {
        let b = input[i];
        if needed == 0 {
            lo = 0x80;
            hi = 0xBF;
            lead = i;
            i += 1;
            if b < 0x80 {
                emit(u32::from(b));
                written += 1;
            } else if (0xC2..=0xDF).contains(&b) {
                needed = 1;
                cp = u32::from(b & 0x1F);
            } else if (0xE0..=0xEF).contains(&b) {
                if b == 0xE0 {
                    lo = 0xA0;
                } else if b == 0xED {
                    hi = 0x9F;
                }
                needed = 2;
                cp = u32::from(b & 0x0F);
            } else if (0xF0..=0xF4).contains(&b) {
                if b == 0xF0 {
                    lo = 0x90;
                } else if b == 0xF4 {
                    hi = 0x8F;
                }
                needed = 3;
                cp = u32::from(b & 0x07);
            } else {
                // Stray continuation byte, C0 / C1, or F5..FF.
                if strict {
                    return (written, Some(lead));
                }
                emit(REPLACEMENT);
                written += 1;
            }
            continue;
        }
        if b < lo || b > hi {
            // The bytes consumed so far form one maximal ill-formed
            // subpart; `b` is reprocessed as a lead byte.
            needed = 0;
            seen = 0;
            cp = 0;
            lo = 0x80;
            hi = 0xBF;
            if strict {
                return (written, Some(lead));
            }
            emit(REPLACEMENT);
            written += 1;
            continue;
        }
        i += 1;
        lo = 0x80;
        hi = 0xBF;
        cp = (cp << 6) | u32::from(b & 0x3F);
        seen += 1;
        if seen == needed {
            emit(cp);
            written += 1;
            needed = 0;
            seen = 0;
            cp = 0;
        }
    }
    if needed != 0 {
        if strict {
            return (written, Some(lead));
        }
        emit(REPLACEMENT);
        written += 1;
    }
    (written, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    // The CJK sample of krutfutil_test.cpp: 8 three-byte characters, 24 bytes.
    const CJK_TEXT: &[u8] = b"\xE8\xBF\x99\xE6\x98\xAF\xE4\xB8\x80\xE6\xAE\xB5\xE6\xB5\x8B\xE8\xAF\x95\xE6\x96\x87\xE6\x9C\xAC";
    const CJK_CODE_POINTS: &[u32] = &[
        0x8FD9, 0x662F, 0x4E00, 0x6BB5, 0x6D4B, 0x8BD5, 0x6587, 0x672C,
    ];
    const EMOJI: &[u8] = b"\xF0\x9F\x98\x80"; // U+1F600

    fn u16s(units: &[u16]) -> Vec<u16> {
        units.to_vec()
    }

    #[test]
    fn byte_truncated_paste_decodes() {
        let decoded = to_utf32(&CJK_TEXT[..16]);
        assert_eq!(decoded.len(), 6);
        assert_eq!(&decoded[..5], &CJK_CODE_POINTS[..5]);
        assert_eq!(decoded[5], 0xFFFD);
    }

    #[test]
    fn boundary_length_floors_to_character_boundary() {
        assert_eq!(utf8_boundary_length(&CJK_TEXT[..16]), 15);
        assert_eq!(utf8_boundary_length(&CJK_TEXT[..24]), 24);
        assert_eq!(utf8_boundary_length(&CJK_TEXT[..15]), 15);
        assert_eq!(utf8_boundary_length(EMOJI), 4);
        assert_eq!(utf8_boundary_length(&EMOJI[..1]), 0);
        assert_eq!(utf8_boundary_length(&EMOJI[..3]), 0);
        assert_eq!(utf8_boundary_length(b"abc"), 3);
        assert_eq!(utf8_boundary_length(&b"abc"[..2]), 2);
    }

    #[test]
    fn valid_input_round_trips() {
        assert_eq!(to_utf32(CJK_TEXT), CJK_CODE_POINTS);
        assert_eq!(utf32_to_utf8(CJK_CODE_POINTS).as_bytes(), CJK_TEXT);
        assert!(to_utf32(b"").is_empty());
        assert_eq!(utf32_to_utf8(&[]), "");
    }

    #[test]
    fn ill_formed_utf8_decodes_with_replacement() {
        assert_eq!(to_utf32(b"a\xFFz"), vec![b'a' as u32, 0xFFFD, b'z' as u32]);
        assert_eq!(to_utf32(&CJK_TEXT[..16])[5], 0xFFFD);
        let decoded = to_utf32(b"\xE4\xB8");
        assert_eq!(decoded.len(), 1);
        assert_eq!(decoded[0], 0xFFFD);
    }

    #[test]
    fn ill_formed_utf32_encodes_with_replacement() {
        assert_eq!(utf32_to_utf8(&[0xD800]), "\u{FFFD}");
        assert_eq!(utf32_to_utf8(&[0x110000]), "\u{FFFD}");
        assert_eq!(
            utf32_to_utf8(&[b'a' as u32, 0xD800, b'z' as u32]),
            "a\u{FFFD}z"
        );
    }

    #[test]
    fn supplementary_plane_round_trips() {
        let emoji = [0x1F600u32];
        assert_eq!(utf32_to_utf8(&emoji).as_bytes(), EMOJI);
        assert_eq!(to_utf32(EMOJI), emoji);
        assert_eq!(to_utf32(utf32_to_utf8(&emoji).as_bytes()), emoji);
    }

    #[test]
    fn nul_terminated_boundary_length() {
        assert_eq!(utf8_boundary_length(CJK_TEXT), 24);
        assert_eq!(utf8_boundary_length(EMOJI), 4);
        assert_eq!(utf8_boundary_length(b"abc"), 3);
        assert_eq!(utf8_boundary_length(b""), 0);
        assert_eq!(utf8_boundary_length(&[]), 0);

        // ArkUI can truncate a fixed-size insert buffer in the middle of a character.
        assert_eq!(utf8_boundary_length(b"a\xE4\xB8"), 1);
        assert_eq!(utf8_boundary_length(b"a\xF0\x9F\x98"), 1);
        assert_eq!(utf8_boundary_length(b"\xE4\xB8"), 0);
        assert_eq!(utf8_boundary_length(b"\xF0\x9F\x98"), 0);

        let mut max_insert = vec![b'a'; 252];
        max_insert.extend_from_slice(b"\xF0\x9F\x98");
        let info = scan_utf8_boundary(&max_insert);
        assert_eq!(info.length, 255);
        assert_eq!(info.boundary, 252);

        // Ill-formed tails without a start byte keep the existing contract.
        assert_eq!(utf8_boundary_length(b"\x80"), 1);
        assert_eq!(utf8_boundary_length(b"a\x80\x80\x80\x80"), 5);

        let info = scan_utf8_boundary(CJK_TEXT);
        assert_eq!(info.length, 24);
        assert_eq!(info.boundary, 24);
    }

    #[test]
    fn boundary_scan_stops_at_nul_like_const_char() {
        assert_eq!(
            scan_utf8_boundary(b"ab\0cd"),
            Utf8BoundaryInfo {
                length: 2,
                boundary: 2
            }
        );
        assert_eq!(
            scan_utf8_boundary(b"a\xE4\0"),
            Utf8BoundaryInfo {
                length: 2,
                boundary: 1
            }
        );
    }

    // Generated with simdutf 9.3.0 (`convert_utf8_to_utf16_with_replacement`,
    // `convert_utf8_to_utf16_with_errors`, `utf16_length_from_utf8_with_replacement`).
    const SIMDUTF_VECTORS: &[(&[u8], &[u16], Option<usize>)] = &[
        (b"", &[], None),
        (b"hello", &[0x68, 0x65, 0x6C, 0x6C, 0x6F], None),
        (b"\xC0\x80", &[0xFFFD, 0xFFFD], Some(0)),
        (b"\xC1\xBF", &[0xFFFD, 0xFFFD], Some(0)),
        (b"\xC2\x41", &[0xFFFD, 0x41], Some(0)),
        (b"\xC2", &[0xFFFD], Some(0)),
        (b"\xE0\x80\x80", &[0xFFFD, 0xFFFD, 0xFFFD], Some(0)),
        (b"\xE0\xA0\x80", &[0x800], None),
        (b"\xE4\xB8", &[0xFFFD], Some(0)),
        (b"\xE4\xB8\x41", &[0xFFFD, 0x41], Some(0)),
        (b"\xED\x9F\xBF", &[0xD7FF], None),
        (b"\xED\xA0\x80", &[0xFFFD, 0xFFFD, 0xFFFD], Some(0)),
        (b"\xED\xBF\xBF", &[0xFFFD, 0xFFFD, 0xFFFD], Some(0)),
        (b"\xEF\xBF\xBD", &[0xFFFD], None),
        (
            b"\xF0\x80\x80\x80",
            &[0xFFFD, 0xFFFD, 0xFFFD, 0xFFFD],
            Some(0),
        ),
        (
            b"\xF0\x8F\xBF\xBF",
            &[0xFFFD, 0xFFFD, 0xFFFD, 0xFFFD],
            Some(0),
        ),
        (b"\xF0\x90\x80\x80", &[0xD800, 0xDC00], None),
        (b"\xF0\x9F\x98\x80", &[0xD83D, 0xDE00], None),
        (b"\xF0\x9F\x98", &[0xFFFD], Some(0)),
        (b"\xF0\x9F\x98\x41", &[0xFFFD, 0x41], Some(0)),
        (b"\xF4\x8F\xBF\xBF", &[0xDBFF, 0xDFFF], None),
        (
            b"\xF4\x90\x80\x80",
            &[0xFFFD, 0xFFFD, 0xFFFD, 0xFFFD],
            Some(0),
        ),
        (
            b"\xF5\x80\x80\x80",
            &[0xFFFD, 0xFFFD, 0xFFFD, 0xFFFD],
            Some(0),
        ),
        (b"\xFE", &[0xFFFD], Some(0)),
        (b"\xFF", &[0xFFFD], Some(0)),
        (b"\x80\xBF", &[0xFFFD, 0xFFFD], Some(0)),
        (b"a\xFFz", &[0x61, 0xFFFD, 0x7A], Some(1)),
        (b"\xE4\xB8\xAD\xE6\x96\x87", &[0x4E2D, 0x6587], None),
        (b"\xE4\xB8\xAD\xE6\x96", &[0x4E2D, 0xFFFD], Some(3)),
        (
            b"\xF0\x9F\x98\x80\xF0\x9F",
            &[0xD83D, 0xDE00, 0xFFFD],
            Some(4),
        ),
        (b"a\xC2\xC2\x80b", &[0x61, 0xFFFD, 0x80, 0x62], Some(1)),
        (b"\xC2\xB6\xC3\xBF\xC2\xA9", &[0xB6, 0xFF, 0xA9], None),
    ];

    #[test]
    fn utf8_replacement_matches_simdutf() {
        for (input, expected, strict_error) in SIMDUTF_VECTORS {
            assert_eq!(to_utf16(input), u16s(expected), "to_utf16({input:02X?})");
            assert_eq!(
                utf16_length(input),
                expected.len(),
                "utf16_length({input:02X?})"
            );
            // WidenToUTF32(ToUTF16(..)) combines valid pairs.
            let mut widened = Vec::new();
            let mut i = 0;
            while i < expected.len() {
                if i + 1 < expected.len()
                    && is_high_surrogate(expected[i])
                    && is_low_surrogate(expected[i + 1])
                {
                    widened.push(
                        0x10000
                            + ((u32::from(expected[i]) - 0xD800) << 10)
                            + (u32::from(expected[i + 1]) - 0xDC00),
                    );
                    i += 2;
                } else {
                    widened.push(u32::from(expected[i]));
                    i += 1;
                }
            }
            assert_eq!(to_utf32(input), widened, "to_utf32({input:02X?})");
            assert_eq!(
                decode_into(input, &mut vec![0; input.len()], true),
                strict_error.map_or(Ok(expected.len()), |position| Err(DecodeError::Malformed {
                    position
                })),
                "decode_into strict ({input:02X?})"
            );
        }
    }

    #[test]
    fn to_utf16_basics() {
        assert_eq!(to_utf16(b""), Vec::<u16>::new());
        assert_eq!(
            to_utf16(CJK_TEXT),
            CJK_CODE_POINTS
                .iter()
                .map(|&c| c as u16)
                .collect::<Vec<_>>()
        );
        assert_eq!(to_utf16(EMOJI), u16s(&[0xD83D, 0xDE00]));
        assert_eq!(utf16_length(EMOJI), 2);
        assert_eq!(utf16_length(b"abc"), 3);
    }

    #[test]
    fn to_utf8_replaces_each_unpaired_surrogate() {
        let fffd: &[u16] = &[0xFFFD];
        assert_eq!(to_utf8(&[], false), Ok(String::new()));
        assert_eq!(to_utf8(&[0x61, 0x4E2D], false), Ok("a\u{4E2D}".to_owned()));
        assert_eq!(
            to_utf8(&[0xD83D, 0xDE00], false),
            Ok("\u{1F600}".to_owned())
        );
        assert_eq!(to_utf8(&[0xD83D], false), Ok("\u{FFFD}".to_owned()));
        assert_eq!(to_utf8(&[0xDC00], false), Ok("\u{FFFD}".to_owned()));
        assert_eq!(
            to_utf8(&[0xD83D, 0xD83D], false),
            Ok("\u{FFFD}\u{FFFD}".to_owned())
        );
        assert_eq!(to_utf8(&[0xD83D, 0x61], false), Ok("\u{FFFD}a".to_owned()));
        assert_eq!(
            to_utf8(&[0xD83D, 0xDE00, 0xDC00], false),
            Ok("\u{1F600}\u{FFFD}".to_owned())
        );
        assert_eq!(to_utf8(fffd, false), Ok("\u{FFFD}".to_owned()));
    }

    #[test]
    fn to_utf8_strict_reports_first_unpaired_surrogate() {
        assert_eq!(
            to_utf8(&[0x61, 0x4E2D, 0xD83D, 0xDE00], true),
            Ok("a\u{4E2D}\u{1F600}".to_owned())
        );
        assert_eq!(
            to_utf8(&[0x61, 0xD83D], true),
            Err(Utf16Error { position: 1 })
        );
        assert_eq!(
            to_utf8(&[0x61, 0xDC00, 0xD83D], true),
            Err(Utf16Error { position: 1 })
        );
        assert_eq!(
            to_utf8(&[0xD83D, 0x41], true),
            Err(Utf16Error { position: 0 })
        );
        let err = to_utf8(&[0xDC00], true).unwrap_err();
        assert_eq!(err.to_string(), "unpaired surrogate at code unit 0");
    }

    #[test]
    fn decode_into_contract() {
        let mut out = [0u16; 16];
        assert_eq!(decode_into(b"", &mut out, false), Ok(0));
        assert_eq!(decode_into(b"", &mut [], true), Ok(0));
        assert_eq!(
            decode_into(EMOJI, &mut [], false),
            Err(DecodeError::CapacityTooSmall)
        );
        assert_eq!(
            decode_into(EMOJI, &mut [0; 3], true),
            Err(DecodeError::CapacityTooSmall)
        );

        let mut out = [0xFFFFu16; 8];
        assert_eq!(decode_into(b"ab\xE4\xB8", &mut out, false), Ok(3));
        assert_eq!(
            out,
            [0x61, 0x62, 0xFFFD, 0xFFFF, 0xFFFF, 0xFFFF, 0xFFFF, 0xFFFF]
        );
        assert_eq!(
            decode_into(b"ab\xE4\xB8", &mut out, true),
            Err(DecodeError::Malformed { position: 2 })
        );
        assert_eq!(decode_into(EMOJI, &mut out, true), Ok(2));
        assert_eq!(&out[..2], &[0xD83D, 0xDE00]);
        assert_eq!(decode_into(b"\xED\xA0\x80", &mut out, false), Ok(3));
        assert_eq!(&out[..3], &[0xFFFD, 0xFFFD, 0xFFFD]);
        assert!(DecodeError::CapacityTooSmall
            .to_string()
            .contains("smaller"));
        assert!(DecodeError::Malformed { position: 7 }
            .to_string()
            .contains("byte 7"));
    }

    #[test]
    fn utf32_round_trips_and_replacements() {
        let all = [
            0x0u32, 0x1, 0x7F, 0x80, 0x7FF, 0x800, 0xD7FF, 0xE000, 0xFFFF, 0x10000, 0x10FFFF,
        ];
        assert_eq!(to_utf32(utf32_to_utf8(&all).as_bytes()), all);
        assert_eq!(
            utf32_to_utf8(&[0xDFFF, 0x110001, 0xFFFFFFFF]),
            "\u{FFFD}\u{FFFD}\u{FFFD}"
        );
        assert_eq!(utf32_to_utf8(&[0x1F600]).as_bytes(), EMOJI);
        // WidenToUTF32(ToUTF16(..)) never emits a surrogate, so to_utf32 cannot either.
        assert!(to_utf32(CJK_TEXT)
            .iter()
            .all(|&c| char::from_u32(c).is_some()));
    }
}
