use std::ops::Range;
use std::time::Duration;

use gpui::prelude::*;
use gpui::{
    App, AvailableSpace, Bounds, ClipboardItem, Context, CursorStyle, Element, ElementId,
    ElementInputHandler, Entity, EntityInputHandler, EventEmitter, FocusHandle, Focusable, Font,
    FontFeatures, FontStyle, FontWeight, GlobalElementId, Hsla, InspectorElementId, KeyBinding,
    LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PaintQuad, Pixels, Point,
    SharedString, Size, StrikethroughStyle, Style, Subscription, Task, TextRun, UTF16Selection,
    UnderlineStyle, Window, WrappedLine, div, fill, point, px, relative, rgb, size,
};
use unicode_segmentation::UnicodeSegmentation;

pub use gpui::TextAlign;

// ───────────────────────────────────────────────────────────────────────────
// 1. TextBuffer — pure model
// ───────────────────────────────────────────────────────────────────────────

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum EditKind {
    None,
    Typing,
    DeleteBack,
    DeleteFwd,
    Compose,
    Other,
}

#[derive(Clone)]
struct Snapshot {
    text: String,
    sel: Range<usize>,
    reversed: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Class {
    Space,
    Newline,
    Word,
    Punct,
}

fn class(c: char) -> Class {
    if c == '\n' {
        Class::Newline
    } else if c.is_whitespace() {
        Class::Space
    } else if c.is_alphanumeric() || c == '_' {
        Class::Word
    } else {
        Class::Punct
    }
}

/// All offsets are UTF-8 byte offsets on char/grapheme boundaries.
pub struct TextBuffer {
    text: String,
    sel: Range<usize>,
    reversed: bool,               // true => cursor is at sel.start, anchor at sel.end
    marked: Option<Range<usize>>, // IME composition
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    last: EditKind,
    /// Last edit as (replaced range, replacement length in bytes); used
    /// to rebase the rich-text style spans after each buffer mutation.
    last_edit: Option<(Range<usize>, usize)>,
}

impl TextBuffer {
    pub fn new(text: impl Into<String>) -> Self {
        let text = text.into();
        let n = text.len();
        Self {
            text,
            sel: n..n,
            reversed: false,
            marked: None,
            undo: Vec::new(),
            redo: Vec::new(),
            last: EditKind::None,
            last_edit: None,
        }
    }

    // ----- queries -----
    pub fn text(&self) -> &str {
        &self.text
    }
    pub fn len(&self) -> usize {
        self.text.len()
    }
    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }
    pub fn selection(&self) -> Range<usize> {
        self.sel.clone()
    }
    pub fn selected_text(&self) -> &str {
        &self.text[self.sel.clone()]
    }
    pub fn marked(&self) -> Option<Range<usize>> {
        self.marked.clone()
    }
    pub fn cursor(&self) -> usize {
        if self.reversed {
            self.sel.start
        } else {
            self.sel.end
        }
    }
    fn anchor(&self) -> usize {
        if self.reversed {
            self.sel.end
        } else {
            self.sel.start
        }
    }

    fn snap(&self, mut i: usize) -> usize {
        i = i.min(self.text.len());
        while !self.text.is_char_boundary(i) {
            i -= 1;
        }
        i
    }

    // ----- boundaries -----
    pub fn prev_boundary(&self, i: usize) -> usize {
        self.text[..i]
            .grapheme_indices(true)
            .next_back()
            .map(|(ix, _)| ix)
            .unwrap_or(0)
    }
    pub fn next_boundary(&self, i: usize) -> usize {
        self.text[i..]
            .graphemes(true)
            .next()
            .map(|g| i + g.len())
            .unwrap_or(self.text.len())
    }
    /// Start of the grapheme cluster containing `i` (hit-testing can land mid-cluster).
    pub fn snap_grapheme(&self, i: usize) -> usize {
        let i = self.snap(i);
        let (ls, le) = (self.line_start(i), self.line_end(i));
        for (ix, g) in self.text[ls..le].grapheme_indices(true) {
            if i < ls + ix + g.len() {
                return ls + ix;
            }
        }
        le
    }
    pub fn line_start(&self, i: usize) -> usize {
        self.text[..i].rfind('\n').map(|p| p + 1).unwrap_or(0)
    }
    pub fn line_end(&self, i: usize) -> usize {
        self.text[i..]
            .find('\n')
            .map(|p| i + p)
            .unwrap_or(self.text.len())
    }
    pub fn prev_word(&self, i: usize) -> usize {
        let mut it = self.text[..i].char_indices().rev().peekable();
        let mut pos = i;
        while let Some(&(ix, c)) = it.peek() {
            if class(c) == Class::Space {
                pos = ix;
                it.next();
            } else {
                break;
            }
        }
        if let Some(&(ix, c)) = it.peek() {
            let k = class(c);
            if k == Class::Newline {
                return ix;
            }
            while let Some(&(ix, c)) = it.peek() {
                if class(c) == k {
                    pos = ix;
                    it.next();
                } else {
                    break;
                }
            }
        }
        pos
    }
    pub fn next_word(&self, i: usize) -> usize {
        let mut it = self.text[i..].char_indices().peekable();
        let mut pos = i;
        while let Some(&(ix, c)) = it.peek() {
            if class(c) == Class::Space {
                pos = i + ix + c.len_utf8();
                it.next();
            } else {
                break;
            }
        }
        if let Some(&(ix, c)) = it.peek() {
            let k = class(c);
            if k == Class::Newline {
                return i + ix + 1;
            }
            while let Some(&(ix, c)) = it.peek() {
                if class(c) == k {
                    pos = i + ix + c.len_utf8();
                    it.next();
                } else {
                    break;
                }
            }
        }
        pos
    }
    /// Word under `i` (double-click).
    pub fn word_range_at(&self, i: usize) -> Range<usize> {
        let i = self.snap(i);
        let after = self.text[i..].chars().next();
        let before = self.text[..i].chars().next_back();
        let Some(k) = after.or(before).map(class) else {
            return i..i;
        };
        if k == Class::Newline {
            return i..i;
        }
        let mut s = i;
        for (ix, c) in self.text[..i].char_indices().rev() {
            if class(c) == k { s = ix } else { break }
        }
        let mut e = i;
        for (ix, c) in self.text[i..].char_indices() {
            if class(c) == k {
                e = i + ix + c.len_utf8()
            } else {
                break;
            }
        }
        s..e
    }

    // ----- selection -----
    pub fn set_selection(&mut self, anchor: usize, head: usize) {
        let (a, h) = (self.snap(anchor), self.snap(head));
        self.sel = a.min(h)..a.max(h);
        self.reversed = h < a;
        self.last = EditKind::None;
    }
    pub fn move_to(&mut self, head: usize, extend: bool) {
        let a = if extend { self.anchor() } else { head };
        self.set_selection(a, head);
    }
    pub fn select_all(&mut self) {
        self.set_selection(0, self.text.len());
    }

