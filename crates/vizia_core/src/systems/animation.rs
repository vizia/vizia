use morphorm::Node;

use crate::{layout::node::SubLayout, prelude::*, systems::animation_inheritance_system};

macro_rules! process_auto_animations {
    ($cx:expr, $property:expr, $height:expr) => {
        if let Some(animations) = $property.get_active_animations() {
            let mut entities = vec![];

            for animation in animations {
                if animation.keyframes.iter().any(|keyframe| keyframe.value == Units::Auto) {
                    for entity in animation.entities.iter() {
                        let current_bounds = $cx.cache.get_bounds(*entity);
                        let current_measured =
                            if $height { current_bounds.h } else { current_bounds.w };
                        entities.push((*entity, animation.clone(), current_measured));
                    }
                }
            }

            if entities.is_empty() {
                // No auto keyframes for this property in the current frame.
            } else {
                // Resolve auto values against a root layout pass so wrapped text is measured using
                // real parent constraints (especially width) rather than isolated node layout.
                let mut linked = Vec::with_capacity(entities.len());
                for (entity, animation, _) in entities.iter() {
                    linked.push($property.data_index(*entity));
                    $property.stop_animation(*entity, animation.id);
                    $property.insert(*entity, Units::Auto);
                }

                Entity::root().layout(
                    &mut $cx.cache,
                    &$cx.tree,
                    &$cx.style,
                    &mut SubLayout {
                        text_context: &mut $cx.text_context,
                        resource_manager: &$cx.resource_manager,
                    },
                );

                for ((entity, mut animation, current_measured), linked) in
                    entities.into_iter().zip(linked)
                {
                    $property.remove(entity);
                    if let Some(linked) = linked {
                        // Keep the entity linked to its rule so that its next change of rule transitions.
                        $property.restore_data_index(entity, linked);
                    }

                    let measured_target =
                        if let Some(bounds) = $cx.cache.relative_bounds.get(entity) {
                            if $height { bounds.h } else { bounds.w }
                        } else {
                            let bounds = $cx.cache.get_bounds(entity);
                            if $height { bounds.h } else { bounds.w }
                        };

                    animation.keyframes.iter_mut().for_each(|keyframe| {
                        if keyframe.value == Units::Auto {
                            // Preserve transition direction: start keyframes resolve from current
                            // geometry, later keyframes resolve from target auto geometry.
                            let measured = if keyframe.time <= 0.0 {
                                current_measured
                            } else {
                                measured_target
                            };
                            keyframe.value = Units::Pixels(measured);
                        }
                    });

                    let id = $cx.style.animation_manager.create();
                    $property.insert_animation(id, animation.clone());
                    $property.play_animation(
                        entity,
                        id,
                        animation.start_time,
                        animation.duration,
                        animation.delay,
                    );
                }
            }
        }
    };
}

