//! Parley shaping entrypoint.
//!
//! This module is the migration boundary for replacing Skia-driven shaping and
//! line-breaking with Parley while preserving Skia text-blob rendering.

use parley::{
    FontFamily, FontStyle as ParleyFontStyle, FontWeight as ParleyFontWeight,
    FontVariations, FontWidth as ParleyFontWidth, Layout, LineHeight as ParleyLineHeight,
    PositionedLayoutItem, StyleProperty, TextWrapMode,
};
use skia_safe::{
    BlendMode, Font, FontArguments, FontStyle, Paint, Typeface, font::Edging,
    font_arguments::VariationPosition, textlayout::FontCollection,
};
use vizia_storage::LayoutChildIterator;
use vizia_style::TextAlign;

use crate::{
    entity::Entity,
    prelude::{FamilyOwned, LineHeight},
    style::Style,
    text::{
        TextContext, resolved_text_direction,
        shaped_text::{PreShapedText, RenderStyle, RunPaint},
    },
    tree::Tree,
};

struct ParleyRunStyle {
    family_css: String,
    font_size: f32,
    font_weight: ParleyFontWeight,
    font_width: ParleyFontWidth,
    font_style: ParleyFontStyle,
    line_height: ParleyLineHeight,
    letter_spacing: f32,
    font_variations: Vec<parley::FontVariation>,
    text_wrap_mode: TextWrapMode,
}

struct ParleyStyleRange {
    range: std::ops::Range<usize>,
    style: ParleyRunStyle,
    text_wrap_mode: Option<TextWrapMode>,
    render_style: u32,
}

fn generic_family_name(family: crate::prelude::GenericFontFamily) -> &'static str {
    match family {
        crate::prelude::GenericFontFamily::Serif => "serif",
        crate::prelude::GenericFontFamily::SansSerif => "sans-serif",
        crate::prelude::GenericFontFamily::Cursive => "cursive",
        crate::prelude::GenericFontFamily::Fantasy => "fantasy",
        crate::prelude::GenericFontFamily::Monospace => "monospace",
    }
}

