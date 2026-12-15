//! Shaped text representation using Skia text blobs.
//!
//! [`ShapedText`] replaces `skia_safe::textlayout::Paragraph` as the per-entity
//! text representation. It stores:
//!
//! - [`PreShapedText`] — attributed Parley layout and drawing styles.
//! - Line ranges and positioned Skia blobs, rebuilt when layout changes.

use std::collections::HashMap;
use std::ops::Range;

use parley::{
    Affinity, Cluster as ParleyCluster, editing::Cursor as ParleyCursor,
    editing::Selection as ParleySelection,
};
use skia_safe::{Font, Paint, Rect, Typeface};
use vizia_style::{TextAlign, TextDecorationLine, TextDecorationStyle};

use crate::context::text_draw_helpers::{DrawTextRun, build_line_runs};

pub(crate) fn compute_line_x_offset(
    align: TextAlign,
    line_width: f32,
    constraint_width: f32,
) -> f32 {
    match align {
        TextAlign::Right => (constraint_width - line_width).max(0.0),
        TextAlign::Center => ((constraint_width - line_width) * 0.5).max(0.0),
        _ => 0.0,
    }
}

// ─── Public API types ─────────────────────────────────────────────────────────
// These mirror the return types from `skia_safe::textlayout::Paragraph` so that
// existing call-sites in `textbox.rs` and `movement.rs` can be ported with
// minimal churn.

/// A selection rectangle within a text region.
/// Mirrors `skia_safe::textlayout::TextBox`.
#[derive(Debug, Clone)]
pub struct TextBox {
    pub rect: Rect,
    /// `true` if this box belongs to an RTL run.
    pub is_rtl: bool,
}

// ─── Internal pre-shaped types ────────────────────────────────────────────────
// Produced by Parley shaping and stored inside `ShapedText`.
// `layout()` reads these without re-invoking the shaper.

/// Style properties stored per pre-shaped run (needed for rendering).
#[derive(Clone)]
pub(crate) struct RunPaint {
    pub fill: Paint,
    pub decoration_lines: TextDecorationLine,
    pub decoration_style: TextDecorationStyle,
    pub decoration_paint: Paint,
}

pub(crate) struct RenderStyle {
    pub paint: RunPaint,
    pub variations: Vec<parley::FontVariation>,
    pub fallback_font: Font,
}

/// Full pre-shaped text block — the result of running Parley shaping over an entity's text.
/// This is stored in `TextContext::text_shaped` after `text_system` runs, and consumed by
/// `text_layout_system` (via `ShapedText::layout`).
pub struct PreShapedText {
    pub(crate) render_styles: Vec<RenderStyle>,
    pub(crate) typefaces: HashMap<(u64, u32), Typeface>,
    pub(crate) backgrounds: Vec<(Range<usize>, Paint)>,
    /// The full display text (UTF-8).
    pub(crate) text: String,
    /// Text alignment for line x-offset computation.
    pub(crate) text_align: TextAlign,
    /// Maximum number of lines (from `line-clamp`).
    pub(crate) max_lines: Option<usize>,
    pub(crate) ellipsis_layout: Option<parley::Layout<[u8; 4]>>,
    pub(crate) is_rtl: bool,
    /// Parley layout used to source line ranges at a given wrap width.
    pub(crate) parley_layout: parley::Layout<[u8; 4]>,
}

#[derive(Clone, Copy)]
struct LineByteRange {
    start_index: usize,
    end_including_newline: usize,
}

// ─── ShapedText ───────────────────────────────────────────────────────────────

/// A fully shaped and laid-out block of text.
///
/// Replaces `skia_safe::textlayout::Paragraph` as the per-entity text cache.
/// Call [`ShapedText::layout`] after creating to produce the laid-out lines.
pub struct ShapedText {
    pub(crate) pre_shaped: PreShapedText,
    line_ranges: Vec<LineByteRange>,
    pub(crate) line_runs: Vec<Vec<DrawTextRun>>,
    pub(crate) ellipsis_runs: Vec<DrawTextRun>,
    pub(crate) ellipsis_baseline: f32,
    pub(crate) line_ellipsis: Vec<Option<LineEllipsis>>,
    pub height: f32,
    pub max_intrinsic_width: f32,
    pub min_intrinsic_width: f32,
}