pub(crate) fn animation_system(cx: &mut Context) -> bool {
    let _scope = crate::profiling::scope("animation_system");
    let started = cx.style.play_pending_animations();
    animation_inheritance_system(cx, &started);

    process_auto_animations!(cx, cx.style.max_height, true);
    process_auto_animations!(cx, cx.style.max_width, false);
    process_auto_animations!(cx, cx.style.height, true);
    process_auto_animations!(cx, cx.style.width, false);

    // Tick all animations

    let time = Instant::now();

    let mut redraw_entities = Vec::new();
    let mut reflow_entities = Vec::new();
    let mut relayout_entities = Vec::new();
    let mut retransform_entities = Vec::new();
    let mut reclip_entities = Vec::new();

    // Properties which affect rendering
    // Opacity
    redraw_entities.extend(cx.style.opacity.tick(time));
    // Corner Colour
    redraw_entities.extend(cx.style.border_top_color.tick(time));
    redraw_entities.extend(cx.style.border_right_color.tick(time));
    redraw_entities.extend(cx.style.border_bottom_color.tick(time));
    redraw_entities.extend(cx.style.border_left_color.tick(time));
    // Corner Radius
    redraw_entities.extend(cx.style.corner_top_left_radius.tick(time));
    redraw_entities.extend(cx.style.corner_top_right_radius.tick(time));
    redraw_entities.extend(cx.style.corner_bottom_left_radius.tick(time));
    redraw_entities.extend(cx.style.corner_bottom_right_radius.tick(time));
    // Background
    for entity in cx.style.background_color.tick(time) {
        // A span's background is painted by the paragraph it's shaped into.
        if cx.style.text_span.get(entity).copied().unwrap_or_default() {
            reflow_entities.push(entity);
        }
        redraw_entities.push(entity);
    }
    redraw_entities.extend(cx.style.background_image.tick(time));
    redraw_entities.extend(cx.style.background_position.tick(time));
    redraw_entities.extend(cx.style.background_repeat.tick(time));
    redraw_entities.extend(cx.style.background_size.tick(time));
    // Box Shadow
    redraw_entities.extend(cx.style.shadow.tick(time));
    // Transform
    retransform_entities.extend(cx.style.transform.tick(time));
    retransform_entities.extend(cx.style.transform_origin.tick(time));
    retransform_entities.extend(cx.style.translate.tick(time));
    retransform_entities.extend(cx.style.rotate.tick(time));
    retransform_entities.extend(cx.style.scale.tick(time));
    // Outline
    redraw_entities.extend(cx.style.outline_color.tick(time));
    redraw_entities.extend(cx.style.outline_offset.tick(time));
    redraw_entities.extend(cx.style.outline_width.tick(time));
    // Clip Path
    reclip_entities.extend(cx.style.clip_path.tick(time));

    redraw_entities.extend(cx.style.fill.tick(time));

    // Caret and Selection Color
    redraw_entities.extend(cx.style.caret_color.tick(time));
    redraw_entities.extend(cx.style.selection_color.tick(time));

    // Font Color
    reflow_entities.extend(cx.style.font_color.tick(time));
    // Text Decoration Color (built into the paragraph, like the font color)
    reflow_entities.extend(cx.style.text_decoration_color.tick(time));
    // Font Size
    reflow_entities.extend(cx.style.font_size.tick(time));
    // Letter Spacing
    reflow_entities.extend(cx.style.letter_spacing.tick(time));
    // Line Height
    reflow_entities.extend(cx.style.line_height.tick(time));

    // Properties which affect layout
    relayout_entities.extend(cx.style.display.tick(time));
    // Border Width
    relayout_entities.extend(cx.style.border_top_width.tick(time));
    relayout_entities.extend(cx.style.border_right_width.tick(time));
    relayout_entities.extend(cx.style.border_bottom_width.tick(time));
    relayout_entities.extend(cx.style.border_left_width.tick(time));
    // Space
    relayout_entities.extend(cx.style.left.tick(time));
    relayout_entities.extend(cx.style.right.tick(time));
    relayout_entities.extend(cx.style.top.tick(time));
    relayout_entities.extend(cx.style.bottom.tick(time));
    // Size
    relayout_entities.extend(cx.style.width.tick(time));
    relayout_entities.extend(cx.style.height.tick(time));
    // Min/Max Size
    relayout_entities.extend(cx.style.max_width.tick(time));
    relayout_entities.extend(cx.style.max_height.tick(time));
    relayout_entities.extend(cx.style.min_width.tick(time));
    relayout_entities.extend(cx.style.min_height.tick(time));
    // Min/Max Gap
    relayout_entities.extend(cx.style.max_horizontal_gap.tick(time));
    relayout_entities.extend(cx.style.max_vertical_gap.tick(time));
    relayout_entities.extend(cx.style.min_horizontal_gap.tick(time));
    relayout_entities.extend(cx.style.min_vertical_gap.tick(time));
    // Row/Col Between
    relayout_entities.extend(cx.style.vertical_gap.tick(time));
    relayout_entities.extend(cx.style.horizontal_gap.tick(time));
    // Child Space
    relayout_entities.extend(cx.style.padding_left.tick(time));
    relayout_entities.extend(cx.style.padding_right.tick(time));
    relayout_entities.extend(cx.style.padding_top.tick(time));
    relayout_entities.extend(cx.style.padding_bottom.tick(time));

    // Tick animations on custom color properties
    for store in cx.style.custom_color_props.values_mut() {
        redraw_entities.extend(store.tick(time));
    }
    // Tick animations on custom length properties
    for store in cx.style.custom_length_props.values_mut() {
        redraw_entities.extend(store.tick(time));
    }
    // Tick animations on custom font-size properties
    for store in cx.style.custom_font_size_props.values_mut() {
        reflow_entities.extend(store.tick(time));
    }
    // Tick animations on custom letter-spacing properties
    for store in cx.style.custom_letter_spacing_props.values_mut() {
        reflow_entities.extend(store.tick(time));
    }
    // Tick animations on custom line-height properties
    for store in cx.style.custom_line_height_props.values_mut() {
        reflow_entities.extend(store.tick(time));
    }
    // Tick animations on custom units properties
    for store in cx.style.custom_units_props.values_mut() {
        relayout_entities.extend(store.tick(time));
    }
    // Tick animations on custom opacity properties
    for store in cx.style.custom_opacity_props.values_mut() {
        redraw_entities.extend(store.tick(time));
    }

    for entity in relayout_entities.iter() {
        cx.style.needs_relayout(*entity);
    }

    for entity in redraw_entities.iter() {
        cx.needs_redraw(*entity);
    }

    for entity in reflow_entities.iter() {
        cx.style.text_construction.insert(*entity);
    }

    for entity in retransform_entities.iter() {
        cx.needs_retransform(*entity);
        cx.needs_redraw(*entity);
    }

    for entity in reclip_entities.iter() {
        cx.needs_reclip(*entity);
        cx.needs_redraw(*entity);
    }

    !redraw_entities.is_empty()
        | !relayout_entities.is_empty()
        | !reflow_entities.is_empty()
        | !retransform_entities.is_empty()
        | !reclip_entities.is_empty()
}

