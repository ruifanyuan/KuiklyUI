/*
 * Tencent is pleased to support the open source community by making KuiklyUI
 * available.
 * Copyright (C) 2026 Tencent. All rights reserved.
 * Licensed under the KuiklyUI License;
 * you may not use this file except in compliance with the License.
 * You may obtain a copy of the License at
 * https://github.com/Tencent-TDS/KuiklyUI/blob/main/LICENSE
 * Unless required by applicable law or agreed to in writing, software
 * distributed under the License is distributed on an "AS IS" BASIS,
 * WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
 * See the License for the specific language governing permissions and
 * limitations under the License.
 */

//! Port of `expand/components/input/KRTextEditorCommon.{h,cpp}`: the state
//! shared by the `ARKUI_NODE_TEXT_EDITOR` views, the styled string /
//! paragraph / span style builders, the raw <-> flat text mapping used after
//! user edits, the selection mapping, the text length maths and the
//! `textInputState` payload.

use std::os::raw::c_void;
use std::ptr;

use kr_core::callback::RenderCallback;
use kr_ffi::bindings::arkui::*;
use kr_json::Json;

use super::{c_text, run_text_post_processor, text_editor_api, NO_COMPOSITION};
use crate::node::{self, Node};

/// `OH_ArkUI_TextEditorStyledStringController *` (main thread only).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Controller(pub *mut OH_ArkUI_TextEditorStyledStringController);

// The controller is only ever touched on the main thread; the view holding
// it must still be `Send` for the render spine.
unsafe impl Send for Controller {}

/// `kDefaultLineHeightMultiplier`.
const DEFAULT_LINE_HEIGHT_MULTIPLIER: f32 = 1.4;
/// `kDescriptorReadBufferSize`: `GetString` reads into a fixed buffer (the
/// probe-then-alloc pattern leaves the SDK descriptor in a bad state).
const DESCRIPTOR_READ_BUFFER_SIZE: usize = 8192;

/// The image span placeholder in the ArkUI flat text (one ASCII space).
pub const IMAGE_SPAN_PLACEHOLDER: char = ' ';

/// `KRTextEditorState::KRImageSpanRecord`: one image span in the node.
///
/// `flat_offset` is the byte offset of its placeholder space in the ArkUI
/// flat text, `utf16_offset` the UTF-16 code unit offset (selections are in
/// UTF-16 units) and `raw_literal` its text in the raw text (`"[smile]"`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ImageSpanRecord {
    pub flat_offset: usize,
    pub utf16_offset: u32,
    pub raw_literal: String,
}

/// The styling half of `KRTextEditorState` (cheap to copy out of the locked
/// state before touching ArkUI).
#[derive(Clone, Debug, PartialEq)]
pub struct EditorStyle {
    /// fp; 15 like the legacy view.
    pub font_size: f32,
    pub font_weight: ArkUI_FontWeight,
    pub font_color: u32,
    pub text_align: ArkUI_TextAlignment,
    pub placeholder_text: String,
    pub placeholder_color: u32,
    pub placeholder_color_set: bool,
    /// vp; `<= 0` means "not set" and the value is derived from the font size.
    pub line_height: f32,
    pub line_height_set: bool,
    /// The controller bound to the node (`NODE_TEXT_EDITOR_STYLED_STRING_CONTROLLER`).
    pub controller: Option<Controller>,
}

impl Default for EditorStyle {
    fn default() -> Self {
        EditorStyle {
            font_size: 15.0,
            font_weight: ArkUI_FontWeight_ARKUI_FONT_WEIGHT_NORMAL,
            font_color: 0xFF000000,
            text_align: ArkUI_TextAlignment_ARKUI_TEXT_ALIGNMENT_START,
            placeholder_text: String::new(),
            placeholder_color: 0x66000000,
            placeholder_color_set: false,
            line_height: 0.0,
            line_height_set: false,
            controller: None,
        }
    }
}

/// The callbacks a view registers (`KRRenderCallback` members).
#[derive(Clone, Default)]
pub struct EditorCallbacks {
    pub text_did_change: Option<RenderCallback>,
    pub input_focus: Option<RenderCallback>,
    pub input_blur: Option<RenderCallback>,
    pub input_return: Option<RenderCallback>,
    pub text_length_beyond_limit: Option<RenderCallback>,
    pub keyboard_height_changed: Option<RenderCallback>,
    pub text_input_state_change: Option<RenderCallback>,
    pub selection_change: Option<RenderCallback>,
}

/// `KRTextEditorState`.
#[derive(Clone, Debug, PartialEq)]
pub struct TextEditorState {
    pub style: EditorStyle,
    pub selection_color: u32,
    pub selection_color_set: bool,
    pub focusable: bool,
    pub max_length: i32,
    pub length_limit_type: i32,
    pub length_input_filter: bool,
    pub drag_entered: bool,
    pub auto_hide_keyboard_on_ime_action: bool,
    /// A text change happened before `textDidChange` was registered; the
    /// event is replayed when the registration arrives.
    pub pending_text_did_change: bool,
    pub pending_text_input_state_change: bool,
    /// Suppresses `textDidChange` / `textInputStateChange` / `selectionChange`
    /// while the view itself writes text or a selection (Android
    /// `isSettingTextInputState`, iOS `_ignoreTextDidChanged`).
    pub is_setting_text_input_state: bool,
    /// The text currently set on the node (raw text).
    pub cached_text: String,
    /// The authoritative image span map of the node's flat text.
    pub image_spans: Vec<ImageSpanRecord>,
    /// Last `returnKeyType` set, echoed back as `ime_action`.
    pub enter_key_type: ArkUI_EnterKeyType,
    /// `KRConfig::GetAssetsDir()` snapshot (resource root for emoji paths).
    pub assets_dir: String,
}

impl Default for TextEditorState {
    fn default() -> Self {
        TextEditorState {
            style: EditorStyle::default(),
            selection_color: 0xFF1A7AFF,
            selection_color_set: false,
            focusable: true,
            max_length: -1,
            length_limit_type: super::LENGTH_LIMIT_UNSET,
            length_input_filter: false,
            drag_entered: false,
            auto_hide_keyboard_on_ime_action: false,
            pending_text_did_change: false,
            pending_text_input_state_change: false,
            is_setting_text_input_state: false,
            cached_text: String::new(),
            image_spans: Vec::new(),
            enter_key_type: ArkUI_EnterKeyType_ARKUI_ENTER_KEY_TYPE_DONE,
            assets_dir: String::new(),
        }
    }
}

// ---------------------------------------------------------------------------
// Text length (same algorithm as the legacy KRTextFieldView)
// ---------------------------------------------------------------------------

/// `GetUTF8ByteLengthOfFirstCharacter`: the length class of a leading byte.
pub fn utf8_byte_length_of_first_char(c: u8) -> usize {
    if c & 0x80 == 0 {
        1
    } else if c & 0xE0 == 0xC0 {
        2
    } else if c & 0xF0 == 0xE0 {
        3
    } else {
        4
    }
}

/// `GetUTF8ByteLengthOfCodePoint`.
pub fn utf8_byte_length_of_code_point(code_point: u32) -> usize {
    if code_point <= 0x7F {
        1
    } else if code_point <= 0x7FF {
        2
    } else if code_point <= 0xFFFF {
        3
    } else {
        4
    }
}

/// `GetVisualWidthOfCodePoint`: 1 for ASCII and zero-width characters, 2
/// for everything else.
pub fn visual_width_of_code_point(code_point: u32) -> i32 {
    if code_point < 128 {
        return 1;
    }
    if (0x200B..=0x200D).contains(&code_point) || code_point == 0xFEFF {
        return 1;
    }
    2
}

/// `GetUTF16Length`: UTF-16 code units of a UTF-8 string (a 4-byte
/// sequence counts as 2).
pub fn utf16_length(text: &str) -> usize {
    let bytes = text.as_bytes();
    let (mut i, mut u16) = (0, 0);
    while i < bytes.len() {
        let len = utf8_byte_length_of_first_char(bytes[i]);
        u16 += if len >= 4 { 2 } else { 1 };
        i += len;
    }
    u16
}

/// `GetUTF8ByteCount`: bytes covering `u16_count` UTF-16 units from `u8_start`.
pub fn utf8_byte_count(text: &str, u8_start: usize, u16_count: usize) -> usize {
    let bytes = text.as_bytes();
    let (mut u8_index, mut u16_index) = (u8_start, 0);
    while u16_index < u16_count && u8_index < bytes.len() {
        let byte_length = utf8_byte_length_of_first_char(bytes[u8_index]);
        u8_index += byte_length;
        u16_index += if byte_length >= 4 { 2 } else { 1 };
    }
    u8_index - u8_start
}