pub(crate) struct LineEllipsis {
    pub(crate) text_x: f32,
    pub(crate) clip_start: f32,
    pub(crate) clip_end: f32,
    pub(crate) marker_x: f32,
    pub(crate) width: f32,
}

impl ShapedText {
    /// Create a new `ShapedText` from pre-shaped data.
    /// Does not perform layout; call [`ShapedText::layout`] before using.
    pub fn new(pre_shaped: PreShapedText) -> Self {
        let widths = pre_shaped.parley_layout.calculate_content_widths();
        let (max_intrinsic_width, min_intrinsic_width) = (widths.max, widths.min);
        let ellipsis_line =
            pre_shaped.ellipsis_layout.as_ref().and_then(|layout| layout.lines().next());
        let ellipsis_runs = ellipsis_line
            .map(|line| build_line_runs(&pre_shaped, line))
            .unwrap_or_default();
        let ellipsis_baseline = ellipsis_line.map(|line| line.metrics().baseline).unwrap_or(0.0);
        ShapedText {
            pre_shaped,
            line_ranges: Vec::new(),
            line_runs: Vec::new(),
            ellipsis_runs,
            ellipsis_baseline,
            line_ellipsis: Vec::new(),
            height: 0.0,
            max_intrinsic_width,
            min_intrinsic_width,
        }
    }

    /// Re-run line breaking at `width` without re-shaping text.
    pub fn layout(&mut self, width: f32) {
        let result = perform_layout(&mut self.pre_shaped, width);
        self.line_ranges = result.line_ranges;
        self.height = result.height;
        self.line_runs = self.pre_shaped.parley_layout.lines().take(self.line_ranges.len())
            .map(|line| build_line_runs(&self.pre_shaped, line))
            .collect();
        self.line_ellipsis = self.pre_shaped.parley_layout
            .lines()
            .take(self.line_ranges.len())
            .enumerate()
            .map(|(index, line)| {
                if self.pre_shaped.ellipsis_layout.is_none() {
                    return None;
                }
                let marker_width: f32 = self.ellipsis_runs.iter().map(|run| run.run_advance).sum();
                let clusters: Vec<_> = line.runs()
                    .flat_map(|run| {
                        run.visual_clusters()
                            .map(|cluster| (cluster.advance(), cluster.is_space_or_nbsp()))
                            .collect::<Vec<_>>()
                    })
                    .collect();
                let advance: f32 = clusters.iter().map(|(advance, _)| advance).sum();
                let clamped = index + 1 == self.line_ranges.len()
                    && self.pre_shaped.parley_layout.len() > self.line_ranges.len();
                let width = width.max(0.0);
                if advance <= width && !clamped {
                    return None;
                }
                let budget = (width - marker_width).max(0.0);
                let mut kept = 0.0;
                let mut trailing_space = 0.0;
                for index in 0..clusters.len() {
                    let index =
                        if self.pre_shaped.is_rtl { clusters.len() - 1 - index } else { index };
                    let (advance, space) = clusters[index];
                    if kept + advance > budget {
                        break;
                    }
                    kept += advance;
                    if space {
                        trailing_space += advance;
                    } else if advance > 0.0 {
                        trailing_space = 0.0;
                    }
                }
                kept -= trailing_space;
                let combined = (kept + marker_width).min(width);
                let start =
                    if self.pre_shaped.is_rtl && self.pre_shaped.text_align == TextAlign::Justify {
                        (width - combined).max(0.0)
                    } else {
                        compute_line_x_offset(self.pre_shaped.text_align, combined, width)
                    };
                let (text_x, clip_start, clip_end, marker_x) = if self.pre_shaped.is_rtl {
                    (
                        start + marker_width + kept - advance,
                        start + marker_width,
                        start + marker_width + kept,
                        start,
                    )
                } else {
                    (start, start, start + kept, start + kept)
                };
                Some(LineEllipsis { text_x, clip_start, clip_end, marker_x, width })
            })
            .collect();
    }