    // ----- editing -----
    fn snapshot(&self) -> Snapshot {
        Snapshot {
            text: self.text.clone(),
            sel: self.sel.clone(),
            reversed: self.reversed,
        }
    }
    fn restore(&mut self, s: Snapshot) {
        let old_len = self.text.len();
        self.text = s.text;
        self.last_edit = Some((0..old_len, self.text.len()));
        self.sel = s.sel;
        self.reversed = s.reversed;
        self.marked = None;
        self.last = EditKind::None;
    }
    fn checkpoint(&mut self, kind: EditKind) {
        let mergeable = matches!(
            kind,
            EditKind::Typing | EditKind::DeleteBack | EditKind::DeleteFwd | EditKind::Compose
        );
        if !(mergeable && self.last == kind) {
            self.undo.push(self.snapshot());
            if self.undo.len() > 256 {
                self.undo.remove(0);
            }
        }
        self.redo.clear();
        self.last = kind;
    }

    pub fn replace(&mut self, range: Range<usize>, new: &str, kind: EditKind) {
        let r = self.snap(range.start)..self.snap(range.end);
        self.checkpoint(kind);
        self.last_edit = Some((r.clone(), new.len()));
        self.text.replace_range(r.clone(), new);
        let c = r.start + new.len();
        self.sel = c..c;
        self.reversed = false;
        self.marked = None;
    }
    /// Type text over the selection (or IME-marked range).
    pub fn insert(&mut self, new: &str) {
        let range = self.marked.clone().unwrap_or_else(|| self.sel.clone());
        let kind = if !range.is_empty() || new.chars().any(char::is_whitespace) {
            EditKind::Other
        } else {
            EditKind::Typing
        };
        self.replace(range, new, kind);
    }
    /// Delete the selection, or the span between cursor and `target`.
    pub fn delete_to(&mut self, target: usize, kind: EditKind) {
        if !self.sel.is_empty() {
            self.replace(self.sel.clone(), "", EditKind::Other);
            return;
        }
        let c = self.cursor();
        let r = c.min(target)..c.max(target);
        if !r.is_empty() {
            self.replace(r, "", kind);
        }
    }
    pub fn replace_marked(
        &mut self,
        range: Range<usize>,
        new: &str,
        new_sel_utf16: Option<Range<usize>>,
    ) {
        let r = self.snap(range.start)..self.snap(range.end);
        self.checkpoint(EditKind::Compose);
        self.last_edit = Some((r.clone(), new.len()));
        self.text.replace_range(r.clone(), new);
        self.marked = (!new.is_empty()).then(|| r.start..r.start + new.len());
        let (a, b) = match new_sel_utf16 {
            Some(s) => (
                r.start + utf16_to_byte(new, s.start),
                r.start + utf16_to_byte(new, s.end),
            ),
            None => (r.start + new.len(), r.start + new.len()),
        };
        self.sel = a..b;
        self.reversed = false;
    }
    pub fn unmark(&mut self) {
        self.marked = None;
    }
    pub fn undo(&mut self) -> bool {
        let Some(s) = self.undo.pop() else {
            return false;
        };
        self.redo.push(self.snapshot());
        self.restore(s);
        true
    }
    pub fn redo(&mut self) -> bool {
        let Some(s) = self.redo.pop() else {
            return false;
        };
        self.undo.push(self.snapshot());
        self.restore(s);
        true
    }
    /// Programmatic buffer replacement (kept for embedding scenarios).
    #[allow(dead_code)]
    pub fn set_text(&mut self, text: &str) {
        let old_len = self.text.len();
        self.checkpoint(EditKind::Other);
        self.text = text.to_string();
        self.last_edit = Some((0..old_len, text.len()));
        let n = self.text.len();
        self.sel = n..n;
        self.reversed = false;
        self.marked = None;
    }

    /// Takes the last recorded edit (range, new length), if any. Consumed
    /// by the editor after each change so rich-text spans can be rebased.
    pub fn take_last_edit(&mut self) -> Option<(Range<usize>, usize)> {
        self.last_edit.take()
    }

    // ----- UTF-16 (the platform IME speaks UTF-16) -----
    pub fn offset_to_utf16(&self, o: usize) -> usize {
        self.text[..self.snap(o)].chars().map(char::len_utf16).sum()
    }
    pub fn offset_from_utf16(&self, u: usize) -> usize {
        utf16_to_byte(&self.text, u)
    }
    pub fn range_to_utf16(&self, r: &Range<usize>) -> Range<usize> {
        self.offset_to_utf16(r.start)..self.offset_to_utf16(r.end)
    }
    pub fn range_from_utf16(&self, r: &Range<usize>) -> Range<usize> {
        self.offset_from_utf16(r.start)..self.offset_from_utf16(r.end)
    }
}

fn utf16_to_byte(s: &str, utf16: usize) -> usize {
    let (mut n, mut b) = (0, 0);
    for c in s.chars() {
        if n >= utf16 {
            break;
        }
        n += c.len_utf16();
        b += c.len_utf8();
    }
    b
}

// ───────────────────────────────────────────────────────────────────────────
// 2. Style
// ───────────────────────────────────────────────────────────────────────────

/// Map your `Item` fields onto this (multiply `font_size` by zoom yourself).
#[derive(Clone)]
pub struct TextStyleSpec {
    pub font_family: SharedString,
    pub font_size: Pixels,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strikethrough: bool,
    pub color: Hsla,
    /// Multiplier, e.g. 1.3
    pub line_height: f32,
    pub align: TextAlign,
}

impl TextStyleSpec {
    pub fn new(family: impl Into<SharedString>, size: Pixels, color: Hsla) -> Self {
        Self {
            font_family: family.into(),
            font_size: size,
            bold: false,
            italic: false,
            underline: false,
            strikethrough: false,
            color,
            line_height: 1.3,
            align: TextAlign::Left,
        }
    }
    #[allow(dead_code)]
    fn font(&self) -> Font {
        Font {
            family: self.font_family.clone(),
            features: FontFeatures::default(),
            fallbacks: None,
            weight: if self.bold {
                FontWeight::BOLD
            } else {
                FontWeight::NORMAL
            },
            style: if self.italic {
                FontStyle::Italic
            } else {
                FontStyle::Normal
            },
        }
    }
    fn lh(&self) -> Pixels {
        self.font_size * self.line_height
    }
}

fn underline(color: Hsla) -> UnderlineStyle {
    UnderlineStyle {
        thickness: px(1.),
        color: Some(color),
        wavy: false,
    }
}

fn strike(color: Hsla) -> StrikethroughStyle {
    StrikethroughStyle {
        thickness: px(1.),
        color: Some(color),
    }
}

fn slice_runs(runs: &[TextRun], range: Range<usize>) -> Vec<TextRun> {
    let (mut out, mut pos) = (Vec::new(), 0);
    for r in runs {
        let (s, e) = (pos, pos + r.len);
        pos = e;
        let (a, b) = (s.max(range.start), e.min(range.end));
        if a < b {
            let mut c = r.clone();
            c.len = b - a;
            out.push(c);
        }
        if pos >= range.end {
            break;
        }
    }
    out
}

// ───────────────────────────────────────────────────────────────────────────
// 2b. Rich-text style spans (per-range formatting)
// ───────────────────────────────────────────────────────────────────────────

/// A formatting toggle for a rich-text range.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum StyleFlag {
    Bold,
    Italic,
    Underline,
    Strikethrough,
}

/// Absolute formatting for one span of text. `color: None` means "use the
/// base colour".
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct StyleFlags {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strikethrough: bool,
    pub color: Option<u32>,
}

