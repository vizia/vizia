use skia_safe::canvas::SaveLayerRec;
use skia_safe::wrapper::PointerWrapper;
use skia_safe::{
    BlurStyle, ClipOp, FilterMode, MaskFilter, Matrix, Paint, PaintStyle, Path, PathBuilder,
    PathEffect, Picture, PictureRecorder, Point, RRect, Rect, SamplingOptions, TileMode,
};
use std::any::{Any, TypeId};
use std::f32::consts::SQRT_2;
use vizia_style::{BackgroundRepeatMode, Length, LengthOrPercentage, LengthPercentageOrAuto};

use hashbrown::HashMap;

use crate::cache::CachedData;
use crate::events::ViewHandler;
use crate::prelude::*;
use crate::resource::{ImageOrSvg, ResourceManager};
use crate::systems::text_origin;
use crate::text::{TextContext, resolved_text_direction};
use vizia_input::MouseState;

use super::ModelData;
use super::text_draw_helpers::compute_line_x_offset;

fn draw_text_decoration(
    canvas: &skia_safe::Canvas,
    start: f32,
    end: f32,
    y: f32,
    paint: &Paint,
    style: TextDecorationStyle,
    scale: f32,
) {
    let mut paint = paint.clone();
    paint.set_style(PaintStyle::Stroke);
    paint.set_stroke_width(scale);
    match style {
        TextDecorationStyle::Solid => {
            canvas.draw_line((start, y), (end, y), &paint);
        }
        TextDecorationStyle::Double => {
            canvas.draw_line((start, y - scale), (end, y - scale), &paint);
            canvas.draw_line((start, y + scale), (end, y + scale), &paint);
        }
        TextDecorationStyle::Dotted | TextDecorationStyle::Dashed => {
            if style == TextDecorationStyle::Dotted {
                paint.set_path_effect(PathEffect::dash(&[0.0, 3.0 * scale], 0.0));
                paint.set_stroke_cap(skia_safe::PaintCap::Round);
            } else {
                paint.set_path_effect(PathEffect::dash(&[4.0 * scale, 3.0 * scale], 0.0));
            }
            canvas.draw_line((start, y), (end, y), &paint);
        }
        TextDecorationStyle::Wavy => {
            let mut path = PathBuilder::new();
            path.move_to((start, y));
            let width = (end - start).max(0.0);
            let mut offset = 0.0;
            let mut direction = 1.0;
            while offset < width {
                let next = (offset + 2.0 * scale).min(width);
                if next == offset {
                    break;
                }
                path.quad_to(
                    (start + (offset + next) * 0.5, y + direction * 2.0 * scale),
                    (start + next, y),
                );
                direction = -direction;
                offset = next;
            }
            canvas.draw_path(&path.detach(), &paint);
        }
    };
}

#[cfg(test)]
mod decoration_tests {
    use super::*;

    #[test]
    fn decoration_styles_produce_distinct_strokes() {
        let render = |style| {
            let mut surface = skia_safe::surfaces::raster_n32_premul((64, 12)).unwrap();
            let canvas = surface.canvas();
            canvas.clear(skia_safe::Color::WHITE);
            let mut paint = Paint::default();
            paint.set_color(skia_safe::Color::BLACK);
            draw_text_decoration(canvas, 4.0, 60.0, 6.0, &paint, style, 1.0);
            let pixels = surface.peek_pixels().unwrap();
            (0..12)
                .flat_map(|y| (0..64).map(move |x| (x, y)))
                .map(|point| pixels.get_color(point))
                .collect::<Vec<_>>()
        };
        let styles = [
            TextDecorationStyle::Solid,
            TextDecorationStyle::Double,
            TextDecorationStyle::Dotted,
            TextDecorationStyle::Dashed,
            TextDecorationStyle::Wavy,
        ];
        let images = styles.map(render);
        for i in 0..images.len() {
            for j in i + 1..images.len() {
                assert_ne!(images[i], images[j], "{:?} and {:?}", styles[i], styles[j]);
            }

        }
    }

    #[test]
    fn decoration_styles_scale_with_dpi() {
        let render = |style, scale: i32| {
            let mut surface = skia_safe::surfaces::raster_n32_premul((64 * scale, 24 * scale)).unwrap();
            let canvas = surface.canvas();
            canvas.clear(skia_safe::Color::WHITE);
            let mut paint = Paint::default();
            paint.set_color(skia_safe::Color::BLACK);
            paint.set_anti_alias(true);
            let s = scale as f32;
            draw_text_decoration(canvas, 4.0 * s, 60.0 * s, 12.0 * s, &paint, style, s);
            let pixels = surface.peek_pixels().unwrap();
            (0..24 * scale)
                .flat_map(|y| (0..64 * scale).map(move |x| (x, y)))
                .map(|point| 255usize - pixels.get_color(point).r() as usize)
                .sum::<usize>()
        };
        for style in [
            TextDecorationStyle::Solid,
            TextDecorationStyle::Double,
            TextDecorationStyle::Dotted,
            TextDecorationStyle::Dashed,
            TextDecorationStyle::Wavy,
        ] {
            let one = render(style, 1);
            let two = render(style, 2);
            assert!(two >= one * 3 && two <= one * 7, "{style:?}: {one} -> {two}");
        }
    }
}

/// A context used when drawing a view.
///
/// The `DrawContext` is provided by the [`draw`](crate::view::View::draw) method in [`View`] and can be used to immutably access the
/// computed style and layout properties of the current view.
///
/// # Example
/// ```
/// # use vizia_core::prelude::*;
/// # use vizia_core::vg;
/// # let cx = &mut Context::default();
///
/// pub struct CustomView {}
///
/// impl CustomView {
///     pub fn new(cx: &mut Context) -> Handle<Self> {
///         Self{}.build(cx, |_|{})
///     }
/// }
///
/// impl View for CustomView {
///     fn draw(&self, cx: &mut DrawContext, canvas: &Canvas) {
///         // Get the computed bounds after layout of the current view
///         let bounds = cx.bounds();
///         // Draw to the canvas using the bounds of the current view
///         let path = vg::Path::new();
///         path.rect(bounds.x, bounds.y, bounds.w, bounds.h);
///         let mut paint = vg::Paint::default();
///         paint.set_color(Color::rgb(200, 100, 100));
///         canvas.draw_path(&path, &paint);
///     }
/// }
/// ```
pub struct DrawContext<'a> {
    pub(crate) current: Entity,
    pub(crate) style: &'a Style,
    pub(crate) cache: &'a mut CachedData,
    pub(crate) tree: &'a Tree<Entity>,
    pub(crate) models: &'a HashMap<Entity, HashMap<TypeId, Box<dyn ModelData>>>,
    pub(crate) views: &'a mut HashMap<Entity, Box<dyn ViewHandler>>,
    pub(crate) resource_manager: &'a ResourceManager,
    pub(crate) text_context: &'a mut TextContext,
    pub(crate) modifiers: &'a Modifiers,
    pub(crate) mouse: &'a MouseState<Entity>,
    pub(crate) windows: &'a mut HashMap<Entity, WindowState>,
}