    pub(crate) fn update_editor_paint(&mut self, paint: RunPaint) {
        for style in &mut self.pre_shaped.render_styles {
            style.paint = paint.clone();
        }
        for run in self.line_runs.iter_mut().flatten() {
            run.paint = paint.fill.clone();
            run.decoration_lines = paint.decoration_lines;
            run.decoration_style = paint.decoration_style;
            run.decoration_paint = paint.decoration_paint.clone();
        }
    }

    // ── Metric API (replaces Paragraph's metric methods) ─────────────────────

    /// Total height of all lines.
    #[inline]
    pub fn height(&self) -> f32 {
        self.height
    }

    /// Maximum intrinsic width (width of the longest single line without wrapping).
    #[inline]
    pub fn max_intrinsic_width(&self) -> f32 {
        self.max_intrinsic_width
    }

    /// Minimum intrinsic width (width of the widest unbreakable word segment).
    #[inline]
    pub fn min_intrinsic_width(&self) -> f32 {
        self.min_intrinsic_width
    }

    pub(crate) fn measured_height(&self, width: f32) -> f32 {
        let mut layout = self.pre_shaped.parley_layout.clone();
        layout.break_all_lines(Some(width.max(0.0)));
        let max_lines = self.pre_shaped.max_lines.unwrap_or(usize::MAX).max(1);
        layout.lines().take(max_lines).last()
            .map(|line| line.metrics().block_max_coord)
            .unwrap_or(0.0)
    }

    /// Number of laid-out lines.
    #[inline]
    pub fn line_count(&self) -> usize {
        self.line_ranges.len()
    }