impl StyleFlags {
    pub fn get(self, flag: StyleFlag) -> bool {
        match flag {
            StyleFlag::Bold => self.bold,
            StyleFlag::Italic => self.italic,
            StyleFlag::Underline => self.underline,
            StyleFlag::Strikethrough => self.strikethrough,
        }
    }
    pub fn set(&mut self, flag: StyleFlag, value: bool) {
        match flag {
            StyleFlag::Bold => self.bold = value,
            StyleFlag::Italic => self.italic = value,
            StyleFlag::Underline => self.underline = value,
            StyleFlag::Strikethrough => self.strikethrough = value,
        }
    }
}

/// A styled byte range in the text buffer.
#[derive(Clone, Debug, PartialEq)]
pub struct Span {
    pub start: usize,
    pub end: usize,
    pub flags: StyleFlags,
}

/// Effective flags at a byte position: the last span covering it, or base.
fn effective_flags(spans: &[Span], pos: usize, base: &StyleFlags) -> StyleFlags {
    let mut f = *base;
    for s in spans {
        if s.start <= pos && pos < s.end {
            f = s.flags;
        }
    }
    f
}

/// Splits `text_len` bytes into runs at span (and optional marked)
/// boundaries and builds a styled `TextRun` per segment. This is the
/// single run builder shared by the editing TextEditor and the read-only
/// canvas display, so both render identically.
pub fn build_rich_runs(
    text_len: usize,
    base: &TextStyleSpec,
    spans: &[Span],
    marked: Option<Range<usize>>,
) -> Vec<TextRun> {
    if text_len == 0 {
        return Vec::new();
    }
    let base_flags = StyleFlags {
        bold: base.bold,
        italic: base.italic,
        underline: base.underline,
        strikethrough: base.strikethrough,
        color: None,
    };
    let mut cuts: Vec<usize> = vec![0, text_len];
    for s in spans {
        if s.start > 0 && s.start < text_len {
            cuts.push(s.start);
        }
        if s.end > 0 && s.end < text_len {
            cuts.push(s.end);
        }
    }
    if let Some(m) = &marked {
        if m.start > 0 && m.start < text_len {
            cuts.push(m.start);
        }
        if m.end > 0 && m.end < text_len {
            cuts.push(m.end);
        }
    }
    cuts.sort_unstable();
    cuts.dedup();
    let mut runs = Vec::new();
    for pair in cuts.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        if b <= a {
            continue;
        }
        let f = effective_flags(spans, a, &base_flags);
        let in_marked = matches!(&marked, Some(m) if a >= m.start && a < m.end);
        let color = f.color.map(|c| rgb(c).into()).unwrap_or(base.color);
        runs.push(TextRun {
            len: b - a,
            font: Font {
                family: base.font_family.clone(),
                features: FontFeatures::default(),
                fallbacks: None,
                weight: if f.bold {
                    FontWeight::BOLD
                } else {
                    FontWeight::NORMAL
                },
                style: if f.italic {
                    FontStyle::Italic
                } else {
                    FontStyle::Normal
                },
            },
            color,
            background_color: None,
            underline: (f.underline || in_marked).then(|| underline(color)),
            strikethrough: f.strikethrough.then(|| strike(color)),
        });
    }
    runs
}

// ───────────────────────────────────────────────────────────────────────────
// 3. Layout (shaped paragraphs + hit-testing)
// ───────────────────────────────────────────────────────────────────────────

struct Para {
    start: usize,              // byte offset in buffer
    len: usize,                // bytes, excluding '\n'
    line: Option<WrappedLine>, // None for empty paragraphs
    rows: Vec<Range<usize>>,   // visual rows, local byte ranges
    y: Pixels,
    height: Pixels,
}

impl Para {
    fn x(&self, local: usize) -> Pixels {
        self.line
            .as_ref()
            .map(|l| l.unwrapped_layout.x_for_index(local))
            .unwrap_or(px(0.))
    }
}

pub struct Layout {
    paras: Vec<Para>,
    bounds: Bounds<Pixels>,
    lh: Pixels,
    wrap_w: Pixels,
    align: TextAlign,
    height: Pixels,
}

fn shape_paragraphs(
    text: &str,
    style: &TextStyleSpec,
    runs: &[TextRun],
    wrap_w: Pixels,
    window: &Window,
) -> (Vec<Para>, Pixels) {
    let lh = style.lh();
    let (mut paras, mut y, mut start) = (Vec::new(), px(0.), 0usize);
    for seg in text.split('\n') {
        let len = seg.len();
        let line = (len > 0)
            .then(|| {
                window
                    .text_system()
                    .shape_text(
                        SharedString::from(seg.to_string()),
                        style.font_size,
                        &slice_runs(runs, start..start + len),
                        Some(wrap_w),
                        None,
                    )
                    .ok()
                    .and_then(|v| v.into_iter().next())
            })
            .flatten();

        // Visual rows from wrap boundaries.
        let mut starts = vec![0usize];
        if let Some(l) = &line {
            for b in l.wrap_boundaries.iter() {
                starts.push(l.unwrapped_layout.runs[b.run_ix].glyphs[b.glyph_ix].index);
            }
        }
        let rows: Vec<Range<usize>> = (0..starts.len())
            .map(|i| starts[i]..starts.get(i + 1).copied().unwrap_or(len))
            .collect();
        let height = lh * rows.len() as f32;
        paras.push(Para {
            start,
            len,
            line,
            rows,
            y,
            height,
        });
        y += height;
        start += len + 1;
    }
    (paras, y)
}

impl Layout {
    fn dx(&self, p: &Para, row: &Range<usize>) -> Pixels {
        let w = p.x(row.end) - p.x(row.start);
        let free = (self.wrap_w - w).max(px(0.));
        match self.align {
            TextAlign::Left => px(0.),
            TextAlign::Center => free * 0.5,
            TextAlign::Right => free,
        }
    }
    fn x_in_row(&self, p: &Para, row: &Range<usize>, local: usize) -> Pixels {
        p.x(local) - p.x(row.start) + self.dx(p, row)
    }
    fn para_index(&self, idx: usize) -> usize {
        self.paras
            .partition_point(|p| p.start <= idx)
            .saturating_sub(1)
    }
    fn row_index(p: &Para, local: usize) -> usize {
        p.rows.iter().rposition(|r| r.start <= local).unwrap_or(0)
    }

    /// Top-left of the caret for `idx`, relative to the element origin.
    pub(crate) fn point_for_index(&self, idx: usize) -> Point<Pixels> {
        let p = &self.paras[self.para_index(idx)];
        let local = idx.saturating_sub(p.start).min(p.len);
        let ri = Self::row_index(p, local);
        let row = &p.rows[ri];
        let x = if p.line.is_none() {
            self.dx(p, row)
        } else {
            self.x_in_row(p, row, local)
        };
        point(x, p.y + self.lh * ri as f32)
    }

    /// Buffer offset for a point relative to the element origin.
    pub(crate) fn index_for_point(&self, pt: Point<Pixels>, buf: &TextBuffer) -> usize {
        let pi = self
            .paras
            .partition_point(|p| p.y + p.height <= pt.y)
            .min(self.paras.len() - 1);
        let p = &self.paras[pi];
        let ri = (((pt.y - p.y) / self.lh).floor().max(0.) as usize).min(p.rows.len() - 1);
        let row = p.rows[ri].clone();
        let Some(line) = &p.line else { return p.start };
        let ux = pt.x - self.dx(p, &row) + p.x(row.start);
        let mut local = line
            .unwrapped_layout
            .closest_index_for_x(ux)
            .clamp(row.start, row.end);
        // Clicking past the end of a wrapped row must not jump to the next row.
        if ri + 1 < p.rows.len() && local >= row.end {
            local = (buf.prev_boundary(p.start + row.end).saturating_sub(p.start)).max(row.start);
        }
        buf.snap_grapheme(p.start + local)
    }