macro_rules! get_units_property {
    (
        $(#[$meta:meta])*
        $name:ident
    ) => {
        $(#[$meta])*
        pub fn $name(&self) -> Units {
            let result = self.style.$name.get(self.current);
            if let Some(Units::Pixels(p)) = result {
                Units::Pixels(self.logical_to_physical(*p))
            } else {
                result.copied().unwrap_or_default()
            }
        }
    };
}

impl DrawContext<'_> {
    pub fn with_current<T>(&mut self, entity: Entity, f: impl FnOnce(&mut DrawContext) -> T) -> T {
        let current = self.current;
        self.current = entity;
        let t = f(self);
        self.current = current;
        t
    }

    /// Returns the bounds of the current view.
    pub fn bounds(&self) -> BoundingBox {
        self.cache.get_bounds(self.current)
    }

    /// Marks the current view as needing to be redrawn.
    pub fn needs_redraw(&mut self) {
        let parent_window = self.tree.get_parent_window(self.current).unwrap_or(Entity::root());
        if let Some(window_state) = self.windows.get_mut(&parent_window) {
            window_state.redraw_list.insert(self.current);
        }
    }

    /// Returns the z-index of the current view.
    pub fn z_index(&self) -> i32 {
        self.style.z_index.get(self.current).copied().unwrap_or_default()
    }

    /// Returns the scale factor.
    pub fn scale_factor(&self) -> f32 {
        self.style.dpi_factor as f32
    }

    /// Returns a reference to the keyboard modifiers state.
    pub fn modifiers(&self) -> &Modifiers {
        self.modifiers
    }

    /// Returns a reference to the mouse state.
    pub fn mouse(&self) -> &MouseState<Entity> {
        self.mouse
    }

    /// Returns the clip path of the current view.
    pub fn clip_path(&self) -> Option<skia_safe::Path> {
        // A cached entry (including None) is authoritative for this entity.
        if let Some(clip_path) = self.cache.clip_path.get(self.current) {
            return clip_path.clone();
        }

        if self.style.ignore_clipping.get(self.current).copied().unwrap_or(false) {
            return None;
        }

        // If there is no cached value yet, walk ancestors to find an inherited clip.
        let mut current = self.current;
        while let Some(parent) = self.tree.get_parent(current) {
            // A cached parent entry (including None) is authoritative.
            if let Some(clip_path) = self.cache.clip_path.get(parent) {
                return clip_path.clone();
            }

            if self.style.ignore_clipping.get(parent).copied().unwrap_or(false) {
                return None;
            }
            current = parent;
        }

        None
    }

    /// Returns the 2D transform of the current view in window coordinates.
    pub fn transform(&self) -> Matrix {
        self.cache.absolute_transform(self.tree, self.current)
    }

    /// Returns the visibility of the current view.
    pub fn visibility(&self) -> Option<Visibility> {
        self.style.visibility.get(self.current).copied()
    }

    /// Returns the display of the current view.
    pub fn display(&self) -> Display {
        self.style.display.get(self.current).copied().unwrap_or(Display::Flex)
    }

    /// Returns the opacity of the current view.
    pub fn opacity(&self) -> f32 {
        self.style
            .opacity
            .get_resolved(self.current, &self.style.custom_opacity_props)
            .unwrap_or(Opacity(1.0))
            .0
    }

    /// Returns the lookup pattern to pick the default font.
    pub fn default_font(&self) -> &[FamilyOwned] {
        &self.style.default_font
    }

    /// Returns the font-size of the current view in physical pixels.
    pub fn font_size(&self) -> f32 {
        let fs = self
            .style
            .font_size
            .get_resolved(self.current, &self.style.custom_font_size_props)
            .and_then(|f| f.0.to_px())
            .unwrap_or(16.0);
        self.logical_to_physical(fs)
    }

    /// Returns the font-weight of the current view.
    pub fn font_weight(&self) -> FontWeight {
        self.style.resolved_font_weight(self.tree, self.current).unwrap_or_default()
    }

    /// Returns the font-width of the current view.
    pub fn font_width(&self) -> FontWidth {
        self.style.font_width.get(self.current).copied().unwrap_or_default()
    }

    /// Returns the font-slant of the current view.
    pub fn font_slant(&self) -> FontSlant {
        self.style.font_slant.get(self.current).copied().unwrap_or_default()
    }

    /// Returns the font variation settings of the current view.
    pub fn font_variation_settings(&self) -> &[FontVariation] {
        self.style.font_variation_settings.get(self.current).map(Vec::as_slice).unwrap_or_default()
    }

    /// Function to convert logical points to physical pixels.
    pub fn logical_to_physical(&self, logical: f32) -> f32 {
        self.style.logical_to_physical(logical)
    }

    /// Function to convert physical pixels to logical points.
    pub fn physical_to_logical(&self, physical: f32) -> f32 {
        self.style.physical_to_logical(physical)
    }

    /// Returns the top border width of the current view in physical pixels.
    pub fn border_top_width(&self) -> f32 {
        let bounds = self.bounds();
        self.style
            .border_top_width
            .get_resolved(self.current, &self.style.custom_length_props)
            .map(|l| l.to_pixels(bounds.w.min(bounds.h), self.scale_factor()).round())
            .unwrap_or(0.0)
    }

    /// Returns the right border width of the current view in physical pixels.
    pub fn border_right_width(&self) -> f32 {
        let bounds = self.bounds();
        self.style
            .border_right_width
            .get_resolved(self.current, &self.style.custom_length_props)
            .map(|l| l.to_pixels(bounds.w.min(bounds.h), self.scale_factor()).round())
            .unwrap_or(0.0)
    }

    /// Returns the bottom border width of the current view in physical pixels.
    pub fn border_bottom_width(&self) -> f32 {
        let bounds = self.bounds();
        self.style
            .border_bottom_width
            .get_resolved(self.current, &self.style.custom_length_props)
            .map(|l| l.to_pixels(bounds.w.min(bounds.h), self.scale_factor()).round())
            .unwrap_or(0.0)
    }

    /// Returns the left border width of the current view in physical pixels.
    pub fn border_left_width(&self) -> f32 {
        let bounds = self.bounds();
        self.style
            .border_left_width
            .get_resolved(self.current, &self.style.custom_length_props)
            .map(|l| l.to_pixels(bounds.w.min(bounds.h), self.scale_factor()).round())
            .unwrap_or(0.0)
    }

    /// Returns the top border color of the current view.
    pub fn border_top_color(&self) -> Color {
        self.style
            .border_top_color
            .get_resolved(self.current, &self.style.custom_color_props)
            .map(|c| Color::rgba(c.r(), c.g(), c.b(), c.a()))
            .unwrap_or(Color::rgba(0, 0, 0, 0))
    }

    /// Returns the right border color of the current view.
    pub fn border_right_color(&self) -> Color {
        self.style
            .border_right_color
            .get_resolved(self.current, &self.style.custom_color_props)
            .map(|c| Color::rgba(c.r(), c.g(), c.b(), c.a()))
            .unwrap_or(Color::rgba(0, 0, 0, 0))
    }

    /// Returns the bottom border color of the current view.
    pub fn border_bottom_color(&self) -> Color {
        self.style
            .border_bottom_color
            .get_resolved(self.current, &self.style.custom_color_props)
            .map(|c| Color::rgba(c.r(), c.g(), c.b(), c.a()))
            .unwrap_or(Color::rgba(0, 0, 0, 0))
    }

    /// Returns the left border color of the current view.
    pub fn border_left_color(&self) -> Color {
        self.style
            .border_left_color
            .get_resolved(self.current, &self.style.custom_color_props)
            .map(|c| Color::rgba(c.r(), c.g(), c.b(), c.a()))
            .unwrap_or(Color::rgba(0, 0, 0, 0))
    }

    /// Returns the top border style of the current view.
    pub fn border_top_style(&self) -> BorderStyleKeyword {
        self.style.border_top_style.get(self.current).copied().unwrap_or_default()
    }

    /// Returns the right border style of the current view.
    pub fn border_right_style(&self) -> BorderStyleKeyword {
        self.style.border_right_style.get(self.current).copied().unwrap_or_default()
    }

    /// Returns the bottom border style of the current view.
    pub fn border_bottom_style(&self) -> BorderStyleKeyword {
        self.style.border_bottom_style.get(self.current).copied().unwrap_or_default()
    }

    /// Returns the left border style of the current view.
    pub fn border_left_style(&self) -> BorderStyleKeyword {
        self.style.border_left_style.get(self.current).copied().unwrap_or_default()
    }

    /// Returns the outline color of the current view.
    pub fn outline_color(&self) -> Color {
        if let Some(col) =
            self.style.outline_color.get_resolved(self.current, &self.style.custom_color_props)
        {
            Color::rgba(col.r(), col.g(), col.b(), col.a())
        } else {
            Color::rgba(0, 0, 0, 0)
        }
    }

    /// Returns the outline width of the current view in physical pixels.
    pub fn outline_width(&self) -> f32 {
        if let Some(length) =
            self.style.outline_width.get_resolved(self.current, &self.style.custom_length_props)
        {
            let bounds = self.bounds();
            return length.to_pixels(bounds.w.min(bounds.h), self.scale_factor()).round();
        }
        0.0
    }

    /// Returns the outline offset of the current view in physical pixels.
    pub fn outline_offset(&self) -> f32 {
        if let Some(length) =
            self.style.outline_offset.get_resolved(self.current, &self.style.custom_length_props)
        {
            let bounds = self.bounds();
            return length.to_pixels(bounds.w.min(bounds.h), self.scale_factor()).round();
        }
        0.0
    }

    /// Returns the corner radius for the top-left corner of the current view.
    pub fn corner_top_left_radius(&self) -> f32 {
        let bounds = self.bounds();
        let scale = self.scale_factor();
        self.style
            .corner_top_left_radius
            .get_resolved(self.current, &self.style.custom_length_props)
            .map(|l| l.to_pixels(bounds.w.min(bounds.h), scale).round())
            .unwrap_or(0.0)
    }

    /// Returns the corner radius for the top-right corner of the current view.
    pub fn corner_top_right_radius(&self) -> f32 {
        let bounds = self.bounds();
        let scale = self.scale_factor();
        self.style
            .corner_top_right_radius
            .get_resolved(self.current, &self.style.custom_length_props)
            .map(|l| l.to_pixels(bounds.w.min(bounds.h), scale).round())
            .unwrap_or(0.0)
    }

    /// Returns the corner radius for the bottom-left corner of the current view.
    pub fn corner_bottom_left_radius(&self) -> f32 {
        let bounds = self.bounds();
        let scale = self.scale_factor();
        self.style
            .corner_bottom_left_radius
            .get_resolved(self.current, &self.style.custom_length_props)
            .map(|l| l.to_pixels(bounds.w.min(bounds.h), scale).round())
            .unwrap_or(0.0)
    }

    /// Returns the corner radius for the bottom-right corner of the current view.
    pub fn corner_bottom_right_radius(&self) -> f32 {
        let bounds = self.bounds();
        let scale = self.scale_factor();
        self.style
            .corner_bottom_right_radius
            .get_resolved(self.current, &self.style.custom_length_props)
            .map(|l| l.to_pixels(bounds.w.min(bounds.h), scale).round())
            .unwrap_or(0.0)
    }

    get_units_property!(
        /// Returns the padding-left space of the current view.
        padding_left
    );

    get_units_property!(
        /// Returns the padding-right space of the current view.
        padding_right
    );

    get_units_property!(
        /// Returns the padding-top space of the current view.
        padding_top
    );

    get_units_property!(
        /// Returns the padding-bottom space of the current view.
        padding_bottom
    );

    /// Returns the alignment of the current view.
    pub fn alignment(&self) -> Alignment {
        self.style.alignment.get(self.current).copied().unwrap_or_default()
    }

    /// Returns the background color of the current view, with `currentcolor` resolved to the
    /// font color.
    pub fn background_color(&self) -> Color {
        match self.style.background_color.get_resolved(self.current, &self.style.custom_color_props)
        {
            Some(Color::CurrentColor) => self.font_color(),
            Some(col) => Color::rgba(col.r(), col.g(), col.b(), col.a()),
            None => Color::rgba(0, 0, 0, 0),
        }
    }

    /// Returns the border color of the current view.
    /// This returns the top border color; use side-specific getters for per-side access.
    pub fn border_color(&self) -> Color {
        self.border_top_color()
    }

    /// Returns the border style of the current view.
    /// This returns the top border style; use side-specific getters for per-side access.
    pub fn border_style(&self) -> BorderStyleKeyword {
        self.border_top_style()
    }

    /// Returns the border width of the current view in physical pixels.
    /// This returns the top border width; use side-specific getters for per-side access.
    pub fn border_width(&self) -> f32 {
        self.border_top_width()
    }

    /// Returns the text selection color for the current view.
    pub fn selection_color(&self) -> Color {
        if let Some(col) =
            self.style.selection_color.get_resolved(self.current, &self.style.custom_color_props)
        {
            Color::rgba(col.r(), col.g(), col.b(), col.a())
        } else {
            Color::rgba(0, 0, 0, 0)
        }
    }

    /// Returns the text caret color for the current view.
    pub fn caret_color(&self) -> Color {
        if let Some(col) =
            self.style.caret_color.get_resolved(self.current, &self.style.custom_color_props)
        {
            Color::rgba(col.r(), col.g(), col.b(), col.a())
        } else {
            Color::rgba(0, 0, 0, 0)
        }
    }

    /// Returns the font color for the current view.
    pub fn font_color(&self) -> Color {
        if let Some(col) =
            self.style.font_color.get_resolved(self.current, &self.style.custom_color_props)
        {
            Color::rgba(col.r(), col.g(), col.b(), col.a())
        } else {
            Color::rgba(0, 0, 0, 0)
        }
    }

    /// Returns whether the current view should have its text wrapped.
    pub fn text_wrap(&self) -> bool {
        self.style.text_wrap.get(self.current).copied().unwrap_or(true)
    }

    /// Returns the text alignment of the current view.
    pub fn text_align(&self) -> TextAlign {
        self.style.text_align.get(self.current).copied().unwrap_or_default()
    }

    /// Returns the text overflow preference of the current view.
    pub fn text_overflow(&self) -> TextOverflow {
        self.style.text_overflow.get(self.current).copied().unwrap_or_default()
    }

    /// Returns the line clamp Of the current view.
    pub fn line_clamp(&self) -> Option<usize> {
        self.style.line_clamp.get(self.current).copied().map(|lc| lc.0 as usize)
    }

    /// Returns the resolved shadows of the current view.
    pub fn shadows(&self) -> Option<Vec<Shadow>> {
        self.style.shadow.get_resolved(self.current, &self.style.custom_shadow_props)
    }

    /// Returns a reference to any filter applied to the current view.
    pub fn filter(&self) -> Option<&Filter> {
        self.style.filter.get(self.current)
    }

    /// Return to reference to any filter applied to the current view.
    pub fn backdrop_filter(&self) -> Option<&Filter> {
        self.style.backdrop_filter.get(self.current)
    }

    /// Returns a reference to any images of the current view.
    ///
    /// In a multi-layer list, `ImageOrGradient::Gradient(Gradient::None)` represents an
    /// empty `none` layer.
    pub fn background_images(&self) -> Option<&Vec<ImageOrGradient>> {
        self.style.background_image.get(self.current)
    }

    ///  Returns a list of background sizes for the current view.
    pub fn background_size(&self) -> Vec<BackgroundSize> {
        self.style.background_size.get(self.current).cloned().unwrap_or_default()
    }

    /// Returns a list of background positions for the current view.
    pub fn background_position(&self) -> Vec<Position> {
        self.style.background_position.get(self.current).cloned().unwrap_or_default()
    }

    /// Returns a list of background repeat modes for the current view.
    pub fn background_repeat(&self) -> Vec<BackgroundRepeat> {
        self.style.background_repeat.get(self.current).cloned().unwrap_or_default()
    }

    pub fn path(&mut self) -> Path {
        if self.cache.path.get(self.current).is_none() {
            self.cache.path.insert(self.current, self.build_path(self.bounds(), (0.0, 0.0)));
        }
        let bounds = self.bounds();
        self.cache.path.get(self.current).unwrap().make_offset(bounds.top_left())
    }

    /// Get the vector path of the current view.
    pub fn build_path(&self, bounds: BoundingBox, outset: (f32, f32)) -> Path {
        self.build_path_with_radii(
            bounds,
            outset,
            (
                self.corner_top_left_radius(),
                self.corner_top_right_radius(),
                self.corner_bottom_right_radius(),
                self.corner_bottom_left_radius(),
            ),
        )
    }

    fn build_rrect_with_radii(
        &self,
        bounds: BoundingBox,
        outset: (f32, f32),
        corner_radii: (f32, f32, f32, f32),
    ) -> RRect {
        let (top_left, top_right, bottom_right, bottom_left) = corner_radii;
        RRect::new_rect_radii(
            Rect::from_xywh(0.0, 0.0, bounds.w, bounds.h),
            &[
                Point::new(top_left, top_left),
                Point::new(top_right, top_right),
                Point::new(bottom_right, bottom_right),
                Point::new(bottom_left, bottom_left),
            ],
        )
        .with_outset(outset)
    }

    fn build_path_with_radii(
        &self,
        bounds: BoundingBox,
        outset: (f32, f32),
        corner_radii: (f32, f32, f32, f32),
    ) -> Path {
        let mut path = PathBuilder::new();
        path.add_rrect(self.build_rrect_with_radii(bounds, outset, corner_radii), None, None);
        path.detach()
    }

    fn rrect(&self, bounds: BoundingBox, outset: (f32, f32)) -> RRect {
        self.build_rrect_with_radii(
            bounds,
            outset,
            (
                self.corner_top_left_radius(),
                self.corner_top_right_radius(),
                self.corner_bottom_right_radius(),
                self.corner_bottom_left_radius(),
            ),
        )
        .with_offset(bounds.top_left())
    }

    fn corner_oval(center_x: f32, center_y: f32, radius: f32) -> Rect {
        Rect::from_xywh(center_x - radius, center_y - radius, radius * 2.0, radius * 2.0)
    }

    fn round_corner_side_path(
        side_ix: usize,
        bounds: BoundingBox,
        outer_radii: (f32, f32, f32, f32),
        inner_radii: (f32, f32, f32, f32),
        widths: (f32, f32, f32, f32),
    ) -> Option<Path> {
        let bx = bounds.x;
        let by = bounds.y;
        let bw = bounds.w;
        let bh = bounds.h;

        let (r_tl, r_tr, r_br, r_bl) = outer_radii;
        let (ir_tl, ir_tr, ir_br, ir_bl) = inner_radii;
        let (top_width, right_width, bottom_width, left_width) = widths;

        let mut path = PathBuilder::new();
        let diag = SQRT_2.recip();

        let outer_tl_center = Point::new(bx + r_tl, by + r_tl);
        let outer_tr_center = Point::new(bx + bw - r_tr, by + r_tr);
        let outer_br_center = Point::new(bx + bw - r_br, by + bh - r_br);
        let outer_bl_center = Point::new(bx + r_bl, by + bh - r_bl);

        let inner_tl_center = Point::new(bx + left_width + ir_tl, by + top_width + ir_tl);
        let inner_tr_center = Point::new(bx + bw - right_width - ir_tr, by + top_width + ir_tr);
        let inner_br_center =
            Point::new(bx + bw - right_width - ir_br, by + bh - bottom_width - ir_br);
        let inner_bl_center = Point::new(bx + left_width + ir_bl, by + bh - bottom_width - ir_bl);

        match side_ix {
            0 => {
                let outer_start = if r_tl > 0.0 {
                    Point::new(outer_tl_center.x - r_tl * diag, outer_tl_center.y - r_tl * diag)
                } else {
                    Point::new(bx, by)
                };
                path.move_to(outer_start);
                if r_tl > 0.0 {
                    path.arc_to(
                        Self::corner_oval(outer_tl_center.x, outer_tl_center.y, r_tl),
                        225.0,
                        45.0,
                        false,
                    );
                }
                path.line_to((bx + bw - r_tr, by));
                if r_tr > 0.0 {
                    path.arc_to(
                        Self::corner_oval(outer_tr_center.x, outer_tr_center.y, r_tr),
                        270.0,
                        45.0,
                        false,
                    );
                }

                let inner_split = if ir_tr > 0.0 {
                    Point::new(inner_tr_center.x + ir_tr * diag, inner_tr_center.y - ir_tr * diag)
                } else {
                    Point::new(bx + bw - right_width, by + top_width)
                };
                path.line_to(inner_split);
                if ir_tr > 0.0 {
                    path.arc_to(
                        Self::corner_oval(inner_tr_center.x, inner_tr_center.y, ir_tr),
                        315.0,
                        -45.0,
                        false,
                    );
                }
                path.line_to((bx + left_width + ir_tl, by + top_width));
                if ir_tl > 0.0 {
                    path.arc_to(
                        Self::corner_oval(inner_tl_center.x, inner_tl_center.y, ir_tl),
                        270.0,
                        -45.0,
                        false,
                    );
                }
            }
            1 => {
                let outer_start = if r_tr > 0.0 {
                    Point::new(outer_tr_center.x + r_tr * diag, outer_tr_center.y - r_tr * diag)
                } else {
                    Point::new(bx + bw, by)
                };
                path.move_to(outer_start);
                if r_tr > 0.0 {
                    path.arc_to(
                        Self::corner_oval(outer_tr_center.x, outer_tr_center.y, r_tr),
                        315.0,
                        45.0,
                        false,
                    );
                }
                path.line_to((bx + bw, by + bh - r_br));
                if r_br > 0.0 {
                    path.arc_to(
                        Self::corner_oval(outer_br_center.x, outer_br_center.y, r_br),
                        0.0,
                        45.0,
                        false,
                    );
                }

                let inner_split = if ir_br > 0.0 {
                    Point::new(inner_br_center.x + ir_br * diag, inner_br_center.y + ir_br * diag)
                } else {
                    Point::new(bx + bw - right_width, by + bh - bottom_width)
                };
                path.line_to(inner_split);
                if ir_br > 0.0 {
                    path.arc_to(
                        Self::corner_oval(inner_br_center.x, inner_br_center.y, ir_br),
                        45.0,
                        -45.0,
                        false,
                    );
                }
                path.line_to((bx + bw - right_width, by + top_width + ir_tr));
                if ir_tr > 0.0 {
                    path.arc_to(
                        Self::corner_oval(inner_tr_center.x, inner_tr_center.y, ir_tr),
                        0.0,
                        -45.0,
                        false,
                    );
                }
            }
            2 => {
                let outer_start = if r_br > 0.0 {
                    Point::new(outer_br_center.x + r_br * diag, outer_br_center.y + r_br * diag)
                } else {
                    Point::new(bx + bw, by + bh)
                };
                path.move_to(outer_start);
                if r_br > 0.0 {
                    path.arc_to(
                        Self::corner_oval(outer_br_center.x, outer_br_center.y, r_br),
                        45.0,
                        45.0,
                        false,
                    );
                }
                path.line_to((bx + r_bl, by + bh));
                if r_bl > 0.0 {
                    path.arc_to(
                        Self::corner_oval(outer_bl_center.x, outer_bl_center.y, r_bl),
                        90.0,
                        45.0,
                        false,
                    );
                }

                let inner_split = if ir_bl > 0.0 {
                    Point::new(inner_bl_center.x - ir_bl * diag, inner_bl_center.y + ir_bl * diag)
                } else {
                    Point::new(bx + left_width, by + bh - bottom_width)
                };
                path.line_to(inner_split);
                if ir_bl > 0.0 {
                    path.arc_to(
                        Self::corner_oval(inner_bl_center.x, inner_bl_center.y, ir_bl),
                        135.0,
                        -45.0,
                        false,
                    );
                }
                path.line_to((bx + bw - right_width - ir_br, by + bh - bottom_width));
                if ir_br > 0.0 {
                    path.arc_to(
                        Self::corner_oval(inner_br_center.x, inner_br_center.y, ir_br),
                        90.0,
                        -45.0,
                        false,
                    );
                }
            }
            3 => {
                let outer_start = if r_bl > 0.0 {
                    Point::new(outer_bl_center.x - r_bl * diag, outer_bl_center.y + r_bl * diag)
                } else {
                    Point::new(bx, by + bh)
                };
                path.move_to(outer_start);
                if r_bl > 0.0 {
                    path.arc_to(
                        Self::corner_oval(outer_bl_center.x, outer_bl_center.y, r_bl),
                        135.0,
                        45.0,
                        false,
                    );
                }
                path.line_to((bx, by + r_tl));
                if r_tl > 0.0 {
                    path.arc_to(
                        Self::corner_oval(outer_tl_center.x, outer_tl_center.y, r_tl),
                        180.0,
                        45.0,
                        false,
                    );
                }

                let inner_split = if ir_tl > 0.0 {
                    Point::new(inner_tl_center.x - ir_tl * diag, inner_tl_center.y - ir_tl * diag)
                } else {
                    Point::new(bx + left_width, by + top_width)
                };
                path.line_to(inner_split);
                if ir_tl > 0.0 {
                    path.arc_to(
                        Self::corner_oval(inner_tl_center.x, inner_tl_center.y, ir_tl),
                        225.0,
                        -45.0,
                        false,
                    );
                }
                path.line_to((bx + left_width, by + bh - bottom_width - ir_bl));
                if ir_bl > 0.0 {
                    path.arc_to(
                        Self::corner_oval(inner_bl_center.x, inner_bl_center.y, ir_bl),
                        180.0,
                        -45.0,
                        false,
                    );
                }
            }
            _ => return None,
        }

        path.close();
        Some(path.detach())
    }

    fn round_corner_side_stroke_path(
        side_ix: usize,
        bounds: BoundingBox,
        outer_radii: (f32, f32, f32, f32),
    ) -> Option<Path> {
        let bx = bounds.x;
        let by = bounds.y;
        let bw = bounds.w;
        let bh = bounds.h;

        let (r_tl, r_tr, r_br, r_bl) = outer_radii;

        let mut path = PathBuilder::new();
        let diag = SQRT_2.recip();

        let outer_tl_center = Point::new(bx + r_tl, by + r_tl);
        let outer_tr_center = Point::new(bx + bw - r_tr, by + r_tr);
        let outer_br_center = Point::new(bx + bw - r_br, by + bh - r_br);
        let outer_bl_center = Point::new(bx + r_bl, by + bh - r_bl);

        match side_ix {
            0 => {
                let outer_start = if r_tl > 0.0 {
                    Point::new(outer_tl_center.x - r_tl * diag, outer_tl_center.y - r_tl * diag)
                } else {
                    Point::new(bx, by)
                };
                path.move_to(outer_start);
                if r_tl > 0.0 {
                    path.arc_to(
                        Self::corner_oval(outer_tl_center.x, outer_tl_center.y, r_tl),
                        225.0,
                        45.0,
                        false,
                    );
                }
                path.line_to((bx + bw - r_tr, by));
                if r_tr > 0.0 {
                    path.arc_to(
                        Self::corner_oval(outer_tr_center.x, outer_tr_center.y, r_tr),
                        270.0,
                        45.0,
                        false,
                    );
                }
            }
            1 => {
                let outer_start = if r_tr > 0.0 {
                    Point::new(outer_tr_center.x + r_tr * diag, outer_tr_center.y - r_tr * diag)
                } else {
                    Point::new(bx + bw, by)
                };
                path.move_to(outer_start);
                if r_tr > 0.0 {
                    path.arc_to(
                        Self::corner_oval(outer_tr_center.x, outer_tr_center.y, r_tr),
                        315.0,
                        45.0,
                        false,
                    );
                }
                path.line_to((bx + bw, by + bh - r_br));
                if r_br > 0.0 {
                    path.arc_to(
                        Self::corner_oval(outer_br_center.x, outer_br_center.y, r_br),
                        0.0,
                        45.0,
                        false,
                    );
                }
            }
            2 => {
                let outer_start = if r_br > 0.0 {
                    Point::new(outer_br_center.x + r_br * diag, outer_br_center.y + r_br * diag)
                } else {
                    Point::new(bx + bw, by + bh)
                };
                path.move_to(outer_start);
                if r_br > 0.0 {
                    path.arc_to(
                        Self::corner_oval(outer_br_center.x, outer_br_center.y, r_br),
                        45.0,
                        45.0,
                        false,
                    );
                }
                path.line_to((bx + r_bl, by + bh));
                if r_bl > 0.0 {
                    path.arc_to(
                        Self::corner_oval(outer_bl_center.x, outer_bl_center.y, r_bl),
                        90.0,
                        45.0,
                        false,
                    );
                }
            }
            3 => {
                let outer_start = if r_bl > 0.0 {
                    Point::new(outer_bl_center.x - r_bl * diag, outer_bl_center.y + r_bl * diag)
                } else {
                    Point::new(bx, by + bh)
                };
                path.move_to(outer_start);
                if r_bl > 0.0 {
                    path.arc_to(
                        Self::corner_oval(outer_bl_center.x, outer_bl_center.y, r_bl),
                        135.0,
                        45.0,
                        false,
                    );
                }
                path.line_to((bx, by + r_tl));
                if r_tl > 0.0 {
                    path.arc_to(
                        Self::corner_oval(outer_tl_center.x, outer_tl_center.y, r_tl),
                        180.0,
                        45.0,
                        false,
                    );
                }
            }
            _ => return None,
        }

        Some(path.detach())
    }

    /// Draw background color or background image (including gradients) for the current view.
    pub fn draw_background(&mut self, canvas: &Canvas) {
        let background_color = self.background_color();
        if background_color.a() > 0 {
            let mut paint = Paint::default();
            paint.set_color(skia_safe::Color::from_argb(
                background_color.a(),
                background_color.r(),
                background_color.g(),
                background_color.b(),
            ));
            paint.set_anti_alias(true);
            canvas.draw_rrect(self.rrect(self.bounds(), (0.0, 0.0)), &paint);
        }

        self.draw_background_images(canvas);
    }

    /// Draw the border of the current view.
    ///
    /// Supports individual side widths, colors, and styles. Borders are rendered from a
    /// ring path (outer minus inner), then split into per-side ownership paths using path
    /// intersections. Dashed/dotted use side-local center-line strokes clipped by the
    /// corresponding side ownership path.
    pub fn draw_border(&mut self, canvas: &Canvas) {
        let top_width = self.border_top_width();
        let right_width = self.border_right_width();
        let bottom_width = self.border_bottom_width();
        let left_width = self.border_left_width();

        let top_color = self.border_top_color();
        let right_color = self.border_right_color();
        let bottom_color = self.border_bottom_color();
        let left_color = self.border_left_color();

        let top_style = self.border_top_style();
        let right_style = self.border_right_style();
        let bottom_style = self.border_bottom_style();
        let left_style = self.border_left_style();

        let top_vis = top_width > 0.0 && top_color.a() > 0 && top_style != BorderStyleKeyword::None;
        let right_vis =
            right_width > 0.0 && right_color.a() > 0 && right_style != BorderStyleKeyword::None;
        let bottom_vis =
            bottom_width > 0.0 && bottom_color.a() > 0 && bottom_style != BorderStyleKeyword::None;
        let left_vis =
            left_width > 0.0 && left_color.a() > 0 && left_style != BorderStyleKeyword::None;

        if !top_vis && !right_vis && !bottom_vis && !left_vis {
            return;
        }

        let bounds = self.bounds();
        let bx = bounds.x;
        let by = bounds.y;
        let bw = bounds.w;
        let bh = bounds.h;

        // Outer corner radii (from style).
        let r_tl = self.corner_top_left_radius();
        let r_tr = self.corner_top_right_radius();
        let r_br = self.corner_bottom_right_radius();
        let r_bl = self.corner_bottom_left_radius();

        // Inner corner radii: outer radius minus the thicker adjacent border, clamped to 0.
        let ir_tl = (r_tl - top_width.max(left_width)).max(0.0);
        let ir_tr = (r_tr - top_width.max(right_width)).max(0.0);
        let ir_br = (r_br - bottom_width.max(right_width)).max(0.0);
        let ir_bl = (r_bl - bottom_width.max(left_width)).max(0.0);

        // Inner rect dimensions.
        let inner_w = (bw - left_width - right_width).max(0.0);
        let inner_h = (bh - top_width - bottom_width).max(0.0);
        let inner_is_empty = inner_w <= 0.0 || inner_h <= 0.0;

        let uniform_borders = top_width == right_width
            && right_width == bottom_width
            && bottom_width == left_width
            && top_color == right_color
            && right_color == bottom_color
            && bottom_color == left_color
            && top_style == right_style
            && right_style == bottom_style
            && bottom_style == left_style;
        let corner_radii = (r_tl, r_tr, r_br, r_bl);
        let outer_rrect = self
            .build_rrect_with_radii(bounds, (0.0, 0.0), corner_radii)
            .with_offset(bounds.top_left());
        let inner_rrect = (!inner_is_empty).then(|| {
            self.build_rrect_with_radii(
                BoundingBox::from_min_max(0.0, 0.0, inner_w, inner_h),
                (0.0, 0.0),
                (ir_tl, ir_tr, ir_br, ir_bl),
            )
            .with_offset((bx + left_width, by + top_width))
        });

        if uniform_borders {
            let mut paint = Paint::default();
            paint.set_color(top_color);
            paint.set_anti_alias(true);

            match top_style {
                BorderStyleKeyword::Dashed | BorderStyleKeyword::Dotted => {
                    paint.set_style(PaintStyle::Stroke);
                    paint.set_stroke_width(top_width);
                    if top_style == BorderStyleKeyword::Dashed {
                        paint.set_path_effect(PathEffect::dash(&[top_width * 2.0, top_width], 0.0));
                    } else {
                        paint.set_path_effect(PathEffect::dash(&[0.0, top_width * 2.0], 0.0));
                        paint.set_stroke_cap(skia_safe::PaintCap::Round);
                    }
                    canvas.draw_rrect(
                        outer_rrect.with_inset((top_width * 0.5, top_width * 0.5)),
                        &paint,
                    );
                }
                _ => {
                    if let Some(inner_rrect) = inner_rrect {
                        canvas.draw_drrect(outer_rrect, inner_rrect, &paint);
                    } else {
                        canvas.draw_rrect(outer_rrect, &paint);
                    }
                }
            }
            return;
        }

        // Outer path in world coordinates.
        let outer_path = self
            .build_path_with_radii(bounds, (0.0, 0.0), corner_radii)
            .make_offset(bounds.top_left());

        // Inner path in world coordinates uses the same corner shape/smoothing pipeline as outer.
        let inner_path = if inner_is_empty {
            None
        } else {
            let inner_bounds = BoundingBox::from_min_max(0.0, 0.0, inner_w, inner_h);
            Some(
                self.build_path_with_radii(inner_bounds, (0.0, 0.0), (ir_tl, ir_tr, ir_br, ir_bl))
                    .make_offset((bx + left_width, by + top_width)),
            )
        };

        let ring_path = (if let Some(inner) = inner_path.as_ref() {
            outer_path
                .op(inner, skia_safe::PathOp::Difference)
                .unwrap_or_else(|| outer_path.clone())
        } else {
            outer_path.clone()
        })
        .with_is_volatile(true);

        // Side ownership masks split corner ownership at the outer->inner corner join line.
        let mask_top: [Point; 4] = [
            Point::new(bx, by),
            Point::new(bx + bw, by),
            Point::new(bx + bw - right_width, by + top_width),
            Point::new(bx + left_width, by + top_width),
        ];
        let mask_right: [Point; 4] = [
            Point::new(bx + bw - right_width, by + top_width),
            Point::new(bx + bw, by),
            Point::new(bx + bw, by + bh),
            Point::new(bx + bw - right_width, by + bh - bottom_width),
        ];
        let mask_bottom: [Point; 4] = [
            Point::new(bx + left_width, by + bh - bottom_width),
            Point::new(bx + bw - right_width, by + bh - bottom_width),
            Point::new(bx + bw, by + bh),
            Point::new(bx, by + bh),
        ];
        let mask_left: [Point; 4] = [
            Point::new(bx, by),
            Point::new(bx + left_width, by + top_width),
            Point::new(bx + left_width, by + bh - bottom_width),
            Point::new(bx, by + bh),
        ];

        let sides: [(usize, bool, Color, BorderStyleKeyword, f32, [Point; 4]); 4] = [
            (0, top_vis, top_color, top_style, top_width, mask_top),
            (1, right_vis, right_color, right_style, right_width, mask_right),
            (2, bottom_vis, bottom_color, bottom_style, bottom_width, mask_bottom),
            (3, left_vis, left_color, left_style, left_width, mask_left),
        ];

        for (side_ix, vis, color, style, side_width, mask_pts) in sides {
            if !vis {
                continue;
            }

            let mut side_mask = PathBuilder::new();
            side_mask.move_to(mask_pts[0]);
            side_mask.line_to(mask_pts[1]);
            side_mask.line_to(mask_pts[2]);
            side_mask.line_to(mask_pts[3]);
            side_mask.close();
            let side_mask = side_mask.detach();
            let Some(side_region) = ring_path.op(&side_mask, skia_safe::PathOp::Intersect) else {
                continue;
            };
            let side_region = side_region.with_is_volatile(true);

            match style {
                BorderStyleKeyword::Dashed | BorderStyleKeyword::Dotted => {
                    canvas.save();
                    canvas.clip_path(&side_region, ClipOp::Intersect, true);

                    let stroke_path = (if !inner_is_empty {
                        Self::round_corner_side_stroke_path(
                            side_ix,
                            bounds,
                            (r_tl, r_tr, r_br, r_bl),
                        )
                        .unwrap_or_else(|| {
                            let mut side_path = PathBuilder::new();
                            let (sx, sy, ex, ey) = match side_ix {
                                0 => (
                                    bx + left_width * 0.5,
                                    by + top_width * 0.5,
                                    bx + bw - right_width * 0.5,
                                    by + top_width * 0.5,
                                ),
                                1 => (
                                    bx + bw - right_width * 0.5,
                                    by + top_width * 0.5,
                                    bx + bw - right_width * 0.5,
                                    by + bh - bottom_width * 0.5,
                                ),
                                2 => (
                                    bx + left_width * 0.5,
                                    by + bh - bottom_width * 0.5,
                                    bx + bw - right_width * 0.5,
                                    by + bh - bottom_width * 0.5,
                                ),
                                _ => (
                                    bx + left_width * 0.5,
                                    by + top_width * 0.5,
                                    bx + left_width * 0.5,
                                    by + bh - bottom_width * 0.5,
                                ),
                            };
                            side_path.move_to((sx, sy));
                            side_path.line_to((ex, ey));
                            side_path.detach()
                        })
                    } else {
                        let mut side_path = PathBuilder::new();
                        let (sx, sy, ex, ey) = match side_ix {
                            0 => (
                                bx + left_width * 0.5,
                                by + top_width * 0.5,
                                bx + bw - right_width * 0.5,
                                by + top_width * 0.5,
                            ),
                            1 => (
                                bx + bw - right_width * 0.5,
                                by + top_width * 0.5,
                                bx + bw - right_width * 0.5,
                                by + bh - bottom_width * 0.5,
                            ),
                            2 => (
                                bx + left_width * 0.5,
                                by + bh - bottom_width * 0.5,
                                bx + bw - right_width * 0.5,
                                by + bh - bottom_width * 0.5,
                            ),
                            _ => (
                                bx + left_width * 0.5,
                                by + top_width * 0.5,
                                bx + left_width * 0.5,
                                by + bh - bottom_width * 0.5,
                            ),
                        };
                        side_path.move_to((sx, sy));
                        side_path.line_to((ex, ey));
                        side_path.detach()
                    })
                    .with_is_volatile(true);
                    let mut paint = Paint::default();
                    paint.set_style(PaintStyle::Stroke);
                    paint.set_color(color);
                    paint.set_stroke_width(side_width);
                    if style == BorderStyleKeyword::Dashed {
                        paint.set_path_effect(PathEffect::dash(
                            &[side_width * 2.0, side_width],
                            0.0,
                        ));
                    } else {
                        paint.set_path_effect(PathEffect::dash(&[0.0, side_width * 2.0], 0.0));
                        paint.set_stroke_cap(skia_safe::PaintCap::Round);
                    }
                    paint.set_anti_alias(true);
                    canvas.draw_path(&stroke_path, &paint);
                    canvas.restore();
                }
                _ => {
                    let exact_side_path = if !inner_is_empty {
                        Self::round_corner_side_path(
                            side_ix,
                            bounds,
                            (r_tl, r_tr, r_br, r_bl),
                            (ir_tl, ir_tr, ir_br, ir_bl),
                            (top_width, right_width, bottom_width, left_width),
                        )
                    } else {
                        None
                    };
                    // Solid and any other opaque style: fill this side's owned part of the ring.
                    let mut paint = Paint::default();
                    paint.set_color(color);
                    paint.set_anti_alias(true);
                    if let Some(path) = exact_side_path {
                        let Some(constrained_path) =
                            path.op(&ring_path, skia_safe::PathOp::Intersect)
                        else {
                            continue;
                        };
                        let constrained_path = constrained_path.with_is_volatile(true);
                        canvas.draw_path(&constrained_path, &paint);
                    } else {
                        canvas.draw_path(&side_region, &paint);
                    }
                }
            }
        }
    }

    /// Draw the outline of the current view.
    pub fn draw_outline(&mut self, canvas: &Canvas) {
        let outline_width = self.outline_width();
        let outline_color = self.outline_color();

        if outline_width > 0.0 && outline_color.a() != 0 {
            let outline_offset = self.outline_offset();

            let bounds = self.bounds();

            let half_outline_width = outline_width / 2.0;
            let outline_rrect = self.rrect(
                bounds,
                (half_outline_width + outline_offset, half_outline_width + outline_offset),
            );

            let mut outline_paint = Paint::default();
            outline_paint.set_color(outline_color);
            outline_paint.set_stroke_width(outline_width);
            outline_paint.set_style(PaintStyle::Stroke);
            outline_paint.set_anti_alias(true);
            canvas.draw_rrect(outline_rrect, &outline_paint);
        }
    }

    /// Draw shadows for the current view.
    pub fn draw_shadows(&mut self, canvas: &Canvas) {
        if let Some(shadows) = self.shadows() {
            if shadows.is_empty() {
                return;
            }

            let bounds = self.bounds();

            let rrect = self.rrect(bounds, (0.0, 0.0));
            let current_color = self.font_color();

            for shadow in shadows.iter().rev() {
                // As in CSS, a shadow without a color uses `currentcolor`.
                let shadow_color = match shadow.color {
                    Some(Color::CurrentColor) | None => current_color,
                    Some(color) => color,
                };

                let shadow_x_offset = shadow.x_offset.to_px().unwrap_or(0.0) * self.scale_factor();
                let shadow_y_offset = shadow.y_offset.to_px().unwrap_or(0.0) * self.scale_factor();
                let spread_radius =
                    shadow.spread_radius.as_ref().and_then(|l| l.to_px()).unwrap_or(0.0)
                        * self.scale_factor();

                let blur_radius =
                    shadow.blur_radius.as_ref().and_then(|br| br.to_px()).unwrap_or(0.0);

                if shadow_color.a() == 0
                    || (shadow_x_offset == 0.0
                        && shadow_y_offset == 0.0
                        && spread_radius == 0.0
                        && blur_radius == 0.0)
                {
                    continue;
                }

                let mut shadow_paint = Paint::default();

                let outset = if shadow.inset { -spread_radius } else { spread_radius };

                shadow_paint.set_style(PaintStyle::Fill);

                shadow_paint.set_color(shadow_color);

                if blur_radius > 0.0 {
                    // The canvas matrix holds the view's transform and not the scale factor, so the
                    // sigma is scaled here, as `filter: blur()` scales its own, and the mask filter
                    // applies the view's transform to it.
                    shadow_paint.set_mask_filter(MaskFilter::blur(
                        BlurStyle::Normal,
                        blur_radius * self.scale_factor() / 2.0,
                        true,
                    ));
                }

                canvas.save();
                if shadow.inset {
                    let path = self.build_path(bounds, (0.0, 0.0)).make_offset(bounds.top_left());
                    let shadow_path = self
                        .build_path(bounds, (outset, outset))
                        .make_offset(bounds.top_left())
                        .make_offset((shadow_x_offset, shadow_y_offset));
                    let shadow_path = path
                        .op(&shadow_path, skia_safe::PathOp::Difference)
                        .unwrap()
                        .with_is_volatile(true);
                    canvas.clip_rrect(rrect, ClipOp::Intersect, true);
                    canvas.draw_path(&shadow_path, &shadow_paint);
                } else {
                    let shadow_rrect = self
                        .rrect(bounds, (outset, outset))
                        .with_offset((shadow_x_offset, shadow_y_offset));
                    canvas.clip_rrect(rrect, ClipOp::Difference, true);
                    canvas.draw_rrect(shadow_rrect, &shadow_paint);
                }
                canvas.restore();
            }
        }
    }

    /// Draw background images (including gradients) for the current view.
    fn draw_background_images(&mut self, canvas: &Canvas) {
        fn layer_value<T>(values: &[T], index: usize) -> Option<&T> {
            if values.is_empty() { None } else { values.get(index % values.len()) }
        }

        fn unresolved_calculation(value: &LengthOrPercentage) -> bool {
            matches!(value, LengthOrPercentage::Length(Length::Calc(_)))
        }

        fn unresolved_dimension(value: &LengthPercentageOrAuto) -> bool {
            matches!(value, LengthPercentageOrAuto::LengthPercentage(length) if unresolved_calculation(length))
        }

        fn image_size(
            size: Option<&BackgroundSize>,
            bounds: BoundingBox,
            scale: f32,
            intrinsic_width: Option<f32>,
            intrinsic_height: Option<f32>,
            ratio: Option<f32>,
        ) -> (f32, f32) {
            let fit = |cover: bool| match ratio {
                Some(ratio) if (ratio > bounds.w / bounds.h) != cover => {
                    (bounds.w, bounds.w / ratio)
                }
                Some(ratio) => (bounds.h * ratio, bounds.h),
                None => (bounds.w, bounds.h),
            };
            match size {
                Some(BackgroundSize::Contain) => fit(false),
                Some(BackgroundSize::Cover) => fit(true),
                explicit => {
                    let dimension = |value: &LengthPercentageOrAuto, available| match value {
                        LengthPercentageOrAuto::LengthPercentage(length) => {
                            Some(length.to_pixels(available, scale))
                        }
                        LengthPercentageOrAuto::Auto => None,
                    };
                    let (width, height) = match explicit {
                        Some(BackgroundSize::Explicit { width, height }) => {
                            (dimension(width, bounds.w), dimension(height, bounds.h))
                        }
                        _ => (None, None),
                    };
                    match (width, height) {
                        (Some(width), Some(height)) => (width, height),
                        (Some(width), None) => (
                            width,
                            ratio
                                .map(|ratio| width / ratio)
                                .or(intrinsic_height)
                                .unwrap_or(bounds.h),
                        ),
                        (None, Some(height)) => (
                            ratio
                                .map(|ratio| height * ratio)
                                .or(intrinsic_width)
                                .unwrap_or(bounds.w),
                            height,
                        ),
                        (None, None) => match (intrinsic_width, intrinsic_height, ratio) {
                            (Some(width), Some(height), _) => (width, height),
                            (Some(width), None, Some(ratio)) => (width, width / ratio),
                            (None, Some(height), Some(ratio)) => (height * ratio, height),
                            (Some(width), None, None) => (width, bounds.h),
                            (None, Some(height), None) => (bounds.w, height),
                            (None, None, Some(_)) => fit(false),
                            (None, None, None) => (bounds.w, bounds.h),
                        },
                    }
                }
            }
        }

        fn svg_intrinsic_dimension(length: skia_safe::svg::Length, scale: f32) -> Option<f32> {
            use skia_safe::svg::LengthUnit;
            let factor = match length.unit {
                LengthUnit::Number | LengthUnit::PX => 1.0,
                LengthUnit::IN => 96.0,
                LengthUnit::CM => 96.0 / 2.54,
                LengthUnit::MM => 96.0 / 25.4,
                LengthUnit::PT => 96.0 / 72.0,
                LengthUnit::PC => 16.0,
                _ => return None,
            };
            Some(length.value * factor * scale)
        }

        fn rounded_size(
            bounds: BoundingBox,
            size: Option<&BackgroundSize>,
            repeat: BackgroundRepeat,
            mut width: f32,
            mut height: f32,
            has_intrinsic_ratio: bool,
        ) -> (f32, f32) {
            use BackgroundRepeatMode::Round;
            let (x, y) = repeat.axes();
            let original_width = width;
            let original_height = height;
            let (auto_x, auto_y) = match size {
                Some(BackgroundSize::Explicit { width, height }) => (
                    matches!(width, LengthPercentageOrAuto::Auto),
                    matches!(height, LengthPercentageOrAuto::Auto),
                ),
                None => (true, true),
                _ => (false, false),
            };
            if x == Round {
                width = bounds.w / (bounds.w / width).round().max(1.0);
            }
            if y == Round {
                height = bounds.h / (bounds.h / height).round().max(1.0);
            }
            if has_intrinsic_ratio {
                if x == Round && y != Round && auto_y {
                    height *= width / original_width;
                } else if y == Round && x != Round && auto_x {
                    width *= height / original_height;
                }
            }
            (width, height)
        }

        fn draw_spaced_or_rounded_layer(
            canvas: &Canvas,
            rrect: RRect,
            view: BoundingBox,
            tile: BoundingBox,
            repeat: BackgroundRepeat,
            picture: &Picture,
        ) {
            fn axis(
                start: f32,
                available: f32,
                tile_start: f32,
                length: f32,
                mode: BackgroundRepeatMode,
            ) -> (f32, f32, bool) {
                match mode {
                    BackgroundRepeatMode::Space => {
                        let count = (available / length).floor();
                        if count >= 2.0 {
                            (start, (available - length) / (count - 1.0), true)
                        } else {
                            (tile_start, length, false)
                        }
                    }
                    BackgroundRepeatMode::NoRepeat => (tile_start, length, false),
                    BackgroundRepeatMode::Repeat | BackgroundRepeatMode::Round => {
                        (tile_start, length, true)
                    }
                }
            }
            let (x_mode, y_mode) = repeat.axes();
            let (x, step_x, repeat_x) = axis(view.x, view.w, tile.x, tile.w, x_mode);
            let (y, step_y, repeat_y) = axis(view.y, view.h, tile.y, tile.h, y_mode);
            let period = Rect::new(0.0, 0.0, step_x, step_y);
            let mut recorder = PictureRecorder::new();
            recorder.begin_recording(period, false).draw_picture(picture, None, None);
            let padded = recorder
                .finish_recording_as_picture(None)
                .expect("background tile recording must produce a picture");
            let mut paint = Paint::default();
            paint.set_anti_alias(true);
            paint.set_shader(padded.to_shader(
                (TileMode::Repeat, TileMode::Repeat),
                FilterMode::Nearest,
                &Matrix::translate((x, y)),
                &period,
            ));

            canvas.save();
            if !repeat_x || !repeat_y {
                canvas.clip_rect(
                    Rect::new(
                        if repeat_x { view.left() } else { x },
                        if repeat_y { view.top() } else { y },
                        if repeat_x { view.right() } else { x + tile.w },
                        if repeat_y { view.bottom() } else { y + tile.h },
                    ),
                    ClipOp::Intersect,
                    true,
                );
            }
            canvas.draw_rrect(rrect, &paint);
            canvas.restore();
        }

        fn repeat_axes(repeat: BackgroundRepeat) -> (bool, bool) {
            (
                matches!(repeat, BackgroundRepeat::Repeat | BackgroundRepeat::RepeatX),
                matches!(repeat, BackgroundRepeat::Repeat | BackgroundRepeat::RepeatY),
            )
        }

        fn needs_background_tiles(
            view: BoundingBox,
            tile: BoundingBox,
            repeat: BackgroundRepeat,
        ) -> bool {
            let (repeat_x, repeat_y) = repeat_axes(repeat);
            (repeat_x && (tile.left() > view.left() || tile.right() < view.right()))
                || (repeat_y && (tile.top() > view.top() || tile.bottom() < view.bottom()))
        }

        fn draw_background_layer(
            canvas: &Canvas,
            rrect: RRect,
            view: BoundingBox,
            tile: BoundingBox,
            repeat: BackgroundRepeat,
            mut paint: Paint,
            already_tiled: bool,
        ) {
            if matches!(repeat, BackgroundRepeat::Axes { .. }) {
                let local = Rect::new(0.0, 0.0, tile.w, tile.h);
                let mut recorder = PictureRecorder::new();
                let tile_canvas = recorder.begin_recording(local, false);
                tile_canvas.translate((-tile.x, -tile.y));
                tile_canvas.draw_rect(
                    Rect::new(tile.left(), tile.top(), tile.right(), tile.bottom()),
                    &paint,
                );
                let picture = recorder
                    .finish_recording_as_picture(None)
                    .expect("gradient tile recording must produce a picture");
                draw_spaced_or_rounded_layer(canvas, rrect, view, tile, repeat, &picture);
                return;
            }
            let (repeat_x, repeat_y) = repeat_axes(repeat);
            let clip_x = !repeat_x && (tile.left() > view.left() || tile.right() < view.right());
            let clip_y = !repeat_y && (tile.top() > view.top() || tile.bottom() < view.bottom());

            if needs_background_tiles(view, tile, repeat) && !already_tiled {
                // Tile the gradient as an image; clipping below restricts non-repeating axes.
                let tile_rect = Rect::new(tile.left(), tile.top(), tile.right(), tile.bottom());
                let mut recorder = PictureRecorder::new();
                recorder.begin_recording(tile_rect, false).draw_rect(tile_rect, &paint);
                let picture = recorder
                    .finish_recording_as_picture(None)
                    .expect("gradient tile recording must produce a picture");
                paint.set_shader(picture.to_shader(
                    (TileMode::Repeat, TileMode::Repeat),
                    FilterMode::Nearest,
                    None,
                    &tile_rect,
                ));
            }

            if clip_x || clip_y {
                canvas.save();
                canvas.clip_rect(
                    Rect::new(
                        if clip_x { tile.left() } else { view.left() - view.w },
                        if clip_y { tile.top() } else { view.top() - view.h },
                        if clip_x { tile.right() } else { view.right() + view.w },
                        if clip_y { tile.bottom() } else { view.bottom() + view.h },
                    ),
                    ClipOp::Intersect,
                    true,
                );
            }
            canvas.draw_rrect(rrect, &paint);
            if clip_x || clip_y {
                canvas.restore();
            }
        }

        let bounds = self.bounds();

        if self.background_images().is_some() {
            let rrect = self.rrect(bounds, (0.0, 0.0));
            if let Some(images) = self.background_images() {
                let image_sizes = self.background_size();
                let image_positions = self.background_position();
                let image_repeats = self.background_repeat();

                for (index, image) in images.iter().enumerate().rev() {
                    let unresolved_size = matches!(
                        layer_value(&image_sizes, index),
                        Some(BackgroundSize::Explicit { width, height })
                            if unresolved_dimension(width) || unresolved_dimension(height)
                    );
                    let unresolved_position =
                        layer_value(&image_positions, index).is_some_and(|position| {
                            unresolved_calculation(&position.x.to_length_or_percentage())
                                || unresolved_calculation(&position.y.to_length_or_percentage())
                        });
                    let unresolved_stop = match image {
                        ImageOrGradient::Gradient(Gradient::Linear(gradient)) => {
                            gradient.stops.as_slice()
                        }
                        ImageOrGradient::Gradient(Gradient::Radial(gradient)) => {
                            gradient.stops.as_slice()
                        }
                        _ => &[],
                    }
                    .iter()
                    .any(|stop| stop.position.as_ref().is_some_and(unresolved_calculation));
                    if unresolved_size || unresolved_position || unresolved_stop {
                        log::warn!(
                            "Cannot draw background layer {index}: unresolved length calculation"
                        );
                        continue;
                    }

                    let gradient_geometry = || {
                        let size = layer_value(&image_sizes, index);
                        let (width, height) = match size {
                            Some(BackgroundSize::Explicit { width, height }) => {
                                let dimension =
                                    |value: &LengthPercentageOrAuto, available| match value {
                                        LengthPercentageOrAuto::LengthPercentage(length) => {
                                            length.to_pixels(available, self.scale_factor())
                                        }
                                        LengthPercentageOrAuto::Auto => available,
                                    };
                                (dimension(width, bounds.w), dimension(height, bounds.h))
                            }
                            _ => (bounds.w, bounds.h),
                        };
                        if width <= 0.0
                            || height <= 0.0
                            || !width.is_finite()
                            || !height.is_finite()
                        {
                            return None;
                        }
                        let repeat = layer_value(&image_repeats, index)
                            .copied()
                            .unwrap_or(BackgroundRepeat::Repeat);
                        let (width, height) =
                            rounded_size(bounds, size, repeat, width, height, false);
                        if width <= 0.0
                            || height <= 0.0
                            || !width.is_finite()
                            || !height.is_finite()
                        {
                            return None;
                        }
                        let position =
                            layer_value(&image_positions, index).cloned().unwrap_or_default();
                        let x = bounds.x
                            + position
                                .x
                                .to_length_or_percentage()
                                .to_pixels(bounds.w - width, self.scale_factor());
                        let y = bounds.y
                            + position
                                .y
                                .to_length_or_percentage()
                                .to_pixels(bounds.h - height, self.scale_factor());
                        Some((BoundingBox { x, y, w: width, h: height }, repeat))
                    };
                    match image {
                        ImageOrGradient::Gradient(gradient) => match gradient {
                            Gradient::Linear(linear_gradient) => {
                                let view_bounds = bounds;
                                let Some((bounds, repeat)) = gradient_geometry() else {
                                    continue;
                                };
                                let (start, end, parent_length) = match linear_gradient.direction {
                                    LineDirection::Horizontal(horizontal_keyword) => {
                                        match horizontal_keyword {
                                            HorizontalPositionKeyword::Left => (
                                                bounds.center_right(),
                                                bounds.center_left(),
                                                bounds.width(),
                                            ),

                                            HorizontalPositionKeyword::Right => (
                                                bounds.center_left(),
                                                bounds.center_right(),
                                                bounds.width(),
                                            ),
                                        }
                                    }

                                    LineDirection::Vertical(vertical_keyword) => {
                                        match vertical_keyword {
                                            VerticalPositionKeyword::Top => (
                                                bounds.center_bottom(),
                                                bounds.center_top(),
                                                bounds.height(),
                                            ),

                                            VerticalPositionKeyword::Bottom => (
                                                bounds.center_top(),
                                                bounds.center_bottom(),
                                                bounds.height(),
                                            ),
                                        }
                                    }

                                    LineDirection::Corner { horizontal, vertical } => {
                                        match (horizontal, vertical) {
                                            (
                                                HorizontalPositionKeyword::Right,
                                                VerticalPositionKeyword::Bottom,
                                            ) => (
                                                bounds.top_left(),
                                                bounds.bottom_right(),
                                                bounds.diagonal(),
                                            ),

                                            (
                                                HorizontalPositionKeyword::Right,
                                                VerticalPositionKeyword::Top,
                                            ) => (
                                                bounds.bottom_left(),
                                                bounds.top_right(),
                                                bounds.diagonal(),
                                            ),

                                            _ => (bounds.top_left(), bounds.bottom_right(), 0.0),
                                        }
                                    }

                                    LineDirection::Angle(angle) => {
                                        let angle_rad = angle.to_radians();
                                        let start_x = bounds.x
                                            + ((angle_rad.sin() * bounds.w) - bounds.w) / -2.0;
                                        let end_x = bounds.x
                                            + ((angle_rad.sin() * bounds.w) + bounds.w) / 2.0;
                                        let start_y = bounds.y
                                            + ((angle_rad.cos() * bounds.h) + bounds.h) / 2.0;
                                        let end_y = bounds.y
                                            + ((angle_rad.cos() * bounds.h) - bounds.h) / -2.0;

                                        let x = (end_x - start_x).abs();
                                        let y = (end_y - start_y).abs();

                                        let dist = (x * x + y * y).sqrt();

                                        ((start_x, start_y), (end_x, end_y), dist)
                                    }
                                };

                                let num_stops = linear_gradient.stops.len();

                                let mut stops = linear_gradient
                                    .stops
                                    .iter()
                                    .enumerate()
                                    .map(|(index, stop)| {
                                        let pos = if let Some(pos) = &stop.position {
                                            pos.to_pixels(parent_length, self.scale_factor())
                                                / parent_length
                                        } else {
                                            index as f32 / (num_stops - 1) as f32
                                        };
                                        (pos, skia_safe::Color::from(stop.color))
                                    })
                                    .collect::<Vec<_>>();

                                // Insert a stop at the front if the first stop is not at 0.
                                if let Some(first) = stops.first()
                                    && first.0 != 0.0
                                {
                                    stops.insert(0, (0.0, first.1));
                                }

                                // Insert a stop at the end if the last stop is not at 1.0.
                                if let Some(last) = stops.last()
                                    && last.0 != 1.0
                                {
                                    stops.push((1.0, last.1));
                                }

                                let (offsets, colors): (Vec<f32>, Vec<skia_safe::Color>) =
                                    stops.into_iter().unzip();
                                let colors4f: Vec<skia_safe::Color4f> =
                                    colors.iter().copied().map(Into::into).collect();

                                let gradient_colors =
                                    skia_safe::gradient_shader::GradientColors::new(
                                        &colors4f,
                                        Some(&offsets[..]),
                                        TileMode::Clamp,
                                        None,
                                    );
                                let gradient = skia_safe::gradient_shader::Gradient::new(
                                    gradient_colors,
                                    skia_safe::gradient_shader::Interpolation::default(),
                                );
                                let shader = skia_safe::shaders::linear_gradient(
                                    (Point::from(start), Point::from(end)),
                                    &gradient,
                                    None,
                                );

                                let mut paint = Paint::default();
                                paint.set_shader(shader);
                                paint.set_anti_alias(true);

                                draw_background_layer(
                                    canvas,
                                    rrect,
                                    view_bounds,
                                    bounds,
                                    repeat,
                                    paint,
                                    false,
                                );
                            }

                            Gradient::Radial(radial_gradient) => {
                                let view_bounds = bounds;
                                let Some((bounds, repeat)) = gradient_geometry() else {
                                    continue;
                                };
                                let num_stops = radial_gradient.stops.len();

                                let mut stops = radial_gradient
                                    .stops
                                    .iter()
                                    .enumerate()
                                    .map(|(index, stop)| {
                                        let pos = if let Some(pos) = &stop.position {
                                            pos.to_pixels(bounds.width(), self.scale_factor())
                                                / bounds.width()
                                        } else {
                                            index as f32 / (num_stops - 1) as f32
                                        };

                                        (pos, skia_safe::Color::from(stop.color))
                                    })
                                    .collect::<Vec<_>>();

                                // Insert a stop at the front if the first stop is not at 0.
                                if let Some(first) = stops.first()
                                    && first.0 != 0.0
                                {
                                    stops.insert(0, (0.0, first.1));
                                }

                                // Insert a stop at the end if the last stop is not at 1.0.
                                if let Some(last) = stops.last()
                                    && last.0 != 1.0
                                {
                                    stops.push((1.0, last.1));
                                }

                                let (offsets, colors): (Vec<f32>, Vec<skia_safe::Color>) =
                                    stops.into_iter().unzip();
                                let colors4f: Vec<skia_safe::Color4f> =
                                    colors.iter().copied().map(Into::into).collect();

                                let gradient_colors =
                                    skia_safe::gradient_shader::GradientColors::new(
                                        &colors4f,
                                        Some(&offsets[..]),
                                        TileMode::Clamp,
                                        None,
                                    );
                                let gradient = skia_safe::gradient_shader::Gradient::new(
                                    gradient_colors,
                                    skia_safe::gradient_shader::Interpolation::default(),
                                );
                                let shader = skia_safe::shaders::radial_gradient(
                                    (Point::from(bounds.center()), bounds.w.max(bounds.h)),
                                    &gradient,
                                    None,
                                );

                                let mut paint = Paint::default();
                                paint.set_shader(shader);
                                paint.set_anti_alias(true);

                                draw_background_layer(
                                    canvas,
                                    rrect,
                                    view_bounds,
                                    bounds,
                                    repeat,
                                    paint,
                                    false,
                                );
                            }

                            _ => {}
                        },

                        ImageOrGradient::Image(image_name) => {
                            if let Some(image_id) = self.resource_manager.image_ids.get(image_name)
                                && let Some(image) = self.resource_manager.images.get(image_id)
                            {
                                match &image.image {
                                    ImageOrSvg::Image(image) => {
                                        let image_width = image.width();
                                        let image_height = image.height();
                                        if image_width <= 0 || image_height <= 0 {
                                            continue;
                                        }
                                        let size = layer_value(&image_sizes, index);
                                        let (width, height) = image_size(
                                            size,
                                            bounds,
                                            self.scale_factor(),
                                            Some(image_width as f32),
                                            Some(image_height as f32),
                                            Some(image_width as f32 / image_height as f32),
                                        );

                                        let repeat = layer_value(&image_repeats, index)
                                            .copied()
                                            .unwrap_or(BackgroundRepeat::Repeat);
                                        if width <= 0.0
                                            || height <= 0.0
                                            || !width.is_finite()
                                            || !height.is_finite()
                                        {
                                            continue;
                                        }
                                        let (width, height) =
                                            rounded_size(bounds, size, repeat, width, height, true);
                                        if width <= 0.0
                                            || height <= 0.0
                                            || !width.is_finite()
                                            || !height.is_finite()
                                        {
                                            continue;
                                        }

                                        let position = layer_value(&image_positions, index)
                                            .cloned()
                                            .unwrap_or_default();
                                        let posx = position
                                            .x
                                            .to_length_or_percentage()
                                            .to_pixels(bounds.width() - width, self.scale_factor());
                                        let posy = position.y.to_length_or_percentage().to_pixels(
                                            bounds.height() - height,
                                            self.scale_factor(),
                                        );
                                        let mut paint = Paint::default();
                                        paint.set_anti_alias(true);

                                        let origin_x = bounds.left() + posx;
                                        let origin_y = bounds.top() + posy;

                                        if matches!(repeat, BackgroundRepeat::Axes { .. }) {
                                            let local = Rect::new(0.0, 0.0, width, height);
                                            let mut recorder = PictureRecorder::new();
                                            recorder
                                                .begin_recording(local, false)
                                                .draw_image_rect_with_sampling_options(
                                                    image,
                                                    None,
                                                    local,
                                                    SamplingOptions::default(),
                                                    &paint,
                                                );
                                            let picture =
                                                recorder.finish_recording_as_picture(None).expect(
                                                    "image tile recording must produce a picture",
                                                );
                                            let tile = BoundingBox {
                                                x: origin_x,
                                                y: origin_y,
                                                w: width,
                                                h: height,
                                            };
                                            draw_spaced_or_rounded_layer(
                                                canvas, rrect, bounds, tile, repeat, &picture,
                                            );
                                            continue;
                                        }

                                        let mut start_x = origin_x;
                                        let mut start_y = origin_y;

                                        if matches!(
                                            repeat,
                                            BackgroundRepeat::Repeat | BackgroundRepeat::RepeatX
                                        ) {
                                            let tiles_to_left =
                                                ((bounds.left() - origin_x) / width).floor();
                                            start_x = origin_x + tiles_to_left * width;
                                            if start_x > bounds.left() {
                                                start_x -= width;
                                            }
                                        }

                                        if matches!(
                                            repeat,
                                            BackgroundRepeat::Repeat | BackgroundRepeat::RepeatY
                                        ) {
                                            let tiles_to_top =
                                                ((bounds.top() - origin_y) / height).floor();
                                            start_y = origin_y + tiles_to_top * height;
                                            if start_y > bounds.top() {
                                                start_y -= height;
                                            }
                                        }

                                        canvas.save();
                                        canvas.clip_rrect(rrect, ClipOp::Intersect, true);

                                        match repeat {
                                            BackgroundRepeat::NoRepeat => {
                                                let dst = Rect::new(
                                                    origin_x,
                                                    origin_y,
                                                    origin_x + width,
                                                    origin_y + height,
                                                );
                                                canvas.draw_image_rect_with_sampling_options(
                                                    image,
                                                    None,
                                                    dst,
                                                    SamplingOptions::default(),
                                                    &paint,
                                                );
                                            }

                                            BackgroundRepeat::RepeatX => {
                                                let mut x = start_x;
                                                while x < bounds.right() {
                                                    let dst = Rect::new(
                                                        x,
                                                        origin_y,
                                                        x + width,
                                                        origin_y + height,
                                                    );
                                                    canvas.draw_image_rect_with_sampling_options(
                                                        image,
                                                        None,
                                                        dst,
                                                        SamplingOptions::default(),
                                                        &paint,
                                                    );
                                                    x += width;
                                                }
                                            }

                                            BackgroundRepeat::RepeatY => {
                                                let mut y = start_y;
                                                while y < bounds.bottom() {
                                                    let dst = Rect::new(
                                                        origin_x,
                                                        y,
                                                        origin_x + width,
                                                        y + height,
                                                    );
                                                    canvas.draw_image_rect_with_sampling_options(
                                                        image,
                                                        None,
                                                        dst,
                                                        SamplingOptions::default(),
                                                        &paint,
                                                    );
                                                    y += height;
                                                }
                                            }

                                            BackgroundRepeat::Repeat => {
                                                let mut y = start_y;
                                                while y < bounds.bottom() {
                                                    let mut x = start_x;
                                                    while x < bounds.right() {
                                                        let dst =
                                                            Rect::new(x, y, x + width, y + height);
                                                        canvas
                                                            .draw_image_rect_with_sampling_options(
                                                                image,
                                                                None,
                                                                dst,
                                                                SamplingOptions::default(),
                                                                &paint,
                                                            );
                                                        x += width;
                                                    }

                                                    y += height;
                                                }
                                            }
                                            BackgroundRepeat::Axes { .. } => unreachable!(),
                                        }

                                        canvas.restore();
                                    }

                                    ImageOrSvg::Svg(svg) => {
                                        let mut root = svg.root();
                                        let original_width = *root.width();
                                        let original_height = *root.height();
                                        let scale = self.scale_factor();
                                        let intrinsic_width =
                                            svg_intrinsic_dimension(original_width, scale);
                                        let intrinsic_height =
                                            svg_intrinsic_dimension(original_height, scale);
                                        let viewbox = root.view_box().copied();
                                        if viewbox.is_none()
                                            && (intrinsic_width.is_some_and(|w| w <= 0.0)
                                                || intrinsic_height.is_some_and(|h| h <= 0.0))
                                        {
                                            continue;
                                        }
                                        let ratio = match (intrinsic_width, intrinsic_height) {
                                            (Some(w), Some(h)) if w > 0.0 && h > 0.0 => Some(w / h),
                                            _ => viewbox.and_then(|rect| {
                                                if rect.width() > 0.0 && rect.height() > 0.0 {
                                                    Some(rect.width() / rect.height())
                                                } else {
                                                    None
                                                }
                                            }),
                                        };
                                        let size = layer_value(&image_sizes, index);
                                        let (width, height) = image_size(
                                            size,
                                            bounds,
                                            scale,
                                            intrinsic_width,
                                            intrinsic_height,
                                            ratio,
                                        );
                                        if width <= 0.0
                                            || height <= 0.0
                                            || !width.is_finite()
                                            || !height.is_finite()
                                        {
                                            continue;
                                        }
                                        let repeat = layer_value(&image_repeats, index)
                                            .copied()
                                            .unwrap_or(BackgroundRepeat::Repeat);
                                        let (width, height) = rounded_size(
                                            bounds,
                                            size,
                                            repeat,
                                            width,
                                            height,
                                            ratio.is_some(),
                                        );
                                        if width <= 0.0
                                            || height <= 0.0
                                            || !width.is_finite()
                                            || !height.is_finite()
                                        {
                                            continue;
                                        }
                                        let position = layer_value(&image_positions, index)
                                            .cloned()
                                            .unwrap_or_default();
                                        let tile = BoundingBox {
                                            x: bounds.x
                                                + position
                                                    .x
                                                    .to_length_or_percentage()
                                                    .to_pixels(bounds.w - width, scale),
                                            y: bounds.y
                                                + position
                                                    .y
                                                    .to_length_or_percentage()
                                                    .to_pixels(bounds.h - height, scale),
                                            w: width,
                                            h: height,
                                        };
                                        // A local tile origin preserves transparent margins in Skia's picture shader.
                                        let tile_rect = Rect::new(0.0, 0.0, width, height);
                                        let mut recorder = PictureRecorder::new();
                                        let tile_canvas =
                                            recorder.begin_recording(tile_rect, false);
                                        tile_canvas.clip_rect(tile_rect, ClipOp::Intersect, true);
                                        tile_canvas.save_layer(&SaveLayerRec::default());

                                        // DOM clones share the root and container, so restore both after recording.
                                        let mut svg = svg.clone();
                                        let original_container = svg.inner().fContainerSize;
                                        if viewbox.is_some() {
                                            root.set_width(skia_safe::svg::Length::new(
                                                width / scale,
                                                skia_safe::svg::LengthUnit::PX,
                                            ));
                                            root.set_height(skia_safe::svg::Length::new(
                                                height / scale,
                                                skia_safe::svg::LengthUnit::PX,
                                            ));
                                            svg.set_container_size((width / scale, height / scale));
                                            tile_canvas.scale((scale, scale));
                                        } else {
                                            if intrinsic_width.is_none() {
                                                root.set_width(skia_safe::svg::Length::new(
                                                    width / scale,
                                                    skia_safe::svg::LengthUnit::PX,
                                                ));
                                            }
                                            if intrinsic_height.is_none() {
                                                root.set_height(skia_safe::svg::Length::new(
                                                    height / scale,
                                                    skia_safe::svg::LengthUnit::PX,
                                                ));
                                            }
                                            let svg_size = root.intrinsic_size();
                                            let svg_width = svg_size.width;
                                            let svg_height = svg_size.height;
                                            if svg_width <= 0.0
                                                || svg_height <= 0.0
                                                || !svg_width.is_finite()
                                                || !svg_height.is_finite()
                                            {
                                                root.set_width(original_width);
                                                root.set_height(original_height);
                                                continue;
                                            }
                                            svg.set_container_size((svg_width, svg_height));
                                            tile_canvas
                                                .scale((width / svg_width, height / svg_height));
                                        }
                                        svg.render(tile_canvas);
                                        root.set_width(original_width);
                                        root.set_height(original_height);
                                        svg.set_container_size((
                                            original_container.fWidth,
                                            original_container.fHeight,
                                        ));

                                        if let Some(color) = self.style.fill.get_resolved(
                                            self.current,
                                            &self.style.custom_color_props,
                                        ) {
                                            // Escape hatch for multi-color SVGs (logos,
                                            // illustrations) that would otherwise be flooded
                                            // by the root-level `fill: var(--foreground)`
                                            // tint in the default theme. Setting
                                            // `fill: transparent` on such elements makes the
                                            // SrcIn pass a no-op, so the SVG's own path
                                            // fills render untouched. Icon SVGs that want
                                            // the tint still work — they set a
                                            // non-transparent fill explicitly. See #636.
                                            if color.a() != 0 {
                                                let mut paint = Paint::default();
                                                paint.set_anti_alias(true);
                                                paint.set_blend_mode(skia_safe::BlendMode::SrcIn);
                                                paint.set_color(color);
                                                tile_canvas.draw_paint(&paint);
                                            }
                                        }
                                        tile_canvas.restore();
                                        let picture = recorder
                                            .finish_recording_as_picture(None)
                                            .expect("SVG tile recording must produce a picture");
                                        if matches!(repeat, BackgroundRepeat::Axes { .. }) {
                                            draw_spaced_or_rounded_layer(
                                                canvas, rrect, bounds, tile, repeat, &picture,
                                            );
                                            continue;
                                        }
                                        if !needs_background_tiles(bounds, tile, repeat) {
                                            canvas.save();
                                            canvas.clip_rrect(rrect, ClipOp::Intersect, true);
                                            canvas.translate((tile.x, tile.y));
                                            canvas.draw_picture(&picture, None, None);
                                            canvas.restore();
                                            continue;
                                        }
                                        let mut paint = Paint::default();
                                        paint.set_anti_alias(true);
                                        paint.set_shader(picture.to_shader(
                                            (TileMode::Repeat, TileMode::Repeat),
                                            FilterMode::Linear,
                                            &Matrix::translate((tile.x, tile.y)),
                                            &tile_rect,
                                        ));
                                        draw_background_layer(
                                            canvas, rrect, bounds, tile, repeat, paint, true,
                                        );
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    /// Draw any text for the current view.
    pub fn draw_text(&mut self, canvas: &Canvas) {
        // ── New shaped-text path ──────────────────────────────────────────────
        if let Some(shaped) = self.text_context.text_shaped.get(self.current) {
            if shaped.line_count() == 0 {
                return;
            }

            let bounds = self.bounds();
            let mut padding_left = match self.padding_left() {
                Units::Pixels(val) => val,
                _ => 0.0,
            };
            let mut padding_right = match self.padding_right() {
                Units::Pixels(val) => val,
                _ => 0.0,
            };
            if resolved_text_direction(self.style, self.current) == Direction::RightToLeft {
                std::mem::swap(&mut padding_left, &mut padding_right);
            }

            let (base_x, base_y) = text_origin(self.style, self.current, bounds, shaped.height());
            let text_constraint_width = (bounds.width() - padding_left - padding_right).max(0.0);

            for (range, paint) in &shaped.pre_shaped.backgrounds {
                for text_box in shaped
                    .get_rects_for_range_with_width(range.clone(), Some(text_constraint_width))
                {
                    canvas.draw_rect(text_box.rect.with_offset((base_x, base_y)), paint);
                }
            }

            let layout = &shaped.pre_shaped.parley_layout;
            let text_len = shaped.pre_shaped.text.len();
            let visible_line_count = shaped.line_count();
            for line_index in 0..visible_line_count {
                let Some(line) = layout.get(line_index) else { continue };
                let mut line_range = line.text_range();
                line_range.start = line_range.start.min(text_len);
                line_range.end = line_range.end.min(text_len);
                if line_range.start >= line_range.end {
                    continue;
                }

                let ellipsis = shaped.line_ellipsis.get(line_index).and_then(Option::as_ref);
                let line_x_offset = if let Some(ellipsis) = ellipsis {
                    ellipsis.text_x
                } else if shaped.pre_shaped.text_align == TextAlign::Justify {
                    line.metrics().offset
                } else {
                    compute_line_x_offset(
                        shaped.pre_shaped.text_align,
                        line.metrics().advance,
                        text_constraint_width,
                    )
                };
                let Some(line_runs) = shaped.line_runs.get(line_index) else { continue };
                if let Some(ellipsis) = ellipsis {
                    canvas.save();
                    canvas.clip_rect(
                        Rect::new(
                            base_x + ellipsis.clip_start,
                            -1.0e7,
                            base_x + ellipsis.clip_end,
                            1.0e7,
                        ),
                        ClipOp::Intersect,
                        false,
                    );
                }
                for run in line_runs {
                    canvas.draw_text_blob(
                        &run.blob,
                        skia_safe::Point::new(base_x + line_x_offset + run.x_offset, base_y),
                        &run.paint,
                    );

                    let x_start = base_x + line_x_offset + run.x_offset;
                    let x_end = x_start + run.run_advance;
                    for (flag, y) in [
                        (TextDecorationLine::Underline, run.baseline_y + run.underline_offset),
                        (TextDecorationLine::Overline, run.baseline_y + run.overline_offset),
                        (TextDecorationLine::Strikethrough, run.baseline_y + run.strikethrough_offset),
                    ] {
                        if run.decoration_lines.contains(flag) {
                            draw_text_decoration(
                                canvas,
                                x_start,
                                x_end,
                                base_y + y,
                                &run.decoration_paint,
                                run.decoration_style,
                                self.scale_factor(),
                            );
                        }
                    }
                }
                if let Some(ellipsis) = ellipsis {
                    canvas.restore();
                    canvas.save();
                    canvas.clip_rect(
                        Rect::new(base_x, -1.0e7, base_x + ellipsis.width, 1.0e7),
                        ClipOp::Intersect,
                        false,
                    );
                    let baseline_delta = line.metrics().baseline - shaped.ellipsis_baseline;
                    for run in &shaped.ellipsis_runs {
                        let x_start = base_x + ellipsis.marker_x + run.x_offset;
                        canvas.draw_text_blob(
                            &run.blob,
                            skia_safe::Point::new(x_start, base_y + baseline_delta),
                            &run.paint,
                        );
                        for (flag, y) in [
                            (
                                TextDecorationLine::Underline,
                                run.baseline_y + baseline_delta + run.underline_offset,
                            ),
                            (TextDecorationLine::Overline, run.baseline_y + baseline_delta + run.overline_offset),
                            (
                                TextDecorationLine::Strikethrough,
                                run.baseline_y + baseline_delta + run.strikethrough_offset,
                            ),
                        ] {
                            if run.decoration_lines.contains(flag) {
                                draw_text_decoration(
                                    canvas,
                                    x_start,
                                    x_start + run.run_advance,
                                    base_y + y,
                                    &run.decoration_paint,
                                    run.decoration_style,
                                    self.scale_factor(),
                                );
                            }
                        }
                    }
                    canvas.restore();
                }
            }
            return;
        }
    }
}

impl DataContext for DrawContext<'_> {
    fn try_data<T: 'static>(&self) -> Option<&T> {
        // Return data for the static model.
        if let Some(t) = <dyn Any>::downcast_ref::<T>(&()) {
            return Some(t);
        }

        for entity in self.current.parent_iter(self.tree) {
            // Return model data.
            if let Some(models) = self.models.get(&entity)
                && let Some(model) = models.get(&TypeId::of::<T>())
            {
                return model.downcast_ref::<T>();
            }

            // Return view data.
            if let Some(view_handler) = self.views.get(&entity)
                && let Some(data) = view_handler.downcast_ref::<T>()
            {
                return Some(data);
            }
        }

        None
    }
}
