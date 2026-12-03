/*
 * Tencent is pleased to support the open source community by making KuiklyUI
 * available.
 * Copyright (C) 2026 Tencent. All rights reserved.
 * Licensed under the License of KuiklyUI;
 * you may not use this file except in compliance with the License.
 * You may obtain a copy of the License at
 * https://github.com/Tencent-TDS/KuiklyUI/blob/main/LICENSE
 * Unless required by applicable law or agreed to in writing, software
 * distributed under the License is distributed on an "AS IS" BASIS,
 * WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
 * See the License for the specific language governing permissions and
 * limitations under the License.
 */

//! PNG chunk iteration and APNG frame extraction.
//!
//! Mirrors `parseAPNG` from `ApngParser.h`, including its quirks:
//!
//! * Every chunk other than `IHDR`/`acTL`/`fcTL`/`fdAT`/`IDAT`/`IEND` is kept
//!   verbatim (header, data, CRC) in [`Apng::pre_data_parts`]. `acTL` is consumed
//!   (only `num_plays` is read) and dropped from the rebuilt per-frame streams.
//! * The first `fcTL` pushes the current (still empty) frame, so when an `fcTL`
//!   precedes `IDAT`, `frames[0]` is a placeholder with zero size and no data.
//!   Downstream code must skip frames with `width == 0 || height == 0`, as the
//!   C++ `APNG::DidAddFrame` does.
//! * `acTL.num_frames` is never read; iteration stops at `IEND` or the end of the
//!   buffer, so `frame_count` is the number of collected frames.
//! * `fdAT` sequence numbers are skipped, `fcTL` sequence numbers are kept in
//!   [`Frame::sequence_number`].

use std::fmt;

/// PNG file signature.
pub const PNG_SIGNATURE: [u8; 8] = [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A];

/// Errors reported by [`each_chunk`] and [`parse_apng`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ApngError {
    /// Fewer than 8 bytes, or the leading bytes are not the PNG signature.
    InvalidSignature,
    /// No `acTL` chunk: the buffer is a plain PNG.
    NotAnimated,
    /// A chunk header, body or CRC extends past the end of the buffer.
    /// `offset` is the position of the chunk's length field.
    Truncated {
        /// Position of the chunk length field.
        offset: usize,
    },
    /// The stored CRC of a chunk does not match the computed one.
    CrcMismatch {
        /// Four type bytes of the offending chunk.
        chunk_type: [u8; 4],
        /// Position of the chunk length field.
        offset: usize,
    },
    /// A known chunk is too short for its fixed fields (for example an `fdAT`
    /// without a sequence number, or an `IHDR` shorter than 8 bytes).
    MalformedChunk {
        /// Four type bytes of the offending chunk.
        chunk_type: [u8; 4],
        /// Position of the chunk length field.
        offset: usize,
    },
}

impl fmt::Display for ApngError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ApngError::InvalidSignature => write!(f, "not a PNG buffer"),
            ApngError::NotAnimated => write!(f, "PNG has no acTL chunk"),
            ApngError::Truncated { offset } => {
                write!(f, "chunk at {offset} runs past end of buffer")
            }
            ApngError::CrcMismatch { chunk_type, offset } => write!(
                f,
                "CRC mismatch in {} chunk at {offset}",
                String::from_utf8_lossy(chunk_type)
            ),
            ApngError::MalformedChunk { chunk_type, offset } => write!(
                f,
                "malformed {} chunk at {offset}",
                String::from_utf8_lossy(chunk_type)
            ),
        }
    }
}

impl std::error::Error for ApngError {}

/// One PNG chunk, borrowing its data from the source buffer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Chunk<'a> {
    /// Byte offset of the chunk's length field.
    pub offset: usize,
    /// Length of `data` in bytes.
    pub length: u32,
    /// Four type bytes (ASCII).
    pub chunk_type: [u8; 4],
    /// Chunk payload.
    pub data: &'a [u8],
    /// CRC stored in the chunk (over type + data).
    pub crc: u32,
}