#[cfg(test)]
mod tests {
    use super::animation_system;
    use crate::prelude::*;
    use crate::systems::{style_system, text_invalidation_system};
    use std::time::Duration;

    const DURATION: Duration = Duration::from_millis(1);
    const FROM: Color = Color::rgb(255, 0, 0);
    const TO: Color = Color::rgb(0, 0, 255);

    /// Builds an element and returns the `anim` keyframes the stylesheet defines.
    fn setup(stylesheet: &'static str) -> (Context, Entity, Animation) {
        let mut cx = Context::default();
        cx.windows.entry(Entity::root()).or_default();
        cx.add_stylesheet(stylesheet).unwrap();
        let entity = Element::new(&mut cx).entity();
        let animation = *cx.style.get_animation("anim").expect("the keyframes are parsed");
        (cx, entity, animation)
    }

    /// Starts the animation, waits out its duration and runs the first frame that ticks it, which
    /// is always past its end. Returns what that frame's animation system returned.
    fn play_to_end(cx: &mut Context, entity: Entity, animation: Animation) -> bool {
        cx.style.enqueue_animation(entity, animation, DURATION, Duration::ZERO);
        cx.style.play_pending_animations();
        std::thread::sleep(DURATION);
        cx.windows.get_mut(&Entity::root()).unwrap().redraw_list.clear();
        cx.style.text_construction.clear();
        animation_system(cx)
    }

    fn redrawn(cx: &Context, entity: Entity) -> bool {
        cx.windows[&Entity::root()].redraw_list.contains(&entity)
    }

    const CARET: &str =
        "@keyframes anim { from { caret-color: #ff0000; } to { caret-color: #0000ff; } }";

    const SELECTION: &str =
        "@keyframes anim { from { selection-color: #ff0000; } to { selection-color: #0000ff; } }";

    const DECORATION: &str = "@keyframes anim {
        from { text-decoration-color: #ff0000; } to { text-decoration-color: #0000ff; } }";

    const POSITION: &str = "@keyframes anim {
        from { background-position: 0px 0px; } to { background-position: 20px 30px; } }
        .end { background-position: 20px 30px; }";

