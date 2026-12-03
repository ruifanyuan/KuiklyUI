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

//! Port of `expand/components/richtext/KRRichTextView.{h,cpp}`: the rich
//! text node. With `KR_TEXT_RENDER_V2_ENABLED` off the node is an
//! `ARKUI_NODE_CUSTOM` whose foreground draw paints the typography the
//! shadow measured (plus selection highlights, truncated last lines and
//! the post processor's image spans). Also holds the paragraph / line
//! selection geometry (`KRParagraphInfo`, `KRLineInfo`, ICU break
//! iterators for word / sentence / character boundaries).

use std::any::Any;
use std::collections::BTreeMap;
use std::os::raw::{c_int, c_void};
use std::sync::{Arc, Mutex};

use kr_core::callback::RenderCallback;
use kr_core::host::{RootPtr, Shadow};
use kr_core::value::Arg;
use kr_core::view::{Point, Rect, SelectionRects, View};
use kr_json::Json;
use kr_ffi::bindings::arkui::{
    OH_ArkUI_DrawContext_GetCanvas, OH_ArkUI_NodeCustomEvent_GetDrawContextInDraw, ArkUI_NodeCustomEvent,
};
use kr_ffi::bindings::drawing::*;
use kr_ffi::bindings::image::{
    OH_PixelmapImageInfo_Create, OH_PixelmapImageInfo_GetHeight, OH_PixelmapImageInfo_GetWidth, OH_PixelmapImageInfo_Release,
    OH_PixelmapNative_GetImageInfo, Image_ErrorCode_IMAGE_SUCCESS,
};

use super::kr_custom_emoji_pixmap_cache::KRCustomEmojiPixmapCache;
use super::kr_paragraph::KRParagraph;
use super::kr_rich_text_shadow::{
    oh_drawing_destroy_text_line, oh_drawing_get_drawing_array_size, oh_drawing_get_end_from_range,
    oh_drawing_get_start_from_range, oh_drawing_get_text_line_by_index, oh_drawing_text_line_create_truncated_line,
    oh_drawing_text_line_paint, oh_drawing_typography_get_line_text_range, KRRichTextShadow,
};
use super::{to_float, TextSelectionType, KR_TEXT_RENDER_V2_ENABLED};
use crate::node::{self, Node};
use crate::view::ViewBase;
use crate::view_hooks::ViewHooks;

const PROP_LINE_BREAK_MARGIN: &str = "lineBreakMargin";
const PROP_CLICK: &str = "click";
const PROP_LONG_PRESS: &str = "longPress";
/// `kMaxAdvancePerGlyph`: code units probed for one glyph rect.
const MAX_ADVANCE_PER_GLYPH: i32 = 4;

// `UBRK_*` (unicode/ubrk.h) through `libicu.so`, which the C++ linked
// for the same purpose.
#[cfg(target_env = "ohos")]
#[link(name = "icu")]
extern "C" {
    fn ubrk_open(ty: c_int, locale: *const std::os::raw::c_char, text: *const u16, length: c_int, status: *mut c_int) -> *mut c_void;
    fn ubrk_following(bi: *mut c_void, pos: c_int) -> c_int;
    fn ubrk_preceding(bi: *mut c_void, pos: c_int) -> c_int;
    fn ubrk_getRuleStatus(bi: *mut c_void) -> c_int;
    fn ubrk_close(bi: *mut c_void);
}

/// Host fallbacks: no ICU on the host, so every boundary is "not found".
#[cfg(not(target_env = "ohos"))]
#[allow(non_snake_case)]
mod ubrk_host {
    use super::*;
    pub unsafe extern "C" fn ubrk_open(
        _: c_int,
        _: *const std::os::raw::c_char,
        _: *const u16,
        _: c_int,
        status: *mut c_int,
    ) -> *mut c_void {
        if !status.is_null() {
            unsafe { *status = 1 };
        }
        std::ptr::null_mut()
    }
    pub unsafe extern "C" fn ubrk_following(_: *mut c_void, _: c_int) -> c_int {
        UBRK_DONE
    }
    pub unsafe extern "C" fn ubrk_preceding(_: *mut c_void, _: c_int) -> c_int {
        UBRK_DONE
    }
    pub unsafe extern "C" fn ubrk_getRuleStatus(_: *mut c_void) -> c_int {
        0
    }
    pub unsafe extern "C" fn ubrk_close(_: *mut c_void) {}
}
#[cfg(not(target_env = "ohos"))]
use ubrk_host::*;

const UBRK_CHARACTER: c_int = 0;
const UBRK_WORD: c_int = 1;
const UBRK_SENTENCE: c_int = 3;
const UBRK_DONE: c_int = -1;
const UBRK_WORD_NONE: c_int = 0;
const UBRK_WORD_NONE_LIMIT: c_int = 100;

/// `KRLineInfo`: a line's metrics plus its glyph rects by text offset.
#[derive(Clone, Debug)]
pub struct KRLineInfo {
    pub line_metrics: OH_Drawing_LineMetrics,
    rects: BTreeMap<i32, Rect>,
}

impl Default for KRLineInfo {
    fn default() -> Self {
        // SAFETY: a plain C metrics struct; zeroed like `OH_Drawing_LineMetrics m = {}`.
        KRLineInfo {
            line_metrics: unsafe { std::mem::zeroed() },
            rects: BTreeMap::new(),
        }
    }
}

impl KRLineInfo {
    fn insert(&mut self, i: i32, rect: Rect) {
        self.rects.insert(i, rect);
    }

    fn front(&self) -> Rect {
        self.rects.values().next().copied().unwrap_or_default()
    }

    fn back(&self) -> Rect {
        self.rects.values().next_back().copied().unwrap_or_default()
    }

    fn back_offset(&self) -> i32 {
        self.rects.keys().next_back().copied().unwrap_or(0)
    }

    fn get(&self, i: i32) -> Rect {
        self.rects.get(&i).copied().unwrap_or_default()
    }

    fn for_each(&self, mut visitor: impl FnMut(i32, Rect)) {
        for (i, rect) in &self.rects {
            visitor(*i, *rect);
        }
    }

    fn front_index(&self) -> i32 {
        self.rects.keys().next().copied().unwrap_or(0)
    }

    fn back_index(&self) -> i32 {
        self.rects.keys().next_back().copied().unwrap_or(0)
    }

    /// First glyph offset within `[begin, end)`, or -1.
    fn first_index_in_range(&self, begin: i32, end: i32) -> i32 {
        match self.rects.range(begin..end).next() {
            Some((&i, _)) => i,
            None => -1,
        }
    }