/// `CalculateTextLength(length_limit_type, text, rm_start, rm_end)`.
pub fn calculate_text_length(length_limit_type: i32, text: &str, rm_start: usize, rm_end: usize) -> i32 {
    match length_limit_type {
        // BYTE
        0 => {
            let mut size = text.len();
            if rm_end > rm_start {
                let byte_count_to_start = utf8_byte_count(text, 0, rm_start);
                size -= utf8_byte_count(text, byte_count_to_start, rm_end - rm_start);
            }
            size as i32
        }
        // CHARACTER (code points)
        1 => {
            let points = kr_codec::utf::to_utf32(text.as_bytes());
            let mut size = points.len();
            if rm_end > rm_start {
                let (mut u32_index, mut u16_index) = (0, 0);
                while u16_index < rm_start && u32_index < size {
                    u16_index += if points[u32_index] > 0xFFFF { 2 } else { 1 };
                    u32_index += 1;
                }
                let u32_start = u32_index;
                while u16_index < rm_end && u32_index < size {
                    u16_index += if points[u32_index] > 0xFFFF { 2 } else { 1 };
                    u32_index += 1;
                }
                size -= u32_index - u32_start;
            }
            size as i32
        }
        // VISUAL_WIDTH
        2 => {
            let points = kr_codec::utf::to_utf32(text.as_bytes());
            let mut visual_width = 0;
            let mut u16_index = 0;
            for &code_point in &points {
                if u16_index < rm_start || u16_index >= rm_end {
                    visual_width += visual_width_of_code_point(code_point);
                }
                u16_index += if code_point > 0xFFFF { 2 } else { 1 };
            }
            visual_width
        }
        _ => 0,
    }
}

/// `CalculateRenderedTextLength`: BYTE counts the raw text; CHARACTER /
/// VISUAL_WIDTH count the rendered text where an image span is 1 / 2.
pub fn calculate_rendered_text_length(length_limit_type: i32, image_spans: &[ImageSpanRecord], text: &str) -> i32 {
    if length_limit_type == 0 || image_spans.is_empty() {
        return calculate_text_length(length_limit_type, text, 0, 0);
    }
    if length_limit_type == 1 || length_limit_type == 2 {
        let mut length = calculate_text_length(length_limit_type, text, 0, 0);
        for span in image_spans {
            if span.raw_literal.is_empty() {
                continue;
            }
            length -= calculate_text_length(length_limit_type, &span.raw_literal, 0, 0);
            length += if length_limit_type == 1 { 1 } else { 2 };
        }
        return length;
    }
    calculate_text_length(length_limit_type, text, 0, 0)
}

/// `CalculateCandidateRenderedTextLength`: the rendered length of `text`
/// after the input post processor ran on it (controlled writes).
pub fn calculate_candidate_rendered_text_length(length_limit_type: i32, text: &str) -> i32 {
    if length_limit_type == 0 {
        return calculate_text_length(length_limit_type, text, 0, 0);
    }
    let Some(spans) = run_text_post_processor(text) else {
        return calculate_text_length(length_limit_type, text, 0, 0);
    };
    let mut length = 0;
    for span in &spans {
        if !span.is_image {
            length += calculate_text_length(length_limit_type, &span.text_or_src, 0, 0);
        } else if length_limit_type == 1 {
            length += 1;
        } else if length_limit_type == 2 {
            length += 2;
        }
    }
    length
}

/// `CalculateTruncateIndex`: the byte index keeping at most `keep` units.
pub fn calculate_truncate_index(length_limit_type: i32, text: &str, keep: usize) -> usize {
    let bytes = text.as_bytes();
    match length_limit_type {
        // BYTE
        0 => {
            let mut byte_index = 0;
            while byte_index < bytes.len() {
                let point_bytes = utf8_byte_length_of_first_char(bytes[byte_index]);
                if byte_index + point_bytes > keep {
                    break;
                }
                byte_index += point_bytes;
            }
            byte_index
        }
        // CHARACTER
        1 => {
            let mut byte_index = 0;
            for _ in 0..keep {
                if byte_index >= bytes.len() {
                    break;
                }
                byte_index += utf8_byte_length_of_first_char(bytes[byte_index]);
            }
            byte_index
        }
        // VISUAL_WIDTH
        2 => {
            let points = kr_codec::utf::to_utf32(bytes);
            let (mut visual_width, mut byte_index) = (0, 0);
            for &point in &points {
                let char_width = visual_width_of_code_point(point);
                if visual_width + char_width as usize > keep {
                    break;
                }
                visual_width += char_width as usize;
                byte_index += utf8_byte_length_of_code_point(point);
            }
            byte_index
        }
        _ => 0,
    }
}

/// `FilterSource`: truncates `source` (a C buffer in C++) so that it fits
/// `max_length` next to `dest` minus the replaced range. Returns whether a
/// truncation happened.
pub fn filter_source(
    source: &mut String,
    dest: &str,
    d_start: usize,
    d_end: usize,
    max_length: i32,
    length_limit_type: i32,
) -> bool {
    if source.is_empty() {
        // quick return for deletion
        return false;
    }
    let keep = max_length - calculate_text_length(length_limit_type, dest, d_start, d_end);
    if keep >= calculate_text_length(length_limit_type, source, 0, 0) {
        return false; // keep original
    } else if keep <= 0 {
        // need to block
        source.clear();
        return true;
    }
    // need to truncate
    let index = calculate_truncate_index(length_limit_type, source, keep as usize);
    source.truncate(index);
    true
}

// ---------------------------------------------------------------------------
// Raw <-> flat mapping
//
// The text the business holds is the raw shortcode text ("[smile]a"); ArkUI
// flattens every image span to one ASCII space when read back (" a"). The
// view keeps an authoritative map (image_spans) built when the styled string
// is written and shifts it after every user edit, so the raw text can be
// rebuilt without any pattern matching (the iOS side gets the same from
// NSTextStorage for free).
// ---------------------------------------------------------------------------

/// `SnapToUtf8CharStart`: moves `pos` left onto a UTF-8 leading byte.
pub fn snap_to_utf8_char_start(s: &str, mut pos: usize) -> usize {
    let bytes = s.as_bytes();
    while pos > 0 && pos < bytes.len() {
        // continuation bytes are 10xxxxxx
        if bytes[pos] & 0xC0 != 0x80 {
            break;
        }
        pos -= 1;
    }
    pos
}

fn char_byte_len(c: u8) -> usize {
    if c < 0xC0 {
        1 // ASCII, or a stray continuation byte: advance by one
    } else if c < 0xE0 {
        2
    } else if c < 0xF0 {
        3
    } else {
        4
    }
}

fn utf16_cursor_to_utf8_byte_offset(s: &str, utf16_cursor: u32) -> usize {
    let bytes = s.as_bytes();
    let (mut byte_idx, mut utf16_idx) = (0usize, 0u32);
    while byte_idx < bytes.len() && utf16_idx < utf16_cursor {
        let char_byte_len = char_byte_len(bytes[byte_idx]);
        let char_utf16_len = if char_byte_len >= 4 { 2 } else { 1 };
        if utf16_idx + char_utf16_len > utf16_cursor {
            break;
        }
        byte_idx += char_byte_len;
        utf16_idx += char_utf16_len;
    }
    snap_to_utf8_char_start(s, byte_idx)
}

/// `RebuildRawByMergingImageSpans`: one pass over the flat text replacing
/// every recorded placeholder with its raw literal (O(N + M)).
fn rebuild_raw_by_merging_image_spans(flat: &str, spans: &[ImageSpanRecord]) -> String {
    let mut raw = String::with_capacity(flat.len());
    let mut cursor = 0;
    for span in spans {
        if span.raw_literal.is_empty() || span.flat_offset >= flat.len() || span.flat_offset < cursor {
            continue;
        }
        raw.push_str(&flat[cursor..span.flat_offset]);
        raw.push_str(&span.raw_literal);
        cursor = span.flat_offset + 1; // past the placeholder space
    }
    raw.push_str(&flat[cursor..]);
    raw
}