impl Chunk<'_> {
    /// The chunk type as a string (lossy for non-ASCII bytes).
    pub fn type_name(&self) -> String {
        self.chunk_type.iter().map(|&b| b as char).collect()
    }

    /// Total chunk size in bytes including length, type and CRC.
    pub fn total_len(&self) -> usize {
        12 + self.length as usize
    }
}

/// One animation frame: the fields `parseAPNG` collects from an `fcTL` chunk,
/// plus the frame's `IDAT`/`fdAT` payloads.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Frame {
    /// Sequence number of the `fcTL` chunk (not used by the C++ parser).
    pub sequence_number: u32,
    pub width: u32,
    pub height: u32,
    /// `fcTL.x_offset` (`Frame::left` in C++).
    pub x_offset: u32,
    /// `fcTL.y_offset` (`Frame::top` in C++).
    pub y_offset: u32,
    /// Numerator of the frame delay (`fcTL.delay_num`).
    pub delay_num: u16,
    /// Denominator of the frame delay (`fcTL.delay_den`), as stored in the file.
    pub delay_den: u16,
    /// Delay in milliseconds as the C++ computes it: `1000 * num / (den or 100)`,
    /// raised to 16 when the result is 10 or less.
    pub delay_ms: i32,
    pub dispose_op: u8,
    pub blend_op: u8,
    /// Payloads of the frame's `IDAT` chunks (data only) and `fdAT` chunks
    /// (data after the sequence number), in stream order.
    pub data_parts: Vec<Vec<u8>>,
}

impl Frame {
    /// A frame the C++ drops when building images: no size and no data.
    pub fn is_placeholder(&self) -> bool {
        self.width == 0 && self.height == 0 && self.data_parts.is_empty()
    }
}

/// Parsed APNG.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Apng {
    /// `IHDR.width`.
    pub width: u32,
    /// `IHDR.height`.
    pub height: u32,
    /// `acTL.num_plays` (0 = infinite).
    pub num_plays: u32,
    /// Sum of every frame's [`Frame::delay_ms`].
    pub play_time_ms: i32,
    /// `frames.len()`, placeholder frame included.
    pub frame_count: usize,
    /// `IHDR` chunk data, used verbatim (with width/height patched) when
    /// rebuilding per-frame PNG streams.
    pub header_data: Vec<u8>,
    /// Chunks that are neither `IHDR`/`acTL`/`fcTL`/`fdAT`/`IDAT`/`IEND`, each
    /// with its header and CRC, in stream order.
    pub pre_data_parts: Vec<Vec<u8>>,
    /// `IEND` chunk with its header and CRC.
    pub post_data_parts: Vec<Vec<u8>>,
    /// Frames in stream order; `frames[0]` may be a placeholder (see module docs).
    pub frames: Vec<Frame>,
}

impl Apng {
    /// Frames with a non-zero size, i.e. the ones the C++ turns into images.
    pub fn real_frames(&self) -> impl Iterator<Item = &Frame> {
        self.frames.iter().filter(|f| f.width != 0 && f.height != 0)
    }

    /// Builds the standalone PNG for `frame` the way `parseAPNG` does: signature,
    /// `IHDR` with the frame's size, the pre-data chunks, one `IDAT` chunk per
    /// data part, then the post-data chunks. Returns an empty vector when the
    /// frame has no width, like `Frame::SetImageBuffer`.
    pub fn build_frame_png(&self, frame: &Frame) -> Vec<u8> {
        if frame.width == 0 {
            return Vec::new();
        }
        let mut header = self.header_data.clone();
        if header.len() >= 8 {
            header[0..4].copy_from_slice(&frame.width.to_be_bytes());
            header[4..8].copy_from_slice(&frame.height.to_be_bytes());
        }
        let mut out = Vec::new();
        out.extend_from_slice(&PNG_SIGNATURE);
        out.extend_from_slice(&make_chunk_bytes(b"IHDR", &header));
        for part in &self.pre_data_parts {
            out.extend_from_slice(part);
        }
        for part in &frame.data_parts {
            out.extend_from_slice(&make_chunk_bytes(b"IDAT", part));
        }
        for part in &self.post_data_parts {
            out.extend_from_slice(part);
        }
        out
    }
}

