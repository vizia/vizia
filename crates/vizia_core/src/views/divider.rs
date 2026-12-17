use crate::prelude::*;

/// The Divider view provides a thin, unobtrusive line for visually separating views.
pub struct Divider {}

impl Divider {
    /// Creates a dividing line. Orientation is determined by context.
    pub fn new(cx: &mut Context) -> Handle<Self> {
        Self {}
            .build(cx, |cx| {
                Element::new(cx).class("divider-line");
            })
            .role(Role::Splitter)
    }

    /// Creates a horizontal dividing line.
    pub fn horizontal(cx: &mut Context) -> Handle<Self> {
        Self::new(cx).orientation(Orientation::Horizontal)
    }

    /// Creates a vertical dividing line.
    pub fn vertical(cx: &mut Context) -> Handle<Self> {
        Self::new(cx).orientation(Orientation::Vertical)
    }
}

impl View for Divider {
    fn element(&self) -> Option<&'static str> {
        Some("divider")
    }
}

impl Handle<'_, Divider> {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dividers_are_separators_with_the_orientation_of_their_line() {
        let mut cx = Context::default();
        let horizontal = Divider::horizontal(&mut cx).entity();
        let vertical = Divider::vertical(&mut cx).entity();

        for (divider, orientation) in
            [(horizontal, Orientation::Horizontal), (vertical, Orientation::Vertical)]
        {
            assert_eq!(cx.style.role.get(divider), Some(&Role::Splitter));
            assert_eq!(cx.style.orientation.get(divider), Some(&orientation));
        }
    }
}
