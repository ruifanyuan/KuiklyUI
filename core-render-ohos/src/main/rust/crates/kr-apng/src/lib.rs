//! APNG chunk parser migrated from `expand/components/apng/ApngParser.h`.
//! Decoding / blending (APNGStructs, PixelMap) stays in C++ until Phase 4b.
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

//! APNG chunk parser, ported from the plain-data parts of
//! `expand/components/apng/ApngParser.h` and `APNGStructs.h`.

pub mod parser;

pub use parser::{
    chunks, crc32, crc32_range, each_chunk, make_chunk_bytes, make_dword_array, parse_apng,
    read_string, sub_buffer, Apng, ApngError, Chunk, Frame, PNG_SIGNATURE,
};