/// `ReconstructRawFromFlat`: rebuilds the raw text from the ArkUI flat text
/// after an edit and shifts the image span map accordingly.
///
/// Steps: A) find the changed range with lcp / lcs, or anchor on the
/// collapsed caret for a pure deletion (several consecutive placeholders
/// are otherwise indistinguishable); B) spans before the range survive
/// unchanged, spans after it shift by `new_e - prev_e`, spans inside it are
/// swallowed; C) the raw text is rebuilt from `new_flat` and the surviving
/// spans; D) the UTF-16 offsets of the surviving spans are recomputed.
pub fn reconstruct_raw_from_flat(
    prev_image_spans: &[ImageSpanRecord],
    prev_flat: &str,
    new_flat: &str,
    new_flat_selection_start: u32,
    new_flat_selection_end: u32,
    out_new_image_spans: &mut Vec<ImageSpanRecord>,
) -> String {
    out_new_image_spans.clear();

    // No change: every span survives.
    if prev_flat == new_flat {
        *out_new_image_spans = prev_image_spans.to_vec();
        if prev_image_spans.is_empty() {
            return new_flat.to_owned();
        }
        return rebuild_raw_by_merging_image_spans(new_flat, prev_image_spans);
    }
    // No image before: raw == flat.
    if prev_image_spans.is_empty() {
        return new_flat.to_owned();
    }

    // Step A: the changed range.
    let (prev_bytes, new_bytes) = (prev_flat.as_bytes(), new_flat.as_bytes());
    let (prev_len, new_len) = (prev_bytes.len(), new_bytes.len());
    let mut lcp = 0;
    while lcp < prev_len && lcp < new_len && prev_bytes[lcp] == new_bytes[lcp] {
        lcp += 1;
    }
    let mut lcs = 0;
    while lcs < prev_len - lcp && lcs < new_len - lcp && prev_bytes[prev_len - 1 - lcs] == new_bytes[new_len - 1 - lcs] {
        lcs += 1;
    }
    lcp = snap_to_utf8_char_start(prev_flat, lcp);
    let mut diff_s = lcp;
    let mut prev_e = prev_len - lcs;
    let mut new_e = new_len - lcs;
    if prev_e < prev_len {
        prev_e = snap_to_utf8_char_start(prev_flat, prev_e);
    }
    if new_e < new_len {
        new_e = snap_to_utf8_char_start(new_flat, new_e);
    }
    // Snapping the end points onto character starts may move them left of
    // diff_s; keep the full covered range instead of an empty one.
    diff_s = diff_s.min(prev_e).min(new_e);

    let has_valid_selection = new_flat_selection_start != u32::MAX && new_flat_selection_end != u32::MAX;
    let is_pure_delete_by_lcs = prev_len > new_len && new_e == diff_s;
    if has_valid_selection && is_pure_delete_by_lcs && new_flat_selection_start == new_flat_selection_end {
        let delete_len = prev_len - new_len;
        let caret_byte = utf16_cursor_to_utf8_byte_offset(new_flat, new_flat_selection_start);
        if caret_byte <= new_len && caret_byte + delete_len <= prev_len {
            diff_s = caret_byte;
            new_e = caret_byte;
            prev_e = caret_byte + delete_len;
        }
    }

    // Step B: shift the spans.
    let shift = new_e as i64 - prev_e as i64;
    out_new_image_spans.reserve(prev_image_spans.len());
    for rec in prev_image_spans {
        if rec.flat_offset < diff_s {
            out_new_image_spans.push(rec.clone()); // unchanged
        } else if rec.flat_offset >= prev_e {
            let mut moved = rec.clone();
            moved.flat_offset = (rec.flat_offset as i64 + shift).max(0) as usize;
            out_new_image_spans.push(moved);
        }
        // inside the changed range: swallowed
    }

    // Step C: raw text.
    let raw = rebuild_raw_by_merging_image_spans(new_flat, out_new_image_spans);

    // Step D: UTF-16 offsets of the surviving spans.
    let flat = new_flat.as_bytes();
    let (mut byte_idx, mut utf16_idx, mut span_idx) = (0usize, 0u32, 0usize);
    while byte_idx < flat.len() && span_idx < out_new_image_spans.len() {
        while span_idx < out_new_image_spans.len() && byte_idx == out_new_image_spans[span_idx].flat_offset {
            out_new_image_spans[span_idx].utf16_offset = utf16_idx;
            span_idx += 1;
        }
        if span_idx >= out_new_image_spans.len() {
            break;
        }
        let len = char_byte_len(flat[byte_idx]);
        byte_idx += len;
        utf16_idx += if len >= 4 { 2 } else { 1 };
    }
    while span_idx < out_new_image_spans.len() {
        out_new_image_spans[span_idx].utf16_offset = utf16_idx;
        span_idx += 1;
    }
    raw
}

/// `DeriveFlatFromRaw`: the flat text the node showed for `raw` (every raw
/// literal replaced by one placeholder space, in span order).
pub fn derive_flat_from_raw(raw: &str, image_spans: &[ImageSpanRecord]) -> String {
    if image_spans.is_empty() {
        return raw.to_owned();
    }
    let mut flat = String::with_capacity(raw.len());
    let mut raw_cursor = 0;
    for rec in image_spans {
        if rec.raw_literal.is_empty() {
            // An image without a raw literal cannot be located in the raw text.
            continue;
        }
        let Some(pos) = raw[raw_cursor..].find(&rec.raw_literal) else {
            // The map and the raw text disagree: append the rest as is.
            break;
        };
        let pos = raw_cursor + pos;
        flat.push_str(&raw[raw_cursor..pos]);
        flat.push(IMAGE_SPAN_PLACEHOLDER);
        raw_cursor = pos + rec.raw_literal.len();
    }
    if raw_cursor < raw.len() {
        flat.push_str(&raw[raw_cursor..]);
    }
    flat
}

/// `RebuildRawAfterUserEdit`: the raw text after the user edit reported as
/// `new_flat`, updating the state's image span map in place.
pub fn rebuild_raw_after_user_edit(
    state: &mut TextEditorState,
    new_flat: &str,
    new_flat_selection_start: u32,
    new_flat_selection_end: u32,
) -> String {
    let prev_flat = derive_flat_from_raw(&state.cached_text, &state.image_spans);
    let mut new_spans = Vec::new();
    let new_raw = reconstruct_raw_from_flat(
        &state.image_spans,
        &prev_flat,
        new_flat,
        new_flat_selection_start,
        new_flat_selection_end,
        &mut new_spans,
    );
    state.image_spans = new_spans;
    new_raw
}

/// `FlatUtf16ToRawUtf16`: a flat (UTF-16) cursor reported to the business,
/// expanded for every image before it by `utf16len(raw) - 1`. A cursor on
/// a placeholder belongs before that image (like iOS).
pub fn flat_utf16_to_raw_utf16(image_spans: &[ImageSpanRecord], flat_cursor: u32) -> u32 {
    let mut raw_cursor = flat_cursor;
    for rec in image_spans {
        if rec.utf16_offset >= flat_cursor {
            break;
        }
        if rec.raw_literal.is_empty() {
            continue;
        }
        let lit_u16 = utf16_length(&rec.raw_literal) as u32;
        if lit_u16 > 1 {
            raw_cursor += lit_u16 - 1;
        }
    }
    raw_cursor
}

/// `RawUtf16ToFlatUtf16`: a raw (UTF-16) cursor from the business mapped
/// onto the flat text; a cursor inside a shortcode collapses to its start.
pub fn raw_utf16_to_flat_utf16(image_spans: &[ImageSpanRecord], raw_cursor: u32) -> u32 {
    let mut flat_cursor = raw_cursor;
    let mut raw_consumed_extra = 0u32;
    for rec in image_spans {
        if rec.raw_literal.is_empty() {
            continue;
        }
        let lit_u16 = utf16_length(&rec.raw_literal) as u32;
        if lit_u16 == 0 {
            continue;
        }
        let raw_image_start = rec.utf16_offset + raw_consumed_extra;
        if raw_cursor <= raw_image_start {
            break;
        }
        let raw_image_end = raw_image_start + lit_u16;
        if raw_cursor < raw_image_end {
            // inside the shortcode: it is atomic, collapse to its start
            return rec.utf16_offset;
        }
        flat_cursor -= lit_u16 - 1;
        raw_consumed_extra += lit_u16 - 1;
    }
    flat_cursor
}

/// `ReplaceUtf16Range`: replaces `[start, end)` (UTF-16 units) of `text`.
pub fn replace_utf16_range(text: &str, start: u32, end: u32, replacement: &str) -> String {
    let (safe_start, safe_end) = (start.min(end), start.max(end));
    let head_bytes = utf8_byte_count(text, 0, safe_start as usize);
    let range_bytes = utf8_byte_count(text, head_bytes, (safe_end - safe_start) as usize);
    let mut result = String::with_capacity(text.len() - range_bytes + replacement.len());
    result.push_str(&text[..head_bytes]);
    result.push_str(replacement);
    result.push_str(&text[head_bytes + range_bytes..]);
    result
}

// ---------------------------------------------------------------------------
// textInputState protocol
// ---------------------------------------------------------------------------

/// `ParsedTextInputState`: `text` plus a clamped selection.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ParsedTextInputState {
    pub text: String,
    pub selection_start: u32,
    pub selection_end: u32,
}