    /// Visual row containing `idx` as an absolute range whose end is a valid caret position.
    fn display_row(&self, idx: usize, buf: &TextBuffer) -> Range<usize> {
        let p = &self.paras[self.para_index(idx)];
        let local = idx.saturating_sub(p.start).min(p.len);
        let ri = Self::row_index(p, local);
        let row = &p.rows[ri];
        let end = if ri + 1 < p.rows.len() {
            buf.prev_boundary(p.start + row.end)
                .max(p.start + row.start)
        } else {
            p.start + row.end
        };
        p.start + row.start..end
    }

    fn selection_rects(&self, sel: &Range<usize>) -> Vec<Bounds<Pixels>> {
        let mut out = Vec::new();
        for p in &self.paras {
            let pe = p.start + p.len;
            if sel.end <= p.start || sel.start > pe {
                continue;
            }
            for (ri, row) in p.rows.iter().enumerate() {
                let last = ri + 1 == p.rows.len();
                let a = sel.start.max(p.start + row.start);
                let b = sel.end.min(p.start + row.end);
                if a > b {
                    continue;
                }
                let newline = last && sel.end > pe;
                if a == b && !newline {
                    continue;
                }
                let x0 = self.x_in_row(p, row, a - p.start);
                let mut x1 = self.x_in_row(p, row, b - p.start);
                if newline {
                    x1 += px(6.);
                }
                out.push(Bounds::new(
                    point(x0, p.y + self.lh * ri as f32),
                    size((x1 - x0).max(px(1.)), self.lh),
                ));
            }
        }
        out
    }
}

// ───────────────────────────────────────────────────────────────────────────
// 4. TextEditor entity
// ───────────────────────────────────────────────────────────────────────────

mod act {
    gpui::actions!(
        text_editor,
        [
            Backspace,
            Delete,
            DeleteWordLeft,
            DeleteWordRight,
            DeleteToLineStart,
            DeleteToLineEnd,
            Left,
            Right,
            Up,
            Down,
            WordLeft,
            WordRight,
            LineStart,
            LineEnd,
            DocStart,
            DocEnd,
            SelectLeft,
            SelectRight,
            SelectUp,
            SelectDown,
            SelectWordLeft,
            SelectWordRight,
            SelectLineStart,
            SelectLineEnd,
            SelectDocStart,
            SelectDocEnd,
            SelectAll,
            ClipCopy,
            ClipCut,
            ClipPaste,
            Undo,
            Redo,
            Newline,
            Escape
        ]
    );
}

const CONTEXT: &str = "TextEditor";

/// Call once at startup.
pub fn init(cx: &mut App) {
    let mac = cfg!(target_os = "macos");
    // KeyBinding::new requires &'static str keystrokes, so spell the
    // word-modifier bindings out instead of formatting them at runtime.
    let (word_left, word_right, word_shift_left, word_shift_right, word_backspace, word_delete) =
        if mac {
            (
                "alt-left",
                "alt-right",
                "alt-shift-left",
                "alt-shift-right",
                "alt-backspace",
                "alt-delete",
            )
        } else {
            (
                "ctrl-left",
                "ctrl-right",
                "ctrl-shift-left",
                "ctrl-shift-right",
                "ctrl-backspace",
                "ctrl-delete",
            )
        };
    let (select_all, clip_copy, clip_cut, clip_paste, undo, redo) = if mac {
        ("cmd-a", "cmd-c", "cmd-x", "cmd-v", "cmd-z", "cmd-shift-z")
    } else {
        (
            "ctrl-a",
            "ctrl-c",
            "ctrl-x",
            "ctrl-v",
            "ctrl-z",
            "ctrl-shift-z",
        )
    };
    let c = Some(CONTEXT);
    let mut k = vec![
        KeyBinding::new("backspace", act::Backspace, c),
        KeyBinding::new("shift-backspace", act::Backspace, c),
        KeyBinding::new("delete", act::Delete, c),
        KeyBinding::new("left", act::Left, c),
        KeyBinding::new("right", act::Right, c),
        KeyBinding::new("up", act::Up, c),
        KeyBinding::new("down", act::Down, c),
        KeyBinding::new("shift-left", act::SelectLeft, c),
        KeyBinding::new("shift-right", act::SelectRight, c),
        KeyBinding::new("shift-up", act::SelectUp, c),
        KeyBinding::new("shift-down", act::SelectDown, c),
        KeyBinding::new("home", act::LineStart, c),
        KeyBinding::new("end", act::LineEnd, c),
        KeyBinding::new("shift-home", act::SelectLineStart, c),
        KeyBinding::new("shift-end", act::SelectLineEnd, c),
        KeyBinding::new("enter", act::Newline, c),
        KeyBinding::new("shift-enter", act::Newline, c),
        KeyBinding::new("escape", act::Escape, c),
        KeyBinding::new(select_all, act::SelectAll, c),
        KeyBinding::new(clip_copy, act::ClipCopy, c),
        KeyBinding::new(clip_cut, act::ClipCut, c),
        KeyBinding::new(clip_paste, act::ClipPaste, c),
        KeyBinding::new(undo, act::Undo, c),
        KeyBinding::new(redo, act::Redo, c),
        KeyBinding::new(word_left, act::WordLeft, c),
        KeyBinding::new(word_right, act::WordRight, c),
        KeyBinding::new(word_shift_left, act::SelectWordLeft, c),
        KeyBinding::new(word_shift_right, act::SelectWordRight, c),
        KeyBinding::new(word_backspace, act::DeleteWordLeft, c),
        KeyBinding::new(word_delete, act::DeleteWordRight, c),
    ];
    if mac {
        k.extend([
            KeyBinding::new("cmd-left", act::LineStart, c),
            KeyBinding::new("cmd-right", act::LineEnd, c),
            KeyBinding::new("cmd-up", act::DocStart, c),
            KeyBinding::new("cmd-down", act::DocEnd, c),
            KeyBinding::new("cmd-shift-left", act::SelectLineStart, c),
            KeyBinding::new("cmd-shift-right", act::SelectLineEnd, c),
            KeyBinding::new("cmd-shift-up", act::SelectDocStart, c),
            KeyBinding::new("cmd-shift-down", act::SelectDocEnd, c),
            KeyBinding::new("cmd-backspace", act::DeleteToLineStart, c),
            KeyBinding::new("ctrl-a", act::LineStart, c),
            KeyBinding::new("ctrl-e", act::LineEnd, c),
            KeyBinding::new("ctrl-k", act::DeleteToLineEnd, c),
        ]);
    } else {
        k.extend([
            KeyBinding::new("ctrl-home", act::DocStart, c),
            KeyBinding::new("ctrl-end", act::DocEnd, c),
            KeyBinding::new("ctrl-shift-home", act::SelectDocStart, c),
            KeyBinding::new("ctrl-shift-end", act::SelectDocEnd, c),
            KeyBinding::new("ctrl-y", act::Redo, c),
        ]);
    }
    cx.bind_keys(k);
}

