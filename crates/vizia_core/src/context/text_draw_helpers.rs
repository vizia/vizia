use skia_safe::{Paint, Point, TextBlob, TextBlobBuilder};
use vizia_style::{TextDecorationLine, TextDecorationStyle};
use crate::text::shaped_text::{PreShapedRun, PreShapedText};
pub(super) use crate::text::shaped_text::compute_line_x_offset;

#[derive(Clone)]
pub(crate) struct DrawTextRun {
    pub(crate) blob: TextBlob,
    pub(crate) x_offset: f32,
    pub(crate) run_advance: f32,
    pub(crate) paint: Paint,
    pub(crate) decoration_lines: TextDecorationLine,
    pub(crate) decoration_style: TextDecorationStyle,
    pub(crate) decoration_paint: Paint,
    pub(crate) baseline_y: f32,
}

pub(crate) struct RunClusterAdvances {
    cluster_bytes: Vec<usize>,
    prefix_advances: Vec<f32>,
}

pub(crate) fn build_line_runs(
    pre: &PreShapedText,
    run_cluster_advances: &[RunClusterAdvances],
    line_start: usize,
    line_end: usize,
    baseline_y: f32,
    line_x_offset: f32,
) -> Vec<DrawTextRun> {
    let mut runs: Vec<DrawTextRun> = Vec::new();
    let mut cursor_x = line_x_offset;

    for (run_index, pre_run) in pre.runs.iter().enumerate() {
        let overlap_start = pre_run.byte_range.start.max(line_start);
        let overlap_end = pre_run.byte_range.end.min(line_end);
        if overlap_start >= overlap_end {
            continue;
        }

        let line_glyphs: Vec<_> = pre_run
            .glyphs
            .iter()
            .filter(|g| g.cluster_byte >= overlap_start && g.cluster_byte < overlap_end)
            .collect();

        if line_glyphs.is_empty() {
            continue;
        }

        let x_origin = line_glyphs.iter().map(|g| g.cluster_x).fold(f32::INFINITY, f32::min);

        let n = line_glyphs.len();
        let mut builder = TextBlobBuilder::new();
        let (glyph_ids, positions) = builder.alloc_run_pos(&pre_run.font, n, None);

        for (i, g) in line_glyphs.iter().enumerate() {
            glyph_ids[i] = g.glyph_id;
            positions[i] = Point::new(g.x - x_origin, baseline_y + g.y);
        }

        let Some(blob) = builder.make() else { continue };

        let slice_advance =
            compute_slice_advance(&run_cluster_advances[run_index], overlap_start, overlap_end);

        runs.push(DrawTextRun {
            blob,
            x_offset: cursor_x,
            run_advance: slice_advance,
            paint: pre_run.paint.fill.clone(),
            decoration_lines: pre_run.paint.decoration_lines,
            decoration_style: pre_run.paint.decoration_style,
            decoration_paint: pre_run.paint.decoration_paint.clone(),
            baseline_y,
        });

        cursor_x += slice_advance;
    }

    runs
}