    const REPEAT: &str = "@keyframes anim {
        from { background-repeat: repeat; } to { background-repeat: no-repeat; } }";

    #[test]
    fn caret_color_animation_reaches_its_end_value_and_redraws() {
        let (mut cx, entity, animation) = setup(CARET);
        let animated = play_to_end(&mut cx, entity, animation);
        assert_eq!(cx.style.caret_color.get(entity), Some(&TO));
        assert!(redrawn(&cx, entity));
        assert!(animated, "the frame reports the animation");
    }

    #[test]
    fn caret_color_animation_is_removed_once_finished() {
        let (mut cx, entity, animation) = setup(CARET);
        play_to_end(&mut cx, entity, animation);
        assert!(cx.style.is_animating(entity, animation));
        animation_system(&mut cx);
        assert!(!cx.style.is_animating(entity, animation));
        assert_eq!(cx.style.caret_color.get(entity), None);
    }

    #[test]
    fn selection_color_animation_reaches_its_end_value_and_redraws() {
        let (mut cx, entity, animation) = setup(SELECTION);
        let animated = play_to_end(&mut cx, entity, animation);
        assert_eq!(cx.style.selection_color.get(entity), Some(&TO));
        assert!(redrawn(&cx, entity));
        assert!(animated, "the frame reports the animation");
    }

    #[test]
    fn selection_color_animation_is_removed_once_finished() {
        let (mut cx, entity, animation) = setup(SELECTION);
        play_to_end(&mut cx, entity, animation);
        assert!(cx.style.is_animating(entity, animation));
        animation_system(&mut cx);
        assert!(!cx.style.is_animating(entity, animation));
        assert_eq!(cx.style.selection_color.get(entity), None);
    }

    #[test]
    fn text_decoration_color_animation_reaches_its_end_value_and_rebuilds_text() {
        let (mut cx, entity, animation) = setup(DECORATION);
        let animated = play_to_end(&mut cx, entity, animation);
        assert_eq!(cx.style.text_decoration_color.get(entity), Some(&TO));
        // The decoration color is baked into the paragraph, so the text has to be rebuilt.
        assert!(cx.style.text_construction.contains(&entity));
        assert!(animated, "the frame reports the animation");
    }

    #[test]
    fn text_decoration_color_animation_is_removed_once_finished() {
        let (mut cx, entity, animation) = setup(DECORATION);
        play_to_end(&mut cx, entity, animation);
        assert!(cx.style.is_animating(entity, animation));
        animation_system(&mut cx);
        assert!(!cx.style.is_animating(entity, animation));
        assert_eq!(cx.style.text_decoration_color.get(entity), None);
    }

    #[test]
    fn text_decoration_color_animation_on_a_span_rebuilds_the_enclosing_paragraph() {
        let (mut cx, _, animation) = setup(DECORATION);
        let span = std::cell::Cell::new(Entity::null());
        let rich = Label::rich(&mut cx, "lead", |cx| {
            span.set(TextSpan::new(cx, "span", |_| {}).entity());
        })
        .entity();
        play_to_end(&mut cx, span.get(), animation);
        text_invalidation_system(&mut cx);
        assert!(cx.style.text_construction.contains(&rich));
    }

    #[test]
    fn background_position_animation_reaches_its_end_value_and_redraws() {
        let (mut cx, entity, animation) = setup(POSITION);
        let end = Element::new(&mut cx).class("end").entity();
        style_system(&mut cx);
        let expected = cx.style.background_position.get(end).cloned();
        assert!(expected.is_some());
        let animated = play_to_end(&mut cx, entity, animation);
        assert_eq!(cx.style.background_position.get(entity).cloned(), expected);
        assert!(redrawn(&cx, entity));
        assert!(animated, "the frame reports the animation");
    }

    #[test]
    fn background_position_animation_is_removed_once_finished() {
        let (mut cx, entity, animation) = setup(POSITION);
        play_to_end(&mut cx, entity, animation);
        assert!(cx.style.is_animating(entity, animation));
        animation_system(&mut cx);
        assert!(!cx.style.is_animating(entity, animation));
        assert_eq!(cx.style.background_position.get(entity), None);
    }

    #[test]
    fn background_repeat_animation_reaches_its_end_value_and_redraws() {
        let (mut cx, entity, animation) = setup(REPEAT);
        let animated = play_to_end(&mut cx, entity, animation);
        assert_eq!(cx.style.background_repeat.get(entity), Some(&vec![BackgroundRepeat::NoRepeat]));
        assert!(redrawn(&cx, entity));
        assert!(animated, "the frame reports the animation");
    }

    #[test]
    fn background_repeat_animation_is_removed_once_finished() {
        let (mut cx, entity, animation) = setup(REPEAT);
        play_to_end(&mut cx, entity, animation);
        assert!(cx.style.is_animating(entity, animation));
        animation_system(&mut cx);
        assert!(!cx.style.is_animating(entity, animation));
        assert_eq!(cx.style.background_repeat.get(entity), None);
    }

    const HELD: &str = "
        @keyframes fade {
            from { opacity: 0.5; translate: 10px 10px; } to { opacity: 0.5; translate: 10px 10px; }
        }
        @keyframes slide { from { translate: 10px 10px; } to { translate: 10px 10px; } }
        @keyframes nudge { from { translate: 20px 20px; } to { translate: 20px 20px; } }";

    const LONG: Duration = Duration::from_secs(60);

    fn held() -> (Context, Entity) {
        let mut cx = Context::default();
        cx.windows.entry(Entity::root()).or_default();
        cx.add_stylesheet(HELD).unwrap();
        let entity = Element::new(&mut cx).entity();
        (cx, entity)
    }

    fn translate(x: f32) -> Translate {
        Translate::new(Length::px(x), Length::px(x))
    }

    /// Lets every animation started with `DURATION` finish, then runs the frame that removes it.
    fn finish(cx: &mut Context) {
        std::thread::sleep(DURATION);
        animation_system(cx);
        animation_system(cx);
    }

    #[test]
    fn restarting_an_animation_with_a_shorter_duration_ends_with_the_restart() {
        let (mut cx, entity) = held();
        EventContext::new_with_current(&mut cx, entity).play_animation(
            "fade",
            LONG,
            Duration::ZERO,
        );
        animation_system(&mut cx);
        EventContext::new_with_current(&mut cx, entity).play_animation(
            "fade",
            DURATION,
            Duration::ZERO,
        );
        animation_system(&mut cx);
        finish(&mut cx);

        assert_eq!(cx.style.opacity.get(entity), None);
        assert_eq!(cx.style.translate.get(entity), None);
    }

    #[test]
    fn setting_a_value_on_an_animating_view_keeps_it_animating() {
        let (mut cx, entity) = held();
        let mut ex = EventContext::new_with_current(&mut cx, entity);
        ex.play_animation("slide", LONG, Duration::ZERO);
        animation_system(&mut cx);

        let mut ex = EventContext::new_with_current(&mut cx, entity);
        ex.set_translate(translate(5.0));
        assert!(ex.is_animating("slide"));
        assert_eq!(cx.style.translate.get(entity), Some(&translate(10.0)));
    }

    #[test]
    fn an_animation_played_after_setting_a_value_replaces_the_one_playing() {
        let (mut cx, entity) = held();
        EventContext::new_with_current(&mut cx, entity).play_animation(
            "slide",
            LONG,
            Duration::ZERO,
        );
        animation_system(&mut cx);

        let mut ex = EventContext::new_with_current(&mut cx, entity);
        ex.set_translate(translate(5.0));
        ex.play_animation("nudge", DURATION, Duration::ZERO);
        animation_system(&mut cx);
        assert_eq!(cx.style.translate.get(entity), Some(&translate(20.0)));
        finish(&mut cx);

        assert_eq!(cx.style.translate.get(entity), Some(&translate(5.0)));
    }

    /// Builds two views with a translation each and plays `slide` on the second, so removing the
    /// first moves the second's value into the freed slot.
    fn setup_removal() -> (Context, Entity, Entity) {
        let (mut cx, removed) = held();
        let entity = Element::new(&mut cx).entity();
        EventContext::new_with_current(&mut cx, removed).set_translate(translate(1.0));
        let mut ex = EventContext::new_with_current(&mut cx, entity);
        ex.set_translate(translate(5.0));
        ex.play_animation("slide", LONG, Duration::ZERO);
        animation_system(&mut cx);
        (cx, removed, entity)
    }

    #[test]
    fn removing_a_view_keeps_another_view_animating() {
        let (mut cx, removed, entity) = setup_removal();
        cx.remove(removed);
        assert!(EventContext::new_with_current(&mut cx, entity).is_animating("slide"));
        assert_eq!(cx.style.translate.get(entity), Some(&translate(10.0)));
    }

    #[test]
    fn an_animation_played_after_removing_a_view_replaces_the_one_playing() {
        let (mut cx, removed, entity) = setup_removal();
        cx.remove(removed);
        EventContext::new_with_current(&mut cx, entity).play_animation(
            "nudge",
            DURATION,
            Duration::ZERO,
        );
        animation_system(&mut cx);
        finish(&mut cx);

        assert_eq!(cx.style.translate.get(entity), Some(&translate(5.0)));
    }

    #[test]
    fn caret_color_transition_reaches_the_new_rule_value() {
        let mut cx = Context::default();
        cx.windows.entry(Entity::root()).or_default();
        cx.add_stylesheet(
            ".field { caret-color: #ff0000; }
             .field.active { caret-color: #0000ff; transition: caret-color 1ms; }",
        )
        .unwrap();
        let entity = Element::new(&mut cx).class("field").entity();
        style_system(&mut cx);
        assert_eq!(cx.style.caret_color.get(entity), Some(&FROM));

        cx.style.set_class(&cx.tree, entity, "active", true);
        style_system(&mut cx);
        // The transition starts from the old value.
        assert_eq!(cx.style.caret_color.get(entity), Some(&FROM));
        std::thread::sleep(DURATION);
        animation_system(&mut cx);
        assert_eq!(cx.style.caret_color.get(entity), Some(&TO));
        // Once the transition is cleared the rule's own value stays.
        animation_system(&mut cx);
        assert_eq!(cx.style.caret_color.get(entity), Some(&TO));
    }
}