#[derive(Clone, Debug)]
pub enum TextEvent {
    /// Text content changed (read `editor.text()`; call `measure_height` to resize your item).
    Changed,
    /// Enter pressed in single-line mode.
    Submit,
    /// Escape pressed.
    Cancel,
    /// Editor lost focus.
    Blur,
}

#[derive(Clone, Copy)]
enum Move {
    Left,
    Right,
    Up,
    Down,
    WordLeft,
    WordRight,
    LineStart,
    LineEnd,
    DocStart,
    DocEnd,
}

pub struct TextEditor {
    focus: FocusHandle,
    buf: TextBuffer,
    pub style: TextStyleSpec,
    pub placeholder: SharedString,
    pub placeholder_color: Hsla,
    pub selection_color: Hsla,
    pub caret_color: Hsla,
    pub multiline: bool,
    pub read_only: bool,
    /// Rich-text style spans over the buffer (byte ranges).
    spans: Vec<Span>,

    layout: Option<Layout>,
    goal_x: Option<Pixels>,
    selecting: bool,
    focused: bool,
    cursor_visible: bool,
    blink: Option<Task<()>>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<TextEvent> for TextEditor {}

impl Focusable for TextEditor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl TextEditor {
    pub fn new(
        text: impl Into<String>,
        style: TextStyleSpec,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        let blur = cx.on_focus_out(&focus, window, |this, _ev, _w, cx| {
            this.focused = false;
            this.selecting = false;
            cx.emit(TextEvent::Blur);
            cx.notify();
        });
        let color = style.color;
        Self {
            focus,
            buf: TextBuffer::new(text),
            style,
            placeholder: SharedString::default(),
            placeholder_color: Hsla { a: 0.4, ..color },
            selection_color: gpui::hsla(0.58, 0.8, 0.55, 0.30),
            caret_color: color,
            multiline: true,
            read_only: false,
            spans: Vec::new(),
            layout: None,
            goal_x: None,
            selecting: false,
            focused: false,
            cursor_visible: true,
            blink: None,
            _subs: vec![blur],
        }
    }

    // ----- public API -----
    pub fn text(&self) -> &str {
        self.buf.text()
    }
    #[allow(dead_code)]
    pub fn set_text(&mut self, text: &str, cx: &mut Context<Self>) {
        self.buf.set_text(text);
        self.after_edit(cx);
    }
    pub fn set_style(&mut self, style: TextStyleSpec, cx: &mut Context<Self>) {
        self.style = style;
        cx.notify();
    }
    pub fn select_all(&mut self, cx: &mut Context<Self>) {
        self.buf.select_all();
        self.touch(cx);
    }
    pub fn focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        self.touch(cx);
    }
    /// Wrapped content height at `width` — use it to size your canvas item.
    #[allow(dead_code)]
    pub fn measure_height(&self, width: Pixels, window: &Window) -> Pixels {
        let (text, runs) = self.display();
        shape_paragraphs(&text, &self.style, &runs, width.max(px(1.)), window).1
    }

    // ----- internals -----
    /// Single place that builds style runs. Base formatting comes from
    /// `self.style`; `self.spans` override flags and colour per range;
    /// the IME marked range always gets an underline.
    fn build_runs(&self) -> Vec<TextRun> {
        build_rich_runs(self.buf.len(), &self.style, &self.spans, self.buf.marked())
    }
    /// Base run covering `len` chars, built from the paragraph style.
    fn base_run(&self, len: usize) -> TextRun {
        let s = &self.style;
        let c = s.color;
        TextRun {
            len,
            font: Font {
                family: s.font_family.clone(),
                features: FontFeatures::default(),
                fallbacks: None,
                weight: if s.bold {
                    FontWeight::BOLD
                } else {
                    FontWeight::NORMAL
                },
                style: if s.italic {
                    FontStyle::Italic
                } else {
                    FontStyle::Normal
                },
            },
            color: c,
            background_color: None,
            underline: s.underline.then(|| underline(c)),
            strikethrough: s.strikethrough.then(|| strike(c)),
        }
    }

    fn display(&self) -> (String, Vec<TextRun>) {
        if self.buf.is_empty() {
            let mut r = self.base_run(self.placeholder.len());
            r.color = self.placeholder_color;
            (self.placeholder.to_string(), vec![r])
        } else {
            (self.buf.text().to_string(), self.build_runs())
        }
    }