pub(crate) fn build_run_cluster_advances(pre_run: &PreShapedRun) -> RunClusterAdvances {
    if pre_run.glyphs.is_empty() {
        return RunClusterAdvances { cluster_bytes: Vec::new(), prefix_advances: vec![0.0] };
    }

    let mut raw: Vec<(usize, f32)> =
        pre_run.glyphs.iter().map(|glyph| (glyph.cluster_byte, glyph.cluster_x)).collect();
    raw.sort_unstable_by(|a, b| {
        a.0.cmp(&b.0).then_with(|| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal))
    });

    let mut by_byte: Vec<(usize, f32)> = Vec::with_capacity(raw.len());
    for (cluster_byte, x) in raw {
        if let Some((last_cluster_byte, last_x)) = by_byte.last_mut()
            && *last_cluster_byte == cluster_byte
        {
            if x < *last_x {
                *last_x = x;
            }
            continue;
        }
        by_byte.push((cluster_byte, x));
    }

    if by_byte.is_empty() {
        return RunClusterAdvances { cluster_bytes: Vec::new(), prefix_advances: vec![0.0] };
    }

    let mut visual_order: Vec<usize> = (0..by_byte.len()).collect();
    visual_order.sort_by(|&lhs, &rhs| {
        by_byte[lhs].1.partial_cmp(&by_byte[rhs].1).unwrap_or(std::cmp::Ordering::Equal)
    });

    let mut advances = vec![0.0f32; by_byte.len()];
    for (visual_rank, &cluster_idx) in visual_order.iter().enumerate() {
        let x = by_byte[cluster_idx].1;
        let next_x = if visual_rank + 1 < visual_order.len() {
            by_byte[visual_order[visual_rank + 1]].1
        } else {
            pre_run.total_advance
        };
        advances[cluster_idx] = (next_x - x).max(0.0);
    }

    let mut cluster_bytes = Vec::with_capacity(by_byte.len());
    let mut prefix_advances = Vec::with_capacity(by_byte.len() + 1);
    prefix_advances.push(0.0);

    for (idx, (cluster_byte, _)) in by_byte.iter().enumerate() {
        let advance = advances[idx];
        cluster_bytes.push(*cluster_byte);
        let next_prefix = prefix_advances.last().copied().unwrap_or(0.0) + advance;
        prefix_advances.push(next_prefix);
    }

    RunClusterAdvances { cluster_bytes, prefix_advances }
}

fn compute_slice_advance(
    run_cluster_advances: &RunClusterAdvances,
    overlap_start: usize,
    overlap_end: usize,
) -> f32 {
    if overlap_start >= overlap_end || run_cluster_advances.cluster_bytes.is_empty() {
        return 0.0;
    }

    let start_idx = run_cluster_advances
        .cluster_bytes
        .partition_point(|cluster_byte| *cluster_byte < overlap_start);
    let end_idx = run_cluster_advances
        .cluster_bytes
        .partition_point(|cluster_byte| *cluster_byte < overlap_end);

    run_cluster_advances.prefix_advances[end_idx] - run_cluster_advances.prefix_advances[start_idx]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::shaped_text::{PreGlyph, RunPaint};
    use skia_safe::{Font, FontMgr, FontStyle};
    use vizia_style::TextAlign;

    #[test]
    fn blob_preserves_vertical_glyph_offset() {
        let typeface = FontMgr::default()
            .match_family_style_character("", FontStyle::normal(), &[], 'A' as i32)
            .unwrap();
        let font = Font::new(typeface, 16.0);
        let glyph_id = font.unichar_to_glyph('A' as i32);
        assert_ne!(glyph_id, 0);
        let paint = RunPaint {
            fill: Paint::default(),
            decoration_lines: TextDecorationLine::empty(),
            decoration_style: TextDecorationStyle::Solid,
            decoration_paint: Paint::default(),
        };
        let mut pre = PreShapedText {
            runs: vec![PreShapedRun {
                font,
                paint,
                byte_range: 0..1,
                glyphs: vec![PreGlyph {
                    glyph_id,
                    cluster_byte: 0,
                    cluster_x: 0.0,
                    x: 0.0,
                    y: 0.0,
                }],
                total_advance: 10.0,
            }],
            backgrounds: Vec::new(),
            text: "A".to_string(),
            text_align: TextAlign::Left,
            max_lines: None,
            parley_layout: Default::default(),
        };
        let advances = vec![build_run_cluster_advances(&pre.runs[0])];
        let baseline_top = build_line_runs(&pre, &advances, 0, 1, 20.0, 0.0)[0].blob.bounds().top;
        pre.runs[0].glyphs[0].y = -5.0;
        let shifted_top = build_line_runs(&pre, &advances, 0, 1, 20.0, 0.0)[0].blob.bounds().top;
        assert!((shifted_top - (baseline_top - 5.0)).abs() < 0.01);
    }
}
