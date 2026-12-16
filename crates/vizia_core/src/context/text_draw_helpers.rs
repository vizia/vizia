use parley::{Line, PositionedLayoutItem};
use skia_safe::{Paint, Point, TextBlob, TextBlobBuilder};
use vizia_style::{TextDecorationLine, TextDecorationStyle};

use crate::text::parley_shaper::font_for_run;
use crate::text::shaped_text::PreShapedText;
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
    pub(crate) underline_offset: f32,
    pub(crate) overline_offset: f32,
    pub(crate) strikethrough_offset: f32,
}

pub(crate) fn build_line_runs(
    pre: &PreShapedText,
    line: Line<'_, [u8; 4]>,
) -> Vec<DrawTextRun> {
    let mut result = Vec::new();
    for item in line.items() {
        let PositionedLayoutItem::GlyphRun(glyph_run) = item else { continue };
        let style_index = u32::from_le_bytes(glyph_run.style().brush) as usize;
        let Some(style) = pre.render_styles.get(style_index) else {
            log::warn!("Text layout references an unknown render style {style_index}");
            continue;
        };
        let run = glyph_run.run();
        let font_data = run.font();
        let key = (font_data.data.id(), font_data.index);
        let font = pre.typefaces.get(&key)
            .map(|typeface| font_for_run(typeface.clone(), run, &style.variations))
            .unwrap_or_else(|| style.fallback_font.clone());
        let glyphs: Vec<_> = glyph_run.positioned_glyphs().filter_map(|glyph| {
            match u16::try_from(glyph.id) {
                Ok(id) => Some((id, glyph)),
                Err(_) => {
                    log::warn!("Cannot draw glyph ID {} in a Skia text blob", glyph.id);
                    None
                }
            }
        }).collect();
        if glyphs.is_empty() {
            continue;
        }

        let mut builder = TextBlobBuilder::new();
        let (glyph_ids, positions) = builder.alloc_run_pos(&font, glyphs.len(), None);
        for (index, (id, glyph)) in glyphs.iter().enumerate() {
            glyph_ids[index] = *id;
            positions[index] = Point::new(glyph.x - glyph_run.offset(), glyph.y);
        }
        let Some(blob) = builder.make() else {
            log::warn!("Failed to build a text blob for a Parley glyph run");
            continue;
        };
        let (_, metrics) = font.metrics();
        result.push(DrawTextRun {
            blob,
            x_offset: glyph_run.offset() - line.metrics().offset,
            run_advance: glyph_run.advance(),
            paint: style.paint.fill.clone(),
            decoration_lines: style.paint.decoration_lines,
            decoration_style: style.paint.decoration_style,
            decoration_paint: style.paint.decoration_paint.clone(),
            baseline_y: glyph_run.baseline(),
            underline_offset: metrics.underline_position().unwrap_or(metrics.descent * 0.3),
            overline_offset: metrics.ascent,
            strikethrough_offset: metrics.strikeout_position().unwrap_or(metrics.ascent * 0.4),
        });
    }
    result
}