    /// Which line contains the glyph at byte offset `byte_pos`.
    /// Mirrors `Paragraph::get_line_number_at`.
    pub fn get_line_number_at(&self, byte_pos: usize) -> Option<usize> {
        // Binary search: find the last line whose start_index <= byte_pos.
        let n = self.line_ranges.len();
        if n == 0 {
            return None;
        }
        let mut lo = 0usize;
        let mut hi = n;
        while lo + 1 < hi {
            let mid = (lo + hi) / 2;
            if self.line_ranges[mid].start_index <= byte_pos {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        // `lo` is the last line whose start_index <= byte_pos.
        // Verify that byte_pos is actually within [start, end_including_newline].
        let line = &self.line_ranges[lo];
        if byte_pos <= line.end_including_newline {
            Some(lo)
        } else {
            Some(n - 1) // past all lines -> last line
        }
    }

    /// Bounding rectangles for the text in a byte range.
    /// Mirrors `Paragraph::get_rects_for_range`.
    pub fn get_rects_for_range(&self, range: Range<usize>) -> Vec<TextBox> {
        self.get_rects_for_range_with_width(range, None)
    }

    pub(crate) fn get_rects_for_range_with_width(
        &self,
        range: Range<usize>,
        constraint_width: Option<f32>,
    ) -> Vec<TextBox> {
        if range.is_empty() {
            return Vec::new();
        }

        let layout = &self.pre_shaped.parley_layout;
        let text_len = self.pre_shaped.text.len();
        let start = range.start.min(text_len);
        let end = range.end.min(text_len);
        if start >= end {
            return Vec::new();
        }

        let anchor = ParleyCursor::from_byte_index(layout, start, Affinity::Downstream);
        let focus = ParleyCursor::from_byte_index(layout, end, Affinity::Upstream);
        let selection = ParleySelection::new(anchor, focus);

        let mut result = Vec::new();
        selection.geometry_with(layout, |bbox, line_index| {
            if line_index >= self.line_count() {
                return;
            }
            let cx = ((bbox.x0 + bbox.x1) * 0.5) as f32;
            let cy = ((bbox.y0 + bbox.y1) * 0.5) as f32;
            let is_rtl = ParleyCluster::from_point(layout, cx, cy)
                .map(|(cluster, _)| cluster.is_rtl())
                .unwrap_or(false);

            let offset = constraint_width
                .and_then(|width| {
                    layout.get(line_index).map(|line| {
                        let target_offset = if self.pre_shaped.text_align == TextAlign::Justify {
                            line.metrics().offset
                        } else {
                            compute_line_x_offset(
                                self.pre_shaped.text_align,
                                line.metrics().advance,
                                width,
                            )
                        };
                        target_offset - line.metrics().offset
                    })
                })
                .unwrap_or(0.0);
            let ellipsis = self.line_ellipsis.get(line_index).and_then(Option::as_ref);
            let offset = if let Some(ellipsis) = ellipsis {
                ellipsis.text_x - layout.get(line_index).unwrap().metrics().offset
            } else {
                offset
            };
            let mut left = bbox.x0 as f32 + offset;
            let mut right = bbox.x1 as f32 + offset;
            if let Some(ellipsis) = ellipsis {
                left = left.max(ellipsis.clip_start);
                right = right.min(ellipsis.clip_end);
                if right <= left {
                    return;
                }
            }
            result.push(TextBox {
                rect: Rect::new(
                    left,
                    bbox.y0 as f32,
                    right,
                    bbox.y1 as f32,
                ),
                is_rtl,
            });
        });

        result
    }

    // ── Private helpers ───────────────────────────────────────────────────────
}

// ─── Layout engine ────────────────────────────────────────────────────────────

struct LayoutResult {
    line_ranges: Vec<LineByteRange>,
    height: f32,
}

/// Parley line-breaking and TextBlob construction from pre-shaped data.
fn perform_layout(pre: &mut PreShapedText, constraint_width: f32) -> LayoutResult {
    if pre.text.is_empty() {
        // Only reachable for an editor-driven `PreShapedText` (e.g. an empty `Textbox`) — a
        // label's text always has a trailing ZWS appended (see `build_pre_shaped_text`), so
        // `pre.text` is never truly empty there. The editor's layout still carries one implicit
        // empty line; use its metrics so callers computing caret/selection vertical-centering
        // (which divide by this height) don't treat the content block as 0-height and draw the
        // caret too low.
        let layout = &mut pre.parley_layout;
        layout.break_all_lines(Some(constraint_width.max(0.0)));
        let height =
            layout.lines().next().map(|line| line.metrics().block_max_coord).unwrap_or(0.0);
        return LayoutResult { line_ranges: Vec::new(), height };
    }

    let layout = &mut pre.parley_layout;
    layout.break_all_lines(Some(constraint_width.max(0.0)));
    if pre.text_align == TextAlign::Justify {
        layout.align(parley::Alignment::Justify, parley::AlignmentOptions::default());
    }

    let text_len = pre.text.len();
    let mut line_ranges: Vec<LineByteRange> = Vec::new();
    let mut height = 0.0;

    for line in layout.lines() {
        let mut text_range = line.text_range();
        text_range.start = text_range.start.min(text_len);
        text_range.end = text_range.end.min(text_len);

        if text_range.start > text_range.end {
            continue;
        }

        let lm = line.metrics();
        // Use `block_max_coord` (baseline + descent + leading-below) rather than
        // `baseline + descent` alone. Parley distributes the line-height leading
        // split above/below the natural ascent/descent; omitting `leading_below`
        // undercounts total content height whenever `line-height` exceeds the
        // font's natural metrics (e.g. 1.5), causing auto-height boxes to be
        // slightly shorter than the rendered content and requiring a tiny scroll.
        height = lm.block_max_coord;

        line_ranges.push(LineByteRange {
            start_index: text_range.start,
            end_including_newline: text_range.end,
        });

        if let Some(max) = pre.max_lines
            && line_ranges.len() >= max
        {
            break;
        }
    }

    LayoutResult { line_ranges, height }
}