const CRC_TABLE: [u32; 256] = build_crc_table();

const fn build_crc_table() -> [u32; 256] {
    let mut table = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        let mut c = i as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 != 0 {
                0xEDB8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
            k += 1;
        }
        table[i] = c;
        i += 1;
    }
    table
}

/// CRC-32 (PNG polynomial `0xEDB88320`, reflected, inverted) over all of `bytes`.
pub fn crc32(bytes: &[u8]) -> u32 {
    crc32_range(bytes, 0, bytes.len())
}

/// CRC-32 over `bytes[start..start + length]`. The range is clamped to the
/// buffer, like the C++ would read past its end.
pub fn crc32_range(bytes: &[u8], start: usize, length: usize) -> u32 {
    let end = start.saturating_add(length).min(bytes.len());
    let mut crc = !0u32;
    for &b in &bytes[start.min(end)..end] {
        crc = (crc >> 8) ^ CRC_TABLE[((crc ^ u32::from(b)) & 0xFF) as usize];
    }
    !crc
}

fn get_uint32(bytes: &[u8], offset: usize) -> Result<u32, ApngError> {
    let slice = bytes
        .get(offset..offset + 4)
        .ok_or(ApngError::Truncated { offset })?;
    Ok(u32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn get_uint16(bytes: &[u8], offset: usize) -> Result<u16, ApngError> {
    let slice = bytes
        .get(offset..offset + 2)
        .ok_or(ApngError::Truncated { offset })?;
    Ok(u16::from_be_bytes([slice[0], slice[1]]))
}

fn get_uint8(bytes: &[u8], offset: usize) -> Result<u8, ApngError> {
    bytes
        .get(offset)
        .copied()
        .ok_or(ApngError::Truncated { offset })
}

/// `readString`: `length` bytes from `offset` as a string.
pub fn read_string(bytes: &[u8], offset: usize, length: usize) -> Result<String, ApngError> {
    let slice = bytes
        .get(offset..offset + length)
        .ok_or(ApngError::Truncated { offset })?;
    Ok(String::from_utf8_lossy(slice).into_owned())
}

/// `subBuffer`: a copy of `bytes[start..start + length]`.
pub fn sub_buffer(bytes: &[u8], start: usize, length: usize) -> Result<Vec<u8>, ApngError> {
    bytes
        .get(start..start + length)
        .map(<[u8]>::to_vec)
        .ok_or(ApngError::Truncated { offset: start })
}

/// `makeChunkBytes`: length, type, data and CRC for one chunk.
pub fn make_chunk_bytes(chunk_type: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(12 + data.len());
    bytes.extend_from_slice(&(data.len() as u32).to_be_bytes());
    bytes.extend_from_slice(chunk_type);
    bytes.extend_from_slice(data);
    let crc = crc32_range(&bytes, 4, 4 + data.len());
    bytes.extend_from_slice(&crc.to_be_bytes());
    bytes
}

/// `makeDWordArray`: a big-endian `u32`.
pub fn make_dword_array(value: u32) -> [u8; 4] {
    value.to_be_bytes()
}

/// `eachChunk`: visits every chunk starting after the 8-byte signature, in
/// order. Stops when `callback` returns `Ok(false)`, after `IEND`, or at the end
/// of the buffer. Verifies each chunk's CRC and that it fits in the buffer.
pub fn each_chunk<'a>(
    bytes: &'a [u8],
    mut callback: impl FnMut(Chunk<'a>) -> Result<bool, ApngError>,
) -> Result<(), ApngError> {
    let mut offset = 8;
    while offset < bytes.len() {
        let length = get_uint32(bytes, offset)? as usize;
        let mut chunk_type = [0u8; 4];
        for (i, slot) in chunk_type.iter_mut().enumerate() {
            *slot =
                get_uint8(bytes, offset + 4 + i).map_err(|_| ApngError::Truncated { offset })?;
        }
        let data_start = offset + 8;
        let data_end = data_start
            .checked_add(length)
            .ok_or(ApngError::Truncated { offset })?;
        let data = bytes
            .get(data_start..data_end)
            .ok_or(ApngError::Truncated { offset })?;
        let crc = get_uint32(bytes, data_end).map_err(|_| ApngError::Truncated { offset })?;
        if crc != crc32_range(bytes, offset + 4, 4 + length) {
            return Err(ApngError::CrcMismatch { chunk_type, offset });
        }
        let chunk = Chunk {
            offset,
            length: length as u32,
            chunk_type,
            data,
            crc,
        };
        offset = data_end + 4;
        if !callback(chunk)? || chunk_type == *b"IEND" {
            break;
        }
    }
    Ok(())
}

/// [`each_chunk`] collecting every chunk into a vector.
pub fn chunks(bytes: &[u8]) -> Result<Vec<Chunk<'_>>, ApngError> {
    let mut chunks = Vec::new();
    each_chunk(bytes, |chunk| {
        chunks.push(chunk);
        Ok(true)
    })?;
    Ok(chunks)
}

/// `parseAPNG`: extracts dimensions, `acTL.num_plays`, every frame's `fcTL`
/// fields and its `IDAT`/`fdAT` payloads. Returns owned data; see the module
/// docs for the placeholder-frame and `pre_data_parts` quirks.
///
/// A buffer that is not a PNG is [`ApngError::InvalidSignature`]; a PNG without
/// `acTL` is [`ApngError::NotAnimated`] (the C++ reports `isAPNG = false`).
pub fn parse_apng(bytes: &[u8]) -> Result<Apng, ApngError> {
    if bytes.len() < 8 || bytes[..8] != PNG_SIGNATURE {
        return Err(ApngError::InvalidSignature);
    }

    let mut is_animated = false;
    each_chunk(bytes, |chunk| {
        is_animated = chunk.chunk_type == *b"acTL";
        Ok(!is_animated)
    })?;
    if !is_animated {
        return Err(ApngError::NotAnimated);
    }

    let mut apng = Apng::default();
    let mut frame = Frame::default();
    each_chunk(bytes, |chunk| {
        let data = chunk.data;
        let malformed = |chunk_type: &[u8; 4]| ApngError::MalformedChunk {
            chunk_type: *chunk_type,
            offset: chunk.offset,
        };
        match &chunk.chunk_type {
            b"IHDR" => {
                if data.len() < 8 {
                    return Err(malformed(b"IHDR"));
                }
                apng.header_data = data.to_vec();
                apng.width = get_uint32(data, 0)?;
                apng.height = get_uint32(data, 4)?;
            }
            b"acTL" => {
                if data.len() < 8 {
                    return Err(malformed(b"acTL"));
                }
                apng.num_plays = get_uint32(data, 4)?;
            }
            b"fcTL" => {
                if data.len() < 26 {
                    return Err(malformed(b"fcTL"));
                }
                // The C++ pushes the frame being built before reading the
                // chunk, so the first fcTL yields an empty placeholder.
                apng.frames.push(std::mem::take(&mut frame));
                frame.sequence_number = get_uint32(data, 0)?;
                frame.width = get_uint32(data, 4)?;
                frame.height = get_uint32(data, 8)?;
                frame.x_offset = get_uint32(data, 12)?;
                frame.y_offset = get_uint32(data, 16)?;
                frame.delay_num = get_uint16(data, 20)?;
                frame.delay_den = get_uint16(data, 22)?;
                let delay_den = if frame.delay_den == 0 {
                    100
                } else {
                    frame.delay_den
                };
                frame.delay_ms = 1000 * i32::from(frame.delay_num) / i32::from(delay_den);
                if frame.delay_ms <= 10 {
                    frame.delay_ms = 16;
                }
                apng.play_time_ms += frame.delay_ms;
                frame.dispose_op = get_uint8(data, 24)?;
                frame.blend_op = get_uint8(data, 25)?;
            }
            b"fdAT" => {
                if chunk.length < 4 {
                    return Err(malformed(b"fdAT"));
                }
                frame.data_parts.push(data[4..].to_vec());
            }
            b"IDAT" => frame.data_parts.push(data.to_vec()),
            b"IEND" => {
                apng.post_data_parts
                    .push(bytes[chunk.offset..chunk.offset + chunk.total_len()].to_vec());
            }
            _ => apng
                .pre_data_parts
                .push(bytes[chunk.offset..chunk.offset + chunk.total_len()].to_vec()),
        }
        Ok(true)
    })?;
    apng.frames.push(frame);
    apng.frame_count = apng.frames.len();
    Ok(apng)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `(seq, width, height, x, y, delay_num, delay_den, dispose, blend)`.
    fn fctl(fields: (u32, u32, u32, u32, u32, u16, u16, u8, u8)) -> Vec<u8> {
        let (seq, width, height, x, y, delay_num, delay_den, dispose, blend) = fields;
        let mut data = Vec::new();
        for word in [seq, width, height, x, y] {
            data.extend_from_slice(&make_dword_array(word));
        }
        data.extend_from_slice(&delay_num.to_be_bytes());
        data.extend_from_slice(&delay_den.to_be_bytes());
        data.push(dispose);
        data.push(blend);
        make_chunk_bytes(b"fcTL", &data)
    }

    fn fdat(seq: u32, payload: &[u8]) -> Vec<u8> {
        let mut data = make_dword_array(seq).to_vec();
        data.extend_from_slice(payload);
        make_chunk_bytes(b"fdAT", &data)
    }

    fn ihdr() -> Vec<u8> {
        let mut data = make_dword_array(2).to_vec();
        data.extend_from_slice(&make_dword_array(1));
        data.extend_from_slice(&[8, 6, 0, 0, 0]);
        make_chunk_bytes(b"IHDR", &data)
    }

    fn actl(num_frames: u32, num_plays: u32) -> Vec<u8> {
        let mut data = make_dword_array(num_frames).to_vec();
        data.extend_from_slice(&make_dword_array(num_plays));
        make_chunk_bytes(b"acTL", &data)
    }

    /// 2x1 APNG with two fcTL frames: frame 1 carries the IDAT, frame 2 an fdAT.
    fn sample() -> Vec<u8> {
        let mut bytes = PNG_SIGNATURE.to_vec();
        bytes.extend_from_slice(&ihdr());
        bytes.extend_from_slice(&actl(2, 3));
        bytes.extend_from_slice(&fctl((0, 2, 1, 0, 0, 1, 10, 0, 0)));
        bytes.extend_from_slice(&make_chunk_bytes(b"IDAT", b"a"));
        bytes.extend_from_slice(&fctl((1, 1, 1, 1, 0, 0, 0, 1, 0)));
        bytes.extend_from_slice(&fdat(2, b"bb"));
        bytes.extend_from_slice(&make_chunk_bytes(b"IEND", b""));
        bytes
    }

    #[test]
    fn crc32_matches_reference_vector() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(crc32(b""), 0);
        assert_eq!(crc32_range(b"xxxx123456789", 4, 9), 0xCBF4_3926);
        assert_eq!(crc32_range(b"123456789", 4, 100), crc32(b"56789"));
    }

    #[test]
    fn dword_array_is_big_endian() {
        assert_eq!(make_dword_array(0x0102_0304), [0x01, 0x02, 0x03, 0x04]);
    }

    #[test]
    fn helpers_round_trip() {
        let bytes = [
            0x00, 0x00, 0x00, 0x05, b'I', b'H', b'D', b'R', 1, 2, 3, 4, 5, 0xAA, 0xBB, 0xCC, 0xDD,
        ];
        assert_eq!(read_string(&bytes, 4, 4).unwrap(), "IHDR");
        assert_eq!(sub_buffer(&bytes, 8, 5).unwrap(), vec![1, 2, 3, 4, 5]);
        assert_eq!(
            read_string(&bytes, 4, 20),
            Err(ApngError::Truncated { offset: 4 })
        );
        assert_eq!(
            sub_buffer(&bytes, 20, 1),
            Err(ApngError::Truncated { offset: 20 })
        );
    }

    #[test]
    fn make_chunk_bytes_layout() {
        let chunk = make_chunk_bytes(b"IDAT", b"abc");
        assert_eq!(&chunk[0..4], &[0, 0, 0, 3]);
        assert_eq!(&chunk[4..8], b"IDAT");
        assert_eq!(&chunk[8..11], b"abc");
        assert_eq!(&chunk[11..15], &crc32(&chunk[4..11]).to_be_bytes());
        assert_eq!(chunk.len(), 15);
    }

    #[test]
    fn each_chunk_visits_all_chunks_until_iend() {
        let bytes = sample();
        let names: Vec<String> = chunks(&bytes)
            .unwrap()
            .iter()
            .map(|c| c.type_name())
            .collect();
        assert_eq!(
            names,
            ["IHDR", "acTL", "fcTL", "IDAT", "fcTL", "fdAT", "IEND"].map(String::from)
        );

        let mut bytes = PNG_SIGNATURE.to_vec();
        bytes.extend_from_slice(&make_chunk_bytes(b"IEND", b""));
        let all = chunks(&bytes).unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].chunk_type, *b"IEND");
        assert_eq!(all[0].total_len(), 12);

        // Callback returning false stops iteration early.
        let mut seen = 0;
        each_chunk(&sample(), |_| {
            seen += 1;
            Ok(false)
        })
        .unwrap();
        assert_eq!(seen, 1);
        assert_eq!(
            each_chunk(&sample(), |_| Err(ApngError::NotAnimated)),
            Err(ApngError::NotAnimated)
        );
    }

    #[test]
    fn each_chunk_rejects_truncation_and_bad_crc() {
        let bytes = sample();
        let truncated = &bytes[..bytes.len() - 5];
        assert_eq!(
            each_chunk(truncated, |_| Ok(true)),
            Err(ApngError::Truncated {
                offset: bytes.len() - 12
            })
        );
        assert_eq!(each_chunk(&PNG_SIGNATURE, |_| Ok(true)), Ok(()));
        assert_eq!(each_chunk(&PNG_SIGNATURE[..7], |_| Ok(true)), Ok(()));

        let mut corrupted = sample();
        let idat_data = bytes.windows(4).position(|w| w == b"IDAT").unwrap() + 4;
        corrupted[idat_data] ^= 0xFF;
        assert_eq!(
            each_chunk(&corrupted, |_| Ok(true)),
            Err(ApngError::CrcMismatch {
                chunk_type: *b"IDAT",
                offset: idat_data - 8
            })
        );
    }

    #[test]
    fn parse_apng_matches_cpp_layout() {
        let bytes = sample();
        let apng = parse_apng(&bytes).unwrap();
        assert_eq!((apng.width, apng.height), (2, 1));
        assert_eq!(apng.num_plays, 3);
        assert_eq!(apng.header_data.len(), 13);
        assert_eq!(apng.frame_count, 3);

        // Placeholder pushed by the first fcTL, exactly like the C++.
        assert!(apng.frames[0].is_placeholder());

        let first = &apng.frames[1];
        assert_eq!(first.sequence_number, 0);
        assert_eq!(
            (first.width, first.height, first.x_offset, first.y_offset),
            (2, 1, 0, 0)
        );
        assert_eq!(
            (first.delay_num, first.delay_den, first.delay_ms),
            (1, 10, 100)
        );
        assert_eq!((first.dispose_op, first.blend_op), (0, 0));
        assert_eq!(first.data_parts, [b"a".to_vec()]);

        let second = &apng.frames[2];
        assert_eq!(second.sequence_number, 1);
        assert_eq!(
            (
                second.width,
                second.height,
                second.x_offset,
                second.y_offset
            ),
            (1, 1, 1, 0)
        );
        // delay_den 0 becomes 100 -> 0 ms -> clamped up to 16 ms.
        assert_eq!(
            (second.delay_num, second.delay_den, second.delay_ms),
            (0, 0, 16)
        );
        assert_eq!((second.dispose_op, second.blend_op), (1, 0));
        assert_eq!(second.data_parts, [b"bb".to_vec()]);
        assert_eq!(apng.play_time_ms, 116);

        // Unknown chunks land in preDataParts, IEND in postDataParts, verbatim.
        assert!(apng.pre_data_parts.is_empty());
        assert_eq!(apng.post_data_parts, [make_chunk_bytes(b"IEND", b"")]);
        assert_eq!(apng.real_frames().count(), 2);
    }

    #[test]
    fn build_frame_png_produces_a_parseable_png() {
        let apng = parse_apng(&sample()).unwrap();
        assert!(apng.build_frame_png(&apng.frames[0]).is_empty());

        let png = apng.build_frame_png(&apng.frames[2]);
        assert_eq!(&png[..8], &PNG_SIGNATURE);
        let all = chunks(&png).unwrap();
        let names: Vec<String> = all.iter().map(|c| c.type_name()).collect();
        assert_eq!(names, ["IHDR", "IDAT", "IEND"].map(String::from));
        assert_eq!(&all[0].data[..8], &[0, 0, 0, 1, 0, 0, 0, 1]);
        assert_eq!(all[1].data, b"bb");
    }

    #[test]
    fn unknown_chunks_are_kept_verbatim_in_pre_data_parts() {
        let phys = make_chunk_bytes(b"pHYs", &[0, 0, 0, 1, 0, 0, 0, 1, 1]);
        let mut bytes = PNG_SIGNATURE.to_vec();
        bytes.extend_from_slice(&ihdr());
        bytes.extend_from_slice(&phys);
        bytes.extend_from_slice(&actl(1, 0));
        bytes.extend_from_slice(&fctl((0, 2, 1, 0, 0, 1, 10, 0, 0)));
        bytes.extend_from_slice(&make_chunk_bytes(b"IDAT", b"a"));
        bytes.extend_from_slice(&make_chunk_bytes(b"IEND", b""));
        let apng = parse_apng(&bytes).unwrap();
        assert_eq!(apng.pre_data_parts, [phys]);
        assert_eq!(apng.frame_count, 2);
        assert_eq!(apng.frames[1].data_parts, [b"a".to_vec()]);
        assert_eq!(apng.play_time_ms, 100);
    }

    #[test]
    fn parse_apng_errors() {
        let bytes = sample();
        assert_eq!(parse_apng(&bytes[..7]), Err(ApngError::InvalidSignature));
        let mut bad_signature = bytes.clone();
        bad_signature[0] = 0x88;
        assert_eq!(parse_apng(&bad_signature), Err(ApngError::InvalidSignature));
        // A bare signature has no chunks, hence no acTL.
        assert_eq!(parse_apng(&PNG_SIGNATURE), Err(ApngError::NotAnimated));

        // Drop acTL: still a PNG, but not animated.
        let mut plain = PNG_SIGNATURE.to_vec();
        plain.extend_from_slice(&ihdr());
        plain.extend_from_slice(&make_chunk_bytes(b"IDAT", b"a"));
        plain.extend_from_slice(&make_chunk_bytes(b"IEND", b""));
        assert_eq!(parse_apng(&plain), Err(ApngError::NotAnimated));

        assert_eq!(
            parse_apng(&bytes[..bytes.len() - 5]),
            Err(ApngError::Truncated {
                offset: bytes.len() - 12
            })
        );

        let mut corrupted = bytes.clone();
        // Flip a bit in the stored IEND CRC.
        let iend_crc_end = corrupted.len() - 1;
        corrupted[iend_crc_end] ^= 0x01;
        assert_eq!(
            parse_apng(&corrupted),
            Err(ApngError::CrcMismatch {
                chunk_type: *b"IEND",
                offset: corrupted.len() - 12
            })
        );

        // fdAT shorter than its sequence number.
        let mut short_fdat = PNG_SIGNATURE.to_vec();
        short_fdat.extend_from_slice(&ihdr());
        short_fdat.extend_from_slice(&actl(1, 0));
        short_fdat.extend_from_slice(&fctl((0, 2, 1, 0, 0, 1, 10, 0, 0)));
        short_fdat.extend_from_slice(&make_chunk_bytes(b"fdAT", b""));
        assert_eq!(
            parse_apng(&short_fdat),
            Err(ApngError::MalformedChunk {
                chunk_type: *b"fdAT",
                offset: short_fdat.len() - 12
            })
        );
    }
}