/// `ParseTextInputStateJson`: a missing `selectionStart` puts the cursor at
/// the end, a missing `selectionEnd` equals the start; both are clamped to
/// `[0, utf16len(text)]`. A parse failure yields an empty text.
pub fn parse_text_input_state_json(json: &str) -> ParsedTextInputState {
    let mut ret = ParsedTextInputState::default();
    if json.is_empty() {
        return ret;
    }
    let Ok(parsed) = Json::parse(json) else {
        return ret;
    };
    let parsed = parsed.as_ref();
    if let Some(text_v) = parsed.get("text") {
        ret.text = text_v.to_string_lossy();
    }
    let max_pos = utf16_length(&ret.text) as u32;
    let clamp = |v: i64| v.clamp(0, max_pos as i64) as u32;
    ret.selection_start = match parsed.get("selectionStart") {
        Some(v) => clamp(v.to_int(0)),
        None => max_pos,
    };
    ret.selection_end = match parsed.get("selectionEnd") {
        Some(v) => clamp(v.to_int(0)),
        None => ret.selection_start,
    };
    ret
}

/// Puts a string value into `map` under `key` as a UTF-16 box
/// (`KRRenderValue::MakeUTF16`).
pub fn put_utf16(map: &mut Json, key: &str, value: &str) {
    map.object_put(key, &Json::string_utf16(&value.encode_utf16().collect::<Vec<u16>>()));
}

/// `BuildTextInputStatePayload`: the `textInputStateChange` /
/// `selectionChange` / `getTextInputState` payload. `fallback_flat` is the
/// node text read before taking the state lock (used when the cache is
/// empty); the selection is read from the controller by the caller through
/// [`payload_selection`].
pub fn build_text_input_state_payload(state: &TextEditorState, fallback_flat: &str, selection: (u32, u32)) -> Json {
    // The text reported to the business is the raw text; fall back to the
    // node content (possibly flat) only when the cache is empty.
    let mut text = state.cached_text.clone();
    if text.is_empty() {
        text = fallback_flat.to_owned();
    }
    let (mut sel_start, mut sel_end) = selection;
    let max_pos = utf16_length(&text) as u32;
    sel_start = sel_start.min(max_pos);
    sel_end = sel_end.min(max_pos);
    // flat UTF-16 -> raw UTF-16 so the business never splits a shortcode
    sel_start = flat_utf16_to_raw_utf16(&state.image_spans, sel_start);
    sel_end = flat_utf16_to_raw_utf16(&state.image_spans, sel_end);

    let mut map = Json::object();
    put_utf16(&mut map, "text", &text);
    map.object_put("selectionStart", &Json::int(sel_start as i64));
    map.object_put("selectionEnd", &Json::int(sel_end as i64));
    map.object_put("compositionStart", &Json::int(NO_COMPOSITION as i64));
    map.object_put("compositionEnd", &Json::int(NO_COMPOSITION as i64));
    if state.length_limit_type != -1 {
        let length = calculate_rendered_text_length(state.length_limit_type, &state.image_spans, &text);
        map.object_put("length", &Json::int(length as i64));
    }
    map
}

/// The flat selection for [`build_text_input_state_payload`]: the
/// controller's selection clamped to the flat text length.
pub fn payload_selection(style: &EditorStyle, flat_text: &str) -> (u32, u32) {
    let (mut start, mut end) = (0, 0);
    read_selection(style, flat_text, Some(&mut start), Some(&mut end));
    (start, end)
}

// ---------------------------------------------------------------------------
// StyledString / controller access
// ---------------------------------------------------------------------------

/// `ResolveLineHeightVp`: an explicit line height (never below the font
/// size), else `fontSize * 1.4`; `<= 0` leaves the system default.
pub fn resolve_line_height_vp(style: &EditorStyle) -> f32 {
    if style.line_height_set && style.line_height > 0.0 {
        return style.line_height.max(style.font_size);
    }
    if style.font_size <= 0.0 {
        return 0.0;
    }
    style.font_size * DEFAULT_LINE_HEIGHT_MULTIPLIER
}

/// `EmptyStyledStringDescGuard`: an empty descriptor built through
/// `_CreateWithString` with one span (the SDK `_Create()` returns an
/// uninitialised struct whose `Destroy` crashes). Dropping it frees both.
struct EmptyStyledStringDescGuard<'a> {
    api: &'a super::TextEditorApi,
    span_style: *mut OH_ArkUI_SpanStyle,
    desc: *mut ArkUI_StyledString_Descriptor,
}

impl<'a> EmptyStyledStringDescGuard<'a> {
    fn new(api: &'a super::TextEditorApi) -> Self {
        // SAFETY: plain SDK constructors.
        let span_style = unsafe { (api.span_style_create)() };
        let styles = [span_style as *const OH_ArkUI_SpanStyle];
        // SAFETY: `styles` is live for the call.
        let desc = unsafe { (api.descriptor_create_with_string)(c"".as_ptr(), styles.as_ptr() as *mut _, 1) };
        EmptyStyledStringDescGuard { api, span_style, desc }
    }

    fn desc(&self) -> *mut ArkUI_StyledString_Descriptor {
        self.desc
    }
}

impl Drop for EmptyStyledStringDescGuard<'_> {
    fn drop(&mut self) {
        // SAFETY: both were created in `new`.
        unsafe {
            if !self.desc.is_null() {
                (self.api.descriptor_destroy)(self.desc);
            }
            if !self.span_style.is_null() {
                (self.api.span_style_destroy)(self.span_style);
            }
        }
    }
}