    fn restart_blink(&mut self, cx: &mut Context<Self>) {
        self.cursor_visible = true;
        self.blink = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(530))
                    .await;
                let alive = this.update(cx, |t, cx| {
                    if !t.focused {
                        return false;
                    }
                    t.cursor_visible = !t.cursor_visible;
                    cx.notify();
                    true
                });
                if !matches!(alive, Ok(true)) {
                    break;
                }
            }
        }));
    }
    fn touch(&mut self, cx: &mut Context<Self>) {
        self.restart_blink(cx);
        cx.notify();
    }
    fn after_edit(&mut self, cx: &mut Context<Self>) {
        if let Some((range, new_len)) = self.buf.take_last_edit() {
            self.rebase_spans(range, new_len);
        }
        self.goal_x = None;
        cx.emit(TextEvent::Changed);
        self.touch(cx);
    }

    // ----- rich-text spans -----

    /// Replaces the span list (when an editing session starts).
    pub fn set_spans(&mut self, spans: Vec<Span>, cx: &mut Context<Self>) {
        self.spans = spans;
        self.normalize_spans();
        cx.notify();
    }

    pub fn spans(&self) -> &[Span] {
        &self.spans
    }

    fn base_flags(&self) -> StyleFlags {
        StyleFlags {
            bold: self.style.bold,
            italic: self.style.italic,
            underline: self.style.underline,
            strikethrough: self.style.strikethrough,
            color: None,
        }
    }

    /// The selection the formatting actions apply to. A bare caret maps
    /// to the character it would type over, so toggles at the caret
    /// style the next typed character.
    fn effective_selection(&self) -> Option<Range<usize>> {
        if self.buf.is_empty() {
            return None;
        }
        let n = self.buf.len();
        let sel = self.buf.selection();
        let (a, b) = (sel.start.min(n), sel.end.min(n));
        if b < a {
            return None;
        }
        if a == b {
            let c = a.min(n.saturating_sub(1));
            Some(c..(c + 1).min(n))
        } else {
            Some(a..b)
        }
    }

    /// Bytes inside `sel` not covered by any span.
    fn uncovered_bytes(&self, sel: &Range<usize>) -> usize {
        let mut covered = 0usize;
        for s in &self.spans {
            let a = s.start.max(sel.start);
            let b = s.end.min(sel.end);
            if b > a {
                covered += b - a;
            }
        }
        (sel.end - sel.start).saturating_sub(covered.min(sel.end - sel.start))
    }

    /// Toggles a formatting flag on the current selection, like Canva:
    /// if any covered character has the flag it is removed everywhere in
    /// the selection, otherwise it is applied to the whole selection.
    pub fn toggle_style_in_selection(&mut self, flag: StyleFlag, cx: &mut Context<Self>) {
        let Some(sel) = self.effective_selection() else {
            return;
        };
        let mut any = self.base_flags().get(flag) && self.uncovered_bytes(&sel) > 0;
        for s in &self.spans {
            if s.end > sel.start && s.start < sel.end && s.flags.get(flag) {
                any = true;
            }
        }
        self.set_range_attr(sel.start, sel.end, flag, !any);
        cx.notify();
    }

    /// Applies a colour to the current selection. Returns false when
    /// there is nothing to colour (the caller then styles the whole
    /// element instead).
    pub fn set_color_in_selection(&mut self, hex: u32, cx: &mut Context<Self>) -> bool {
        let Some(sel) = self.effective_selection() else {
            return false;
        };
        self.set_range_color(sel.start, sel.end, hex);
        cx.notify();
        true
    }

    /// Whether the flag is active for the current selection (used by the
    /// inspector toolbar to show the pressed state).
    pub fn flag_active(&self, flag: StyleFlag) -> bool {
        let Some(sel) = self.effective_selection() else {
            return false;
        };
        (self.base_flags().get(flag) && self.uncovered_bytes(&sel) > 0)
            || self
                .spans
                .iter()
                .any(|s| s.end > sel.start && s.start < sel.end && s.flags.get(flag))
    }

    /// Clears every rich-text override inside the current selection.
    /// With a bare caret (or nothing selected) the whole buffer is reset,
    /// including the paragraph's own flags; selecting all of the text
    /// resets the paragraph flags too.
    pub fn clear_style_in_selection(&mut self, cx: &mut Context<Self>) {
        let Some(sel) = self.effective_selection() else {
            return;
        };
        if sel.start == sel.end {
            self.spans.clear();
            self.style.bold = false;
            self.style.italic = false;
            self.style.underline = false;
            self.style.strikethrough = false;
            cx.notify();
            return;
        }
        let n = self.buf.len();
        let (start, end) = (sel.start.min(n), sel.end.min(n));
        let mut out = Vec::new();
        for s in self.spans.drain(..) {
            if s.end <= start || s.start >= end {
                out.push(s);
                continue;
            }
            // Keep the parts of partially covered spans that lie outside
            // the cleared range.
            if s.start < start {
                out.push(Span {
                    start: s.start,
                    end: start,
                    flags: s.flags,
                });
            }
            if s.end > end {
                out.push(Span {
                    start: end,
                    end: s.end,
                    flags: s.flags,
                });
            }
        }
        self.spans = out;
        if start == 0 && end >= n {
            self.style.bold = false;
            self.style.italic = false;
            self.style.underline = false;
            self.style.strikethrough = false;
        }
        cx.notify();
    }

    fn set_range_attr(&mut self, start: usize, end: usize, flag: StyleFlag, value: bool) {
        let n = self.buf.len();
        let base = self.base_flags();
        let mut cuts = vec![0, n, start.min(n), end.min(n)];
        for s in &self.spans {
            cuts.push(s.start.min(n));
            cuts.push(s.end.min(n));
        }
        cuts.sort_unstable();
        cuts.dedup();
        let mut out = Vec::new();
        for pair in cuts.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            if b <= a {
                continue;
            }
            let mut f = effective_flags(&self.spans, a, &base);
            if a >= start && a < end {
                f.set(flag, value);
            }
            out.push(Span {
                start: a,
                end: b,
                flags: f,
            });
        }
        self.spans = out;
        self.normalize_spans();
    }

    fn set_range_color(&mut self, start: usize, end: usize, hex: u32) {
        let n = self.buf.len();
        let base = self.base_flags();
        let mut cuts = vec![0, n, start.min(n), end.min(n)];
        for s in &self.spans {
            cuts.push(s.start.min(n));
            cuts.push(s.end.min(n));
        }
        cuts.sort_unstable();
        cuts.dedup();
        let mut out = Vec::new();
        for pair in cuts.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            if b <= a {
                continue;
            }
            let mut f = effective_flags(&self.spans, a, &base);
            if a >= start && a < end {
                f.color = Some(hex);
            }
            out.push(Span {
                start: a,
                end: b,
                flags: f,
            });
        }
        self.spans = out;
        self.normalize_spans();
    }

    /// Sorts, clamps and merges spans; drops empty ones and ones equal to
    /// the base formatting.
    fn normalize_spans(&mut self) {
        let n = self.buf.len();
        let base = self.base_flags();
        self.spans.sort_by_key(|s| s.start);
        let mut out: Vec<Span> = Vec::new();
        for s in self.spans.drain(..) {
            let s = Span {
                start: s.start.min(n),
                end: s.end.min(n),
                flags: s.flags,
            };
            if s.start >= s.end || s.flags == base {
                continue;
            }
            if let Some(last) = out.last_mut() {
                if last.end == s.start && last.flags == s.flags {
                    last.end = s.end;
                    continue;
                }
            }
            out.push(s);
        }
        self.spans = out;
    }

    /// Shifts span boundaries after a buffer edit so styles keep covering
    /// the text they belonged to. Typing at a boundary inherits the style
    /// of the span to the left, like every mainstream editor.
    fn rebase_spans(&mut self, range: Range<usize>, new_len: usize) {
        let old_len = range.end - range.start;
        let delta = new_len as i64 - old_len as i64;
        let map = |b: usize| -> usize {
            if b <= range.start {
                b
            } else if b >= range.end {
                (b as i64 + delta).max(range.start as i64 + new_len as i64) as usize
            } else {
                range.start
            }
        };
        for s in self.spans.iter_mut() {
            let (a, b) = (map(s.start), map(s.end));
            s.start = a;
            s.end = b;
        }
        self.normalize_spans();
    }
    fn sanitize(&self, s: &str) -> String {
        if self.multiline {
            s.replace("\r\n", "\n").replace('\r', "\n")
        } else {
            s.replace("\r\n", " ").replace(['\n', '\r'], " ")
        }
    }

    fn index_for_position(&self, pos: Point<Pixels>) -> usize {
        match &self.layout {
            Some(l) => l
                .index_for_point(pos - l.bounds.origin, &self.buf)
                .min(self.buf.len()),
            None => self.buf.len(),
        }
    }

    // ----- movement -----
    fn mv(&mut self, m: Move, select: bool, cx: &mut Context<Self>) {
        if !matches!(m, Move::Up | Move::Down) {
            self.goal_x = None;
        }
        let sel = self.buf.selection();
        let c = self.buf.cursor();
        let target = match m {
            Move::Left if !select && !sel.is_empty() => sel.start,
            Move::Right if !select && !sel.is_empty() => sel.end,
            Move::Left => self.buf.prev_boundary(c),
            Move::Right => self.buf.next_boundary(c),
            Move::WordLeft => self.buf.prev_word(c),
            Move::WordRight => self.buf.next_word(c),
            Move::LineStart => match &self.layout {
                Some(l) => l.display_row(c, &self.buf).start,
                None => self.buf.line_start(c),
            },
            Move::LineEnd => match &self.layout {
                Some(l) => l.display_row(c, &self.buf).end,
                None => self.buf.line_end(c),
            },
            Move::DocStart => 0,
            Move::DocEnd => self.buf.len(),
            Move::Up | Move::Down => {
                let Some(l) = &self.layout else { return };
                let pt = l.point_for_index(c);
                let gx = *self.goal_x.get_or_insert(pt.x);
                let dir = if matches!(m, Move::Up) { -1.0 } else { 1.0 };
                let ny = pt.y + l.lh * 0.5 + l.lh * dir;
                if ny < px(0.) {
                    0
                } else if ny >= l.height {
                    self.buf.len()
                } else {
                    l.index_for_point(point(gx, ny), &self.buf)
                        .min(self.buf.len())
                }
            }
        };
        self.buf.move_to(target, select);
        self.touch(cx);
    }

    fn delete(
        &mut self,
        kind: EditKind,
        target: impl FnOnce(&TextBuffer, usize) -> usize,
        cx: &mut Context<Self>,
    ) {
        if self.read_only {
            return;
        }
        let t = target(&self.buf, self.buf.cursor());
        self.buf.delete_to(t, kind);
        self.after_edit(cx);
    }

    fn insert(&mut self, text: &str, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        let t = self.sanitize(text);
        self.buf.insert(&t);
        self.after_edit(cx);
    }

    // ----- mouse -----
    fn on_mouse_down(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        self.focused = true;
        let idx = self.index_for_position(e.position);
        match e.click_count {
            1 => self.buf.move_to(idx, e.modifiers.shift),
            2 => {
                let r = self.buf.word_range_at(idx);
                self.buf.set_selection(r.start, r.end);
            }
            _ => {
                let (s, en) = (self.buf.line_start(idx), self.buf.line_end(idx));
                self.buf.set_selection(s, en);
            }
        }
        self.selecting = true;
        self.goal_x = None;
        self.touch(cx);
    }
    fn on_mouse_move(&mut self, e: &MouseMoveEvent, _w: &mut Window, cx: &mut Context<Self>) {
        if self.selecting {
            let idx = self.index_for_position(e.position);
            self.buf.move_to(idx, true);
            cx.notify();
        }
    }
    fn on_mouse_up(&mut self, _e: &MouseUpEvent, _w: &mut Window, _cx: &mut Context<Self>) {
        self.selecting = false;
    }
}