fn family_list_to_css(families: &[FamilyOwned]) -> String {
    families
        .iter()
        .map(|family| match family {
            FamilyOwned::Generic(generic) => generic_family_name(*generic).to_string(),
            FamilyOwned::Named(name) => format!("\"{}\"", name.replace('"', "\\\"")),
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn parley_font_width(width: vizia_style::FontWidth) -> ParleyFontWidth {
    match width {
        vizia_style::FontWidth::UltraCondensed => ParleyFontWidth::ULTRA_CONDENSED,
        vizia_style::FontWidth::ExtraCondensed => ParleyFontWidth::EXTRA_CONDENSED,
        vizia_style::FontWidth::Condensed => ParleyFontWidth::CONDENSED,
        vizia_style::FontWidth::SemiCondensed => ParleyFontWidth::SEMI_CONDENSED,
        vizia_style::FontWidth::Normal => ParleyFontWidth::NORMAL,
        vizia_style::FontWidth::SemiExpanded => ParleyFontWidth::SEMI_EXPANDED,
        vizia_style::FontWidth::Expanded => ParleyFontWidth::EXPANDED,
        vizia_style::FontWidth::ExtraExpanded => ParleyFontWidth::EXTRA_EXPANDED,
        vizia_style::FontWidth::UltraExpanded => ParleyFontWidth::ULTRA_EXPANDED,
    }
}

fn parley_font_style(slant: vizia_style::FontSlant) -> ParleyFontStyle {
    match slant {
        vizia_style::FontSlant::Normal => ParleyFontStyle::Normal,
        vizia_style::FontSlant::Italic => ParleyFontStyle::Italic,
        vizia_style::FontSlant::Oblique => ParleyFontStyle::Oblique(Some(14.0)),
    }
}

fn parley_line_height(style: &Style, entity: Entity, font_size: f32) -> ParleyLineHeight {
    match style.line_height.get_resolved(entity, &style.custom_line_height_props) {
        Some(LineHeight::Normal) | None => ParleyLineHeight::MetricsRelative(1.0),
        Some(LineHeight::Number(n)) => ParleyLineHeight::FontSizeRelative(n),
        Some(LineHeight::Percentage(p)) => ParleyLineHeight::FontSizeRelative(p / 100.0),
        Some(LineHeight::Length(len)) => {
            let absolute = len.to_px().unwrap_or(font_size);
            ParleyLineHeight::Absolute(absolute)
        }
    }
}

fn parley_letter_spacing(style: &Style, entity: Entity) -> f32 {
    match style.letter_spacing.get_resolved(entity, &style.custom_letter_spacing_props) {
        Some(vizia_style::LetterSpacing::Length(length)) => {
            length.to_px().unwrap_or(0.0)
        }
        _ => 0.0,
    }
}

fn parley_run_style(
    style: &Style,
    tree: &Tree<Entity>,
    entity: Entity,
    font_size: f32,
) -> ParleyRunStyle {
    let default_families: Vec<FamilyOwned> =
        vec![FamilyOwned::Generic(crate::prelude::GenericFontFamily::SansSerif)];
    let families: &[FamilyOwned] =
        style.font_family.get(entity).map(Vec::as_slice).unwrap_or(default_families.as_slice());

    let family_css = family_list_to_css(families);
    let font_weight = ParleyFontWeight::new(
        style.resolved_font_weight(tree, entity).unwrap_or_default().0 as f32,
    );
    let font_width = parley_font_width(style.font_width.get(entity).copied().unwrap_or_default());
    let font_style = parley_font_style(style.font_slant.get(entity).copied().unwrap_or_default());
    let line_height = parley_line_height(style, entity, font_size);
    let letter_spacing = parley_letter_spacing(style, entity);
    let font_variations = style
        .font_variation_settings
        .get(entity)
        .into_iter()
        .flatten()
        .map(|variation| {
            parley::FontVariation::new(
                parley::setting::Tag::from_bytes((*variation.0.axis).to_be_bytes()),
                variation.0.value,
            )
        })
        .collect();
    let text_wrap_mode = if style.text_wrap.get(entity).copied().unwrap_or(true) {
        TextWrapMode::Wrap
    } else {
        TextWrapMode::NoWrap
    };

    ParleyRunStyle {
        family_css,
        font_size,
        font_weight,
        font_width,
        font_style,
        line_height,
        letter_spacing,
        font_variations,
        text_wrap_mode,
    }
}

fn build_parley_layout(
    entity: Entity,
    style: &Style,
    tree: &Tree<Entity>,
    text: &str,
    style_ranges: &[ParleyStyleRange],
    text_context: &mut TextContext,
) -> Layout<[u8; 4]> {
    let font_size = style
        .font_size
        .get_resolved(entity, &style.custom_font_size_props)
        .and_then(|size| size.0.to_px())
        .unwrap_or(16.0);
    let run_style = parley_run_style(style, tree, entity, font_size);

    let mut builder = text_context.parley_layout_context.ranged_builder(
        &mut text_context.parley_font_context,
        text,
        style.scale_factor(),
        true,
    );

    builder.set_base_direction(resolve_parley_direction(style, entity));
    builder.push_default(StyleProperty::FontSize(run_style.font_size));
    builder
        .push_default(StyleProperty::FontFamily(FontFamily::from(run_style.family_css.as_str())));
    builder.push_default(StyleProperty::FontWeight(run_style.font_weight));
    builder.push_default(StyleProperty::FontWidth(run_style.font_width));
    builder.push_default(StyleProperty::FontStyle(run_style.font_style));
    builder.push_default(StyleProperty::LineHeight(run_style.line_height));
    builder.push_default(StyleProperty::LetterSpacing(run_style.letter_spacing));
    builder.push_default(StyleProperty::FontVariations(FontVariations::from(
        run_style.font_variations.as_slice(),
    )));
    builder.push_default(StyleProperty::TextWrapMode(run_style.text_wrap_mode));

    for style_range in style_ranges {
        let run_style = &style_range.style;
        builder.push(
            StyleProperty::Brush(style_range.render_style.to_le_bytes()),
            style_range.range.clone(),
        );
        builder.push(StyleProperty::FontSize(run_style.font_size), style_range.range.clone());
        builder.push(
            StyleProperty::FontFamily(FontFamily::from(run_style.family_css.as_str())),
            style_range.range.clone(),
        );
        builder.push(StyleProperty::FontWeight(run_style.font_weight), style_range.range.clone());
        builder.push(StyleProperty::FontWidth(run_style.font_width), style_range.range.clone());
        builder.push(StyleProperty::FontStyle(run_style.font_style), style_range.range.clone());
        builder.push(StyleProperty::LineHeight(run_style.line_height), style_range.range.clone());
        builder.push(
            StyleProperty::LetterSpacing(run_style.letter_spacing),
            style_range.range.clone(),
        );
        builder.push(
            StyleProperty::FontVariations(FontVariations::from(run_style.font_variations.as_slice())),
            style_range.range.clone(),
        );
        if let Some(text_wrap_mode) = style_range.text_wrap_mode {
            builder.push(StyleProperty::TextWrapMode(text_wrap_mode), style_range.range.clone());
        }
    }

    let mut layout: Layout<[u8; 4]> = builder.build(text);
    layout.break_all_lines(None);
    layout
}

/// Resolves (and caches) a Skia [`Typeface`] built directly from the raw font bytes that
/// Parley/fontique selected for a shaped run. Building the typeface from the exact same
/// data (rather than re-resolving a typeface from the CSS family list via Skia's own font
/// manager) guarantees that the glyph ids produced by shaping refer to glyphs that exist
/// in the typeface used for drawing. This matters most for script fallback (e.g. Arabic,
/// CJK) where Parley may pick a different physical font than Skia's family-name matching
/// would, which previously caused shaped glyph ids to be drawn against the wrong font and
/// render as incorrect/garbled glyphs.
///
/// Some system font collections (e.g. macOS's `STHeiti Medium.ttc`) expose more faces to
/// fontique's own TTC parsing than Skia's platform `FontMgr` is willing to load by index
/// (`new_from_data` returns `None` for indices beyond what it recognizes), even though the
/// extra faces share the same glyph table as face 0. If the requested index fails to load,
/// retry with index 0 from the same font blob rather than falling all the way back to a
/// CSS-family-resolved font from a completely different file (which would very likely have
/// a different glyph id mapping and render the wrong characters).
fn typeface_for_font_data(
    text_context: &mut TextContext,
    font_data: &parley::FontData,
) -> Option<Typeface> {
    let key = (font_data.data.id(), font_data.index);
    if let Some(typeface) = text_context.typeface_cache.get(&key) {
        return Some(typeface.clone());
    }

    let data = skia_safe::Data::new_copy(font_data.data.data());
    let typeface = text_context
        .default_font_manager
        .new_from_data(data.clone(), font_data.index)
        .or_else(|| {
            (font_data.index != 0)
                .then(|| text_context.default_font_manager.new_from_data(data, 0u32))
                .flatten()
        })?;
    text_context.typeface_cache.insert(key, typeface.clone());
    Some(typeface)
}

fn collect_typefaces(
    layout: &Layout<[u8; 4]>,
    text_context: &mut TextContext,
) -> std::collections::HashMap<(u64, u32), Typeface> {
    let mut typefaces = std::collections::HashMap::new();
    for line in layout.lines() {
        for item in line.items() {
            if let PositionedLayoutItem::GlyphRun(glyph_run) = item {
                let font_data = glyph_run.run().font();
                let key = (font_data.data.id(), font_data.index);
                if !typefaces.contains_key(&key) {
                    if let Some(typeface) = typeface_for_font_data(text_context, font_data) {
                        typefaces.insert(key, typeface);
                    } else {
                        log::warn!("Failed to load Parley's font for drawing");
                    }
                }
            }
        }
    }
    typefaces
}

pub(crate) fn font_for_run(
    typeface: Typeface,
    run: &parley::Run<'_, [u8; 4]>,
    variations: &[parley::FontVariation],
) -> Font {
    use skia_safe::font_arguments::variation_position::Coordinate;

    let synthesis = run.synthesis();
    let mut coordinates: Vec<Coordinate> = synthesis
        .variation_settings()
        .iter()
        .map(|(tag, value)| Coordinate {
            axis: u32::from_be_bytes(tag.into_bytes()).into(),
            value: *value,
        })
        .collect();
    for variation in variations {
        let axis = u32::from_be_bytes(variation.tag.to_bytes()).into();
        coordinates.retain(|coordinate| coordinate.axis != axis);
        coordinates.push(Coordinate { axis, value: variation.value });
    }

    let typeface = if coordinates.is_empty() {
        typeface
    } else {
        let args = FontArguments::new()
            .set_variation_design_position(VariationPosition { coordinates: &coordinates });
        typeface.clone_with_arguments(&args).unwrap_or_else(|| {
            log::warn!("Failed to apply variable-font coordinates to the drawing typeface");
            typeface
        })
    };
    let mut font = Font::new(typeface, run.font_size());
    font.set_subpixel(true);
    font.set_embolden(synthesis.embolden());
    if let Some(angle) = synthesis.skew() {
        font.set_skew_x(-angle.to_radians().tan());
    }
    font
}

pub(crate) fn build_run_paint(style: &Style, entity: Entity) -> RunPaint {
    let mut fill_paint = Paint::default();
    if let Some(color) = style.font_color.get_resolved(entity, &style.custom_color_props) {
        fill_paint.set_color(color);
    }
    fill_paint.set_anti_alias(true);
    fill_paint.set_blend_mode(BlendMode::SrcOver);

    if let Some(stroke_width) = style.text_stroke_width.get(entity) {
        fill_paint.set_stroke_width(stroke_width.to_px().unwrap_or(0.0));
        fill_paint.set_style(style.text_stroke_style.get(entity).copied().unwrap_or_default().into());
    }

    let font_color =
        style.font_color.get_resolved(entity, &style.custom_color_props).unwrap_or_default();
    let dec_color =
        match style.text_decoration_color.get_resolved(entity, &style.custom_color_props) {
            Some(crate::prelude::Color::CurrentColor) | None => font_color,
            Some(c) => c,
        };
    let mut decoration_paint = Paint::default();
    decoration_paint.set_color(dec_color);
    decoration_paint.set_anti_alias(true);

    let decoration_lines = style.text_decoration_line.get(entity).copied().unwrap_or_default();
    let decoration_style = style.text_decoration_style.get(entity).copied().unwrap_or_default();

    RunPaint { fill: fill_paint, decoration_lines, decoration_style, decoration_paint }
}

fn resolve_font(
    style: &Style,
    tree: &Tree<Entity>,
    entity: Entity,
    font_collection: &mut FontCollection,
) -> Font {
    let scale = style.scale_factor();

    let font_size = style
        .font_size
        .get_resolved(entity, &style.custom_font_size_props)
        .and_then(|f| f.0.to_px())
        .unwrap_or(16.0)
        * scale;

    let weight = style.resolved_font_weight(tree, entity).unwrap_or_default();
    let width = style.font_width.get(entity).copied().unwrap_or_default();
    let slant = style.font_slant.get(entity).copied().unwrap_or_default();
    let font_style = FontStyle::new(weight.into(), width.into(), slant.into());

    let default_families: Vec<FamilyOwned> =
        vec![FamilyOwned::Generic(crate::prelude::GenericFontFamily::SansSerif)];
    let families: &[FamilyOwned] =
        style.font_family.get(entity).map(Vec::as_slice).unwrap_or(default_families.as_slice());

    let typefaces = font_collection.find_typefaces(families, font_style);
    let typeface: Option<Typeface> = typefaces.into_iter().next();

    let mut font = if let Some(tf) = typeface {
        Font::new(tf, font_size)
    } else {
        let mut f = Font::default();
        f.set_size(font_size);
        f
    };

    if let Some(coords) = style.font_variation_settings.get(entity) {
        let coordinates: Vec<_> = coords.iter().map(|c| c.0).collect();
        let tf = font.typeface();
        let args = FontArguments::new()
            .set_variation_design_position(VariationPosition { coordinates: &coordinates });
        if let Some(new_tf) = tf.clone_with_arguments(&args) {
            font = Font::new(new_tf, font_size);
        }
    }

    font.set_edging(Edging::AntiAlias);
    font.set_subpixel(true);

    font
}

fn resolve_text_align(style: &Style, entity: Entity) -> TextAlign {
    use crate::prelude::Alignment;

    let is_rtl = resolved_text_direction(style, entity) == crate::style::Direction::RightToLeft;

    if let Some(align) = style.text_align.get(entity).copied() {
        return flip_for_rtl(align, is_rtl);
    }

    if let Some(alignment) = style.alignment.get(entity).copied() {
        let align = match alignment {
            Alignment::TopLeft | Alignment::Left | Alignment::BottomLeft => TextAlign::Left,
            Alignment::TopCenter | Alignment::Center | Alignment::BottomCenter => TextAlign::Center,
            Alignment::TopRight | Alignment::Right | Alignment::BottomRight => TextAlign::Right,
        };
        return flip_for_rtl(align, is_rtl);
    }

    flip_for_rtl(TextAlign::Left, is_rtl)
}

fn resolve_parley_direction(style: &Style, entity: Entity) -> parley::BaseDirection {
    match style.direction.get(entity).copied().unwrap_or_default() {
        crate::style::Direction::LeftToRight => parley::BaseDirection::Ltr,
        crate::style::Direction::RightToLeft => parley::BaseDirection::Rtl,
        crate::style::Direction::Auto => parley::BaseDirection::Auto,
    }
}

fn flip_for_rtl(align: TextAlign, is_rtl: bool) -> TextAlign {
    let align = match align {
        TextAlign::Start => TextAlign::Left,
        TextAlign::End => TextAlign::Right,
        other => other,
    };
    if !is_rtl {
        return align;
    }

    match align {
        TextAlign::Left => TextAlign::Right,
        TextAlign::Right => TextAlign::Left,
        other => other,
    }
}

/// Resolves the visual text alignment for `entity` (already RTL-flipped, matching
/// [`resolve_text_align`]) into a [`parley::Alignment`] suitable for [`parley::editing::PlainEditor::set_alignment`].
///
/// This is only needed so that Parley's own hit-testing/caret-geometry (which is computed
/// against the editor's internal layout) agrees with the manually-computed visual offsets
/// used by the Skia draw path (see `compute_line_x_offset` in `context/text_draw_helpers.rs`).
pub(crate) fn resolve_parley_alignment(style: &Style, entity: Entity) -> parley::Alignment {
    match resolve_text_align(style, entity) {
        TextAlign::Right => parley::Alignment::Right,
        TextAlign::Center => parley::Alignment::Center,
        TextAlign::Justify => parley::Alignment::Justify,
        _ => parley::Alignment::Left,
    }
}

struct PreShapedAccumulator {
    render_styles: Vec<RenderStyle>,
    text: String,
    style_ranges: Vec<ParleyStyleRange>,
    backgrounds: Vec<(std::ops::Range<usize>, Paint)>,
}

fn add_run(
    style: &mut Style,
    tree: &Tree<Entity>,
    entity: Entity,
    text_context: &mut TextContext,
    acc: &mut PreShapedAccumulator,
) {
    if let Some(text) = style.text.get(entity).cloned() {
        if !text.is_empty() {
            let fallback_font =
                resolve_font(style, tree, entity, &mut text_context.font_collection);
            let run_paint = build_run_paint(style, entity);

            let byte_start = acc.text.len();
            acc.text.push_str(text.as_str());
            let byte_end = acc.text.len();
            style.text_range.insert(entity, byte_start..byte_end);
            if style.text_span.get(entity).copied().unwrap_or_default()
                && let Some(color) =
                    style.background_color.get_resolved(entity, &style.custom_color_props)
            {
                let mut paint = Paint::default();
                paint.set_color(color);
                acc.backgrounds.push((byte_start..byte_end, paint));
            }

            let layout_font_size = style
                .font_size
                .get_resolved(entity, &style.custom_font_size_props)
                .and_then(|size| size.0.to_px())
                .unwrap_or(16.0);
            let layout_style = parley_run_style(style, tree, entity, layout_font_size);
            let render_style = u32::try_from(acc.render_styles.len())
                .expect("too many text style ranges");
            acc.render_styles.push(RenderStyle {
                paint: run_paint.clone(),
                variations: layout_style.font_variations.clone(),
                fallback_font: fallback_font.clone(),
            });
            acc.style_ranges.push(ParleyStyleRange {
                range: byte_start..byte_end,
                style: layout_style,
                render_style,
                text_wrap_mode: style
                    .text_wrap
                    .get(entity)
                    .map(|wrap| if *wrap { TextWrapMode::Wrap } else { TextWrapMode::NoWrap }),
            });

        }
    }

    let iter = LayoutChildIterator::new(tree, entity);
    for child in iter {
        if style.text_span.get(child).copied().unwrap_or_default() {
            add_run(style, tree, child, text_context, acc);
        }
    }
}

/// Build a [`PreShapedText`] directly from a `PlainEditor`'s own up-to-date parley
/// [`Layout`], for glyph drawing only. Selection/caret geometry should be queried
/// directly from the editor (`selection_geometry_with`/`cursor_geometry`) instead of
/// through this bridge, since the editor already owns an authoritative layout.
///
/// This performs a single pass over the editor's already-broken lines instead of
/// re-shaping the text a second time via [`build_pre_shaped_text`].
pub(crate) fn pre_shaped_from_editor_layout(
    entity: Entity,
    style: &Style,
    tree: &Tree<Entity>,
    text: &str,
    layout: &Layout<[u8; 4]>,
    text_context: &mut TextContext,
    display_overflow: bool,
) -> PreShapedText {
    let text_align = resolve_text_align(style, entity);

    let fallback_font = resolve_font(style, tree, entity, &mut text_context.font_collection);
    let paint = build_run_paint(style, entity);
    let run_style = parley_run_style(
        style,
        tree,
        entity,
        style
            .font_size
            .get_resolved(entity, &style.custom_font_size_props)
            .and_then(|size| size.0.to_px())
            .unwrap_or(16.0),
    );

    let mut typefaces = collect_typefaces(layout, text_context);
    let ellipsis_layout = display_overflow
        .then(|| build_ellipsis_layout(entity, style, tree, text_context, &mut typefaces))
        .flatten();
    PreShapedText {
        render_styles: vec![RenderStyle {
            paint,
            variations: run_style.font_variations,
            fallback_font,
        }],
        typefaces,
        backgrounds: Vec::new(),
        text: text.to_string(),
        text_align,
        max_lines: display_overflow
            .then(|| style.line_clamp.get(entity).map(|c| c.0 as usize))
            .flatten(),
        ellipsis_layout,
        is_rtl: resolved_text_direction(style, entity) == crate::style::Direction::RightToLeft,
        parley_layout: layout.clone(),
    }
}

fn build_ellipsis_layout(
    entity: Entity,
    style: &Style,
    tree: &Tree<Entity>,
    text_context: &mut TextContext,
    typefaces: &mut std::collections::HashMap<(u64, u32), Typeface>,
) -> Option<Layout<[u8; 4]>> {
    if style.text_overflow.get(entity).copied().unwrap_or_default()
        != crate::prelude::TextOverflow::Ellipsis
    {
        return None;
    }
    let mut layout = build_parley_layout(entity, style, tree, "\u{2026}", &[], text_context);
    layout.break_all_lines(None);
    typefaces.extend(collect_typefaces(&layout, text_context));
    Some(layout)
}

/// Populate a `PlainEditor`'s style set from an entity's resolved CSS style.
pub(crate) fn apply_editor_style(
    entity: Entity,
    style: &Style,
    tree: &Tree<Entity>,
    editor: &mut parley::editing::PlainEditor<[u8; 4]>,
) {
    let font_size = style
        .font_size
        .get_resolved(entity, &style.custom_font_size_props)
        .and_then(|size| size.0.to_px())
        .unwrap_or(16.0);
    let run_style = parley_run_style(style, tree, entity, font_size);

    let family: FontFamily<'static> = FontFamily::from(run_style.family_css.as_str()).into_owned();

    let direction = resolve_parley_direction(style, entity);
    if editor.base_direction() != direction {
        editor.set_base_direction(direction);
    }
    let styles = editor.edit_styles();
    styles.insert(StyleProperty::FontSize(run_style.font_size));
    styles.insert(StyleProperty::FontFamily(family));
    styles.insert(StyleProperty::FontWeight(run_style.font_weight));
    styles.insert(StyleProperty::FontWidth(run_style.font_width));
    styles.insert(StyleProperty::FontStyle(run_style.font_style));
    styles.insert(StyleProperty::LineHeight(run_style.line_height));
    styles.insert(StyleProperty::LetterSpacing(run_style.letter_spacing));
    styles.insert(StyleProperty::FontVariations(FontVariations::List(
        run_style.font_variations.into(),
    )));
    styles.insert(StyleProperty::TextWrapMode(run_style.text_wrap_mode));
}

/// Build pre-shaped text for an entity.
pub fn build_pre_shaped_text(
    entity: Entity,
    style: &mut Style,
    tree: &Tree<Entity>,
    text_context: &mut TextContext,
) -> PreShapedText {
    let text_align = resolve_text_align(style, entity);
    let max_lines = style.line_clamp.get(entity).map(|c| c.0 as usize);

    let mut acc = PreShapedAccumulator {
        render_styles: vec![RenderStyle {
            paint: build_run_paint(style, entity),
            variations: parley_run_style(
                style,
                tree,
                entity,
                style
                    .font_size
                    .get_resolved(entity, &style.custom_font_size_props)
                    .and_then(|size| size.0.to_px())
                    .unwrap_or(16.0),
            ).font_variations,
            fallback_font: resolve_font(style, tree, entity, &mut text_context.font_collection),
        }],
        text: String::new(),
        style_ranges: Vec::new(),
        backgrounds: Vec::new(),
    };

    add_run(style, tree, entity, text_context, &mut acc);

    acc.text.push('\u{200B}');
    if let Some(last) = acc.style_ranges.last_mut() {
        last.range.end = acc.text.len();
    }

    let parley_layout =
        build_parley_layout(entity, style, tree, &acc.text, &acc.style_ranges, text_context);
    let mut typefaces = collect_typefaces(&parley_layout, text_context);
    let ellipsis_layout =
        build_ellipsis_layout(entity, style, tree, text_context, &mut typefaces);
    let is_rtl = parley_layout.is_rtl();

    PreShapedText {
        render_styles: acc.render_styles,
        typefaces,
        backgrounds: acc.backgrounds,
        text: acc.text,
        text_align,
        max_lines,
        ellipsis_layout,
        is_rtl,
        parley_layout,
    }
}

#[cfg(test)]
mod tests {
    use parley::editing::PlainEditor;
    use skia_safe::{FontMgr, textlayout::FontCollection};
    use vizia_id::GenerationalId;

    use super::{ParleyStyleRange, build_parley_layout, parley_run_style, typeface_for_font_data};
    use crate::text::TextContext;
    use crate::{entity::Entity, style::Style};

    #[test]
    fn stroke_width_defaults_to_stroke_and_fill() {
        use crate::prelude::*;

        let mut cx = Context::default();
        let label = Label::new(&mut cx, "text").text_stroke_width(Pixels(2.0)).entity();
        let paint = super::build_run_paint(&cx.style, label);
        assert_eq!(paint.fill.style(), skia_safe::PaintStyle::StrokeAndFill);

        cx.style.text_stroke_style.insert(label, TextStrokeStyle::Stroke);
        let paint = super::build_run_paint(&cx.style, label);
        assert_eq!(paint.fill.style(), skia_safe::PaintStyle::Stroke);
    }

    fn make_text_context() -> TextContext {
        let mut font_collection = FontCollection::new();
        let default_font_manager = FontMgr::default();
        font_collection.set_default_font_manager(default_font_manager.clone(), None);
        let asset_provider = skia_safe::textlayout::TypefaceFontProvider::new();
        let asset_font_manager: FontMgr = asset_provider.clone().into();
        font_collection.set_asset_font_manager(asset_font_manager);

        TextContext {
            parley_font_context: parley::FontContext::new(),
            parley_layout_context: parley::LayoutContext::new(),
            font_collection,
            default_font_manager,
            asset_provider,
            text_bounds: Default::default(),
            text_shaped: Default::default(),
            plain_editors: Default::default(),
            typeface_cache: Default::default(),
        }
    }

    /// Regression test for pasting CJK text (e.g. "你好") into a Textbox: on macOS, fontique
    /// picks face index 1 of `STHeiti Medium.ttc` for CJK shaping, but Skia's platform
    /// `FontMgr` only recognizes face 0 of that file. Verify `typeface_for_font_data` still
    /// resolves a typeface (by falling back to index 0 in the same blob) whose glyph ids match
    /// what was actually shaped, instead of silently returning `None` and letting callers fall
    /// back to an unrelated CSS-resolved font (which previously rendered the wrong characters).
    #[test]
    fn cjk_typeface_resolves_despite_ttc_index_mismatch() {
        let mut tc = make_text_context();
        let mut editor = PlainEditor::<[u8; 4]>::new(16.0);
        {
            let mut driver =
                editor.driver(&mut tc.parley_font_context, &mut tc.parley_layout_context);
            driver.select_byte_range(0, 0);
            driver.insert_or_replace_selection("你好");
        }

        let mut driver = editor.driver(&mut tc.parley_font_context, &mut tc.parley_layout_context);
        let layout = driver.layout().clone();
        drop(driver);

        let mut checked_any = false;
        for line in layout.lines() {
            for item in line.items() {
                if let parley::PositionedLayoutItem::GlyphRun(glyph_run) = item {
                    let run = glyph_run.run();
                    let font_data = run.font();
                    let typeface = typeface_for_font_data(&mut tc, font_data)
                        .expect("typeface should resolve even when the exact ttc index fails");
                    let font = skia_safe::Font::new(typeface, run.font_size());
                    for cluster in run.visual_clusters() {
                        for glyph in cluster.glyphs() {
                            let ch_start = cluster.text_range().start;
                            let ch =
                                editor.raw_text()[ch_start..].chars().next().unwrap();
                            let expected_glyph = font.unichar_to_glyph(ch as i32);
                            assert_eq!(
                                expected_glyph, glyph.id as u16,
                                "glyph id mismatch for char {ch:?}: shaped={}, typeface={}",
                                glyph.id, expected_glyph
                            );
                            checked_any = true;
                        }
                    }
                }
            }
        }
        assert!(checked_any, "expected at least one glyph run to be checked");
    }

    #[test]
    fn rich_text_layout_uses_span_font_size() {
        let mut tc = make_text_context();
        let mut style = Style::default();
        style.dpi_factor = 1.0;
        let entity = Entity::root();
        let tree = crate::tree::Tree::new();
        let text = "MMMMMMMM";

        let base_layout = build_parley_layout(entity, &style, &tree, text, &[], &mut tc)
            .calculate_content_widths();

        let mut span_style = parley_run_style(&style, &tree, entity, 16.0);
        span_style.font_size = 40.0;
        let style_range =
            ParleyStyleRange {
                range: 0..text.len(),
                style: span_style,
                text_wrap_mode: None,
                render_style: 0,
            };
        let span_layout = build_parley_layout(entity, &style, &tree, text, &[style_range], &mut tc)
            .calculate_content_widths();

        assert!(
            span_layout.max > base_layout.max * 2.0,
            "expected range font size to affect layout width: base={}, span={}",
            base_layout.max,
            span_layout.max
        );
    }

    #[test]
    fn parley_style_resolves_relative_font_weight() {
        use crate::prelude::*;

        let mut cx = Context::default();
        cx.add_stylesheet(".parent { font-weight: 400; } .child { font-weight: bolder; }")
            .unwrap();
        let mut child = Entity::null();
        VStack::new(&mut cx, |cx| {
            child = Label::new(cx, "text").class("child").entity();
        })
        .class("parent");
        crate::systems::style_system(&mut cx);

        let run_style = parley_run_style(&cx.style, &cx.tree, child, 16.0);
        assert_eq!(run_style.font_weight, parley::FontWeight::new(700.0));
    }

    #[test]
    fn spacing_and_absolute_line_height_scale_once() {
        use crate::prelude::*;

        let mut cx = Context::default();
        cx.add_stylesheet(".spaced { letter-spacing: 2px; line-height: 40px; }").unwrap();
        let entity = Label::new(&mut cx, "MMMM").class("spaced").entity();
        crate::systems::binding_system(&mut cx);
        crate::systems::style_system(&mut cx);

        let mut measurements = Vec::new();
        for scale in [1.0, 2.0] {
            cx.style.dpi_factor = scale;
            let scale = cx.style.scale_factor();
            let layout = build_parley_layout(
                entity,
                &cx.style,
                &cx.tree,
                "MMMM",
                &[],
                &mut cx.text_context,
            );
            let pre = super::build_pre_shaped_text(
                entity,
                &mut cx.style,
                &cx.tree,
                &mut cx.text_context,
            );
            let mut shaped = crate::text::shaped_text::ShapedText::new(pre);
            shaped.layout(1000.0);
            let advance = shaped.pre_shaped.parley_layout.lines().next().unwrap().metrics().advance;
            let drawn_advance: f32 = shaped.line_runs[0].iter().map(|run| run.run_advance).sum();
            assert!((drawn_advance - advance).abs() < 0.1);

            let mut editor = PlainEditor::new(16.0);
            super::apply_editor_style(entity, &cx.style, &cx.tree, &mut editor);
            editor.set_scale(scale);
            editor.set_text("MMMM");
            let mut driver = editor.driver(
                &mut cx.text_context.parley_font_context,
                &mut cx.text_context.parley_layout_context,
            );
            let editor_line = driver.layout().lines().next().unwrap().metrics().clone();
            assert!(
                (editor_line.line_height - layout.lines().next().unwrap().metrics().line_height)
                    .abs()
                    < 0.1
            );
            measurements.push((
                layout.calculate_content_widths().max,
                layout.lines().next().unwrap().metrics().line_height,
            ));
        }
        assert!((measurements[1].0 - measurements[0].0 * 2.0).abs() < 0.1);
        assert!((measurements[0].1 - 40.0).abs() < 0.1);
        assert!((measurements[1].1 - 80.0).abs() < 0.1);
    }

    #[test]
    fn logical_alignment_resolves_for_both_directions() {
        use crate::prelude::*;

        for (direction, align, expected) in [
            (Direction::LeftToRight, TextAlign::Start, parley::Alignment::Left),
            (Direction::LeftToRight, TextAlign::End, parley::Alignment::Right),
            (Direction::RightToLeft, TextAlign::Start, parley::Alignment::Right),
            (Direction::RightToLeft, TextAlign::End, parley::Alignment::Left),
        ] {
            let mut cx = Context::default();
            let entity = Label::new(&mut cx, "text").direction(direction).text_align(align).entity();
            assert_eq!(super::resolve_parley_alignment(&cx.style, entity), expected);
        }
    }

    #[test]
    fn span_bounds_follow_line_alignment() {
        use crate::prelude::*;

        for (align, lead) in [
            (TextAlign::Center, "lead "),
            (TextAlign::Right, "lead "),
            (TextAlign::Center, "lead\n"),
            (TextAlign::Right, "lead\n"),
        ] {
            let mut cx = Context::default();
            let span = std::cell::Cell::new(Entity::null());
            let label = Label::rich(&mut cx, lead, |cx| {
                span.set(TextSpan::new(cx, "span", |_| {}).entity());
            })
            .text_align(align)
            .entity();
            crate::systems::binding_system(&mut cx);
            crate::systems::style_system(&mut cx);
            let pre = super::build_pre_shaped_text(
                label,
                &mut cx.style,
                &cx.tree,
                &mut cx.text_context,
            );
            let range = cx.style.text_range.get(span.get()).unwrap().clone();
            let mut shaped = crate::text::shaped_text::ShapedText::new(pre);
            shaped.layout(200.0);
            let line_index = shaped.get_line_number_at(range.start).unwrap();
            let raw = shaped.get_rects_for_range(range)[0].rect;
            let advance =
                shaped.pre_shaped.parley_layout.get(line_index).unwrap().metrics().advance;
            let offset = crate::text::shaped_text::compute_line_x_offset(align, advance, 200.0);
            cx.cache.set_bounds(label, BoundingBox { x: 10.0, y: 0.0, w: 200.0, h: 40.0 });
            crate::systems::text::layout_span(
                &mut cx.style,
                &mut cx.cache,
                &cx.tree,
                label,
                &shaped,
                (10.0, 0.0),
            );
            let bounds = cx.cache.get_bounds(span.get());
            assert!((bounds.x - (10.0 + raw.x() + offset)).abs() < 0.01);
        }
    }

    #[test]
    fn span_layout_does_not_overwrite_nested_label_spans() {
        use crate::prelude::*;
        use std::cell::Cell;

        let mut cx = Context::default();
        let inner_label = Cell::new(Entity::null());
        let inner_span = Cell::new(Entity::null());
        let outer_span = Cell::new(Entity::null());
        let nested_span = Cell::new(Entity::null());
        let outer = Label::rich(&mut cx, "outer ", |cx| {
            outer_span.set(TextSpan::new(cx, "", |cx| {
                nested_span.set(TextSpan::new(cx, "nested", |_| {}).entity());
            }).entity());
            inner_label.set(Label::rich(cx, "inner ", |cx| {
                inner_span.set(TextSpan::new(cx, "link", |_| {}).entity());
            }).entity());
        }).entity();
        crate::systems::binding_system(&mut cx);
        crate::systems::style_system(&mut cx);
        let shape = |cx: &mut Context, entity| {
            let pre = super::build_pre_shaped_text(entity, &mut cx.style, &cx.tree, &mut cx.text_context);
            let mut shaped = crate::text::shaped_text::ShapedText::new(pre);
            shaped.layout(200.0);
            shaped
        };
        let outer_shaped = shape(&mut cx, outer);
        let inner_shaped = shape(&mut cx, inner_label.get());
        let bounds = BoundingBox { x: 0.0, y: 0.0, w: 200.0, h: 40.0 };
        cx.cache.set_bounds(outer, bounds);
        cx.cache.set_bounds(inner_label.get(), bounds);
        crate::systems::text::layout_span(
            &mut cx.style, &mut cx.cache, &cx.tree, inner_label.get(), &inner_shaped, (100.0, 40.0),
        );
        let inner_bounds = cx.cache.get_bounds(inner_span.get());
        assert!(inner_bounds.width() > 0.0);
        crate::systems::text::layout_span(
            &mut cx.style, &mut cx.cache, &cx.tree, outer, &outer_shaped, (0.0, 0.0),
        );
        assert_eq!(cx.cache.get_bounds(inner_span.get()), inner_bounds);
        assert_eq!(cx.cache.get_bounds(outer_span.get()), cx.cache.get_bounds(nested_span.get()));
        assert!(cx.cache.get_bounds(nested_span.get()).width() > 0.0);
    }

    #[test]
    fn rich_rtl_runs_are_painted_in_visual_order() {
        use crate::prelude::*;

        let mut cx = Context::default();
        cx.add_stylesheet(".first { color: red; } .second { color: blue; }").unwrap();
        let label = Label::rich(&mut cx, "", |cx| {
            TextSpan::new(cx, "\u{05d0}\u{05d1}", |_| {}).class("first");
            TextSpan::new(cx, "\u{05d2}\u{05d3}", |_| {}).class("second");
        })
        .direction(Direction::RightToLeft)
        .entity();
        crate::systems::binding_system(&mut cx);
        crate::systems::style_system(&mut cx);
        let pre = super::build_pre_shaped_text(label, &mut cx.style, &cx.tree, &mut cx.text_context);
        let mut shaped = crate::text::shaped_text::ShapedText::new(pre);
        shaped.layout(200.0);
        let runs = &shaped.line_runs[0];
        let blue = runs.iter().position(|run| run.paint.color() == skia_safe::Color::BLUE).unwrap();
        let red = runs.iter().position(|run| run.paint.color() == skia_safe::Color::RED).unwrap();
        assert!(runs[blue].x_offset < runs[red].x_offset);
        assert!(blue < red);
    }

    #[test]
    fn decoration_offsets_follow_each_runs_font_size() {
        use crate::prelude::*;

        let mut cx = Context::default();
        let label = Label::rich(&mut cx, "", |cx| {
            TextSpan::new(cx, "small", |_| {}).font_size(12.0);
            TextSpan::new(cx, "large", |_| {}).font_size(36.0);
        })
        .text_overflow(TextOverflow::Ellipsis)
        .entity();
        crate::systems::binding_system(&mut cx);
        crate::systems::style_system(&mut cx);
        let pre = super::build_pre_shaped_text(label, &mut cx.style, &cx.tree, &mut cx.text_context);
        let mut shaped = crate::text::shaped_text::ShapedText::new(pre);
        shaped.layout(300.0);
        let runs = &shaped.line_runs[0];
        assert_eq!(runs.len(), 2);
        assert!(runs[1].overline_offset < runs[0].overline_offset * 2.0);
        assert!(runs[1].strikethrough_offset < runs[0].strikethrough_offset * 2.0);
        assert_ne!(runs[0].overline_offset, shaped.ellipsis_runs[0].overline_offset);
    }

    #[test]
    fn auto_direction_rich_ellipsis_uses_assembled_text() {
        use crate::prelude::*;

        let mut cx = Context::default();
        let label = Label::rich(&mut cx, "", |cx| {
            TextSpan::new(cx, "\u{05d0}\u{05d1}\u{05d2} \u{05d3}\u{05d4}\u{05d5}", |_| {});
        })
        .direction(Direction::Auto)
        .text_wrap(false)
        .text_overflow(TextOverflow::Ellipsis)
        .entity();
        crate::systems::binding_system(&mut cx);
        crate::systems::style_system(&mut cx);
        let pre = super::build_pre_shaped_text(label, &mut cx.style, &cx.tree, &mut cx.text_context);
        assert!(pre.parley_layout.is_rtl());
        let mut shaped = crate::text::shaped_text::ShapedText::new(pre);
        shaped.layout(35.0);
        let ellipsis = shaped.line_ellipsis[0].as_ref().expect("text should be truncated");
        assert!(ellipsis.marker_x <= ellipsis.clip_start);
    }

    #[test]
    fn justified_lines_use_adjusted_glyph_positions() {
        use crate::prelude::*;

        let mut cx = Context::default();
        let text = "one two three four five six seven";
        let left = Label::new(&mut cx, text).text_align(TextAlign::Left).entity();
        let justified = Label::new(&mut cx, text).text_align(TextAlign::Justify).entity();
        crate::systems::binding_system(&mut cx);
        crate::systems::style_system(&mut cx);
        assert_eq!(super::resolve_parley_alignment(&cx.style, justified), parley::Alignment::Justify);

        let layout = |cx: &mut Context, entity| {
            let pre = super::build_pre_shaped_text(
                entity,
                &mut cx.style,
                &cx.tree,
                &mut cx.text_context,
            );
            let mut shaped = crate::text::shaped_text::ShapedText::new(pre);
            shaped.layout(100.0);
            shaped
        };
        let left = layout(&mut cx, left);
        let mut justified = layout(&mut cx, justified);
        assert!(justified.line_count() > 1);
        let line = justified.pre_shaped.parley_layout.lines().next().unwrap();
        assert_eq!(line.text_range(), left.pre_shaped.parley_layout.lines().next().unwrap().text_range());
        let end = |shaped: &crate::text::shaped_text::ShapedText| {
            let runs = &shaped.line_runs[0];
            let last = runs.last().unwrap();
            last.x_offset + last.run_advance
        };
        assert!(end(&justified) > end(&left) + 1.0);
        let range = line.text_range();
        let rects = justified.get_rects_for_range(range);
        let right = rects.iter().map(|rect| rect.rect.right()).fold(0.0, f32::max);
        assert!((right - end(&justified)).abs() < 1.0);
        let last = justified.line_count() - 1;
        let last_advance = |shaped: &crate::text::shaped_text::ShapedText| {
            let run = shaped.line_runs[last].last().unwrap();
            run.x_offset + run.run_advance
        };
        assert!((last_advance(&justified) - last_advance(&left)).abs() < 0.01);
        let original_end = end(&justified);
        justified.layout(70.0);
        justified.layout(100.0);
        assert!((end(&justified) - original_end).abs() < 0.01);
    }

    #[test]
    fn ellipsis_respects_width_clamp_and_visible_geometry() {
        use crate::prelude::*;

        for (text, wrap, clamp, direction) in [
            ("one two three four five", false, None, Direction::LeftToRight),
            ("one two three four five", true, Some(LineClamp(1)), Direction::LeftToRight),
            ("\u{5d0}\u{5d1}\u{5d2} \u{5d3}\u{5d4}\u{5d5} \u{5d6}\u{5d7}\u{5d8}", false, None, Direction::RightToLeft),
        ] {
            let mut cx = Context::default();
            let mut label = Label::new(&mut cx, text)
                .text_wrap(wrap)
                .direction(direction)
                .text_overflow(TextOverflow::Ellipsis);
            if let Some(clamp) = clamp {
                label = label.line_clamp(clamp);
            }
            let entity = label.entity();
            crate::systems::binding_system(&mut cx);
            crate::systems::style_system(&mut cx);
            let pre = super::build_pre_shaped_text(entity, &mut cx.style, &cx.tree, &mut cx.text_context);
            let mut shaped = crate::text::shaped_text::ShapedText::new(pre);
            shaped.layout(55.0);
            let ellipsis = shaped.line_ellipsis[0].as_ref().expect("text should be truncated");
            assert!(!shaped.ellipsis_runs.is_empty());
            assert!(ellipsis.clip_start >= 0.0 && ellipsis.clip_end <= 55.0);
            assert!(ellipsis.clip_end > ellipsis.clip_start);
            for rect in shaped.get_rects_for_range(0..text.len()) {
                assert!(rect.rect.x() >= ellipsis.clip_start - 0.01);
                assert!(rect.rect.right() <= ellipsis.clip_end + 0.01);
            }
            let last_character = text.char_indices().last().unwrap().0;
            assert!(shaped.get_rects_for_range(last_character..text.len()).is_empty());
            if direction == Direction::RightToLeft {
                assert!(ellipsis.marker_x <= ellipsis.clip_start);
            } else {
                assert!(ellipsis.marker_x >= ellipsis.clip_end);
            }
            shaped.layout(1000.0);
            assert!(shaped.line_ellipsis[0].is_none());
        }
    }

    #[test]
    fn arabic_word_split_across_spans_keeps_shaping_context() {
        use crate::prelude::*;

        let mut cx = Context::default();
        let text = "\u{0645}\u{0631}\u{062d}\u{0628}\u{0627}";
        let plain = Label::new(&mut cx, text).entity();
        let rich = Label::rich(&mut cx, "", |cx| {
            TextSpan::new(cx, "\u{0645}\u{0631}", |_| {});
            TextSpan::new(cx, "\u{062d}\u{0628}\u{0627}", |_| {});
        })
        .entity();
        crate::systems::binding_system(&mut cx);
        crate::systems::style_system(&mut cx);

        let render = |cx: &mut Context, entity| {
            let pre = super::build_pre_shaped_text(
                entity,
                &mut cx.style,
                &cx.tree,
                &mut cx.text_context,
            );
            let mut shaped = crate::text::shaped_text::ShapedText::new(pre);
            shaped.layout(200.0);
            let mut surface = skia_safe::surfaces::raster_n32_premul((200, 40)).unwrap();
            let canvas = surface.canvas();
            canvas.clear(skia_safe::Color::WHITE);
            for run in &shaped.line_runs[0] {
                canvas.draw_text_blob(&run.blob, (run.x_offset, 0.0), &run.paint);
            }
            let pixels = surface.peek_pixels().unwrap();
            (0..40)
                .flat_map(|y| (0..200).map(move |x| (x, y)))
                .map(|point| pixels.get_color(point))
                .collect::<Vec<_>>()
        };
        let plain_pixels = render(&mut cx, plain);
        let rich_pixels = render(&mut cx, rich);
        assert!(plain_pixels.iter().any(|color| *color != skia_safe::Color::WHITE));
        assert_eq!(rich_pixels, plain_pixels);
    }

    #[test]
    fn paragraph_direction_controls_label_and_editor_bidi_order() {
        use crate::prelude::*;

        let mut cx = Context::default();
        let mut orders = Vec::new();
        for (text, direction, rtl) in [
            ("ABC \u{05d0}\u{05d1} XYZ", Direction::LeftToRight, false),
            ("ABC \u{05d0}\u{05d1} XYZ", Direction::RightToLeft, true),
            ("ABC \u{05d0}\u{05d1} XYZ", Direction::Auto, false),
            ("\u{05d0}\u{05d1} ABC", Direction::Auto, true),
        ] {
            let label = Label::new(&mut cx, text).direction(direction).entity();
            let textbox = Textbox::new(&mut cx, Signal::new(text.to_string()))
                .direction(direction)
                .entity();
            crate::systems::binding_system(&mut cx);
            crate::systems::style_system(&mut cx);
            let pre =
                super::build_pre_shaped_text(label, &mut cx.style, &cx.tree, &mut cx.text_context);
            assert_eq!(pre.parley_layout.is_rtl(), rtl);
            let order: Vec<_> = pre
                .parley_layout
                .lines()
                .next()
                .unwrap()
                .runs()
                .map(|run| run.text_range().start)
                .collect();
            let mut editor = PlainEditor::new(16.0);
            super::apply_editor_style(textbox, &cx.style, &cx.tree, &mut editor);
            editor.set_text(text);
            let mut driver = editor.driver(
                &mut cx.text_context.parley_font_context,
                &mut cx.text_context.parley_layout_context,
            );
            let layout = driver.layout();
            assert_eq!(layout.is_rtl(), rtl);
            let editor_order: Vec<_> = layout
                .lines()
                .next()
                .unwrap()
                .runs()
                .map(|run| run.text_range().start)
                .collect();
            assert_eq!(editor_order, order);
            orders.push(order);
        }
        assert_ne!(orders[0], orders[1]);
        assert_eq!(orders[0], orders[2]);
    }

    #[test]
    fn cached_blobs_use_parleys_positioned_glyphs() {
        use crate::prelude::*;

        let mut cx = Context::default();
        let label = Label::new(&mut cx, "a\u{301}\u{304}\u{307}").entity();
        crate::systems::binding_system(&mut cx);
        crate::systems::style_system(&mut cx);
        let pre = super::build_pre_shaped_text(label, &mut cx.style, &cx.tree, &mut cx.text_context);
        let mut shaped = crate::text::shaped_text::ShapedText::new(pre);
        shaped.layout(200.0);
        let mut actual = skia_safe::surfaces::raster_n32_premul((200, 50)).unwrap();
        let mut expected = skia_safe::surfaces::raster_n32_premul((200, 50)).unwrap();
        actual.canvas().clear(skia_safe::Color::WHITE);
        expected.canvas().clear(skia_safe::Color::WHITE);
        for run in &shaped.line_runs[0] {
            actual.canvas().draw_text_blob(&run.blob, (run.x_offset + 0.25, 0.0), &run.paint);
        }

        let line = shaped.pre_shaped.parley_layout.lines().next().unwrap();
        let mut has_vertical_offset = false;
        let mut has_multiple_glyphs = false;
        for item in line.items() {
            let parley::PositionedLayoutItem::GlyphRun(glyph_run) = item else { continue };
            let run = glyph_run.run();
            has_multiple_glyphs |= run.visual_clusters().any(|cluster| cluster.glyphs().count() > 1);
            let font_data = run.font();
            let typeface = shaped.pre_shaped.typefaces.get(&(font_data.data.id(), font_data.index)).unwrap();
            let style_index = u32::from_le_bytes(glyph_run.style().brush) as usize;
            let style = &shaped.pre_shaped.render_styles[style_index];
            let mut font = super::font_for_run(typeface.clone(), run, &style.variations);
            font.set_subpixel(true);
            let glyphs: Vec<_> = glyph_run.positioned_glyphs().collect();
            if glyphs.is_empty() {
                continue;
            }
            has_vertical_offset |= glyphs.iter().any(|glyph| (glyph.y - glyph_run.baseline()).abs() > 0.01);
            let mut builder = skia_safe::TextBlobBuilder::new();
            let (ids, positions) = builder.alloc_run_pos(&font, glyphs.len(), None);
            for (index, glyph) in glyphs.iter().enumerate() {
                ids[index] = u16::try_from(glyph.id).unwrap();
                positions[index] = skia_safe::Point::new(glyph.x, glyph.y);
            }
            expected.canvas().draw_text_blob(&builder.make().unwrap(), (0.25, 0.0), &style.paint.fill);
        }
        assert!(has_multiple_glyphs && has_vertical_offset);
        let actual_pixels = actual.peek_pixels().unwrap();
        let expected_pixels = expected.peek_pixels().unwrap();
        for y in 0..50 {
            for x in 0..200 {
                assert_eq!(actual_pixels.get_color((x, y)), expected_pixels.get_color((x, y)));
            }
        }
    }

    #[test]
    fn overline_and_decoration_style_reach_draw_runs() {
        use crate::prelude::*;

        let mut cx = Context::default();
        cx.add_stylesheet(
            ".decorated { text-decoration-line: overline; text-decoration-style: wavy; }",
        )
        .unwrap();
        let entity = Label::new(&mut cx, "text").class("decorated").entity();
        crate::systems::binding_system(&mut cx);
        crate::systems::style_system(&mut cx);
        let pre = super::build_pre_shaped_text(
            entity,
            &mut cx.style,
            &cx.tree,
            &mut cx.text_context,
        );
        let mut shaped = crate::text::shaped_text::ShapedText::new(pre);
        shaped.layout(100.0);
        let run = &shaped.line_runs[0][0];
        assert!(run.decoration_lines.contains(TextDecorationLine::Overline));
        assert_eq!(run.decoration_style, TextDecorationStyle::Wavy);
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn synthetic_bold_and_italic_reach_drawing_font() {
        use crate::prelude::*;

        let Some(windows) = std::env::var_os("WINDIR") else { return };
        let path = std::path::PathBuf::from(windows).join("Fonts").join("impact.ttf");
        let Ok(data) = std::fs::read(path) else { return };
        let mut cx = Context::default();
        cx.text_context.parley_font_context.collection = parley::fontique::Collection::new(
            parley::fontique::CollectionOptions { shared: false, system_fonts: false },
        );
        cx.load_font_mem(&data);
        cx.add_stylesheet(
            ".synthetic { font-family: \"Impact\"; font-weight: 900; font-style: italic; }",
        ).unwrap();
        let label = Label::new(&mut cx, "Text").class("synthetic").entity();
        crate::systems::binding_system(&mut cx);
        crate::systems::style_system(&mut cx);
        let pre = super::build_pre_shaped_text(label, &mut cx.style, &cx.tree, &mut cx.text_context);
        let item = pre.parley_layout.lines().next().unwrap().items().next().unwrap();
        let parley::PositionedLayoutItem::GlyphRun(glyph_run) = item else { panic!("expected glyph run") };
        let run = glyph_run.run();
        assert!(run.synthesis().embolden());
        let angle = run.synthesis().skew().unwrap();
        let data = run.font();
        let typeface = pre.typefaces.get(&(data.data.id(), data.index)).unwrap();
        let font = super::font_for_run(typeface.clone(), run, &[]);
        assert!(font.is_embolden());
        assert!((font.skew_x() + angle.to_radians().tan()).abs() < 0.0001);
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn variable_font_coordinates_reach_label_and_editor_typefaces() {
        use crate::prelude::*;

        let Some(windows) = std::env::var_os("WINDIR") else { return };
        let path = std::path::PathBuf::from(windows).join("Fonts").join("bahnschrift.ttf");
        let Ok(font_data) = std::fs::read(path) else { return };
        let typeface = FontMgr::default()
            .new_from_data(skia_safe::Data::new_copy(&font_data), None)
            .unwrap();
        let weight_axis = skia_safe::FourByteTag::from(('w', 'g', 'h', 't'));
        if typeface.family_name() != "Bahnschrift"
            || !typeface
                .variation_design_parameters()
                .unwrap_or_default()
                .iter()
                .any(|axis| axis.tag == weight_axis && axis.min <= 650.0 && axis.max >= 650.0)
        {
            return;
        }

        let mut cx = Context::default();
        cx.load_font_mem(&font_data);
        cx.add_stylesheet(
            ".variable { font-family: \"Bahnschrift\"; font-variation-settings: \"wght\" 650; }",
        )
        .unwrap();
        let label = Label::new(&mut cx, "Variable").class("variable").entity();
        let textbox = Textbox::new(&mut cx, Signal::new("Variable".to_string()))
            .class("variable")
            .entity();
        crate::systems::binding_system(&mut cx);
        crate::systems::style_system(&mut cx);
        let pre = super::build_pre_shaped_text(label, &mut cx.style, &cx.tree, &mut cx.text_context);

        let check = |pre: &crate::text::shaped_text::PreShapedText| {
            let item = pre.parley_layout.lines().next().unwrap().items().next().unwrap();
            let parley::PositionedLayoutItem::GlyphRun(glyph_run) = item else { panic!("expected glyph run") };
            let run = glyph_run.run();
            assert!(run.normalized_coords().iter().any(|coord| coord.to_bits() != 0));
            let font_data = run.font();
            let typeface = pre.typefaces.get(&(font_data.data.id(), font_data.index)).unwrap();
            let style_index = u32::from_le_bytes(glyph_run.style().brush) as usize;
            let font = super::font_for_run(typeface.clone(), run, &pre.render_styles[style_index].variations);
            let coordinates = font.typeface().variation_design_position().unwrap();
            let weight = coordinates.iter().find(|coordinate| coordinate.axis == weight_axis).unwrap();
            assert_eq!(weight.value, 650.0);
        };
        check(&pre);

        let mut editor = PlainEditor::new(16.0);
        super::apply_editor_style(textbox, &cx.style, &cx.tree, &mut editor);
        editor.set_text("Variable");
        let mut driver = editor.driver(
            &mut cx.text_context.parley_font_context,
            &mut cx.text_context.parley_layout_context,
        );
        let layout = driver.layout().clone();
        drop(driver);
        let editor_pre = super::pre_shaped_from_editor_layout(
            textbox,
            &cx.style,
            &cx.tree,
            "Variable",
            &layout,
            &mut cx.text_context,
            true,
        );
        check(&editor_pre);
    }
}