/// `ReadDescriptorString`: reads a descriptor into a fixed 8 KB buffer
/// (longer text is truncated).
fn read_descriptor_string(api: &super::TextEditorApi, desc: *const ArkUI_StyledString_Descriptor) -> String {
    if desc.is_null() {
        return String::new();
    }
    let mut buf = vec![0u8; DESCRIPTOR_READ_BUFFER_SIZE];
    let mut actual: i32 = 0;
    // SAFETY: `desc` is live; the buffer and length are valid outs.
    let code = unsafe { (api.descriptor_get_string)(desc, buf.as_mut_ptr() as *mut std::os::raw::c_char, buf.len() as i32, &mut actual) };
    if code != ArkUI_ErrorCode_ARKUI_ERROR_CODE_NO_ERROR {
        return String::new();
    }
    // `actual` may or may not include the NUL; stop at the first NUL.
    let limit = actual.max(0) as usize;
    let bytes: Vec<u8> = buf.iter().take(limit).copied().take_while(|&b| b != 0).collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

/// `GetStyledText`: the controller's whole text (flat).
pub fn get_styled_text(style: &EditorStyle) -> String {
    let Some(api) = text_editor_api() else { return String::new() };
    let Some(controller) = style.controller else { return String::new() };
    let guard = EmptyStyledStringDescGuard::new(api);
    if guard.desc().is_null() {
        return String::new();
    }
    // SAFETY: the controller is live; the guard's descriptor is a valid out.
    let code = unsafe { (api.get_styled_string)(controller.0, guard.desc()) };
    if code != ArkUI_ErrorCode_ARKUI_ERROR_CODE_NO_ERROR {
        return String::new();
    }
    read_descriptor_string(api, guard.desc())
}

/// The replacement string of a `NODE_TEXT_EDITOR_ON_WILL_CHANGE` event
/// (`GetReplacementStyledString` + `ReadDescriptorString`); empty when the
/// SDK reports nothing.
///
/// # Safety
/// `event` a live `NODE_TEXT_EDITOR_ON_WILL_CHANGE` event.
pub(crate) unsafe fn will_change_replacement_text(event: *mut ArkUI_NodeEvent) -> String {
    let Some(api) = text_editor_api() else { return String::new() };
    // SAFETY: `event` is live for the callback.
    let change_event = (api.get_will_change_event)(event);
    if change_event.is_null() {
        return String::new();
    }
    let guard = EmptyStyledStringDescGuard::new(api);
    if guard.desc().is_null() {
        return String::new();
    }
    // SAFETY: `change_event` is live; the guard's descriptor is a valid out.
    let code = (api.change_get_replacement)(change_event, guard.desc());
    if code != ArkUI_ErrorCode_ARKUI_ERROR_CODE_NO_ERROR {
        return String::new();
    }
    read_descriptor_string(api, guard.desc())
}

/// `OH_ArkUI_TextEditorChangeEvent_GetRangeBefore`.
///
/// # Safety
/// `event` a live `NODE_TEXT_EDITOR_ON_WILL_CHANGE` event.
pub(crate) unsafe fn will_change_range_before(event: *mut ArkUI_NodeEvent) -> (u32, u32) {
    let (mut start, mut end) = (0, 0);
    let Some(api) = text_editor_api() else { return (start, end) };
    // SAFETY: `event` is live for the callback.
    let change_event = (api.get_will_change_event)(event);
    if change_event.is_null() {
        return (start, end);
    }
    // SAFETY: `change_event` is live; both are valid outs.
    (api.change_get_range_before)(change_event, &mut start, &mut end);
    (start, end)
}

/// `CreateTextStyleFromState` (the caller destroys it).
fn create_text_style_from_state(api: &super::TextEditorApi, style: &EditorStyle) -> *mut OH_ArkUI_TextEditorTextStyle {
    // SAFETY: plain SDK constructors / setters on the fresh style.
    unsafe {
        let text_style = (api.typing_style_create)();
        if text_style.is_null() {
            return ptr::null_mut();
        }
        (api.typing_style_set_font_color)(text_style, style.font_color);
        (api.typing_style_set_font_size)(text_style, style.font_size);
        (api.typing_style_set_font_weight)(text_style, style.font_weight);
        let lh = resolve_line_height_vp(style);
        if lh > 0.0 {
            // SetLineHeight takes int32 vp.
            (api.typing_style_set_line_height)(text_style, (lh + 0.5) as i32);
        }
        text_style
    }
}

/// `CreateParagraphStyleFromState` (the caller destroys it).
fn create_paragraph_style_from_state(api: &super::TextEditorApi, style: &EditorStyle) -> *mut OH_ArkUI_TextEditorParagraphStyle {
    // SAFETY: plain SDK constructors / setters on the fresh style.
    unsafe {
        let paragraph = (api.paragraph_style_create)();
        if paragraph.is_null() {
            return ptr::null_mut();
        }
        (api.paragraph_style_set_text_align)(paragraph, style.text_align);
        // Vertical centring is done on the node (NODE_TEXT_CONTENT_ALIGN);
        // keep the paragraph at CENTER so both paths render alike.
        (api.paragraph_style_set_text_vertical_align)(paragraph, ArkUI_TextVerticalAlignment_ARKUI_TEXT_VERTICAL_ALIGNMENT_CENTER);
        paragraph
    }
}

/// `ApplyTypingStyle`: pushes the style into the controller so text typed
/// from now on inherits it.
pub fn apply_typing_style(style: &EditorStyle) {
    let Some(api) = text_editor_api() else { return };
    let Some(controller) = style.controller else { return };
    // SAFETY: the styles are created and destroyed here; the controller is live.
    unsafe {
        let text_style = create_text_style_from_state(api, style);
        if !text_style.is_null() {
            (api.set_typing_style)(controller.0, text_style);
            (api.typing_style_destroy)(text_style);
        }
        let paragraph = create_paragraph_style_from_state(api, style);
        if !paragraph.is_null() {
            (api.set_typing_paragraph_style)(controller.0, paragraph);
            (api.paragraph_style_destroy)(paragraph);
        }
    }
}

/// `BuildImageSpanDescriptor`: an image attachment descriptor; `width` /
/// `height` in vp (`<= 0` scales with `fallback_size_vp`, then 16 vp).
fn build_image_span_descriptor(api: &super::TextEditorApi, resource_uri: &str, width_vp: f32, height_vp: f32, fallback_size_vp: f32) -> *mut ArkUI_StyledString_Descriptor {
    if resource_uri.is_empty() {
        return ptr::null_mut();
    }
    let uri = c_text(resource_uri);
    // SAFETY: the attachment is created here and either handed to the
    // descriptor (which takes over) or destroyed before returning.
    unsafe {
        let attachment = (api.image_attachment_create)();
        if attachment.is_null() {
            return ptr::null_mut();
        }
        // Fast path: the process-wide emoji cache already decoded this uri,
        // bind its pixelmap and skip the SDK's asynchronous resource load.
        // The `Arc` keeps the pixelmap alive for the bind even when an
        // eviction runs concurrently.
        let mut used_pixmap = false;
        if let Some(holder) = crate::richtext::KRCustomEmojiPixmapCache::instance().get(resource_uri) {
            // bindgen emits one opaque `OH_PixelmapNative` per header; the
            // image and arkui copies are the same C type.
            let pixelmap = holder.0 as *mut OH_PixelmapNative;
            used_pixmap = (api.image_attachment_set_pixel_map)(attachment, pixelmap) == ArkUI_ErrorCode_ARKUI_ERROR_CODE_NO_ERROR;
        }
        if !used_pixmap {
            (api.image_attachment_set_resource)(attachment, uri.as_ptr());
            // Pre-decode for the next insertion of the same uri.
            crate::richtext::KRCustomEmojiPixmapCache::instance().prefetch(resource_uri, None);
        }
        let fb = if fallback_size_vp > 0.0 { fallback_size_vp } else { 16.0 };
        let w = if width_vp > 0.0 { width_vp } else { fb };
        let h = if height_vp > 0.0 { height_vp } else { w };
        (api.image_attachment_set_size_width)(attachment, w);
        (api.image_attachment_set_size_height)(attachment, h);
        (api.image_attachment_set_vertical_align)(attachment, ArkUI_ImageSpanAlignment_ARKUI_IMAGE_SPAN_ALIGNMENT_CENTER);
        (api.image_attachment_set_object_fit)(attachment, ArkUI_ObjectFit_ARKUI_OBJECT_FIT_CONTAIN);
        let desc = (api.descriptor_create_with_image_attachment)(attachment);
        // The descriptor took what it needs.
        (api.image_attachment_destroy)(attachment);
        desc
    }
}

/// The caller-owned style objects behind a plain text descriptor
/// (`DestroyTextSpanResources` releases them).
#[derive(Default)]
pub struct TextSpanResources {
    pub text_style: *mut OH_ArkUI_TextStyle,
    pub span_style: *mut OH_ArkUI_SpanStyle,
    pub para_style: *mut OH_ArkUI_ParagraphStyle,
    pub line_height_style: *mut OH_ArkUI_LineHeightStyle,
}

impl TextSpanResources {
    /// `DestroyTextSpanResources`.
    pub(crate) fn destroy(&mut self, api: &super::TextEditorApi) {
        // SAFETY: every pointer was created by `build_plain_text_descriptor`.
        unsafe {
            if !self.span_style.is_null() {
                (api.span_style_destroy)(self.span_style);
            }
            if !self.text_style.is_null() {
                (api.text_style_destroy)(self.text_style);
            }
            if !self.para_style.is_null() {
                (api.paragraph_destroy)(self.para_style);
            }
            if !self.line_height_style.is_null() {
                (api.line_height_destroy)(self.line_height_style);
            }
        }
        *self = TextSpanResources::default();
    }
}

/// `BuildPlainTextDescriptor`: a text descriptor whose single span covers
/// the whole text with the current text / paragraph / line height style.
/// The span count must stay 1 even for an empty text: with `nullptr, 0`
/// the SDK does not write the text at all (`setText("")` would not clear).
fn build_plain_text_descriptor(api: &super::TextEditorApi, style: &EditorStyle, text: &str, out: &mut TextSpanResources) -> *mut ArkUI_StyledString_Descriptor {
    let text_c = c_text(text);
    // SAFETY: styles are created here and tracked in `out` for the caller.
    unsafe {
        out.text_style = (api.text_style_create)();
        out.span_style = (api.span_style_create)();
        out.para_style = (api.paragraph_create)();
        out.line_height_style = ptr::null_mut();
        if out.text_style.is_null() || out.span_style.is_null() {
            return ptr::null_mut();
        }
        let u16_len = utf16_length(text) as i32;
        (api.text_style_set_font_color)(out.text_style, style.font_color);
        (api.text_style_set_font_size)(out.text_style, style.font_size);
        (api.text_style_set_font_weight)(out.text_style, style.font_weight);
        (api.span_style_set_start)(out.span_style, 0);
        (api.span_style_set_length)(out.span_style, u16_len);
        (api.span_style_set_text_style)(out.span_style, out.text_style);
        let lh = resolve_line_height_vp(style);
        if lh > 0.0 {
            out.line_height_style = (api.line_height_create)();
            if !out.line_height_style.is_null() {
                (api.line_height_set)(out.line_height_style, lh);
                (api.span_style_set_line_height_style)(out.span_style, out.line_height_style);
            }
        }
        if !out.para_style.is_null() {
            (api.paragraph_set_text_align)(out.para_style, style.text_align);
            (api.paragraph_set_text_vertical_align)(out.para_style, ArkUI_TextVerticalAlignment_ARKUI_TEXT_VERTICAL_ALIGNMENT_CENTER);
            (api.span_style_set_paragraph_style)(out.span_style, out.para_style);
        }
        let spans = [out.span_style as *const OH_ArkUI_SpanStyle];
        (api.descriptor_create_with_string)(text_c.as_ptr(), spans.as_ptr() as *mut _, 1)
    }
}

/// `SetPlainStyledText`: writes `text` without running the post processor
/// (used to export the raw text on copy).
pub fn set_plain_styled_text(style: &EditorStyle, text: &str) {
    let Some(api) = text_editor_api() else { return };
    let Some(controller) = style.controller else { return };
    let mut resources = TextSpanResources::default();
    let desc = build_plain_text_descriptor(api, style, text, &mut resources);
    // SAFETY: `desc` was built above; the controller is live.
    unsafe {
        if !desc.is_null() {
            (api.set_styled_string)(controller.0, desc);
            (api.descriptor_destroy)(desc);
        }
    }
    resources.destroy(api);
}

/// `SetStyledText`: writes `text` through the post processor and returns
/// the image span map of the written flat text (the caller stores it).
///
/// The adapter splits the raw text into text / image spans; each image is
/// one placeholder space in the flat text. Without an adapter the text is
/// written as one styled span (the fastest path, unchanged behaviour).
pub fn set_styled_text(style: &EditorStyle, text: &str) -> Vec<ImageSpanRecord> {
    let mut image_spans = Vec::new();
    let Some(api) = text_editor_api() else { return image_spans };
    let Some(controller) = style.controller else { return image_spans };
    let mut resources: Vec<TextSpanResources> = Vec::new();

    /// Appends a text segment descriptor to `root` (building it when it is
    /// the first segment) and tracks the segment's style objects.
    fn append_text_span(
        api: &super::TextEditorApi,
        style: &EditorStyle,
        seg: &str,
        root: &mut *mut ArkUI_StyledString_Descriptor,
        resources: &mut Vec<TextSpanResources>,
    ) {
        let mut res = TextSpanResources::default();
        let seg_desc = build_plain_text_descriptor(api, style, seg, &mut res);
        if !seg_desc.is_null() {
            // SAFETY: both descriptors were built here; Append copies.
            unsafe {
                if root.is_null() {
                    *root = seg_desc;
                } else {
                    (api.descriptor_append)(*root, seg_desc);
                    (api.descriptor_destroy)(seg_desc);
                }
            }
        }
        resources.push(res);
    }

    let mut root_desc: *mut ArkUI_StyledString_Descriptor = ptr::null_mut();
    if let Some(spans) = run_text_post_processor(text) {
        let (mut flat_byte_cursor, mut flat_utf16_cursor) = (0usize, 0u32);
        for span in &spans {
            if !span.is_image {
                if !span.text_or_src.is_empty() {
                    append_text_span(api, style, &span.text_or_src, &mut root_desc, &mut resources);
                    flat_byte_cursor += span.text_or_src.len();
                    flat_utf16_cursor += utf16_length(&span.text_or_src) as u32;
                }
            } else {
                // SAFETY: the image descriptor is built and destroyed here.
                unsafe {
                    let img_desc = build_image_span_descriptor(api, &span.text_or_src, span.width, span.height, style.font_size);
                    if !img_desc.is_null() {
                        if root_desc.is_null() {
                            // A string descriptor has to be the root for
                            // AppendStyledString to work.
                            append_text_span(api, style, "", &mut root_desc, &mut resources);
                        }
                        if !root_desc.is_null() {
                            (api.descriptor_append)(root_desc, img_desc);
                        }
                        (api.descriptor_destroy)(img_desc);
                    }
                }
                image_spans.push(ImageSpanRecord {
                    flat_offset: flat_byte_cursor,
                    utf16_offset: flat_utf16_cursor,
                    raw_literal: span.raw_literal.clone(),
                });
                flat_byte_cursor += 1;
                flat_utf16_cursor += 1; // one ASCII space = one UTF-16 unit
            }
        }
    } else {
        // Legacy path: plain text (no adapter or no span).
        append_text_span(api, style, text, &mut root_desc, &mut resources);
    }

    // SAFETY: the root descriptor and its styles were built above.
    unsafe {
        if !root_desc.is_null() {
            (api.set_styled_string)(controller.0, root_desc);
            (api.descriptor_destroy)(root_desc);
        }
    }
    for res in &mut resources {
        res.destroy(api);
    }
    image_spans
}

/// `ApplyPlaceholder`: `NODE_TEXT_EDITOR_PLACEHOLDER` from the state.
pub fn apply_placeholder(node: Node, style: &EditorStyle) {
    if node.is_null() {
        return;
    }
    let Some(api) = text_editor_api() else { return };
    let placeholder = c_text(&style.placeholder_text);
    // SAFETY: options is created here, handed to the node for the call and
    // destroyed afterwards (setAttribute copies what it needs).
    unsafe {
        let options = (api.placeholder_create)();
        if options.is_null() {
            return;
        }
        (api.placeholder_set_value)(options, placeholder.as_ptr());
        (api.placeholder_set_font_size)(options, style.font_size);
        (api.placeholder_set_font_weight)(options, style.font_weight);
        if style.placeholder_color_set {
            (api.placeholder_set_font_color)(options, style.placeholder_color);
        }
        let item = ArkUI_AttributeItem {
            value: ptr::null(),
            size: 0,
            string: ptr::null(),
            object: options as *mut c_void,
        };
        node::set_attribute(node, ArkUI_NodeAttributeType_NODE_TEXT_EDITOR_PLACEHOLDER, &item);
        (api.placeholder_destroy)(options);
    }
}

// ---- node attributes ----

/// `UpdateCaretColor` (`NODE_TEXT_EDITOR_CARET_COLOR`).
pub fn update_caret_color(node: Node, hex_color: u32) {
    node::set_attribute(node, ArkUI_NodeAttributeType_NODE_TEXT_EDITOR_CARET_COLOR, &node::nums(&[node::num_u(hex_color)]));
}

/// `UpdateEnterKeyType` (`NODE_TEXT_EDITOR_ENTER_KEY_TYPE`).
pub fn update_enter_key_type(node: Node, ty: ArkUI_EnterKeyType) {
    node::set_attribute(node, ArkUI_NodeAttributeType_NODE_TEXT_EDITOR_ENTER_KEY_TYPE, &node::nums(&[node::num_i(ty as i32)]));
}

/// `UpdateMaxLengthAttr` (`NODE_TEXT_EDITOR_MAX_LENGTH`, UTF-16 units).
pub fn update_max_length_attr(node: Node, max_length: i32) {
    node::set_attribute(node, ArkUI_NodeAttributeType_NODE_TEXT_EDITOR_MAX_LENGTH, &node::nums(&[node::num_i(max_length)]));
}

/// `ResetMaxLengthAttr`.
pub fn reset_max_length_attr(node: Node) {
    node::reset_attribute(node, ArkUI_NodeAttributeType_NODE_TEXT_EDITOR_MAX_LENGTH);
}

/// `UpdateMaxLines` (multi-line only).
pub fn update_max_lines(node: Node, max_lines: i32) {
    node::set_attribute(node, ArkUI_NodeAttributeType_NODE_TEXT_EDITOR_MAX_LINES, &node::nums(&[node::num_i(max_lines)]));
}

/// `UpdateSingleLine`.
pub fn update_single_line(node: Node, single_line: bool) {
    node::set_attribute(node, ArkUI_NodeAttributeType_NODE_TEXT_EDITOR_SINGLE_LINE, &node::nums(&[node::num_i(single_line as i32)]));
}

/// `UpdateFocusStatus` (`NODE_FOCUS_STATUS`).
pub fn update_focus_status(node: Node, focus: bool) {
    node::set_attribute(node, ArkUI_NodeAttributeType_NODE_FOCUS_STATUS, &node::nums(&[node::num_i(focus as i32)]));
}

/// `UpdateFocusable`.
pub fn update_focusable(node: Node, focusable: bool) {
    node::set_attribute(node, ArkUI_NodeAttributeType_NODE_FOCUSABLE, &node::nums(&[node::num_i(focusable as i32)]));
}

// ---- controller ----

/// `GetCaretOffset` (0 without a controller).
pub fn get_caret_offset(style: &EditorStyle) -> i32 {
    let (Some(api), Some(controller)) = (text_editor_api(), style.controller) else { return 0 };
    let mut offset = 0;
    // SAFETY: the controller is live; `offset` is a valid out.
    unsafe { (api.get_caret_offset)(controller.0, &mut offset) };
    offset
}

/// `SetCaretOffset`.
pub fn set_caret_offset(style: &EditorStyle, offset: i32) {
    let (Some(api), Some(controller)) = (text_editor_api(), style.controller) else { return };
    // SAFETY: the controller is live.
    unsafe { (api.set_caret_offset)(controller.0, offset) };
}

/// `GetSelection` straight from the controller (`None` when it fails).
pub fn controller_selection(style: &EditorStyle) -> Option<(u32, u32)> {
    let (api, controller) = (text_editor_api()?, style.controller?);
    let (mut start, mut end) = (0, 0);
    // SAFETY: the controller is live; both are valid outs.
    let code = unsafe { (api.get_selection)(controller.0, &mut start, &mut end) };
    (code == ArkUI_ErrorCode_ARKUI_ERROR_CODE_NO_ERROR).then_some((start, end))
}

/// `SetSelectionRange`: `[start, end]` through the controller, falling back
/// to a collapsed caret at `end`. Returns whether the range was applied.
pub fn set_selection_range(style: &EditorStyle, start: u32, end: u32) -> bool {
    let (Some(api), Some(controller)) = (text_editor_api(), style.controller) else { return false };
    // SAFETY: the controller is live.
    unsafe {
        let code = (api.set_selection)(controller.0, start, end, ArkUI_MenuPolicy_ARKUI_MENU_POLICY_DEFAULT);
        if code == ArkUI_ErrorCode_ARKUI_ERROR_CODE_NO_ERROR {
            return true;
        }
        (api.set_caret_offset)(controller.0, end as i32);
        false
    }
}

/// `ReadSelection`: the controller's selection, or the caret when it is
/// collapsed, clamped to `[0, utf16len(text)]`.
pub fn read_selection(style: &EditorStyle, text: &str, out_start: Option<&mut u32>, out_end: Option<&mut u32>) {
    let (mut start, mut end) = (0u32, 0u32);
    if style.controller.is_some() {
        if let Some((s, e)) = controller_selection(style) {
            (start, end) = (s, e);
        }
        // A collapsed selection may read 0/0: fall back to the caret so the
        // caret position reaches the state.
        if start == end {
            let caret = get_caret_offset(style);
            if caret > 0 {
                start = caret as u32;
                end = caret as u32;
            }
        }
    }
    let max_pos = utf16_length(text) as u32;
    start = start.min(max_pos);
    end = end.min(max_pos);
    if let Some(out) = out_start {
        *out = start;
    }
    if let Some(out) = out_end {
        *out = end;
    }
}

/// `GetUTF16Length` (alias kept for the view code).
pub fn get_utf16_length(text: &str) -> usize {
    utf16_length(text)
}

/// The style objects of a multi-span styled string (`values` mode): one
/// text style span per value, plus its line height and paragraph spans.
#[derive(Default)]
pub struct SpanStyleBag {
    pub text_styles: Vec<*mut OH_ArkUI_TextStyle>,
    pub span_styles: Vec<*mut OH_ArkUI_SpanStyle>,
    pub para_styles: Vec<*mut OH_ArkUI_ParagraphStyle>,
    pub line_height_styles: Vec<*mut OH_ArkUI_LineHeightStyle>,
    /// The spans handed to `_CreateWithString` (borrowed from the vectors).
    pub refs: Vec<*const OH_ArkUI_SpanStyle>,
}

impl SpanStyleBag {
    /// Appends a text span `[start, start + length)` styled like `style`,
    /// with its line height and paragraph spans.
    pub(crate) fn push_styled_span(&mut self, api: &super::TextEditorApi, style: &EditorStyle, start: i32, length: i32) {
        // SAFETY: every object is created here and tracked for `destroy`.
        unsafe {
            let text_style = (api.text_style_create)();
            let span_style = (api.span_style_create)();
            if !text_style.is_null() && !span_style.is_null() {
                (api.text_style_set_font_color)(text_style, style.font_color);
                (api.text_style_set_font_size)(text_style, style.font_size);
                (api.text_style_set_font_weight)(text_style, style.font_weight);
                (api.span_style_set_start)(span_style, start);
                (api.span_style_set_length)(span_style, length);
                (api.span_style_set_text_style)(span_style, text_style);
                self.refs.push(span_style);
            }
            if !text_style.is_null() {
                self.text_styles.push(text_style);
            }
            if !span_style.is_null() {
                self.span_styles.push(span_style);
            }

            let line_height = resolve_line_height_vp(style);
            if line_height > 0.0 {
                let line_height_style = (api.line_height_create)();
                let line_height_span = (api.span_style_create)();
                if !line_height_style.is_null() && !line_height_span.is_null() {
                    (api.line_height_set)(line_height_style, line_height);
                    (api.span_style_set_start)(line_height_span, start);
                    (api.span_style_set_length)(line_height_span, length);
                    (api.span_style_set_line_height_style)(line_height_span, line_height_style);
                    self.refs.push(line_height_span);
                }
                if !line_height_style.is_null() {
                    self.line_height_styles.push(line_height_style);
                }
                if !line_height_span.is_null() {
                    self.span_styles.push(line_height_span);
                }
            }

            let paragraph = (api.paragraph_create)();
            let paragraph_span = (api.span_style_create)();
            if !paragraph.is_null() && !paragraph_span.is_null() {
                (api.paragraph_set_text_align)(paragraph, style.text_align);
                (api.paragraph_set_text_vertical_align)(paragraph, ArkUI_TextVerticalAlignment_ARKUI_TEXT_VERTICAL_ALIGNMENT_CENTER);
                (api.span_style_set_start)(paragraph_span, start);
                (api.span_style_set_length)(paragraph_span, length);
                (api.span_style_set_paragraph_style)(paragraph_span, paragraph);
                self.refs.push(paragraph_span);
            }
            if !paragraph.is_null() {
                self.para_styles.push(paragraph);
            }
            if !paragraph_span.is_null() {
                self.span_styles.push(paragraph_span);
            }
        }
    }

    /// Releases every style object.
    pub(crate) fn destroy(&mut self, api: &super::TextEditorApi) {
        // SAFETY: every pointer was created in `push_styled_span`.
        unsafe {
            for &style in &self.text_styles {
                (api.text_style_destroy)(style);
            }
            for &style in &self.span_styles {
                (api.span_style_destroy)(style);
            }
            for &style in &self.para_styles {
                (api.paragraph_destroy)(style);
            }
            for &style in &self.line_height_styles {
                (api.line_height_destroy)(style);
            }
        }
        *self = SpanStyleBag::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf16_and_byte_counts_follow_the_cpp_length_classes() {
        assert_eq!(utf16_length("abc"), 3);
        assert_eq!(utf16_length("\u{4e2d}\u{6587}"), 2);
        assert_eq!(utf16_length("a\u{1F600}b"), 4, "an emoji is two units");
        assert_eq!(utf8_byte_count("a\u{4e2d}b", 0, 2), 4);
        assert_eq!(utf8_byte_count("a\u{1F600}b", 0, 3), 5);
        assert_eq!(utf8_byte_count("abc", 1, 5), 2, "clamped to the end");
    }

    #[test]
    fn text_length_by_limit_type_and_removal_range() {
        // 1 + 3 + 4 + 2 bytes, 5 code points, utf16 6, visual width 1 + 2 + 2 + 2
        let text = "a\u{4e2d}\u{1F600}bc";
        assert_eq!(calculate_text_length(0, text, 0, 0), 10);
        assert_eq!(calculate_text_length(1, text, 0, 0), 5);
        assert_eq!(calculate_text_length(2, text, 0, 0), 7);
        assert_eq!(calculate_text_length(-1, text, 0, 0), 0);
        // remove [1, 3) = the CJK char and the first unit of the emoji: every
        // type drops both whole characters the range touches (BYTE 7 bytes,
        // CHARACTER 2 code points, VISUAL_WIDTH 4)
        assert_eq!(calculate_text_length(0, text, 1, 3), 3);
        assert_eq!(calculate_text_length(1, text, 1, 3), 3);
        assert_eq!(calculate_text_length(2, text, 1, 3), 3);
        // remove [2, 4) = the emoji (2 units): BYTE drops 4, CHARACTER drops 1, width drops 2
        assert_eq!(calculate_text_length(0, text, 2, 4), 6);
        assert_eq!(calculate_text_length(1, text, 2, 4), 4);
        assert_eq!(calculate_text_length(2, text, 2, 4), 5);
        assert_eq!(visual_width_of_code_point(0x200B), 1);
        assert_eq!(visual_width_of_code_point(0xFEFF), 1);
    }

    #[test]
    fn rendered_length_counts_an_image_as_one_or_two() {
        let spans = vec![ImageSpanRecord { flat_offset: 0, utf16_offset: 0, raw_literal: "[smile]".into() }];
        let raw = "[smile]ab";
        assert_eq!(calculate_rendered_text_length(1, &spans, raw), 3);
        assert_eq!(calculate_rendered_text_length(2, &spans, raw), 4);
        assert_eq!(calculate_rendered_text_length(0, &spans, raw), 9);
        assert_eq!(calculate_rendered_text_length(1, &[], raw), 9);
    }

    #[test]
    fn truncate_index_and_filter_keep_whole_characters() {
        let text = "a\u{4e2d}\u{1F600}bc";
        assert_eq!(calculate_truncate_index(0, text, 4), 4, "bytes: 'a' + the CJK char fit in 4");
        assert_eq!(calculate_truncate_index(0, text, 3), 1, "bytes: the CJK char does not fit in 3");
        assert_eq!(calculate_truncate_index(0, text, 5), 4);
        assert_eq!(calculate_truncate_index(1, text, 2), 4);
        assert_eq!(calculate_truncate_index(2, text, 2), 1, "width 2 holds 'a' only");
        assert_eq!(calculate_truncate_index(2, text, 3), 4, "width 3 holds 'a' + the CJK char");
        assert_eq!(calculate_truncate_index(2, text, 5), 8);
        let mut source = String::from(text);
        assert!(!filter_source(&mut source, "", 0, 0, 10, 1));
        assert_eq!(source, text);
        assert!(filter_source(&mut source, "", 0, 0, 2, 1));
        assert_eq!(source, "a\u{4e2d}");
        let mut source = String::from(text);
        // the replaced range does not count: keep = 1 - 0 = 1 -> one character
        assert!(filter_source(&mut source, "xx", 0, 2, 1, 1));
        assert_eq!(source, "a");
        let mut source = String::from(text);
        assert!(filter_source(&mut source, "", 0, 0, 0, 1));
        assert!(source.is_empty(), "keep <= 0 blocks the whole insert");
    }

    #[test]
    fn selection_maps_between_raw_and_flat_through_image_spans() {
        // raw "[smile]a" (utf16 8) <-> flat " a" (utf16 2)
        let spans = vec![ImageSpanRecord { flat_offset: 0, utf16_offset: 0, raw_literal: "[smile]".into() }];
        assert_eq!(flat_utf16_to_raw_utf16(&spans, 1), 7);
        assert_eq!(flat_utf16_to_raw_utf16(&spans, 0), 0);
        assert_eq!(flat_utf16_to_raw_utf16(&spans, 2), 8);
        assert_eq!(raw_utf16_to_flat_utf16(&spans, 7), 1);
        assert_eq!(raw_utf16_to_flat_utf16(&spans, 8), 2);
        assert_eq!(raw_utf16_to_flat_utf16(&spans, 0), 0);
        assert_eq!(raw_utf16_to_flat_utf16(&spans, 4), 0, "inside the shortcode -> its start");
        // two images back to back
        let two = vec![
            ImageSpanRecord { flat_offset: 0, utf16_offset: 0, raw_literal: "[a]".into() },
            ImageSpanRecord { flat_offset: 1, utf16_offset: 1, raw_literal: "[bb]".into() },
        ];
        assert_eq!(flat_utf16_to_raw_utf16(&two, 2), 3 + 4);
        assert_eq!(raw_utf16_to_flat_utf16(&two, 5), 1);
        assert_eq!(raw_utf16_to_flat_utf16(&two, 7), 2);
    }

    #[test]
    fn reconstruct_raw_keeps_shifts_and_deletes_images() {
        // flat " a b" with images at 0 and 2; raw "[x]a[y]b"
        let spans = vec![
            ImageSpanRecord { flat_offset: 0, utf16_offset: 0, raw_literal: "[x]".into() },
            ImageSpanRecord { flat_offset: 2, utf16_offset: 2, raw_literal: "[y]".into() },
        ];
        let mut out = Vec::new();
        // insertion in front of the second image (" a b" -> " aZ b"): both
        // survive, the second shifts
        let raw = reconstruct_raw_from_flat(&spans, " a b", " aZ b", 3, 3, &mut out);
        assert_eq!(raw, "[x]aZ[y]b");
        assert_eq!(out[1].flat_offset, 3);
        assert_eq!(out[1].utf16_offset, 3);
        // insertion after the second image (" a b" -> " a Zb"): it stays put
        let raw = reconstruct_raw_from_flat(&spans, " a b", " a Zb", 4, 4, &mut out);
        assert_eq!(raw, "[x]a[y]Zb");
        assert_eq!(out[1].flat_offset, 2);
        // pure deletion of the first image (" a b" -> "a b"): the collapsed caret anchors it
        let raw = reconstruct_raw_from_flat(&spans, " a b", "a b", 0, 0, &mut out);
        assert_eq!(raw, "a[y]b");
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].flat_offset, 1);
        // same length, the second placeholder itself replaced by a character: swallowed
        let raw = reconstruct_raw_from_flat(&spans, " a b", " aQb", 3, 3, &mut out);
        assert_eq!(raw, "[x]aQb");
        // no change keeps everything
        let raw = reconstruct_raw_from_flat(&spans, " a b", " a b", 0, 0, &mut out);
        assert_eq!(raw, "[x]a[y]b");
        assert_eq!(out, spans);
        // multi-byte text right after an image snaps onto character starts
        let spans_cjk = vec![ImageSpanRecord { flat_offset: 0, utf16_offset: 0, raw_literal: "[x]".into() }];
        let raw = reconstruct_raw_from_flat(&spans_cjk, " \u{4e2d}", " \u{6587}", 2, 2, &mut out);
        assert_eq!(raw, "[x]\u{6587}");
        assert_eq!(out[0].utf16_offset, 0);
    }

    #[test]
    fn derive_flat_and_rebuild_after_edit_round_trip() {
        let mut state = TextEditorState {
            cached_text: "[x]a[y]".to_owned(),
            image_spans: vec![
                ImageSpanRecord { flat_offset: 0, utf16_offset: 0, raw_literal: "[x]".into() },
                ImageSpanRecord { flat_offset: 2, utf16_offset: 2, raw_literal: "[y]".into() },
            ],
            ..Default::default()
        };
        assert_eq!(derive_flat_from_raw(&state.cached_text, &state.image_spans), " a ");
        // " a " -> " a b": a character inserted after the second placeholder
        // shifts it (lcp / lcs still see the placeholder).
        let raw = rebuild_raw_after_user_edit(&mut state, " a b", 4, 4);
        assert_eq!(raw, "[x]a[y]b");
        assert_eq!(state.image_spans[1].flat_offset, 2);
        // " a " -> " ab" replaces the placeholder itself: the image is swallowed.
        let raw = rebuild_raw_after_user_edit(&mut state, " ab", 3, 3);
        assert_eq!(raw, "[x]ab");
        assert_eq!(state.image_spans.len(), 1);
        // an image without a raw literal is skipped by the derivation
        let spans = vec![ImageSpanRecord::default()];
        assert_eq!(derive_flat_from_raw("ab", &spans), "ab");
    }

    #[test]
    fn snapping_and_range_replacement_respect_character_boundaries() {
        assert_eq!(snap_to_utf8_char_start("a\u{4e2d}b", 2), 1);
        assert_eq!(snap_to_utf8_char_start("a\u{4e2d}b", 3), 1, "inside the 3-byte sequence");
        assert_eq!(snap_to_utf8_char_start("a\u{4e2d}b", 4), 4);
        assert_eq!(snap_to_utf8_char_start("abc", 0), 0);
        assert_eq!(replace_utf16_range("a\u{4e2d}b", 1, 2, "XY"), "aXYb");
        assert_eq!(replace_utf16_range("abc", 2, 1, "Z"), "aZc", "reversed range is ordered");
        assert_eq!(replace_utf16_range("abc", 0, 0, ""), "abc");
    }

    #[test]
    fn text_input_state_json_defaults_and_clamps() {
        let parsed = parse_text_input_state_json(r#"{"text":"a\u4e2d","selectionStart":9,"selectionEnd":-1}"#);
        assert_eq!(parsed, ParsedTextInputState { text: "a\u{4e2d}".into(), selection_start: 2, selection_end: 0 });
        let parsed = parse_text_input_state_json(r#"{"text":"ab"}"#);
        assert_eq!((parsed.selection_start, parsed.selection_end), (2, 2), "missing start -> end of text");
        let parsed = parse_text_input_state_json(r#"{"text":"ab","selectionStart":1}"#);
        assert_eq!((parsed.selection_start, parsed.selection_end), (1, 1));
        assert_eq!(parse_text_input_state_json("not json"), ParsedTextInputState::default());
        assert_eq!(parse_text_input_state_json(""), ParsedTextInputState::default());
    }

    #[test]
    fn payload_reports_raw_text_and_raw_selection() {
        let state = TextEditorState {
            cached_text: "[smile]ab".to_owned(),
            image_spans: vec![ImageSpanRecord { flat_offset: 0, utf16_offset: 0, raw_literal: "[smile]".into() }],
            length_limit_type: 1,
            ..Default::default()
        };
        // No controller on the host: ReadSelection falls back to 0/0.
        let payload = build_text_input_state_payload(&state, "", (0, 0));
        let payload = payload.as_ref();
        let text: String = String::from_utf16(payload.get("text").unwrap().as_utf16().unwrap()).unwrap();
        assert_eq!(text, "[smile]ab");
        assert_eq!(payload.get("selectionStart").unwrap().to_int(-1), 0);
        assert_eq!(payload.get("compositionStart").unwrap().to_int(0), -1);
        assert_eq!(payload.get("compositionEnd").unwrap().to_int(0), -1);
        assert_eq!(payload.get("length").unwrap().to_int(0), 3);
    }

    #[test]
    fn line_height_is_explicit_or_derived() {
        let mut style = EditorStyle::default();
        assert!((resolve_line_height_vp(&style) - 21.0).abs() < 1e-6);
        style.font_size = 0.0;
        assert_eq!(resolve_line_height_vp(&style), 0.0);
        style.font_size = 20.0;
        style.line_height_set = true;
        style.line_height = 10.0;
        assert_eq!(resolve_line_height_vp(&style), 20.0, "never below the font size");
        style.line_height = 30.0;
        assert_eq!(resolve_line_height_vp(&style), 30.0);
    }
}