// ----- IME / platform text input -----

impl EntityInputHandler for TextEditor {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual: &mut Option<Range<usize>>,
        _w: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let r = self.buf.range_from_utf16(&range_utf16);
        actual.replace(self.buf.range_to_utf16(&r));
        Some(self.buf.text()[r].to_string())
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _w: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let sel = self.buf.selection();
        Some(UTF16Selection {
            range: self.buf.range_to_utf16(&sel),
            reversed: self.buf.cursor() == sel.start && !sel.is_empty(),
        })
    }

    fn marked_text_range(&self, _w: &mut Window, _cx: &mut Context<Self>) -> Option<Range<usize>> {
        self.buf.marked().map(|m| self.buf.range_to_utf16(&m))
    }

    fn unmark_text(&mut self, _w: &mut Window, _cx: &mut Context<Self>) {
        self.buf.unmark();
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        _w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.read_only {
            return;
        }
        let range = range_utf16
            .map(|r| self.buf.range_from_utf16(&r))
            .or_else(|| self.buf.marked())
            .unwrap_or_else(|| self.buf.selection());
        let t = self.sanitize(new_text);
        let kind = if !range.is_empty() || t.chars().any(char::is_whitespace) {
            EditKind::Other
        } else {
            EditKind::Typing
        };
        self.buf.replace(range, &t, kind);
        self.after_edit(cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_utf16: Option<Range<usize>>,
        _w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.read_only {
            return;
        }
        let range = range_utf16
            .map(|r| self.buf.range_from_utf16(&r))
            .or_else(|| self.buf.marked())
            .unwrap_or_else(|| self.buf.selection());
        let t = self.sanitize(new_text);
        self.buf.replace_marked(range, &t, new_selected_utf16);
        self.after_edit(cx);
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        _element_bounds: Bounds<Pixels>,
        _w: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let l = self.layout.as_ref()?;
        let r = self.buf.range_from_utf16(&range_utf16);
        let p = l.point_for_index(r.start);
        Some(Bounds::new(l.bounds.origin + p, size(px(1.), l.lh)))
    }

    fn character_index_for_point(
        &mut self,
        pt: Point<Pixels>,
        _w: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        Some(self.buf.offset_to_utf16(self.index_for_position(pt)))
    }
}

// ----- render + actions -----

impl Render for TextEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.focused = self.focus.is_focused(window);

        let mut el = div()
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .cursor(CursorStyle::IBeam)
            .w_full()
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up));

        macro_rules! moves {
            ($($a:ident => $m:expr, $sel:expr;)*) => {$(
                el = el.on_action(cx.listener(|t, _: &act::$a, _, cx| t.mv($m, $sel, cx)));
            )*};
        }
        moves! {
            Left => Move::Left, false;           SelectLeft => Move::Left, true;
            Right => Move::Right, false;         SelectRight => Move::Right, true;
            Up => Move::Up, false;               SelectUp => Move::Up, true;
            Down => Move::Down, false;           SelectDown => Move::Down, true;
            WordLeft => Move::WordLeft, false;   SelectWordLeft => Move::WordLeft, true;
            WordRight => Move::WordRight, false; SelectWordRight => Move::WordRight, true;
            LineStart => Move::LineStart, false; SelectLineStart => Move::LineStart, true;
            LineEnd => Move::LineEnd, false;     SelectLineEnd => Move::LineEnd, true;
            DocStart => Move::DocStart, false;   SelectDocStart => Move::DocStart, true;
            DocEnd => Move::DocEnd, false;       SelectDocEnd => Move::DocEnd, true;
        }

        el.on_action(cx.listener(|t, _: &act::Backspace, _, cx| {
            t.delete(EditKind::DeleteBack, |b, c| b.prev_boundary(c), cx)
        }))
        .on_action(cx.listener(|t, _: &act::Delete, _, cx| {
            t.delete(EditKind::DeleteFwd, |b, c| b.next_boundary(c), cx)
        }))
        .on_action(cx.listener(|t, _: &act::DeleteWordLeft, _, cx| {
            t.delete(EditKind::Other, |b, c| b.prev_word(c), cx)
        }))
        .on_action(cx.listener(|t, _: &act::DeleteWordRight, _, cx| {
            t.delete(EditKind::Other, |b, c| b.next_word(c), cx)
        }))
        .on_action(cx.listener(|t, _: &act::DeleteToLineStart, _, cx| {
            t.delete(EditKind::Other, |b, c| b.line_start(c), cx)
        }))
        .on_action(cx.listener(|t, _: &act::DeleteToLineEnd, _, cx| {
            t.delete(EditKind::Other, |b, c| b.line_end(c), cx)
        }))
        .on_action(cx.listener(|t, _: &act::SelectAll, _, cx| t.select_all(cx)))
        .on_action(cx.listener(|t, _: &act::ClipCopy, _, cx| {
            if !t.buf.selection().is_empty() {
                cx.write_to_clipboard(ClipboardItem::new_string(t.buf.selected_text().to_string()));
            }
        }))
        .on_action(cx.listener(|t, _: &act::ClipCut, _, cx| {
            if !t.buf.selection().is_empty() && !t.read_only {
                cx.write_to_clipboard(ClipboardItem::new_string(t.buf.selected_text().to_string()));
                t.insert("", cx);
            }
        }))
        .on_action(cx.listener(|t, _: &act::ClipPaste, _, cx| {
            if let Some(s) = cx.read_from_clipboard().and_then(|c| c.text()) {
                t.insert(&s, cx);
            }
        }))
        .on_action(cx.listener(|t, _: &act::Undo, _, cx| {
            if !t.read_only && t.buf.undo() {
                t.after_edit(cx);
            }
        }))
        .on_action(cx.listener(|t, _: &act::Redo, _, cx| {
            if !t.read_only && t.buf.redo() {
                t.after_edit(cx);
            }
        }))
        .on_action(cx.listener(|t, _: &act::Newline, _, cx| {
            if t.multiline {
                t.insert("\n", cx);
            } else {
                cx.emit(TextEvent::Submit);
            }
        }))
        .on_action(cx.listener(|_, _: &act::Escape, _, cx| cx.emit(TextEvent::Cancel)))
        .child(TextElement {
            editor: cx.entity(),
        })
    }
}