    /// Last glyph offset within `[begin, end)`, or -1.
    fn last_index_in_range(&self, begin: i32, end: i32) -> i32 {
        self.rects.range(begin..end).next_back().map_or(-1, |(&i, _)| i)
    }
}

/// `KRParagraphSelectionInfo`.
#[derive(Clone, Debug, Default)]
pub struct ParagraphSelectionInfo {
    pub selection_rects: Vec<Rect>,
    /// Typography offsets count every placeholder as one unit;
    /// `text_content` has none.
    pub text_content: Vec<u16>,
    /// `(span_index, begin, end)`.
    pub span_offsets: Vec<(i32, i32, i32)>,
    pub start: i32,
    pub end: i32,
    pub first_char_width: f32,
    pub last_char_width: f32,
}

impl ParagraphSelectionInfo {
    /// `TextIndexForTypographyOffset`.
    pub fn text_index_for_typography_offset(&self, offset: i32) -> i32 {
        if offset <= 0 || self.span_offsets.is_empty() {
            return offset.max(0);
        }
        let mut text_index = 0;
        for &(_, begin, end) in &self.span_offsets {
            if offset <= begin {
                return text_index;
            }
            if offset < end {
                return text_index + (offset - begin);
            }
            text_index += end - begin;
        }
        text_index
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SelectionStrategy {
    Leading,
    Trailing,
}

/// `KRParagraphInfo`: the laid-out lines of a typography plus the
/// selection geometry computed from them.
#[derive(Clone, Debug, Default)]
pub struct KRParagraphInfo {
    pub line_info_list: Vec<KRLineInfo>,
    pub text_content: Vec<u16>,
    pub typography: *mut OH_Drawing_Typography,
    pub width: f32,
    pub height: f32,
    /// `(span_index, begin, end)`.
    pub span_offsets: Vec<(i32, i32, i32)>,
}

unsafe impl Send for KRParagraphInfo {}

fn is_line_terminator(c: u16) -> bool {
    c == b'\n' as u16 || c == b'\r' as u16 || c == 0x2028 || c == 0x2029 || c == 0x0085
}

/// `GetBreakIteratorBoundary`: the ICU segment `[begin, end)` holding
/// `offset`; with `words_only`, non-word segments report "not found".
fn break_iterator_boundary(ty: c_int, text: &[u16], offset: i32, words_only: bool) -> (i32, i32) {
    let length = text.len() as i32;
    if offset < 0 || offset >= length {
        return (offset, offset);
    }
    let mut status: c_int = 0;
    // SAFETY: ICU C API on a live buffer for the iterator's lifetime.
    let iterator = unsafe { ubrk_open(ty, std::ptr::null(), text.as_ptr(), length, &mut status) };
    if status > 0 || iterator.is_null() {
        kr_ffi::kr_log_error!("ubrk_open failed, type:{}, status:{}", ty, status);
        if !iterator.is_null() {
            // SAFETY: as above.
            unsafe { ubrk_close(iterator) };
        }
        return (offset, offset);
    }
    // SAFETY: `iterator` is open; text outlives the calls.
    let (end, rule_status, begin) = unsafe {
        let mut end = ubrk_following(iterator, offset);
        if end == UBRK_DONE {
            end = length;
        }
        // The rule status describes the segment ending at that boundary.
        let rule_status = ubrk_getRuleStatus(iterator);
        let mut begin = ubrk_preceding(iterator, end);
        if begin == UBRK_DONE {
            begin = 0;
        }
        ubrk_close(iterator);
        (end, rule_status, begin)
    };
    if words_only && (UBRK_WORD_NONE..UBRK_WORD_NONE_LIMIT).contains(&rule_status) {
        return (offset, offset);
    }
    (begin, end)
}

impl KRParagraphInfo {
    /// `GetCharacterBoundary`.
    fn character_boundary(&self, offset: i32) -> (i32, i32) {
        let boundary = break_iterator_boundary(UBRK_CHARACTER, &self.text_content, offset, false);
        if boundary.0 >= boundary.1 {
            return (offset, offset + 1);
        }
        boundary
    }

    fn word_boundary(&self, offset: i32) -> (i32, i32) {
        break_iterator_boundary(UBRK_WORD, &self.text_content, offset, true)
    }

    /// Trailing spaces / line terminators stay inside the sentence, aligned
    /// with iOS and Android.
    fn sentence_boundary(&self, offset: i32) -> (i32, i32) {
        break_iterator_boundary(UBRK_SENTENCE, &self.text_content, offset, false)
    }

    /// A paragraph is delimited by line terminators, which are not part of
    /// the range; touching a terminator selects the paragraph it ends.
    fn paragraph_boundary(&self, offset: i32) -> (i32, i32) {
        let length = self.text_content.len() as i32;
        if offset < 0 || offset >= length {
            return (offset, offset);
        }
        let mut begin = offset;
        while begin > 0 && !is_line_terminator(self.text_content[(begin - 1) as usize]) {
            begin -= 1;
        }
        let mut end = offset;
        while end < length && !is_line_terminator(self.text_content[end as usize]) {
            end += 1;
        }
        (begin, end)
    }

    /// The half-open range of the span containing `offset`, or an empty
    /// range when none does.
    fn span_boundary(&self, offset: i32) -> (i32, i32) {
        for &(_, begin, end) in &self.span_offsets {
            if offset >= begin && offset < end {
                return (begin, end);
            }
        }
        (offset, offset)
    }

    /// `GetBoundary`: every type falls back to the grapheme cluster under
    /// the touch point.
    fn boundary(&self, ty: i32, offset: i32) -> (i32, i32) {
        let mut boundary = match ty {
            t if t == TextSelectionType::Word as i32 => self.word_boundary(offset),
            t if t == TextSelectionType::Sentence as i32 => self.sentence_boundary(offset),
            t if t == TextSelectionType::Paragraph as i32 => self.paragraph_boundary(offset),
            t if t == TextSelectionType::Span as i32 => self.span_boundary(offset),
            _ => (offset, offset),
        };
        if boundary.0 >= boundary.1 {
            boundary = self.character_boundary(offset);
        }
        boundary
    }

    /// `GetSelectionRectsAll`.
    pub fn selection_rects_all(&self) -> ParagraphSelectionInfo {
        let density = node::dpi();
        let mut selected_rect_list = Vec::new();
        for line_info in &self.line_info_list {
            let start_rect = line_info.front();
            let end_rect = line_info.back();
            selected_rect_list.push(Rect::new(
                start_rect.x / density,
                line_info.line_metrics.y as f32 / density,
                (end_rect.x - start_rect.x + end_rect.width) / density,
                line_info.line_metrics.height as f32 / density,
            ));
        }
        ParagraphSelectionInfo {
            selection_rects: selected_rect_list,
            text_content: self.text_content.clone(),
            span_offsets: self.span_offsets.clone(),
            start: 0,
            end: self
                .line_info_list
                .last()
                .map_or(0, |l| l.line_metrics.endIndex as i32),
            first_char_width: 0.0,
            last_char_width: 0.0,
        }
    }

    /// `GetSelectionRects2(p0, p1, type)` (vp).
    #[allow(unused_assignments)]
    pub fn selection_rects_2(&self, p0: Point, p1: Point, ty: i32) -> ParagraphSelectionInfo {
        let density = node::dpi();
        if self.line_info_list.is_empty() {
            return ParagraphSelectionInfo {
                text_content: self.text_content.clone(),
                span_offsets: self.span_offsets.clone(),
                ..Default::default()
            };
        }
        let mut points = [p0, p1];
        let mut line_numbers = [0usize; 2];
        for (point_index, p) in points.iter().enumerate() {
            let point = Point::new(p.x * density, p.y * density);
            let mut min_distance = 100000.0f32;
            let mut which_line: i32 = -1;
            for (line_index, line_info) in self.line_info_list.iter().enumerate() {
                let center = line_info.line_metrics.y as f32 + line_info.line_metrics.height as f32 / 2.0;
                let distance = (center - point.y).abs();
                if distance < min_distance {
                    min_distance = distance;
                    which_line = line_index as i32;
                }
            }
            line_numbers[point_index] = which_line.max(0) as usize;
        }

        if line_numbers[0] > line_numbers[1] {
            line_numbers.swap(0, 1);
            points.swap(0, 1);
        }

        let mut first_line_text_offset: i32;
        let mut first_line_text_is_first_in_line = true;
        let mut first_line_text_is_last_in_line = true;
        let mut which_part_of_first_line_text = SelectionStrategy::Leading;
        let mut last_line_text_offset: i32;
        let mut last_line_text_is_first_in_line = true;
        let mut last_line_text_is_last_in_line = true;
        let mut which_part_of_last_line_text = SelectionStrategy::Trailing;
        let mut rects: Vec<Rect> = Vec::new();
        {
            let line_info = self.line_info_list[line_numbers[0]].clone();
            let first_point = Point::new(points[0].x * density, points[0].y * density);
            if first_point.y < self.line_info_list[line_numbers[0]].line_metrics.y as f32 {
                first_line_text_offset = self.line_info_list[line_numbers[0]].line_metrics.startIndex as i32;
            } else {
                first_line_text_offset = get_offset_in_line(
                    &line_info,
                    points[0],
                    &mut which_part_of_first_line_text,
                    &mut first_line_text_is_first_in_line,
                    &mut first_line_text_is_last_in_line,
                );
            }
        }
        {
            let line_info = self.line_info_list[line_numbers[1]].clone();
            let last_point = Point::new(points[1].x * density, points[1].y * density);
            let metrics = &self.line_info_list[line_numbers[1]].line_metrics;
            if last_point.y > (metrics.y + metrics.height) as f32 {
                last_line_text_offset = self.line_info_list[line_numbers[1]].back_offset();
            } else {
                last_line_text_offset = get_offset_in_line(
                    &line_info,
                    points[1],
                    &mut which_part_of_last_line_text,
                    &mut last_line_text_is_first_in_line,
                    &mut last_line_text_is_last_in_line,
                );
            }
        }

        if first_line_text_offset > last_line_text_offset {
            std::mem::swap(&mut first_line_text_offset, &mut last_line_text_offset);
            std::mem::swap(&mut first_line_text_is_first_in_line, &mut last_line_text_is_first_in_line);
            std::mem::swap(&mut first_line_text_is_last_in_line, &mut last_line_text_is_last_in_line);
        }

        // Expand the touched offset to the range of `type`. Dragging reuses
        // CHARACTER with two distinct points, so CHARACTER only expands
        // when both points coincide.
        let expand_by_type = matches!(
            ty,
            t if t == TextSelectionType::Word as i32
                || t == TextSelectionType::Sentence as i32
                || t == TextSelectionType::Paragraph as i32
                || t == TextSelectionType::Span as i32
                || (t == TextSelectionType::Character as i32 && p0 == p1)
        );
        let mut range_start: i32 = -1;
        let mut range_end: i32 = -1;
        if expand_by_type && first_line_text_offset >= 0 {
            let (boundary_start, boundary_end) = self.boundary(ty, first_line_text_offset);
            // Map [boundary_start, boundary_end) onto glyph offsets; the
            // start line locks onto the FIRST matching line so a soft-wrap
            // boundary never pushes it one line too far.
            let mut first_line: i32 = -1;
            let mut first_offset: i32 = -1;
            let mut last_line: i32 = -1;
            let mut last_offset: i32 = -1;
            for (i, line) in self.line_info_list.iter().enumerate() {
                if first_line < 0 {
                    let offset = line.first_index_in_range(boundary_start, boundary_end);
                    if offset >= 0 {
                        first_line = i as i32;
                        first_offset = offset;
                    }
                }
                let offset = line.last_index_in_range(boundary_start, boundary_end);
                if offset >= 0 {
                    last_line = i as i32;
                    last_offset = offset;
                }
            }
            if first_line >= 0 && last_line >= 0 {
                range_start = boundary_start;
                range_end = boundary_end;
                line_numbers[0] = first_line as usize;
                line_numbers[1] = last_line as usize;
                // `last_line_text_offset` stays inclusive.
                first_line_text_offset = first_offset;
                last_line_text_offset = last_offset;
                // The flags described the raw touch points: reset them so
                // the rect logic takes the "has width" branches.
                first_line_text_is_first_in_line = false;
                first_line_text_is_last_in_line = false;
                last_line_text_is_first_in_line = false;
                last_line_text_is_last_in_line = false;
                which_part_of_first_line_text = SelectionStrategy::Leading;
                which_part_of_last_line_text = SelectionStrategy::Trailing;
            }
        }

        let mut first_char_width: f32 = -1.0;
        let mut last_char_width: f32 = -1.0;
        let line_rect = |line: &KRLineInfo, x: f32, width: f32| {
            Rect::new(
                x / density,
                line.line_metrics.y as f32 / density,
                width / density,
                line.line_metrics.height as f32 / density,
            )
        };
        if line_numbers[0] == line_numbers[1] {
            let line_info = &self.line_info_list[line_numbers[0]];
            if last_line_text_is_first_in_line
                && first_line_text_is_first_in_line
                && which_part_of_last_line_text == which_part_of_first_line_text
            {
                let start_rect = line_info.get(first_line_text_offset);
                rects.push(line_rect(line_info, start_rect.x, 0.0));
                first_char_width = start_rect.width;
            } else {
                let start_rect = line_info.get(first_line_text_offset);
                let end_rect = line_info.get(last_line_text_offset);
                rects.push(line_rect(line_info, start_rect.x, end_rect.x - start_rect.x + end_rect.width));
                first_char_width = start_rect.width;
                last_char_width = end_rect.width;
            }
        } else {
            {
                let line_info = &self.line_info_list[line_numbers[0]];
                if !(first_line_text_is_last_in_line && which_part_of_first_line_text == SelectionStrategy::Trailing) {
                    let start_rect = line_info.get(first_line_text_offset);
                    let end_rect = line_info.back();
                    rects.push(line_rect(line_info, start_rect.x, end_rect.x - start_rect.x + end_rect.width));
                    first_char_width = start_rect.width;
                } else {
                    let end_rect = line_info.back();
                    rects.push(line_rect(line_info, end_rect.x + end_rect.width, 0.0));
                    first_char_width = end_rect.width;
                }
            }
            for line_info in &self.line_info_list[line_numbers[0] + 1..line_numbers[1]] {
                rects.push(line_rect(
                    line_info,
                    line_info.line_metrics.x as f32,
                    line_info.line_metrics.width as f32,
                ));
                if first_char_width < 0.0 {
                    first_char_width = line_info.front().width;
                } else {
                    last_char_width = line_info.back().width;
                }
            }
            {
                let line_info = &self.line_info_list[line_numbers[1]];
                let end_rect = line_info.get(last_line_text_offset);
                let start_rect = line_info.front();
                if !(last_line_text_is_first_in_line && which_part_of_last_line_text == SelectionStrategy::Leading) {
                    rects.push(line_rect(line_info, start_rect.x, end_rect.x - start_rect.x + end_rect.width));
                } else {
                    rects.push(line_rect(line_info, start_rect.x, 0.0));
                }
                last_char_width = end_rect.width;
            }
        }

        ParagraphSelectionInfo {
            text_content: self.text_content.clone(),
            span_offsets: self.span_offsets.clone(),
            start: if range_start >= 0 {
                range_start
            } else {
                first_line_text_offset
            },
            end: if range_start >= 0 {
                range_end
            } else if rects.is_empty() || rects[0].width <= 0.0 {
                last_line_text_offset
            } else {
                last_line_text_offset + 1
            },
            selection_rects: rects,
            first_char_width: if first_char_width > 0.0 { first_char_width / density } else { 0.0 },
            last_char_width: if last_char_width > 0.0 { last_char_width / density } else { 0.0 },
        }
    }
}

/// `GetOffsetInLine`: the glyph whose centre is nearest to the point.
fn get_offset_in_line(
    info: &KRLineInfo,
    point_in: Point,
    which_part: &mut SelectionStrategy,
    first_in_line: &mut bool,
    last_in_line: &mut bool,
) -> i32 {
    let density = node::dpi();
    let point = Point::new(point_in.x * density, point_in.y * density);
    let mut min_distance = 100000.0f32;
    let mut index: i32 = -1;
    info.for_each(|i, rect| {
        let dist = (point.x - rect.x - rect.width / 2.0).abs();
        if dist < min_distance {
            min_distance = dist;
            index = i;
        }
    });
    *first_in_line = index == info.front_index();
    *last_in_line = index == info.back_index();
    if index == -1 {
        index = info.front_index();
    }
    let rect = info.get(index);
    *which_part = if point.x - rect.x - rect.width / 2.0 > 0.0 {
        SelectionStrategy::Trailing
    } else {
        SelectionStrategy::Leading
    };
    index
}

struct ViewState {
    shadow: Option<Arc<dyn Shadow>>,
    paragraph: Option<Arc<KRParagraph>>,
    last_draw_frame_width: f32,
    line_break_margin: f32,
    selection: ParagraphSelectionInfo,
}

/// `KRRichTextView` (and, with `gradient = true`,
/// `KRGradientRichTextView`).
pub struct KRRichTextView {
    base: ViewBase,
    gradient: bool,
    state: Mutex<ViewState>,
}

impl KRRichTextView {
    /// A fresh view; use [`KRRichTextView::create`] to wire the hooks.
    pub fn new() -> KRRichTextView {
        Self::new_variant(false)
    }

    fn new_variant(gradient: bool) -> KRRichTextView {
        KRRichTextView {
            base: ViewBase::new(),
            gradient,
            state: Mutex::new(ViewState {
                shadow: None,
                paragraph: None,
                last_draw_frame_width: -1.0,
                line_break_margin: 0.0,
                selection: ParagraphSelectionInfo::default(),
            }),
        }
    }

    /// Builds a view wired to its `Arc`.
    pub fn create() -> Arc<KRRichTextView> {
        Self::create_variant(false)
    }

    /// `std::make_shared<KRGradientRichTextView>()`.
    pub fn create_gradient() -> Arc<KRRichTextView> {
        Self::create_variant(true)
    }

    fn create_variant(gradient: bool) -> Arc<KRRichTextView> {
        let view = Arc::new(KRRichTextView::new_variant(gradient));
        let hooks: std::sync::Weak<dyn ViewHooks> = Arc::downgrade(&view) as _;
        let view_weak: std::sync::Weak<dyn View> = Arc::downgrade(&view) as _;
        view.base.bind(view_weak, hooks);
        view
    }

    pub fn base(&self) -> &ViewBase {
        &self.base
    }

    /// `dynamic_pointer_cast<KRRichTextView>`.
    pub fn of(view: &dyn View) -> Option<&KRRichTextView> {
        (view as &dyn Any).downcast_ref::<KRRichTextView>()
    }

    fn shadow(&self) -> Option<Arc<KRRichTextShadow>> {
        self.text_shadow()
    }

    /// The shadow as a strong rich text shadow (`dynamic_pointer_cast`).
    fn text_shadow(&self) -> Option<Arc<KRRichTextShadow>> {
        let shadow = self.state.lock().unwrap_or_else(|p| p.into_inner()).shadow.clone()?;
        KRRichTextShadow::of(&shadow)?.strong()
    }

    fn set_needs_display(&self) {
        if let Some(mark) = node::node_api().markDirty {
            // SAFETY: the node is live.
            unsafe { mark(self.base.node(), kr_ffi::bindings::arkui::ArkUI_NodeDirtyFlag_NODE_NEED_RENDER) };
        }
    }

    /// `FirstSelectionRect`.
    pub fn first_selection_rect(&self) -> Rect {
        self.state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .selection
            .selection_rects
            .first()
            .copied()
            .unwrap_or_default()
    }

    /// `LastSelectionRect`.
    pub fn last_selection_rect(&self) -> Rect {
        self.state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .selection
            .selection_rects
            .last()
            .copied()
            .unwrap_or_default()
    }

    /// `GetSelectionInfo`.
    pub fn selection_info(&self) -> ParagraphSelectionInfo {
        self.state.lock().unwrap_or_else(|p| p.into_inner()).selection.clone()
    }

    /// `SetSelectionAll`.
    pub fn set_selection_all(&self) {
        let info = self.get_paragraph_info().selection_rects_all();
        {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            state.selection = info;
        }
        self.base.set_selected(true);
        self.set_needs_display();
    }

    /// `SetSelection(start, end, type)`.
    pub fn set_selection(&self, start: Point, end: Point, ty: i32) -> ParagraphSelectionInfo {
        let info = self.get_paragraph_info().selection_rects_2(start, end, ty);
        {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            state.selection = info.clone();
        }
        self.base.set_selected(true);
        self.set_needs_display();
        info
    }

    /// `GetParagraphInfo`: lines, glyph rects and the text of the main
    /// thread typography.
    pub fn get_paragraph_info(&self) -> KRParagraphInfo {
        let mut paragraph_info = KRParagraphInfo::default();
        let Some(text_shadow) = self.shadow() else {
            return paragraph_info;
        };
        let Some(typo) = text_shadow.main_thread_typography_handle() else {
            return paragraph_info;
        };
        let frame = self.base.frame();
        paragraph_info.width = frame.width;
        paragraph_info.height = frame.height;
        paragraph_info.text_content = text_shadow.text_content();
        paragraph_info.span_offsets = text_shadow.span_offsets();
        paragraph_info.typography = typo.0;
        // SAFETY: `typo` keeps the typography alive for the whole pass.
        unsafe {
            let line_count = OH_Drawing_TypographyGetLineCount(typo.0);
            for i in 0..line_count {
                let mut line_info = KRLineInfo::default();
                OH_Drawing_TypographyGetLineInfo(typo.0, i as c_int, true, true, &mut line_info.line_metrics);
                if let (Some(range), Some(start), Some(end)) = (
                    oh_drawing_typography_get_line_text_range(),
                    oh_drawing_get_start_from_range(),
                    oh_drawing_get_end_from_range(),
                ) {
                    let text_range = range(typo.0, i as c_int, true);
                    if !text_range.is_null() {
                        let _ = (start(text_range), end(text_range));
                    }
                }
                let mut index = line_info.line_metrics.startIndex as i32;
                while index < line_info.line_metrics.endIndex as i32 {
                    let mut advance_count = 1;
                    // A glyph may span several code units (surrogate pairs
                    // / combining marks): widen the query until a rect
                    // comes back.
                    let mut boxes: *mut OH_Drawing_TextBox = std::ptr::null_mut();
                    let mut count = 0;
                    while advance_count < MAX_ADVANCE_PER_GLYPH {
                        boxes = OH_Drawing_TypographyGetRectsForRange(
                            typo.0,
                            index as usize,
                            (index + advance_count) as usize,
                            OH_Drawing_RectHeightStyle_RECT_HEIGHT_STYLE_TIGHT,
                            OH_Drawing_RectWidthStyle_RECT_WIDTH_STYLE_TIGHT,
                        );
                        count = OH_Drawing_GetSizeOfTextBox(boxes);
                        if count > 0 {
                            break;
                        }
                        advance_count += 1;
                    }
                    if count == 1 {
                        for bi in 0..count {
                            let left = OH_Drawing_GetLeftFromTextBox(boxes, bi as c_int);
                            let right = OH_Drawing_GetRightFromTextBox(boxes, bi as c_int);
                            let top = OH_Drawing_GetTopFromTextBox(boxes, bi as c_int);
                            let bottom = OH_Drawing_GetBottomFromTextBox(boxes, bi as c_int);
                            line_info.insert(index, Rect::new(left, top, right - left, bottom - top));
                        }
                    }
                    if !boxes.is_null() {
                        OH_Drawing_TypographyDestroyTextBox(boxes);
                    }
                    index += advance_count;
                }
                paragraph_info.line_info_list.push(line_info);
            }
        }
        paragraph_info
    }

    /// `GetTextContent`.
    pub fn text_content(&self) -> Vec<u16> {
        self.shadow().map_or_else(Vec::new, |s| s.text_content())
    }

    /// `GetSelectedContent(pre, post)`.
    pub fn selected_content(&self) -> (Vec<u16>, Vec<u16>, Vec<u16>) {
        let state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        let selection = &state.selection;
        let str16 = &selection.text_content;
        let n = str16.len();
        let sel_end = (selection.text_index_for_typography_offset(selection.end).max(0) as usize).min(n);
        let sel_start = (selection.text_index_for_typography_offset(selection.start).max(0) as usize).min(sel_end);
        let mut pre = Vec::new();
        let mut post = Vec::new();
        if sel_start > 0 {
            pre = str16[..sel_start].to_vec();
        }
        if sel_end < n {
            post = str16[sel_end..].to_vec();
        }
        (pre, post, str16[sel_start..sel_end].to_vec())
    }

    /// `OnForegroundDraw`.
    fn on_foreground_draw(&self, event: *mut ArkUI_NodeCustomEvent) {
        let Some(rich_text_shadow) = self.shadow() else {
            kr_ffi::kr_log_error!(
                "OnForegroundDraw, shadow or frame not ready, shadow: null, frame width:{}",
                self.base.frame().width
            );
            return;
        };
        if self.base.frame().width == 0.0 {
            kr_ffi::kr_log_error!(
                "OnForegroundDraw, shadow or frame not ready, frame width:{}",
                self.base.frame().width
            );
            return;
        }
        if let Some(root) = self.base.root() {
            if root
                .core()
                .is_some_and(|core| super::core_is_perform_main_tasking(&core))
            {
                // Defer to the next loop: a Kotlin task is running.
                let node = self.base.node() as usize;
                kr_thread::main_thread::run_on_main_thread_for_next_loop(Box::new(move || mark_dirty(node as Node)));
                kr_ffi::kr_log_error!("OnForegroundDraw, IsPerformMainTasking Skip");
                return;
            }
        }
        // A strong reference for this call stack: a Kotlin callback
        // re-entering measure cannot free the typography under us.
        let Some(text_typo) = rich_text_shadow.main_thread_typography_handle() else {
            kr_ffi::kr_log_error!("OnForegroundDraw, textTypo null");
            return;
        };
        let draw_offset_y = rich_text_shadow.draw_offset_y();
        let text_align = rich_text_shadow.text_align();

        let text_typo_size = rich_text_shadow.main_measure_size();
        // SAFETY: the event is live; the canvas belongs to it.
        let (draw_context, drawing_handle) = unsafe {
            let ctx = OH_ArkUI_NodeCustomEvent_GetDrawContextInDraw(event);
            (ctx, OH_ArkUI_DrawContext_GetCanvas(ctx) as *mut OH_Drawing_Canvas)
        };
        let _ = draw_context;
        let frame_width = self.base.frame().width;
        let (last_draw_frame_width, line_break_margin, selection_rects) = {
            let state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            (state.last_draw_frame_width, state.line_break_margin, state.selection.selection_rects.clone())
        };
        let mut need_re_layout = last_draw_frame_width > 0.0 && (last_draw_frame_width - frame_width).abs() > 0.01;
        if (text_typo_size.0 - frame_width as f64).abs() > 1.0 || text_align != OH_Drawing_TextAlign_TEXT_ALIGN_LEFT {
            need_re_layout = true;
        }
        // SAFETY: layout / paint on the live typography and canvas; every
        // drawing object is created and destroyed here.
        unsafe {
            if need_re_layout {
                let dpi = node::dpi() as f64;
                OH_Drawing_TypographyLayout(text_typo.0, frame_width as f64 * dpi);
                self.state.lock().unwrap_or_else(|p| p.into_inner()).last_draw_frame_width = frame_width;
                if text_align != OH_Drawing_TextAlign_TEXT_ALIGN_LEFT {
                    rich_text_shadow.reset_text_align();
                }
            }

            if !selection_rects.is_empty() {
                let density = node::dpi();
                let background_brush = OH_Drawing_BrushCreate();
                OH_Drawing_BrushSetColor(background_brush, 0x33007DFF);
                OH_Drawing_CanvasAttachBrush(drawing_handle, background_brush);
                let background_path = OH_Drawing_PathCreate();
                for rect in &selection_rects {
                    OH_Drawing_PathReset(background_path);
                    OH_Drawing_PathMoveTo(background_path, rect.x * density, rect.y * density);
                    OH_Drawing_PathLineTo(
                        background_path,
                        (rect.x + rect.width) * density,
                        rect.y * density,
                    );
                    OH_Drawing_PathLineTo(
                        background_path,
                        (rect.x + rect.width) * density,
                        (rect.y + rect.height) * density,
                    );
                    OH_Drawing_PathLineTo(background_path, rect.x * density, (rect.y + rect.height) * density);
                    OH_Drawing_PathClose(background_path);
                    OH_Drawing_CanvasDrawPath(drawing_handle, background_path);
                }
                OH_Drawing_CanvasDetachBrush(drawing_handle);
                OH_Drawing_BrushDestroy(background_brush);
                OH_Drawing_PathDestroy(background_path);
            }

            let exceed = rich_text_shadow.did_exceed_max_lines();
            if let (Some(paint), Some(get_size)) = (oh_drawing_text_line_paint(), oh_drawing_get_drawing_array_size()) {
                if line_break_margin > 0.0 && exceed {
                    let text_lines = rich_text_shadow.text_lines();
                    if text_lines.is_null() {
                        return;
                    }
                    let line_count = get_size(text_lines);
                    for i in 0..line_count {
                        let Some(line) = oh_drawing_get_text_line_by_index().map(|f| f(text_lines, i)) else {
                            break;
                        };
                        if line.is_null() {
                            continue;
                        }
                        let is_last = i + 1 == line_count;
                        if is_last && exceed {
                            if let (Some(truncate), Some(destroy)) =
                                (oh_drawing_text_line_create_truncated_line(), oh_drawing_destroy_text_line())
                            {
                                let ellipsis = b"...\0";
                                let truncated = truncate(
                                    line,
                                    ((frame_width - line_break_margin) * node::dpi()) as f64,
                                    OH_Drawing_EllipsisModal_ELLIPSIS_MODAL_TAIL as c_int,
                                    ellipsis.as_ptr() as *const _,
                                );
                                paint(truncated, drawing_handle, 0.0, -draw_offset_y as f64);
                                destroy(truncated);
                            }
                        } else {
                            paint(line, drawing_handle, 0.0, -draw_offset_y as f64);
                        }
                    }
                    if line_count > 0 {
                        return;
                    }
                }
            }
            // Fallback: paint the whole typography.
            OH_Drawing_TypographyPaint(text_typo.0, drawing_handle, 0.0, -draw_offset_y as f64);
            // Image spans produced by the `richtext` post processor, drawn
            // above the text. Placeholder rects are px (already scaled).
            let image_records = rich_text_shadow.image_draw_records();
            if !image_records.is_empty() {
                let placeholder_rects = OH_Drawing_TypographyGetRectsForPlaceholders(text_typo.0);
                if !placeholder_rects.is_null() {
                    let rect_count = OH_Drawing_GetSizeOfTextBox(placeholder_rects) as i32;
                    let sampling =
                        OH_Drawing_SamplingOptionsCreate(OH_Drawing_FilterMode_FILTER_MODE_LINEAR, OH_Drawing_MipmapMode_MIPMAP_MODE_NONE);
                    for rec in &image_records {
                        if rec.placeholder_index < 0 || rec.placeholder_index >= rect_count {
                            continue;
                        }
                        // The cache's `Arc` keeps the pixmap alive for this
                        // frame even if it is evicted concurrently.
                        let Some(pm_holder) = KRCustomEmojiPixmapCache::instance().get(&rec.src_uri) else {
                            // Not decoded yet: the loaded callback marks
                            // the node dirty for the next frame.
                            continue;
                        };
                        let pm = pm_holder.0;
                        let draw_pm = OH_Drawing_PixelMapGetFromOhPixelMapNative(pm as *mut _);
                        if draw_pm.is_null() {
                            continue;
                        }
                        let left = OH_Drawing_GetLeftFromTextBox(placeholder_rects, rec.placeholder_index);
                        let top = OH_Drawing_GetTopFromTextBox(placeholder_rects, rec.placeholder_index);
                        let right = OH_Drawing_GetRightFromTextBox(placeholder_rects, rec.placeholder_index);
                        let bottom = OH_Drawing_GetBottomFromTextBox(placeholder_rects, rec.placeholder_index);
                        let mut info: *mut kr_ffi::bindings::image::OH_Pixelmap_ImageInfo = std::ptr::null_mut();
                        let mut img_w: u32 = 0;
                        let mut img_h: u32 = 0;
                        OH_PixelmapImageInfo_Create(&mut info);
                        if !info.is_null() && OH_PixelmapNative_GetImageInfo(pm, info) == Image_ErrorCode_IMAGE_SUCCESS {
                            OH_PixelmapImageInfo_GetWidth(info, &mut img_w);
                            OH_PixelmapImageInfo_GetHeight(info, &mut img_h);
                        }
                        if !info.is_null() {
                            OH_PixelmapImageInfo_Release(info);
                        }
                        if img_w == 0 || img_h == 0 {
                            // No size: skip rather than draw an empty src rect.
                            OH_Drawing_PixelMapDissolve(draw_pm);
                            continue;
                        }
                        let src = OH_Drawing_RectCreate(0.0, 0.0, img_w as f32, img_h as f32);
                        let dst = OH_Drawing_RectCreate(left, top - draw_offset_y, right, bottom - draw_offset_y);
                        OH_Drawing_CanvasDrawPixelMapRect(drawing_handle, draw_pm, src, dst, sampling);
                        OH_Drawing_RectDestroy(src);
                        OH_Drawing_RectDestroy(dst);
                        // The native pixmap stays owned by the cache.
                        OH_Drawing_PixelMapDissolve(draw_pm);
                    }
                    if !sampling.is_null() {
                        OH_Drawing_SamplingOptionsDestroy(sampling);
                    }
                    OH_Drawing_TypographyDestroyTextBox(placeholder_rects);
                }
            }
        }
    }
}

fn mark_dirty(node: Node) {
    if let Some(mark) = node::node_api().markDirty {
        // SAFETY: the node is live on the next loop.
        unsafe { mark(node, kr_ffi::bindings::arkui::ArkUI_NodeDirtyFlag_NODE_NEED_RENDER) };
    }
}

/// `GetSelectionFrameInAncestorCoordinate` (vp).
fn selection_frame_in_ancestor(view: &ViewBase, ancestor: &dyn View, p1: Point, p2: Point) -> (Rect, Rect) {
    let (first, second) = if p1.y > p2.y { (p2, p1) } else { (p1, p2) };
    let mut frame = view.frame();
    let origin = node::point_to_ancestor(Point::default(), view.node(), ancestor.node() as Node);
    frame.x = origin.x;
    frame.y = origin.y;
    let mut first = first;
    let mut second = second;
    if first.y < frame.y {
        first = frame.origin();
    }
    if second.y > frame.y + frame.height {
        second = Point::new(frame.x + frame.width, frame.y + frame.height);
    }
    (frame, Rect::from_points(first, second))
}

/// `ConvertPointToChildCoordinate(point, ancestor, child)` (vp).
fn convert_point_to_child(point: Point, ancestor: &dyn View, child: Node) -> Point {
    let offset = node::point_to_ancestor(Point::default(), child, ancestor.node() as Node);
    Point::new(point.x - offset.x, point.y - offset.y)
}

impl Default for KRRichTextView {
    fn default() -> Self {
        Self::new()
    }
}

impl ViewHooks for KRRichTextView {
    fn base(&self) -> &ViewBase {
        &self.base
    }

    /// `CreateNode`: `ARKUI_NODE_TEXT` only for the styled-string path.
    fn create_node(&self) -> Node {
        let ty = if KR_TEXT_RENDER_V2_ENABLED {
            kr_ffi::bindings::arkui::ArkUI_NodeType_ARKUI_NODE_TEXT
        } else {
            kr_ffi::bindings::arkui::ArkUI_NodeType_ARKUI_NODE_CUSTOM
        };
        node::create_node(ty)
    }

    fn reuse_enable(&self) -> bool {
        true
    }

    /// `OnDestroy`: drop the styled string attribute, then the shadow.
    fn on_destroy(&self) {
        node::reset_attribute(
            self.base.node(),
            kr_ffi::bindings::arkui::ArkUI_NodeAttributeType_NODE_TEXT_CONTENT_WITH_STYLED_STRING,
        );
        self.state.lock().unwrap_or_else(|p| p.into_inner()).shadow = None;
    }

    /// `SetShadow`.
    fn set_shadow(&self, shadow: Option<Arc<dyn Shadow>>) {
        let text_shadow = {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            state.shadow = shadow;
            state.paragraph = None;
            // The lock is released before any shadow call: `set_shadow`
            // may run from a Kotlin task while the context thread measures.
            state
                .shadow
                .clone()
                .and_then(|s| KRRichTextShadow::of(&s).and_then(KRRichTextShadow::strong))
        };
        let Some(text_shadow) = text_shadow else { return };
        // Image spans (from the `richtext` post processor) can only be
        // drawn on the V1 path: the styled string is rendered by ArkUI
        // itself, which offers no image hook.
        let use_styled_string = text_shadow.styled_string_enabled();
        if use_styled_string {
            if let Some(paragraph) = text_shadow.paragraph() {
                // SAFETY: the styled string stays alive in `state.paragraph`.
                unsafe {
                    let mut item: kr_ffi::bindings::arkui::ArkUI_AttributeItem = std::mem::zeroed();
                    item.object = paragraph.styled_string() as *mut c_void;
                    node::set_attribute(
                        self.base.node(),
                        kr_ffi::bindings::arkui::ArkUI_NodeAttributeType_NODE_TEXT_CONTENT_WITH_STYLED_STRING,
                        &item,
                    );
                }
                // Ownership is not transferred and the string is not
                // reference counted: keep it alive after the attribute.
                self.state.lock().unwrap_or_else(|p| p.into_inner()).paragraph = Some(paragraph);
            }
        } else {
            self.base.register_custom_event(
                kr_ffi::bindings::arkui::ArkUI_NodeCustomEventType_ARKUI_NODE_CUSTOM_EVENT_ON_FOREGROUND_DRAW,
            );
            self.set_needs_display();
        }
        // The decode callback holds a weak view: no dangling access. It
        // runs on the main thread, so a markDirty is enough.
        if text_shadow.has_image_spans() {
            let weak = self.base.self_weak();
            text_shadow.set_image_loaded_callback(Some(Arc::new(move |_uri| {
                if let Some(view) = weak.as_ref().and_then(std::sync::Weak::upgrade) {
                    if let Some(me) = KRRichTextView::of(view.as_ref()) {
                        me.set_needs_display();
                    }
                }
            })));
        } else {
            text_shadow.set_image_loaded_callback(None);
        }
    }

    /// `DidMoveToParentView`.
    fn did_move_to_parent_view(&self) {
        self.base.register_custom_event(
            kr_ffi::bindings::arkui::ArkUI_NodeCustomEventType_ARKUI_NODE_CUSTOM_EVENT_ON_FOREGROUND_DRAW,
        );
    }

    /// `DidRemoveFromParentView`.
    fn did_remove_from_parent_view(&self) {
        node::reset_attribute(
            self.base.node(),
            kr_ffi::bindings::arkui::ArkUI_NodeAttributeType_NODE_TEXT_CONTENT_WITH_STYLED_STRING,
        );
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        state.shadow = None;
        state.paragraph = None;
        state.last_draw_frame_width = -1.0;
    }

    /// `OnCustomEvent`.
    fn on_custom_event(&self, event: *mut ArkUI_NodeCustomEvent, event_type: u32) {
        if event_type == kr_ffi::bindings::arkui::ArkUI_NodeCustomEventType_ARKUI_NODE_CUSTOM_EVENT_ON_FOREGROUND_DRAW {
            self.on_foreground_draw(event);
        }
    }

    /// `SetProp`: `lineBreakMargin`; `click` / `longPress` get the span
    /// `index` added through `wrap_event_callback`; the gradient view drops
    /// `backgroundImage`.
    fn set_prop(&self, key: &str, value: Arg<'_>, _event: Option<RenderCallback>) -> bool {
        if self.gradient && key == "backgroundImage" {
            return true;
        }
        if key == PROP_LINE_BREAK_MARGIN {
            self.state.lock().unwrap_or_else(|p| p.into_inner()).line_break_margin = to_float(value);
            return true;
        }
        false
    }

    /// `KRGradientRichTextView::ToSetProp` returns before the base class,
    /// so the gradient must not reach the background props handler.
    fn intercept_prop_before_base(&self, key: &str) -> bool {
        self.gradient && key == "backgroundImage"
    }

    fn wrap_event_callback(&self, key: &str, callback: RenderCallback) -> RenderCallback {
        if key != PROP_CLICK && key != PROP_LONG_PRESS {
            return callback;
        }
        // The shadow is read when the event fires (`weakSelf->shadow_`),
        // not when the prop was set.
        let weak = self.base.self_weak();
        let long_press = key == PROP_LONG_PRESS;
        Arc::new(move |res: Json| {
            let shadow = weak
                .as_ref()
                .and_then(std::sync::Weak::upgrade)
                .and_then(|view| KRRichTextView::of(view.as_ref()).and_then(KRRichTextView::shadow));
            match shadow {
                Some(shadow) if long_press => callback(shadow.build_long_press_event_params(&res)),
                Some(shadow) => callback(shadow.build_event_params(&res)),
                None => callback(res),
            }
        })
    }

    /// `ClearSelection`.
    fn reset_prop(&self, key: &str) -> bool {
        if key == PROP_LINE_BREAK_MARGIN {
            self.state.lock().unwrap_or_else(|p| p.into_inner()).line_break_margin = 0.0;
            return true;
        }
        false
    }
}

/// The rich text specifics of `View` (`IsTextView`, selection).
macro_rules! rich_text_view_impl {
    () => {
        fn is_text_view(&self) -> bool {
            true
        }

        /// `ClearSelection`.
        fn clear_selection(&self) {
            {
                let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
                state.selection.start = 0;
                state.selection.end = 0;
                state.selection.selection_rects.clear();
            }
            self.base.set_selected(false);
            self.set_needs_display();
        }

        /// `UpdateSelection(ancestor, p1, p2, type)`.
        fn update_selection(&self, ancestor: &dyn View, ancestor_point1: Point, ancestor_point2: Point, ty: i32) -> bool {
            let (frame, selection_frame) = selection_frame_in_ancestor(&self.base, ancestor, ancestor_point1, ancestor_point2);
            let has_intersection = if selection_frame.is_valid() {
                selection_frame.is_intersect(&frame)
            } else {
                let reverse_frame = Rect::new(
                    ancestor_point1.x.min(ancestor_point2.x),
                    ancestor_point1.y.min(ancestor_point2.y),
                    (ancestor_point1.x - ancestor_point2.x).abs(),
                    (ancestor_point1.y - ancestor_point2.y).abs(),
                );
                reverse_frame.is_intersect(&frame)
            };
            if has_intersection {
                let start = selection_frame.origin();
                let end = Point::new(selection_frame.x + selection_frame.width, selection_frame.y + selection_frame.height);
                let view_start = convert_point_to_child(start, ancestor, self.base.node());
                let view_end = convert_point_to_child(end, ancestor, self.base.node());
                self.set_selection(view_start, view_end, ty);
            }
            self.base.set_selected(has_intersection);
            has_intersection
        }

        fn selection_rects(&self) -> Option<SelectionRects> {
            Some(SelectionRects {
                first: self.first_selection_rect(),
                last: self.last_selection_rect(),
                first_char_width: self.selection_info().first_char_width,
                last_char_width: self.selection_info().last_char_width,
            })
        }

        /// `GetTextContent` as UTF-8 (lossy for unpaired surrogates).
        fn text_content(&self) -> Option<String> {
            let units = KRRichTextView::text_content(self);
            Some(String::from_utf16_lossy(&units))
        }

        /// `GetSelectedContent`: `(selected, pre, post)` as UTF-8.
        fn selected_content(&self) -> Option<(String, String, String)> {
            let (pre, post, selected) = KRRichTextView::selected_content(self);
            Some((
                String::from_utf16_lossy(&selected),
                String::from_utf16_lossy(&pre),
                String::from_utf16_lossy(&post),
            ))
        }
    };
}

impl View for KRRichTextView {
    crate::base_view_body!();
    rich_text_view_impl!();
}
