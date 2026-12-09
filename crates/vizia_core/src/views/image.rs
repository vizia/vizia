use vizia_style::Url;

use crate::prelude::*;

/// A view which presents an image.
///
/// The image is exposed to assistive technology as an image. Describe it with the `name` modifier, or hide a
/// decorative image with the `hidden` modifier.
///
/// The image URL can be static or reactive (via a Signal). Loading and error
/// UI can be composed externally with `Binding` and `LoadingStatus`.
pub struct Image {}

impl Image {
    /// Creates a new [Image] view.
    ///
    /// The `img` parameter can be a static string or a reactive signal of image paths/URLs.
    pub fn new<T>(cx: &mut Context, img: impl Res<T> + 'static) -> Handle<'_, Self>
    where
        T: ToString + Clone + 'static,
    {
        let img = img.to_signal(cx).map(|img| {
            let path = img.to_string();
            BackgroundImage::Url(Url { url: path.into() })
        });

        let handle = Self {}.build(cx, |_| {}).role(Role::Image);

        handle.background_image(img)
    }
}

impl View for Image {
    fn element(&self) -> Option<&'static str> {
        Some("image")
    }
}

/// A view which presents an SVG image.
///
/// By default the SVG viewport fills the view without repeating. The SVG's
/// `preserveAspectRatio` attribute still controls how its content fits that
/// viewport. Both defaults can be overridden with background styles.
pub struct Svg {}

impl Svg {
    /// Creates a new [Svg] view.
    pub fn new<T>(cx: &mut Context, data: impl Res<T>) -> Handle<Self>
    where
        T: AsRef<[u8]> + 'static,
    {
        let mut handle = Self {}.build(cx, |_| {});
        let entity = handle.entity();

        data.set_or_bind(handle.context(), move |cx, data| {
            let svg_data = data.get_value(cx);
            let hash = format!("{:x}", fxhash::hash64(svg_data.as_ref()));

            cx.load_svg(&hash, svg_data.as_ref(), ImageRetentionPolicy::DropWhenNoObservers);
            cx.style.background_image.insert(entity, vec![ImageOrGradient::Image(hash)]);
            cx.style.background_image_entities.insert(entity);
            cx.needs_redraw(entity);
        });

        handle.hoverable(false)
    }
}

impl View for Svg {
    fn element(&self) -> Option<&'static str> {
        Some("svg")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_image_is_exposed_as_an_image() {
        let mut cx = Context::default();
        let image = Image::new(&mut cx, "picture.png").entity();
        assert_eq!(cx.style.role.get(image), Some(&Role::Image));
    }
}