// ───────────────────────────────────────────────────────────────────────────
// 5. TextElement — shaping, painting, hit-test cache
// ───────────────────────────────────────────────────────────────────────────

struct TextElement {
    editor: Entity<TextEditor>,
}

struct Prepaint {
    layout: Option<Layout>,
    selection: Vec<PaintQuad>,
    caret: Option<PaintQuad>,
}

impl Element for TextElement {
    type RequestLayoutState = ();
    type PrepaintState = Prepaint;

    fn id(&self) -> Option<ElementId> {
        None
    }
    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let ed = self.editor.read(cx);
        let (text, runs) = ed.display();
        let style_spec = ed.style.clone();

        let mut style = Style::default();
        style.size.width = relative(1.).into();

        // Height is derived from real shaping, so wrapping/auto-height are exact.
        let id = window.request_measured_layout(
            style,
            move |known: Size<Option<Pixels>>, avail: Size<AvailableSpace>, window, _cx| {
                let w = known.width.unwrap_or(match avail.width {
                    AvailableSpace::Definite(w) => w,
                    _ => px(100_000.),
                });
                let (_, h) = shape_paragraphs(&text, &style_spec, &runs, w.max(px(1.)), window);
                size(w, h)
            },
        );
        (id, ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _rl: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Prepaint {
        let ed = self.editor.read(cx);
        let (text, runs) = ed.display();
        let wrap_w = bounds.size.width.max(px(1.));
        let (paras, height) = shape_paragraphs(&text, &ed.style, &runs, wrap_w, window);
        let layout = Layout {
            paras,
            bounds,
            lh: ed.style.lh(),
            wrap_w,
            align: ed.style.align,
            height,
        };

        let focused = ed.focus.is_focused(window);
        let sel = ed.buf.selection();
        let mut selection = Vec::new();
        if focused && !sel.is_empty() && !ed.buf.is_empty() {
            for r in layout.selection_rects(&sel) {
                selection.push(fill(
                    Bounds::new(bounds.origin + r.origin, r.size),
                    ed.selection_color,
                ));
            }
        }
        let caret = (focused && sel.is_empty() && ed.cursor_visible && !ed.read_only).then(|| {
            let idx = if ed.buf.is_empty() {
                0
            } else {
                ed.buf.cursor()
            };
            let p = layout.point_for_index(idx);
            fill(
                Bounds::new(bounds.origin + p, size(px(1.5), layout.lh)),
                ed.caret_color,
            )
        });
        Prepaint {
            layout: Some(layout),
            selection,
            caret,
        }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _rl: &mut (),
        pre: &mut Prepaint,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus = self.editor.read(cx).focus.clone();
        window.handle_input(
            &focus,
            ElementInputHandler::new(bounds, self.editor.clone()),
            cx,
        );

        for q in pre.selection.drain(..) {
            window.paint_quad(q);
        }
        let layout = pre.layout.take().expect("layout computed in prepaint");
        for p in &layout.paras {
            if let Some(line) = &p.line {
                let b = Bounds::new(
                    point(bounds.origin.x, bounds.origin.y + p.y),
                    size(layout.wrap_w, p.height),
                );
                let _ = line.paint(b.origin, layout.lh, layout.align, Some(b), window, cx);
            }
        }
        if let Some(c) = pre.caret.take() {
            window.paint_quad(c);
        }
        self.editor.update(cx, |ed, _| ed.layout = Some(layout));
    }
}

// ───────────────────────────────────────────────────────────────────────────
// 6. RichTextDisplay — read-only shaped rich text for the canvas
// ───────────────────────────────────────────────────────────────────────────

/// Renders text with the exact same shaping, wrapping and alignment as
/// the TextEditor, but without caret, selection or input handling. Used
/// for text items on the canvas so they look identical whether or not
/// they are being edited.
pub struct RichTextDisplay {
    text: String,
    runs: Vec<TextRun>,
    style: TextStyleSpec,
}

pub fn rich_text_display(
    text: String,
    style: TextStyleSpec,
    runs: Vec<TextRun>,
) -> RichTextDisplay {
    RichTextDisplay { text, runs, style }
}

impl Element for RichTextDisplay {
    type RequestLayoutState = ();
    type PrepaintState = Option<Layout>;

    fn id(&self) -> Option<ElementId> {
        None
    }
    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        _cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        let text = self.text.clone();
        let runs = self.runs.clone();
        let style_spec = self.style.clone();
        let id = window.request_measured_layout(
            style,
            move |known: Size<Option<Pixels>>, avail: Size<AvailableSpace>, window, _cx| {
                let w = known.width.unwrap_or(match avail.width {
                    AvailableSpace::Definite(w) => w,
                    _ => px(100_000.),
                });
                let (_, h) = shape_paragraphs(&text, &style_spec, &runs, w.max(px(1.)), window);
                size(w, h)
            },
        );
        (id, ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _rl: &mut (),
        window: &mut Window,
        _cx: &mut App,
    ) -> Option<Layout> {
        let wrap_w = bounds.size.width.max(px(1.));
        let (paras, height) = shape_paragraphs(&self.text, &self.style, &self.runs, wrap_w, window);
        Some(Layout {
            paras,
            bounds,
            lh: self.style.lh(),
            wrap_w,
            align: self.style.align,
            height,
        })
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _rl: &mut (),
        pre: &mut Option<Layout>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let Some(layout) = pre.take() else { return };
        for p in &layout.paras {
            if let Some(line) = &p.line {
                let b = Bounds::new(
                    point(bounds.origin.x, bounds.origin.y + p.y),
                    size(layout.wrap_w, p.height),
                );
                let _ = line.paint(b.origin, layout.lh, layout.align, Some(b), window, cx);
            }
        }
    }
}

// ───────────────────────────────────────────────────────────────────────────
// Tests for the pure model (no GUI needed): `cargo test`
// ───────────────────────────────────────────────────────────────────────────
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn graphemes_and_words() {
        let mut b = TextBuffer::new("héllo 👨‍👩‍👧 world");
        let end = b.len();
        let before = b.prev_boundary(end - 5 - 1); // before the space preceding "world"
        assert_eq!(&b.text()[before..end - 6], "👨‍👩‍👧"); // whole ZWJ family is one grapheme
        assert_eq!(b.prev_word(end), end - 5);
        b.set_selection(0, 0);
        assert_eq!(b.next_word(0), "héllo".len());
    }

    #[test]
    fn undo_coalesces_typing() {
        let mut b = TextBuffer::new("");
        for c in ["a", "b", "c"] {
            b.insert(c);
        }
        assert_eq!(b.text(), "abc");
        assert!(b.undo());
        assert_eq!(b.text(), "");
        assert!(b.redo());
        assert_eq!(b.text(), "abc");
    }

    #[test]
    fn utf16_roundtrip() {
        let b = TextBuffer::new("a😀b");
        assert_eq!(b.offset_to_utf16(5), 3);
        assert_eq!(b.offset_from_utf16(3), 5);
    }
}
