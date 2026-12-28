use crate::context::{InternalEvent, ResourceContext};
use crate::events::EventMeta;
use crate::prelude::*;
#[cfg(debug_assertions)]
use crate::systems::compute_matched_rules;
use crate::systems::{binding_system, file_drag_target, hover_system};
use crate::tree::{focus_backward, focus_forward, is_navigatable};
#[cfg(debug_assertions)]
use log::debug;
use std::any::Any;
use std::path::PathBuf;
use vizia_storage::LayoutParentIterator;
#[cfg(debug_assertions)]
use vizia_storage::ParentIterator;
use vizia_storage::TreeIterator;

/// Dispatches events to views and models.
///
/// The [EventManager] is responsible for taking the events in the event queue in cx
/// and dispatching them to views and models based on the target and propagation metadata of the event.
#[doc(hidden)]
pub struct EventManager {
    // Queue of events to be processed.
    event_queue: Vec<Event>,
}

impl Default for EventManager {
    fn default() -> Self {
        Self::new()
    }
}

impl EventManager {
    pub fn new() -> Self {
        EventManager { event_queue: Vec::with_capacity(10) }
    }

    /// Flush the event queue, dispatching events to their targets.
    /// Returns whether there are still more events to process, i.e. the event handlers sent events.
    pub fn flush_events(
        &mut self,
        cx: &mut Context,
        mut window_event_callback: impl FnMut(&WindowEvent),
    ) {
        let _scope = crate::profiling::scope("flush_events");
        while {
            // Clear the event queue in the event manager.
            self.event_queue.clear();

            // Move events from cx to event manager. This is so the cx can be passed
            // mutably to the view when handling events.
            self.event_queue.extend(cx.drain_events());

            // Loop over the events in the event queue.
            'events: for event in self.event_queue.iter_mut() {
                if !resolve_routed_file_drag(cx, event) {
                    continue 'events;
                }

                let mut modifier_scope = ModifierScope::new(cx, event.meta.modifiers);
                let cx = modifier_scope.context();
                let keyboard_lock_root = keyboard_event_lock_root(cx, event);
                let mut is_drop_event = false;
                event.map(|window_event: &WindowEvent, _| {
                    is_drop_event = matches!(window_event, WindowEvent::Drop(_));
                });

                // Handle internal events.
                event.take(|internal_event, meta| match internal_event {
                    InternalEvent::Redraw => cx.needs_redraw(Entity::root()),
                    InternalEvent::RefreshHover => {
                        hover_system(cx, meta.origin);
                        meta.consume();
                    }
                    InternalEvent::LoadImage { path, image, policy } => {
                        if let Some(image) = image.lock().unwrap().take() {
                            ResourceContext::new(cx).load_image(path, image, policy);
                        }
                    }
                    InternalEvent::LoadSvg { path, data, policy } => {
                        cx.load_svg(&path, &data, policy);
                    }
                    InternalEvent::LoadFont { path, data } => {
                        ResourceContext::new(cx).load_font(path, &data);
                    }
                    InternalEvent::LoadTranslation { lang, path, ftl } => {
                        ResourceContext::new(cx).load_translation(lang, path, &ftl);
                    }
                    InternalEvent::UpdateResourceStatus { path, status } => {
                        cx.resource_manager.set_resource_status(path, status);
                    }
                });

                // Route file drags from the OS, which backends send to their window.
                event.take(|drag: FileDragEvent, meta| {
                    route_file_drag(cx, meta.origin, drag);
                    meta.consume();
                });

                // Send events to any global listeners.
                let mut global_listeners = vec![];
                std::mem::swap(&mut cx.global_listeners, &mut global_listeners);
                for listener in &global_listeners {
                    cx.with_current(Entity::root(), |cx| {
                        listener(&mut EventContext::new(cx), event)
                    });
                }
                std::mem::swap(&mut cx.global_listeners, &mut global_listeners);

                // Send events to any local listeners.
                let listeners = cx.listeners.keys().copied().collect::<Vec<Entity>>();
                for entity in listeners {
                    if let Some(lock_root) = keyboard_lock_root
                        && !entity.is_descendant_of(&cx.tree, lock_root)
                    {
                        continue;
                    }

                    if let Some(listener) = cx.listeners.remove(&entity) {
                        if let Some(mut event_handler) = cx.views.remove(&entity) {
                            cx.with_current(entity, |cx| {
                                (listener)(
                                    event_handler.as_mut(),
                                    &mut EventContext::new(cx),
                                    event,
                                );
                            });

                            cx.views.insert(entity, event_handler);
                        }

                        cx.listeners.insert(entity, listener);
                    }

                    if event.meta.consumed {
                        clear_drop_state_for_drop_event(is_drop_event, &mut cx.drop_data);
                        continue 'events;
                    }
                }

                // Handle state updates for window events.
                event.map(|window_event, meta| {
                    if cx.windows.contains_key(&meta.origin) {
                        internal_state_updates(cx, window_event, meta);
                    }
                });

                // Skip to next event if the current event was consumed when handling internal state updates.
                if event.meta.consumed {
                    clear_drop_state_for_drop_event(is_drop_event, &mut cx.drop_data);
                    continue 'events;
                }

                let cx = &mut EventContext::new(cx);

                // Copy the target to prevent multiple mutable borrows error.
                let target = event.meta.target;

                // Send event to target.
                if keyboard_lock_root
                    .map(|lock_root| target.is_descendant_of(cx.tree, lock_root))
                    .unwrap_or(true)
                {
                    visit_entity(cx, target, event);
                }

                // Skip to next event if the current event was consumed.
                if event.meta.consumed {
                    clear_drop_state_for_drop_event(is_drop_event, &mut *cx.drop_data);
                    continue 'events;
                }

                // Propagate up from target to root (not including the target).
                if event.meta.propagation == Propagation::Up {
                    // Create a parent iterator and skip the first element which is the target.
                    let iter = target.parent_iter(cx.tree).skip(1);

                    for entity in iter {
                        if let Some(lock_root) = keyboard_lock_root
                            && !entity.is_descendant_of(cx.tree, lock_root)
                        {
                            break;
                        }

                        // Send event to all ancestors of the target.
                        visit_entity(cx, entity, event);

                        // Skip to the next event if the current event was consumed.
                        if event.meta.consumed {
                            clear_drop_state_for_drop_event(is_drop_event, &mut *cx.drop_data);
                            continue 'events;
                        }
                    }
                }

                // Propagate the event down the subtree from the target (not including the target).
                if event.meta.propagation == Propagation::Subtree {
                    // Create a branch (subtree) iterator and skip the first element which is the target.
                    let iter = target.branch_iter(cx.tree).skip(1);

                    for entity in iter {
                        if keyboard_lock_root
                            .map(|lock_root| entity.is_descendant_of(cx.tree, lock_root))
                            .unwrap_or(true)
                        {
                            // Send event to all entities in the subtree after the target.
                            visit_entity(cx, entity, event);
                        }

                        // Skip to the next event if the current event was consumed.
                        if event.meta.consumed {
                            clear_drop_state_for_drop_event(is_drop_event, &mut *cx.drop_data);
                            continue 'events;
                        }
                    }
                }

                event.map(|window_event: &WindowEvent, _| {
                    (window_event_callback)(window_event);
                });

                clear_drop_state_for_drop_event(is_drop_event, &mut *cx.drop_data);
            }

            binding_system(cx);

            // Return true if there are new events in the queue.
            cx.has_queued_events()
        } {}
    }
}

/// One dispatch borrows the application and restores its ambient native flags on every exit.
struct ModifierScope<'a> {
    cx: &'a mut Context,
    previous: Modifiers,
}

impl<'a> ModifierScope<'a> {
    fn new(cx: &'a mut Context, snapshot: Option<Modifiers>) -> Self {
        let previous = cx.modifiers;
        cx.modifiers = snapshot.unwrap_or(previous);
        Self { cx, previous }
    }

    fn context(&mut self) -> &mut Context {
        self.cx
    }
}

impl Drop for ModifierScope<'_> {
    fn drop(&mut self) {
        self.cx.modifiers = self.previous;
    }
}

fn clear_drop_state_for_drop_event(is_drop_event: bool, drop_data: &mut Option<DropData>) {
    if is_drop_event && drop_data.is_some() {
        *drop_data = None;
    }
}

fn is_keyboard_window_event(window_event: &WindowEvent) -> bool {
    matches!(
        window_event,
        WindowEvent::KeyDown(_, _)
            | WindowEvent::KeyUp(_, _)
            | WindowEvent::CharInput(_)
            | WindowEvent::ImeActivate(_)
            | WindowEvent::ImeCommit(_)
            | WindowEvent::ImePreedit(_, _)
            | WindowEvent::SetImeCursorArea(_, _)
    )
}

fn keyboard_event_lock_root(cx: &Context, event: &mut Event) -> Option<Entity> {
    let mut lock_root = None;

    event.map(|window_event: &WindowEvent, _| {
        if is_keyboard_window_event(window_event) {
            let candidate = cx.tree.lock_focus_within(cx.focused);
            if candidate != Entity::root() {
                lock_root = Some(candidate);
            }
        }
    });

    lock_root
}

fn visit_entity(cx: &mut EventContext, entity: Entity, event: &mut Event) {
    // Send event to models attached to the entity
    if let Some(ids) =
        cx.models.get(&entity).map(|models| models.keys().cloned().collect::<Vec<_>>())
    {
        for id in ids {
            if let Some(mut model) =
                cx.models.get_mut(&entity).and_then(|models| models.remove(&id))
            {
                cx.current = entity;

                model.event(cx, event);

                cx.models.get_mut(&entity).and_then(|models| models.insert(id, model));
            }
        }
    }

    // Return early if the event was consumed by a model
    if event.meta.consumed {
        return;
    }

    // Send event to the view attached to the entity
    if let Some(mut view) = cx.views.remove(&entity) {
        cx.current = entity;
        view.event(cx, event);

        cx.views.insert(entity, view);
    }
}

/// Update the internal state of the cx based on received window event and emit window event to relevant target.
fn internal_state_updates(cx: &mut Context, window_event: &WindowEvent, meta: &mut EventMeta) {
    cx.current = meta.target;

    match window_event {
        WindowEvent::Drop(drop_data) => {
            cx.drop_data = Some(drop_data.clone());
        }

        WindowEvent::MouseMove(x, y) => {
            if !x.is_nan() && !y.is_nan() {
                cx.mouse.previous_cursor_x = cx.mouse.cursor_x;
                cx.mouse.previous_cursor_y = cx.mouse.cursor_y;
                cx.mouse.cursor_x = *x;
                cx.mouse.cursor_y = *y;

                hover_system(cx, meta.origin);
                if cx.drop_data.is_some() || cx.drag_hovered != Entity::null() {
                    dispatch_drag_events(cx, *x, *y);
                }

                if let Some(drag_view) = cx.active_drag_view {
                    if cx.drop_data.is_some() {
                        position_drag_view(cx, drag_view, *x, *y);
                    } else {
                        hide_drag_view(cx, drag_view);
                        cx.active_drag_view = None;
                    }
                }

                mutate_direct_or_up(meta, cx.captured, cx.hovered, false);
            }

            // if cx.mouse.cursor_x != cx.mouse.previous_cursor_x
            //     || cx.mouse.cursor_y != cx.mouse.previous_cursor_y
            // {
            // }

            // if let Some(dropped_file) = cx.dropped_file.take() {
            //     emit_direct_or_up(
            //         cx,
            //         WindowEvent::DroppedFile(dropped_file),
            //         cx.captured,
            //         cx.hovered,
            //         true,
            //     );
            // }
        }
        WindowEvent::MouseDown(button) => {
            // do direct state-updates
            match button {
                MouseButton::Left => {
                    cx.mouse.left.state = MouseButtonState::Pressed;

                    cx.mouse.left.pos_down = (cx.mouse.cursor_x, cx.mouse.cursor_y);
                    cx.mouse.left.pressed = cx.hovered;
                    cx.triggered = cx.hovered;

                    let disabled = cx.style.disabled.get(cx.hovered).copied().unwrap_or_default();

                    if let Some(pseudo_classes) = cx.style.pseudo_classes.get_mut(cx.triggered)
                        && !disabled
                    {
                        pseudo_classes.set(PseudoClassFlags::ACTIVE, true);
                        cx.needs_restyle(cx.triggered);
                    }
                    let focusable = cx
                        .style
                        .abilities
                        .get(cx.hovered)
                        .filter(|abilities| abilities.contains(Abilities::FOCUSABLE))
                        .is_some();

                    // Reset drag data
                    cx.drop_data = None;
                    cx.drag_hovered = Entity::null();
                    if let Some(drag_view) = cx.active_drag_view.take() {
                        hide_drag_view(cx, drag_view);
                    }

                    cx.with_current(if focusable { cx.hovered } else { cx.focused }, |cx| {
                        cx.focus_with_visibility(false)
                    });
                }
                MouseButton::Right => {
                    cx.mouse.right.state = MouseButtonState::Pressed;
                    cx.mouse.right.pos_down = (cx.mouse.cursor_x, cx.mouse.cursor_y);
                    cx.mouse.right.pressed = cx.hovered;
                }
                MouseButton::Middle => {
                    cx.mouse.middle.state = MouseButtonState::Pressed;
                    cx.mouse.middle.pos_down = (cx.mouse.cursor_x, cx.mouse.cursor_y);
                    cx.mouse.middle.pressed = cx.hovered;
                }
                _ => {}
            }

            // emit trigger events
            if matches!(button, MouseButton::Left) {
                emit_direct_or_up(
                    cx,
                    WindowEvent::PressDown { mouse: true },
                    cx.captured,
                    cx.triggered,
                    true,
                );
            }

            // track double/triple -click
            let new_click_time = Instant::now();
            let click_duration = new_click_time - cx.click_time;
            let new_click_pos = (cx.mouse.cursor_x, cx.mouse.cursor_y);
            let double_click_interval = cx.environment().double_click_interval;
            if click_duration <= double_click_interval
                && new_click_pos == cx.click_pos
                && *button == cx.click_button
            {
                if cx.clicks <= 2 {
                    cx.clicks += 1;
                    let event = if cx.clicks == 3 {
                        WindowEvent::MouseTripleClick(*button)
                    } else {
                        WindowEvent::MouseDoubleClick(*button)
                    };
                    meta.consume();
                    emit_direct_or_up(cx, event, cx.captured, cx.hovered, true);
                }
            } else {
                cx.clicks = 1;
            }
            cx.click_time = new_click_time;
            cx.click_pos = new_click_pos;
            cx.click_button = *button;
            mutate_direct_or_up(meta, cx.captured, cx.hovered, true);
        }
        WindowEvent::MouseUp(button) => {
            let had_drop_data = cx.drop_data.is_some();

            if let Some(drag_view) = cx.active_drag_view.take() {
                hide_drag_view(cx, drag_view);
            }

            match button {
                MouseButton::Left => {
                    cx.mouse.left.pos_up = (cx.mouse.cursor_x, cx.mouse.cursor_y);
                    cx.mouse.left.released = cx.hovered;
                    cx.mouse.left.state = MouseButtonState::Released;
                }
                MouseButton::Right => {
                    cx.mouse.right.pos_up = (cx.mouse.cursor_x, cx.mouse.cursor_y);
                    cx.mouse.right.released = cx.hovered;
                    cx.mouse.right.state = MouseButtonState::Released;
                }
                MouseButton::Middle => {
                    cx.mouse.middle.pos_up = (cx.mouse.cursor_x, cx.mouse.cursor_y);
                    cx.mouse.middle.released = cx.hovered;
                    cx.mouse.middle.state = MouseButtonState::Released;
                }
                _ => {}
            }

            if matches!(button, MouseButton::Left) {
                if cx.hovered == cx.triggered {
                    let disabled = cx.style.disabled.get(cx.hovered).copied().unwrap_or_default();

                    if !disabled {
                        emit_direct_or_up(
                            cx,
                            WindowEvent::Press { mouse: true },
                            cx.captured,
                            cx.triggered,
                            true,
                        );
                    }
                }

                if let Some(pseudo_classes) = cx.style.pseudo_classes.get_mut(cx.triggered) {
                    pseudo_classes.set(PseudoClassFlags::ACTIVE, false);
                }

                cx.needs_restyle(cx.triggered);

                cx.triggered = Entity::null();
            }

            if had_drop_data {
                let drop_data = cx.drop_data.take();

                // Dispatch Drop to the hovered drop target.
                if cx.drag_hovered != Entity::null() {
                    if let Some(data) = drop_data {
                        cx.send_event(Event::new(WindowEvent::Drop(data)).target(cx.drag_hovered));
                    }

                    // Drag is ending, so notify the last hovered drop target that the pointer left.
                    cx.send_event(Event::new(WindowEvent::DragLeave).target(cx.drag_hovered));
                }
                cx.drag_hovered = Entity::null();
            }
            // Always route MouseUp through the captured entity (the drag source) so it
            // receives the release and can reset its dragging state via DragModel::MouseUp.
            // Capture is cleared by DragModel calling cx.release(). Drop and DragLeave are
            // already queued to drag_hovered and will fire on the next event cycle.
            mutate_direct_or_up(meta, cx.captured, cx.hovered, true);
        }
        WindowEvent::MouseScroll(_, _) | WindowEvent::MouseScrollPixels(_, _) => {
            meta.target = cx.hovered;
        }
        WindowEvent::KeyDown(code, _) => {
            meta.target = cx.focused;

            #[cfg(debug_assertions)]
            if *code == Code::KeyP && cx.modifiers.ctrl() {
                for entity in TreeIterator::full(&cx.tree) {
                    if let Some(models) = cx.models.get(&entity)
                        && !models.is_empty()
                    {
                        debug!("Models for {}", entity);
                        for (_, model) in models.iter() {
                            debug!("M: {:?}", model.name())
                        }
                    }
                }
            }

            #[cfg(debug_assertions)]
            if *code == Code::KeyI {
                debug!("Entity tree");
                let (tree, views, cache) = (&cx.tree, &cx.views, &cx.cache);
                let has_next_sibling = |entity| tree.get_next_sibling(entity).is_some();
                let root_indents = |entity: Entity| {
                    let parent_iter = ParentIterator::new(tree, Some(entity));
                    parent_iter
                        .skip(1)
                        .collect::<Vec<_>>()
                        .into_iter()
                        .rev()
                        .skip(1)
                        .map(|entity| if has_next_sibling(entity) { "│   " } else { "    " })
                        .collect::<String>()
                };
                let local_idents =
                    |entity| if has_next_sibling(entity) { "├── " } else { "└── " };
                let indents = |entity| root_indents(entity) + local_idents(entity);

                for entity in TreeIterator::full(tree).skip(1) {
                    if let Some(element_name) = views.get(&entity).and_then(|view| view.element()) {
                        let w = cache.get_bounds(entity).w;
                        let h = cache.get_bounds(entity).h;
                        let classes = cx.style.classes.get(entity);
                        let mut class_names = String::new();
                        if let Some(classes) = classes {
                            for class in classes.iter() {
                                class_names += &format!(".{}", class);
                            }
                        }
                        println!(
                            "{}{} {}{} [x: {} y: {} w: {} h: {}]",
                            indents(entity),
                            entity,
                            element_name,
                            class_names,
                            cache.get_bounds(entity).x,
                            cache.get_bounds(entity).y,
                            if w == f32::MAX { "inf".to_string() } else { w.to_string() },
                            if h == f32::MAX { "inf".to_string() } else { h.to_string() },
                        );
                    }
                }
            }

            #[cfg(debug_assertions)]
            if *code == Code::KeyS
                && cx.modifiers == Modifiers::CTRL | Modifiers::SHIFT | Modifiers::ALT
            {
                use crate::systems::compute_element_hash;
                use vizia_style::selectors::bloom::BloomFilter;

                let mut filter = BloomFilter::default();
                compute_element_hash(cx.hovered, &cx.tree, &cx.style, &mut filter);
                let result = compute_matched_rules(cx.hovered, &cx.style, &cx.tree, &filter);

                let entity = cx.hovered;
                debug!(
                    "/* Matched rules for Entity: {} Parent: {:?} View: {} posx: {} posy: {} width: {} height: {}",
                    entity,
                    entity.parent(&cx.tree),
                    cx.views
                        .get(&entity)
                        .map_or("<None>", |view| view.element().unwrap_or("<Unnamed>")),
                    cx.cache.get_posx(entity),
                    cx.cache.get_posy(entity),
                    cx.cache.get_width(entity),
                    cx.cache.get_height(entity)
                );
                for rule in result.into_iter() {
                    for selectors in cx.style.rules.iter() {
                        if *selectors.0 == rule.0 {
                            debug!("{:?}", selectors.1.selector);
                        }
                    }
                }
            }

            #[cfg(debug_assertions)]
            if *code == Code::KeyT
                && cx.modifiers == Modifiers::CTRL | Modifiers::SHIFT | Modifiers::ALT
            {
                // debug!("Loaded font face info:");
                // for face in cx.text_context.font_system().db().faces() {
                //     debug!(
                //         "family: {:?}\npost_script_name: {:?}\nstyle: {:?}\nweight: {:?}\nstretch: {:?}\nmonospaced: {:?}\n",
                //         face.families,
                //         face.post_script_name,
                //         face.style,
                //         face.weight,
                //         face.stretch,
                //         face.monospaced,
                //     );
                // }
            }

            if *code == Code::F5 {
                EventContext::new(cx).reload_styles().unwrap();
            }

            if *code == Code::Tab {
                if cx.ime_state.is_composing() {
                    return;
                }

                let lock_focus_to = cx.tree.lock_focus_within(cx.focused);

                // If the locked subtree contains no navigatable items (e.g. a menu popup
                // where items are focusable but not navigatable), fall back to global
                // navigation so Tab can escape the lock. Dialog boxes with navigatable
                // items inside are unaffected.
                let effective_lock = if lock_focus_to != Entity::root()
                    && !TreeIterator::full(&cx.tree)
                        .any(|node| is_navigatable(&cx.tree, &cx.style, node, lock_focus_to))
                {
                    Entity::root()
                } else {
                    lock_focus_to
                };

                if cx.modifiers.shift() {
                    let prev_focused = if let Some(prev_focused) =
                        focus_backward(&cx.tree, &cx.style, cx.focused, effective_lock)
                    {
                        prev_focused
                    } else {
                        TreeIterator::full(&cx.tree)
                            .rfind(|node| {
                                is_navigatable(&cx.tree, &cx.style, *node, effective_lock)
                            })
                            .unwrap_or(Entity::root())
                    };

                    if prev_focused != cx.focused {
                        cx.set_focus_pseudo_classes(cx.focused, false, true);
                        cx.set_focus_pseudo_classes(prev_focused, true, true);
                        cx.send_event(
                            Event::new(WindowEvent::FocusOut)
                                .target(cx.focused)
                                .origin(Entity::root()),
                        );
                        cx.send_event(
                            Event::new(WindowEvent::FocusIn)
                                .target(prev_focused)
                                .origin(Entity::root()),
                        );
                        cx.send_event(
                            Event::new(ScrollEvent::ScrollToView(prev_focused))
                                .target(prev_focused)
                                .origin(Entity::root()),
                        );

                        cx.focused = prev_focused;

                        if let Some(pseudo_classes) = cx.style.pseudo_classes.get_mut(cx.triggered)
                        {
                            pseudo_classes.set(PseudoClassFlags::ACTIVE, false);
                            cx.needs_restyle(cx.triggered);
                        }
                        cx.triggered = Entity::null();
                    }
                } else {
                    let next_focused = if let Some(next_focused) =
                        focus_forward(&cx.tree, &cx.style, cx.focused, effective_lock)
                    {
                        next_focused
                    } else {
                        TreeIterator::full(&cx.tree)
                            .find(|node| is_navigatable(&cx.tree, &cx.style, *node, effective_lock))
                            .unwrap_or(Entity::root())
                    };

                    if next_focused != cx.focused {
                        cx.set_focus_pseudo_classes(cx.focused, false, true);
                        cx.set_focus_pseudo_classes(next_focused, true, true);
                        cx.send_event(
                            Event::new(WindowEvent::FocusOut)
                                .target(cx.focused)
                                .origin(Entity::root()),
                        );
                        cx.send_event(
                            Event::new(WindowEvent::FocusIn)
                                .target(next_focused)
                                .origin(Entity::root()),
                        );
                        cx.send_event(
                            Event::new(ScrollEvent::ScrollToView(next_focused))
                                .target(next_focused)
                                .origin(Entity::root()),
                        );

                        cx.focused = next_focused;

                        if let Some(pseudo_classes) = cx.style.pseudo_classes.get_mut(cx.triggered)
                        {
                            pseudo_classes.set(PseudoClassFlags::ACTIVE, false);
                            cx.needs_restyle(cx.triggered);
                        }
                        cx.triggered = Entity::null();
                    }
                }
            }

            if matches!(*code, Code::Enter | Code::NumpadEnter | Code::Space) {
                cx.triggered = cx.focused;
                if let Some(pseudo_classes) = cx.style.pseudo_classes.get_mut(cx.triggered) {
                    pseudo_classes.set(PseudoClassFlags::ACTIVE, true);
                }
                cx.with_current(cx.focused, |cx| cx.emit(WindowEvent::PressDown { mouse: false }));
            }
        }
        WindowEvent::KeyUp(code, _) => {
            meta.target = cx.focused;
            if matches!(code, Code::Enter | Code::NumpadEnter | Code::Space) {
                if cx.focused == cx.triggered {
                    cx.with_current(cx.triggered, |cx| {
                        cx.emit(WindowEvent::Press { mouse: false })
                    });
                }
                if let Some(pseudo_classes) = cx.style.pseudo_classes.get_mut(cx.triggered) {
                    pseudo_classes.set(PseudoClassFlags::ACTIVE, false);
                }
                cx.needs_restyle(cx.triggered);
                cx.triggered = Entity::null();
            }
        }
        WindowEvent::CharInput(_) => {
            meta.target = cx.focused;
        }
        WindowEvent::ImeActivate(_) => {
            meta.target = cx.focused;
        }
        WindowEvent::ImeCommit(_) => {
            meta.target = cx.focused;
        }
        WindowEvent::ImePreedit(_, _) => {
            meta.target = cx.focused;
        }
        WindowEvent::SetImeCursorArea(_, _) => {
            meta.target = cx.focused;
        }
        WindowEvent::WindowFocused(is_focused) => {
            let focused = cx.focused;
            let has = |cx: &Context, flag| {
                cx.style.pseudo_classes.get(focused).is_some_and(|classes| classes.contains(flag))
            };
            if *is_focused {
                // A view focused while the window was unfocused already has the visibility it
                // was focused with.
                if !has(cx, PseudoClassFlags::FOCUS) {
                    let focus_visible = cx.focus_visible_before_window_blur;
                    cx.set_focus_pseudo_classes(focused, true, focus_visible);
                }
                cx.style.needs_access_update(cx.focused);
                cx.needs_restyle(cx.focused);
                cx.needs_redraw(cx.focused);
            } else {
                // A repeated loss finds the classes already cleared, so keep what the first saw.
                if has(cx, PseudoClassFlags::FOCUS) {
                    cx.focus_visible_before_window_blur = has(cx, PseudoClassFlags::FOCUS_VISIBLE);
                }
                cx.set_focus_pseudo_classes(cx.focused, false, true);
                cx.needs_restyle(cx.focused);

                cx.send_event(
                    Event::new(WindowEvent::FocusVisibility(false))
                        .target(cx.focused)
                        .origin(Entity::root()), //.propagate(Propagation::Direct),
                );

                cx.send_event(
                    Event::new(WindowEvent::MouseOut).target(cx.hovered).origin(Entity::root()), // .propagate(Propagation::Direct),
                );
            }
        }
        WindowEvent::MouseEnter => {
            cx.set_pseudo_class(meta.origin, PseudoClassFlags::OVER, true);
        }
        WindowEvent::MouseLeave => {
            cx.set_pseudo_class(meta.origin, PseudoClassFlags::OVER, false);

            let hovered = cx.hovered;
            let ancestors = LayoutParentIterator::new(&cx.tree, hovered).collect::<Vec<_>>();
            for ancestor in ancestors {
                cx.set_pseudo_class(ancestor, PseudoClassFlags::HOVER, false);
            }

            cx.hovered = Entity::null();

            // Let the view that lost hover know, as the hover system does when the cursor moves
            // between views, so things like tooltips close when the cursor leaves the window.
            if cx.entity_manager.is_alive(hovered) {
                cx.send_event(Event::new(WindowEvent::MouseOut).target(hovered));
            }
        }

        _ => {}
    }
}

fn position_drag_view(cx: &mut Context, drag_view: Entity, x: f32, y: f32) {
    if !cx.entity_manager.is_alive(drag_view) {
        cx.active_drag_view = None;
        return;
    }

    let left = cx.style.physical_to_logical(drag_view, x);
    let top = cx.style.physical_to_logical(drag_view, y);

    cx.with_current(drag_view, |cx| {
        let mut ex = EventContext::new(cx);
        ex.set_display(Display::Flex);
        ex.set_left(Units::Pixels(left));
        ex.set_top(Units::Pixels(top));
    });
}

fn hide_drag_view(cx: &mut Context, drag_view: Entity) {
    if !cx.entity_manager.is_alive(drag_view) {
        return;
    }

    cx.with_current(drag_view, |cx| {
        let mut ex = EventContext::new(cx);
        ex.set_display(Display::None);
    });
}

fn dispatch_drag_events(cx: &mut Context, x: f32, y: f32) {
    if cx.drop_data.is_some() {
        let hovered = cx.hovered;

        if hovered != cx.drag_hovered {
            if cx.drag_hovered != Entity::null() {
                cx.send_event(Event::new(WindowEvent::DragLeave).target(cx.drag_hovered));
            }

            if hovered != Entity::null() {
                cx.send_event(Event::new(WindowEvent::DragEnter).target(hovered));
            }

            cx.drag_hovered = hovered;
        }

        if hovered != Entity::null() {
            cx.send_event(Event::new(WindowEvent::DragMove(x, y)).target(hovered));
        }
    } else if cx.drag_hovered != Entity::null() {
        cx.send_event(Event::new(WindowEvent::DragLeave).target(cx.drag_hovered));
        cx.drag_hovered = Entity::null();
    }
}

/// The view a file drag from the OS last entered in a window, and what the drag last carried.
pub(crate) struct FileDragHover {
    /// The entered view followed by its ancestors up to the window.
    path: Vec<Entity>,
    files: Vec<PathBuf>,
    position: Option<(f32, f32)>,
}

impl FileDragHover {
    /// Sends a leave to the view the drag entered, or the closest of its ancestors that's still
    /// alive when the leave is delivered, with the paths and position the drag last had when the
    /// backend doesn't give them.
    fn leave(
        self,
        cx: &mut Context,
        window: Entity,
        files: Vec<PathBuf>,
        position: Option<(f32, f32)>,
    ) {
        let files = if files.is_empty() { self.files } else { files };
        let position = position.or(self.position);
        let leave = FileDragEvent { phase: FileDragPhase::Leave, files, position };
        send_file_drag(cx, window, &self.path, leave);
    }
}

fn route_file_drag(cx: &mut Context, window: Entity, drag: FileDragEvent) {
    let hover = cx.file_drag_hover.remove(&window);
    if !cx.windows.contains_key(&window) {
        return;
    }

    if drag.phase == FileDragPhase::Leave {
        if let Some(hover) = hover {
            hover.leave(cx, window, drag.files, drag.position);
        }
        return;
    }

    // With a position the drag goes to the view under it, otherwise to the window.
    let target = drag.position.map_or(window, |position| file_drag_target(cx, window, position));
    let path = target
        .parent_iter(&cx.tree)
        .take_while(|&entity| entity != window)
        .chain(std::iter::once(window))
        .collect::<Vec<_>>();

    // Moving onto another view, including by dropping on it, leaves the old one and enters the
    // new one.
    match hover {
        Some(hover) if hover.path == path => {}
        hover => {
            if let Some(hover) = hover {
                hover.leave(cx, window, Vec::new(), None);
            }
            let enter = FileDragEvent { phase: FileDragPhase::Enter, ..drag.clone() };
            send_file_drag(cx, window, &path, enter);
        }
    }

    if drag.phase != FileDragPhase::Enter {
        send_file_drag(cx, window, &path, drag.clone());
    }

    let FileDragEvent { phase, files, position } = drag;
    let hover = FileDragHover { path, files, position };
    if phase == FileDragPhase::Drop {
        // A drop clears the hover.
        hover.leave(cx, window, Vec::new(), None);
    } else {
        cx.file_drag_hover.insert(window, hover);
    }
}

/// A file drag event on its way to the first view on its path, a view and its ancestors up to the
/// window, that's still alive when it's delivered.
struct RoutedFileDrag {
    path: Vec<Entity>,
    event: WindowEvent,
}

/// Unwraps a routed file drag for the first view on its path that's still alive, so a view removed
/// between routing and delivery doesn't take the event with it. Returns `false` if none are left.
fn resolve_routed_file_drag(cx: &Context, event: &mut Event) -> bool {
    if !event.message.as_ref().is_some_and(|message| message.is::<RoutedFileDrag>()) {
        return true;
    }

    let routed = event.message.take().and_then(|message| message.downcast::<RoutedFileDrag>().ok());
    let Some(routed) = routed else {
        return false;
    };
    let Some(&target) = routed.path.iter().find(|&&entity| cx.entity_manager.is_alive(entity))
    else {
        return false;
    };

    event.meta.target = target;
    event.message = Some(Box::new(routed.event));
    true
}

/// Sends a file drag phase along a path, followed by the matching drag and drop event so the drag
/// and drop modifiers fire for it too.
fn send_file_drag(cx: &mut Context, window: Entity, path: &[Entity], drag: FileDragEvent) {
    let followed_by = match drag.phase {
        FileDragPhase::Enter => Some(WindowEvent::DragEnter),
        FileDragPhase::Move => drag.position.map(|(x, y)| WindowEvent::DragMove(x, y)),
        FileDragPhase::Leave => Some(WindowEvent::DragLeave),
        FileDragPhase::Drop => Some(WindowEvent::Drop(DropData::Files(drag.files.clone()))),
    };

    for event in std::iter::once(WindowEvent::FileDrag(drag)).chain(followed_by) {
        let routed = RoutedFileDrag { path: path.to_vec(), event };
        cx.send_event(Event::new(routed).target(path[0]).origin(window).propagate(Propagation::Up));
    }
}

fn mutate_direct_or_up(meta: &mut EventMeta, direct: Entity, up: Entity, root: bool) {
    if direct != Entity::null() {
        meta.target = direct;
        meta.propagation = Propagation::Direct;
    } else if up != Entity::root() || root {
        meta.target = up;
        meta.propagation = Propagation::Up;
    } else {
        meta.consume();
    }
}

fn emit_direct_or_up<M: Any>(cx: &mut Context, message: M, direct: Entity, up: Entity, root: bool) {
    let mut event = Event::new(message);
    mutate_direct_or_up(&mut event.meta, direct, up, root);
    cx.emit_custom(event);
}

#[cfg(test)]
mod tests {
    use crate::context::backend::BackendContext;
    use crate::context::{Context, InternalEvent, WindowState};
    use crate::events::{Event, EventManager, Propagation};
    use crate::prelude::*;
    use std::cell::RefCell;
    use std::path::PathBuf;
    use std::rc::Rc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use vizia_id::GenerationalId;
    use vizia_storage::TreeIterator;

    #[derive(Clone, Copy, Debug)]
    struct Derived;

    #[test]
    fn queued_hover_refresh_preserves_newer_cursor_position() {
        let mut context = Context::default();
        context.windows.insert(Entity::root(), WindowState::default());
        context.mouse.cursor_x = 537.0;
        context.mouse.cursor_y = 97.0;
        let refresh = Event::new(InternalEvent::RefreshHover)
            .target(Entity::root())
            .origin(Entity::root())
            .propagate(Propagation::Up);
        context.send_event(
            Event::new(WindowEvent::MouseMove(542.0, 433.0))
                .target(Entity::root())
                .origin(Entity::root())
                .propagate(Propagation::Up),
        );
        context.send_event(refresh);

        EventManager::new().flush_events(&mut context, |_| {});

        assert_eq!(context.mouse.cursor_x, 542.0);
        assert_eq!(context.mouse.cursor_y, 433.0);
        assert_eq!(context.mouse.previous_cursor_x, 537.0);
        assert_eq!(context.mouse.previous_cursor_y, 97.0);
    }

    #[test]
    fn queued_ui_input_and_derived_events_keep_their_modifier_context() {
        let seen = Rc::new(RefCell::new(Vec::new()));
        let record = seen.clone();
        let mut cx = BackendContext::new(Context::new());
        cx.0.windows.insert(Entity::root(), Default::default());
        cx.0.add_global_listener(move |cx, event| {
            event.map(|event: &WindowEvent, _| {
                let kind = match event {
                    WindowEvent::KeyDown(_, _) => Some("key"),
                    WindowEvent::KeyUp(_, _) => Some("release"),
                    WindowEvent::MouseDown(_) => Some("click"),
                    WindowEvent::PressDown { .. } => Some("press-down"),
                    _ => None,
                };
                if let Some(kind) = kind {
                    record.borrow_mut().push((kind, *cx.modifiers()));
                }
                if matches!(event, WindowEvent::KeyDown(_, _)) {
                    cx.emit(Derived);
                }
            });
            event.map(|_: &Derived, _| record.borrow_mut().push(("derived", *cx.modifiers())));
        });
        *cx.modifiers() = Modifiers::CTRL | Modifiers::SHIFT;
        cx.emit_origin(WindowEvent::KeyDown(Code::ArrowLeft, None));
        cx.emit_window_event(Entity::root(), WindowEvent::MouseDown(MouseButton::Left));
        *cx.modifiers() = Modifiers::empty();
        cx.emit_origin(WindowEvent::KeyUp(Code::ShiftLeft, None));
        EventManager::new().flush_events(&mut cx.0, |_| {});
        assert_eq!(
            *seen.borrow(),
            [
                ("key", Modifiers::CTRL | Modifiers::SHIFT),
                ("click", Modifiers::CTRL | Modifiers::SHIFT),
                ("release", Modifiers::empty()),
                ("derived", Modifiers::CTRL | Modifiers::SHIFT),
                ("press-down", Modifiers::CTRL | Modifiers::SHIFT),
            ]
        );
        assert_eq!(*cx.modifiers(), Modifiers::empty());
    }

    #[test]
    fn consumed_input_restores_the_ambient_modifier_context() {
        let seen = Rc::new(RefCell::new(Vec::new()));
        let record = seen.clone();
        let mut cx = Context::new();
        let entity = Element::new(&mut cx).entity();
        cx.with_current(entity, |cx| {
            cx.add_listener(move |_: &mut Element, cx, event| {
                event.map(|_: &Derived, meta| {
                    record.borrow_mut().push(*cx.modifiers());
                    meta.consume();
                });
            })
        });
        cx.modifiers = Modifiers::CTRL;
        cx.emit_to(entity, Derived);
        cx.modifiers = Modifiers::ALT;
        EventManager::new().flush_events(&mut cx, |_| {});
        assert_eq!(*seen.borrow(), [Modifiers::CTRL]);
        assert_eq!(cx.modifiers, Modifiers::ALT);
    }

    #[test]
    fn panicking_input_callback_restores_the_ambient_modifier_context() {
        let mut cx = Context::new();
        cx.add_global_listener(|cx, event| {
            event.map(|_: &Derived, _| {
                assert_eq!(*cx.modifiers(), Modifiers::SHIFT);
                panic!("modifier callback panic");
            });
        });
        cx.modifiers = Modifiers::SHIFT;
        cx.emit(Derived);
        cx.modifiers = Modifiers::ALT;
        let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            EventManager::new().flush_events(&mut cx, |_| {});
        }))
        .expect_err("the callback must panic");
        assert_eq!(panic.downcast_ref::<&str>(), Some(&"modifier callback panic"));
        assert_eq!(cx.modifiers, Modifiers::ALT);
    }

    #[test]
    fn forwarded_ui_event_preserves_its_snapshot_and_proxy_event_uses_ambient() {
        let mut source = Context::new();
        source.drain_events().for_each(drop);
        source.modifiers = Modifiers::SHIFT;
        source.emit(Derived);
        let forwarded = source.drain_events().next().unwrap();
        let mut cx = BackendContext::new(Context::new());
        let seen = Rc::new(RefCell::new(Vec::new()));
        let record = seen.clone();
        cx.0.add_global_listener(move |cx, event| {
            event.map(|_: &Derived, _| record.borrow_mut().push(*cx.modifiers()));
        });
        *cx.modifiers() = Modifiers::CTRL;
        cx.0.emit_custom(forwarded);
        let forwarded = cx.0.drain_events().next().unwrap();
        EventContext::new(&mut cx.0).emit_custom(forwarded);
        let forwarded = cx.0.drain_events().next().unwrap();
        cx.send_event(forwarded);
        // A proxy has no UI emission context, so its payload arrives with no UI snapshot.
        cx.send_event(crate::events::ProxyEvent::new(Derived).into_event());
        *cx.modifiers() = Modifiers::ALT;
        EventManager::new().flush_events(&mut cx.0, |_| {});
        assert_eq!(*seen.borrow(), [Modifiers::SHIFT, Modifiers::ALT]);
        assert_eq!(*cx.modifiers(), Modifiers::ALT);
    }

    #[test]
    fn queued_mouse_move_preserves_modifiers_for_every_hover_derivative() {
        let root = Entity::root();
        let mut cx = BackendContext::new(Context::new());
        cx.0.windows.insert(root, Default::default());
        cx.0.add_built_in_styles();
        let child = Element::new(&mut cx.0).width(Pixels(50.0)).height(Pixels(50.0)).entity();
        cx.set_window_size(root, 100.0, 100.0);
        cx.process_style_updates();
        cx.process_visual_updates();
        let seen = Rc::new(RefCell::new(Vec::new()));
        let record = seen.clone();
        cx.0.add_global_listener(move |cx, event| {
            event.map(|event: &WindowEvent, meta| {
                let kind = match event {
                    WindowEvent::MouseEnter => Some("enter"),
                    WindowEvent::MouseLeave => Some("leave"),
                    WindowEvent::MouseOver => Some("over"),
                    WindowEvent::MouseOut => Some("out"),
                    _ => None,
                };
                if let Some(kind) = kind {
                    record.borrow_mut().push((kind, meta.target, *cx.modifiers()));
                }
            });
        });
        *cx.modifiers() = Modifiers::SHIFT;
        cx.emit_origin(WindowEvent::MouseMove(25.0, 25.0));
        *cx.modifiers() = Modifiers::empty();
        cx.emit_origin(WindowEvent::KeyUp(Code::ShiftLeft, None));
        EventManager::new().flush_events(&mut cx.0, |_| {});
        assert_eq!(
            *seen.borrow(),
            [
                ("enter", child, Modifiers::SHIFT),
                ("leave", root, Modifiers::SHIFT),
                ("over", child, Modifiers::SHIFT),
                ("out", root, Modifiers::SHIFT),
            ]
        );
        assert_eq!(*cx.modifiers(), Modifiers::empty());
    }

    #[derive(Debug, PartialEq)]
    enum DragSeen {
        File(FileDragEvent),
        Enter,
        Move(f32, f32),
        Leave,
        Drop(Vec<PathBuf>),
        DropEntity(Entity),
    }

    type DragVisit = (&'static str, Entity, DragSeen);

    /// Records each file drag phase, and the drag and drop event that follows it, that reaches the
    /// view it's attached to, along with the view the event was sent to.
    struct DragRecorder(&'static str, Rc<RefCell<Vec<DragVisit>>>);

    impl Model for DragRecorder {
        fn event(&mut self, _cx: &mut EventContext, event: &mut Event) {
            event.map(|window_event: &WindowEvent, meta| {
                let seen = match window_event {
                    WindowEvent::FileDrag(drag) => DragSeen::File(drag.clone()),
                    WindowEvent::DragEnter => DragSeen::Enter,
                    WindowEvent::DragMove(x, y) => DragSeen::Move(*x, *y),
                    WindowEvent::DragLeave => DragSeen::Leave,
                    WindowEvent::Drop(DropData::Files(files)) => DragSeen::Drop(files.clone()),
                    WindowEvent::Drop(DropData::Id(entity)) => DragSeen::DropEntity(*entity),
                    _ => return,
                };
                self.1.borrow_mut().push((self.0, meta.target, seen));
            });
        }
    }

    fn record_drags(
        cx: &mut BackendContext,
        views: &[(&'static str, Entity)],
    ) -> Rc<RefCell<Vec<DragVisit>>> {
        let visits = Rc::new(RefCell::new(Vec::new()));
        for &(name, entity) in views {
            cx.with_current(entity, |cx| {
                DragRecorder(name, visits.clone()).build(cx);
            });
        }
        visits
    }

    fn files(names: &[&str]) -> Vec<PathBuf> {
        names.iter().map(PathBuf::from).collect()
    }

    fn file_drag(
        phase: FileDragPhase,
        files: &[PathBuf],
        position: Option<(f32, f32)>,
    ) -> FileDragEvent {
        FileDragEvent { phase, files: files.to_vec(), position }
    }

    /// A 100x50 window with two 50x50 views side by side.
    fn two_drop_zones() -> (BackendContext, Entity, Entity) {
        let root = Entity::root();
        let mut cx = BackendContext::new(Context::new());
        cx.0.windows.insert(root, Default::default());
        cx.0.add_built_in_styles();
        let left = Element::new(&mut cx.0)
            .position_type(PositionType::Absolute)
            .size(Pixels(50.0))
            .entity();
        let right = Element::new(&mut cx.0)
            .position_type(PositionType::Absolute)
            .left(Pixels(50.0))
            .size(Pixels(50.0))
            .entity();
        cx.set_window_size(root, 100.0, 50.0);
        cx.process_style_updates();
        cx.process_visual_updates();
        (cx, left, right)
    }

    fn send_file_drags(cx: &mut BackendContext, window: Entity, drags: Vec<FileDragEvent>) {
        for drag in drags {
            cx.emit_window_event(window, drag);
        }
        EventManager::new().flush_events(&mut cx.0, |_| {});
    }

    #[test]
    fn file_drag_enters_and_leaves_the_views_under_it() {
        use DragSeen::*;
        use FileDragPhase::{Drop as Dropped, Enter as Entered, Leave as Left, Move as Moved};

        let (mut cx, left, right) = two_drop_zones();
        let visits = record_drags(&mut cx, &[("left", left), ("right", right)]);
        let paths = files(&["one.txt", "two.txt", "three.txt"]);
        let drag = |phase, x, y| File(file_drag(phase, &paths, Some((x, y))));

        send_file_drags(
            &mut cx,
            Entity::root(),
            vec![
                file_drag(Entered, &paths, Some((10.0, 20.0))),
                file_drag(Moved, &paths, Some((20.0, 20.0))),
                file_drag(Moved, &paths, Some((60.0, 20.0))),
                // baseview's leave has no paths or position.
                file_drag(Left, &[], None),
                file_drag(Entered, &paths, Some((60.0, 20.0))),
                file_drag(Dropped, &paths, Some((70.0, 20.0))),
            ],
        );

        assert_eq!(
            *visits.borrow(),
            [
                ("left", left, drag(Entered, 10.0, 20.0)),
                ("left", left, Enter),
                ("left", left, drag(Moved, 20.0, 20.0)),
                ("left", left, Move(20.0, 20.0)),
                // Moving onto the other view leaves the first one where the drag last was.
                ("left", left, drag(Left, 20.0, 20.0)),
                ("left", left, Leave),
                ("right", right, drag(Entered, 60.0, 20.0)),
                ("right", right, Enter),
                ("right", right, drag(Moved, 60.0, 20.0)),
                ("right", right, Move(60.0, 20.0)),
                ("right", right, drag(Left, 60.0, 20.0)),
                ("right", right, Leave),
                ("right", right, drag(Entered, 60.0, 20.0)),
                ("right", right, Enter),
                // One drop with every path, then the hover is cleared where the drop was.
                ("right", right, drag(Dropped, 70.0, 20.0)),
                ("right", right, Drop(paths.clone())),
                ("right", right, drag(Left, 70.0, 20.0)),
                ("right", right, Leave),
            ]
        );

        // The mouse hover state is left alone.
        assert_eq!(cx.0.hovered, Entity::root());
        for view in [left, right] {
            let over = cx.0.style.pseudo_classes.get(view).copied().unwrap_or_default();
            assert!(!over.intersects(PseudoClassFlags::OVER | PseudoClassFlags::HOVER));
        }
        assert!(cx.0.drop_data.is_none());
    }

    #[test]
    fn file_drop_on_another_view_leaves_the_entered_one_first() {
        use DragSeen::*;
        use FileDragPhase::{Drop as Dropped, Enter as Entered, Leave as Left};

        let (mut cx, left, right) = two_drop_zones();
        let visits = record_drags(&mut cx, &[("left", left), ("right", right)]);
        let paths = files(&["one.txt"]);
        let drag = |phase, x, y| File(file_drag(phase, &paths, Some((x, y))));

        send_file_drags(
            &mut cx,
            Entity::root(),
            vec![
                file_drag(Entered, &paths, Some((10.0, 20.0))),
                file_drag(Dropped, &paths, Some((60.0, 20.0))),
            ],
        );

        assert_eq!(
            *visits.borrow(),
            [
                ("left", left, drag(Entered, 10.0, 20.0)),
                ("left", left, Enter),
                ("left", left, drag(Left, 10.0, 20.0)),
                ("left", left, Leave),
                ("right", right, drag(Entered, 60.0, 20.0)),
                ("right", right, Enter),
                ("right", right, drag(Dropped, 60.0, 20.0)),
                ("right", right, Drop(paths.clone())),
                ("right", right, drag(Left, 60.0, 20.0)),
                ("right", right, Leave),
            ]
        );
    }

    #[test]
    fn mouse_hover_still_marks_the_view_under_the_cursor() {
        let (mut cx, _, right) = two_drop_zones();

        dispatch(&mut cx, WindowEvent::MouseMove(60.0, 20.0));

        assert_eq!(cx.0.hovered, right);
        let classes = cx.0.style.pseudo_classes.get(right).copied().unwrap_or_default();
        assert!(classes.contains(PseudoClassFlags::OVER | PseudoClassFlags::HOVER));
    }

    /// Two windows under an application root that isn't a window, the way winit sets them up, each
    /// with a view in it.
    fn two_windows() -> (BackendContext, [Entity; 2], [Entity; 2]) {
        let mut cx = BackendContext::new(Context::new());
        let windows = [(); 2].map(|_| {
            let window = Element::new(&mut cx.0).entity();
            cx.0.tree.set_window(window, true);
            cx.0.windows.insert(window, Default::default());
            window
        });
        let views = windows.map(|window| cx.0.with_current(window, |cx| Element::new(cx).entity()));
        (cx, windows, views)
    }

    #[test]
    fn file_drag_without_a_position_goes_to_its_window_and_up() {
        use DragSeen::*;
        use FileDragPhase::{Drop as Dropped, Enter as Entered, Leave as Left};

        let app = Entity::root();
        let (mut cx, [first, second], [first_view, second_view]) = two_windows();
        let visits = record_drags(
            &mut cx,
            &[
                ("app", app),
                ("first", first),
                ("first view", first_view),
                ("second", second),
                ("second view", second_view),
            ],
        );
        let paths = files(&["one.txt", "two.txt", "three.txt"]);
        let drag = |phase| File(file_drag(phase, &paths, None));

        for (window, drag) in [
            (first, file_drag(Entered, &paths, None)),
            (second, file_drag(Entered, &paths, None)),
            (first, file_drag(Dropped, &paths, None)),
            (second, file_drag(Left, &[], None)),
        ] {
            cx.emit_window_event(window, drag);
        }
        EventManager::new().flush_events(&mut cx.0, |_| {});

        // Each window's drag reaches that window and bubbles up to the app, but never reaches
        // the views in the windows or the other window.
        assert_eq!(
            *visits.borrow(),
            [
                ("first", first, drag(Entered)),
                ("app", first, drag(Entered)),
                ("first", first, Enter),
                ("app", first, Enter),
                ("second", second, drag(Entered)),
                ("app", second, drag(Entered)),
                ("second", second, Enter),
                ("app", second, Enter),
                ("first", first, drag(Dropped)),
                ("app", first, drag(Dropped)),
                ("first", first, Drop(paths.clone())),
                ("app", first, Drop(paths.clone())),
                ("first", first, drag(Left)),
                ("app", first, drag(Left)),
                ("first", first, Leave),
                ("app", first, Leave),
                ("second", second, drag(Left)),
                ("app", second, drag(Left)),
                ("second", second, Leave),
                ("app", second, Leave),
            ]
        );
    }

    #[test]
    fn closing_a_window_forgets_its_file_drag() {
        let (mut cx, [first, second], _) = two_windows();
        let paths = files(&["one.txt"]);
        for window in [first, second] {
            cx.emit_window_event(window, file_drag(FileDragPhase::Enter, &paths, None));
        }
        EventManager::new().flush_events(&mut cx.0, |_| {});
        assert!(cx.0.file_drag_hover.contains_key(&first));

        cx.0.remove(first);
        assert!(!cx.0.file_drag_hover.contains_key(&first));
        assert!(cx.0.file_drag_hover.contains_key(&second));
    }

    #[test]
    fn in_app_drag_and_drop_is_unaffected_by_file_drags() {
        use DragSeen::*;

        let root = Entity::root();
        let mut cx = BackendContext::new(Context::new());
        cx.0.windows.insert(root, Default::default());
        cx.0.add_built_in_styles();
        let source = Element::new(&mut cx.0)
            .position_type(PositionType::Absolute)
            .size(Pixels(50.0))
            .on_drag(|ex| ex.set_drop_data(ex.current()))
            .entity();
        let zone = Element::new(&mut cx.0)
            .position_type(PositionType::Absolute)
            .left(Pixels(50.0))
            .size(Pixels(50.0))
            .entity();
        cx.set_window_size(root, 100.0, 50.0);
        cx.process_style_updates();
        cx.process_visual_updates();
        let visits = record_drags(&mut cx, &[("zone", zone)]);

        dispatch(&mut cx, WindowEvent::MouseMove(25.0, 25.0));
        dispatch(&mut cx, WindowEvent::MouseDown(MouseButton::Left));
        dispatch(&mut cx, WindowEvent::MouseMove(75.0, 25.0));
        dispatch(&mut cx, WindowEvent::MouseMove(80.0, 25.0));
        dispatch(&mut cx, WindowEvent::MouseUp(MouseButton::Left));

        assert_eq!(
            *visits.borrow(),
            [
                ("zone", zone, Enter),
                ("zone", zone, Move(80.0, 25.0)),
                ("zone", zone, DropEntity(source)),
                ("zone", zone, Leave),
            ]
        );
        assert!(cx.0.drop_data.is_none());
        assert!(cx.0.file_drag_hover.is_empty());
    }

    #[test]
    fn file_drag_without_a_position_at_first_moves_onto_a_view() {
        use DragSeen::*;
        use FileDragPhase::{Enter as Entered, Leave as Left, Move as Moved};

        let root = Entity::root();
        let (mut cx, left, _) = two_drop_zones();
        let visits = record_drags(&mut cx, &[("root", root), ("left", left)]);
        let paths = files(&["one.txt"]);
        let drag = |phase, position| File(file_drag(phase, &paths, position));
        let point = Some((10.0, 20.0));

        // On X11 the drag enters with no position, then moves.
        send_file_drags(
            &mut cx,
            root,
            vec![
                file_drag(Entered, &paths, None),
                file_drag(Moved, &paths, point),
                file_drag(Left, &[], None),
            ],
        );

        assert_eq!(
            *visits.borrow(),
            [
                ("root", root, drag(Entered, None)),
                ("root", root, Enter),
                ("root", root, drag(Left, None)),
                ("root", root, Leave),
                ("left", left, drag(Entered, point)),
                ("root", left, drag(Entered, point)),
                ("left", left, Enter),
                ("root", left, Enter),
                ("left", left, drag(Moved, point)),
                ("root", left, drag(Moved, point)),
                ("left", left, Move(10.0, 20.0)),
                ("root", left, Move(10.0, 20.0)),
                ("left", left, drag(Left, point)),
                ("root", left, drag(Left, point)),
                ("left", left, Leave),
                ("root", left, Leave),
            ]
        );
    }

    #[test]
    fn file_drag_leave_reaches_the_entered_view_after_the_view_under_it_is_removed() {
        let root = Entity::root();
        let mut cx = BackendContext::new(Context::new());
        cx.0.windows.insert(root, Default::default());
        cx.0.add_built_in_styles();
        let log = Arc::new(Mutex::new(Vec::new()));
        let (enter_log, leave_log) = (log.clone(), log.clone());
        let mut child = Entity::null();
        let zone = Element::new(&mut cx.0)
            .size(Pixels(80.0))
            .on_drag_enter(move |_| enter_log.lock().unwrap().push("enter"))
            .on_drag_leave(move |_| leave_log.lock().unwrap().push("leave"))
            .entity();
        cx.with_current(zone, |cx| child = Element::new(cx).size(Pixels(40.0)).entity());
        cx.set_window_size(root, 100.0, 100.0);
        cx.process_style_updates();
        cx.process_visual_updates();
        let visits = record_drags(&mut cx, &[("zone", zone)]);
        let paths = files(&["one.txt"]);

        send_file_drags(
            &mut cx,
            root,
            vec![file_drag(FileDragPhase::Enter, &paths, Some((10.0, 10.0)))],
        );
        cx.0.remove(child);
        visits.take();
        send_file_drags(&mut cx, root, vec![file_drag(FileDragPhase::Leave, &[], None)]);

        assert_eq!(*log.lock().unwrap(), ["enter", "leave"]);
        assert_eq!(
            visits.take(),
            [
                (
                    "zone",
                    zone,
                    DragSeen::File(file_drag(FileDragPhase::Leave, &paths, Some((10.0, 10.0))))
                ),
                ("zone", zone, DragSeen::Leave),
            ]
        );
    }

    #[test]
    fn file_drag_leave_reaches_the_zone_when_the_view_under_it_goes_before_delivery() {
        let root = Entity::root();
        let mut cx = BackendContext::new(Context::new());
        cx.0.windows.insert(root, Default::default());
        cx.0.add_built_in_styles();
        let log = Arc::new(Mutex::new(Vec::new()));
        let (enter_log, leave_log) = (log.clone(), log.clone());
        let show_child = Signal::new(true);
        let zone = Element::new(&mut cx.0)
            .size(Pixels(80.0))
            .on_drag_enter(move |_| enter_log.lock().unwrap().push("enter"))
            .on_drag_leave(move |_| leave_log.lock().unwrap().push("leave"))
            .entity();
        cx.with_current(zone, |cx| {
            Binding::new(cx, show_child, move |cx| {
                if show_child.get() {
                    Element::new(cx).size(Pixels(40.0));
                }
            });
        });
        cx.set_window_size(root, 100.0, 100.0);
        cx.process_style_updates();
        cx.process_visual_updates();

        let paths = files(&["one.txt"]);
        send_file_drags(
            &mut cx,
            root,
            vec![file_drag(FileDragPhase::Enter, &paths, Some((10.0, 10.0)))],
        );
        // The binding removes the view under the drag after the leave is routed to it, but
        // before the leave is delivered.
        show_child.set(false);
        send_file_drags(&mut cx, root, vec![file_drag(FileDragPhase::Leave, &[], None)]);

        assert_eq!(*log.lock().unwrap(), ["enter", "leave"]);
    }

    #[test]
    fn file_drop_reaches_on_drop_once_with_every_path() {
        let root = Entity::root();
        let mut cx = BackendContext::new(Context::new());
        cx.0.windows.insert(root, Default::default());
        cx.0.add_built_in_styles();
        let log = Arc::new(Mutex::new(Vec::new()));
        let record = || {
            let log = log.clone();
            move |entry: String| log.lock().unwrap().push(entry)
        };
        let (enter, moved, dropped, leave) = (record(), record(), record(), record());
        Element::new(&mut cx.0)
            .size(Pixels(50.0))
            .on_drag_enter(move |_| enter("enter".into()))
            .on_drag_move(move |_, x, y| moved(format!("move {x},{y}")))
            .on_drop(move |_, data| dropped(format!("drop {data:?}")))
            .on_drag_leave(move |_| leave("leave".into()));
        cx.set_window_size(root, 100.0, 100.0);
        cx.process_style_updates();
        cx.process_visual_updates();
        let paths = files(&["one.txt", "two.txt", "three.txt"]);

        send_file_drags(
            &mut cx,
            root,
            vec![
                file_drag(FileDragPhase::Enter, &paths, Some((10.0, 20.0))),
                file_drag(FileDragPhase::Move, &paths, Some((12.0, 20.0))),
                file_drag(FileDragPhase::Drop, &paths, Some((12.0, 20.0))),
            ],
        );

        assert_eq!(
            *log.lock().unwrap(),
            [
                "enter".to_string(),
                "move 12,20".to_string(),
                format!("drop {:?}", DropData::Files(paths)),
                "leave".to_string(),
            ]
        );
    }

    fn dispatch(cx: &mut BackendContext, event: WindowEvent) {
        cx.emit_window_event(Entity::root(), event);
        EventManager::new().flush_events(&mut cx.0, |_| {});
    }

    type MouseOutVisit = (Entity, Entity, Propagation, Modifiers);

    /// Records each `MouseOut` that reaches the view it's attached to.
    struct MouseOutRecorder(Rc<RefCell<Vec<MouseOutVisit>>>);

    impl Model for MouseOutRecorder {
        fn event(&mut self, cx: &mut EventContext, event: &mut Event) {
            event.map(|window_event: &WindowEvent, meta| {
                if matches!(window_event, WindowEvent::MouseOut) {
                    self.0.borrow_mut().push((
                        cx.current(),
                        meta.target,
                        meta.propagation,
                        *cx.modifiers(),
                    ));
                }
            });
        }
    }

    #[test]
    fn window_leave_bubbles_one_mouse_out_from_the_hovered_view() {
        let root = Entity::root();
        let mut cx = BackendContext::new(Context::new());
        cx.0.windows.insert(root, Default::default());
        cx.0.add_built_in_styles();
        let parent = Element::new(&mut cx.0).size(Pixels(80.0)).entity();
        let child = cx.0.with_current(parent, |cx| Element::new(cx).size(Pixels(50.0)).entity());
        cx.set_window_size(root, 100.0, 100.0);
        cx.process_style_updates();
        cx.process_visual_updates();
        let visits = Rc::new(RefCell::new(Vec::new()));
        for entity in [child, parent] {
            cx.with_current(entity, |cx| {
                MouseOutRecorder(visits.clone()).build(cx);
            });
        }
        let targets = Rc::new(RefCell::new(Vec::new()));
        let record = targets.clone();
        cx.0.add_global_listener(move |_, event| {
            event.map(|window_event: &WindowEvent, meta| {
                if matches!(window_event, WindowEvent::MouseOut) {
                    record.borrow_mut().push(meta.target);
                }
            });
        });
        let bubbled_from_child = |modifiers| {
            [child, parent].map(|view| (view, child, Propagation::Up, modifiers)).to_vec()
        };

        // Moving off the child inside the window.
        dispatch(&mut cx, WindowEvent::MouseMove(25.0, 25.0));
        assert_eq!(cx.0.hovered, child);
        visits.take();
        targets.take();
        *cx.modifiers() = Modifiers::CTRL;
        dispatch(&mut cx, WindowEvent::MouseMove(90.0, 90.0));
        assert_eq!(visits.take(), bubbled_from_child(Modifiers::CTRL));
        assert_eq!(targets.take(), [child]);

        // Leaving the window from the child sends the same event, once.
        dispatch(&mut cx, WindowEvent::MouseMove(25.0, 25.0));
        assert_eq!(cx.0.hovered, child);
        visits.take();
        targets.take();
        *cx.modifiers() = Modifiers::SHIFT;
        cx.emit_window_event(root, WindowEvent::MouseLeave);
        cx.emit_window_event(root, WindowEvent::MouseLeave);
        *cx.modifiers() = Modifiers::ALT;
        EventManager::new().flush_events(&mut cx.0, |_| {});
        assert_eq!(cx.0.hovered, Entity::null());
        assert_eq!(visits.take(), bubbled_from_child(Modifiers::SHIFT));
        assert_eq!(targets.take(), [child]);
        assert_eq!(*cx.modifiers(), Modifiers::ALT);

        // A hovered view that has since been removed gets nothing.
        dispatch(&mut cx, WindowEvent::MouseEnter);
        dispatch(&mut cx, WindowEvent::MouseMove(25.0, 25.0));
        assert_eq!(cx.0.hovered, child);
        cx.0.remove(child);
        visits.take();
        targets.take();
        dispatch(&mut cx, WindowEvent::MouseLeave);
        assert_eq!(cx.0.hovered, Entity::null());
        assert_eq!(visits.take(), []);
        assert_eq!(targets.take(), []);
    }

    fn tip(cx: &mut Context) -> Handle<'_, Tooltip> {
        Tooltip::new(cx, |cx| {
            Label::new(cx, "Tip");
        })
    }

    /// The views whose tooltips are open.
    fn open_tooltips(cx: &BackendContext) -> Vec<Entity> {
        TreeIterator::full(&cx.0.tree)
            .filter(|entity| {
                cx.0.views.get(entity).and_then(|view| view.element()) == Some("tooltip")
            })
            .filter_map(|tooltip| cx.0.tree.get_layout_parent(tooltip))
            .collect()
    }

    #[test]
    fn hover_tooltip_closes_when_the_pointer_leaves_the_window() {
        let root = Entity::root();
        let mut cx = BackendContext::new(Context::new());
        cx.0.windows.insert(root, Default::default());
        cx.0.add_built_in_styles();
        let hovered = Element::new(&mut cx.0).size(Pixels(50.0)).tooltip(tip).entity();
        let focused =
            Element::new(&mut cx.0).size(Pixels(50.0)).focusable(true).tooltip(tip).entity();
        cx.set_window_size(root, 100.0, 100.0);
        cx.process_style_updates();
        cx.process_visual_updates();

        // A tooltip shown for keyboard focus isn't about the cursor, so it should stay open.
        EventContext::new_with_current(&mut cx.0, focused).focus_with_visibility(true);
        EventManager::new().flush_events(&mut cx.0, |_| {});
        assert_eq!(open_tooltips(&cx), [focused]);

        dispatch(&mut cx, WindowEvent::MouseEnter);
        dispatch(&mut cx, WindowEvent::MouseMove(25.0, 25.0));
        assert_eq!(cx.0.hovered, hovered);
        assert_eq!(open_tooltips(&cx), [hovered, focused]);

        dispatch(&mut cx, WindowEvent::MouseLeave);
        assert_eq!(open_tooltips(&cx), [focused], "only the hover tooltip should close");
        assert_eq!(cx.focused(), focused);
    }

    /// A window with three views in a column that can be tabbed to and have tooltips.
    fn tooltip_views() -> (BackendContext, [Entity; 3]) {
        let root = Entity::root();
        let mut cx = BackendContext::new(Context::new());
        cx.0.windows.insert(root, Default::default());
        cx.0.add_built_in_styles();
        let views = [(); 3].map(|_| {
            Element::new(&mut cx.0)
                .size(Pixels(30.0))
                .focusable(true)
                .navigable(true)
                .tooltip(tip)
                .entity()
        });
        cx.set_window_size(root, 100.0, 100.0);
        cx.process_style_updates();
        cx.process_visual_updates();
        (cx, views)
    }

    #[test]
    fn window_focus_gain_does_not_reopen_the_keyboard_focus_tooltip() {
        let (mut cx, [view, ..]) = tooltip_views();
        focus(&mut cx, view, true);
        assert_eq!(open_tooltips(&cx), [view]);

        dispatch(&mut cx, WindowEvent::WindowFocused(false));
        assert_eq!(open_tooltips(&cx), []);

        dispatch(&mut cx, WindowEvent::WindowFocused(true));
        assert_eq!(cx.focused(), view);
        assert_eq!(open_tooltips(&cx), []);
    }

    #[test]
    fn tab_still_shows_the_tooltip_after_window_focus_comes_back() {
        let (mut cx, [view, next, _]) = tooltip_views();
        focus(&mut cx, view, true);
        dispatch(&mut cx, WindowEvent::WindowFocused(false));
        dispatch(&mut cx, WindowEvent::WindowFocused(true));

        dispatch(&mut cx, WindowEvent::KeyDown(Code::Tab, None));
        assert_eq!(cx.focused(), next);
        assert_eq!(open_tooltips(&cx), [next]);
    }

    #[test]
    fn hover_still_shows_the_tooltip_after_window_focus_comes_back() {
        let (mut cx, [view, _, hovered]) = tooltip_views();
        focus(&mut cx, view, true);
        dispatch(&mut cx, WindowEvent::WindowFocused(false));
        dispatch(&mut cx, WindowEvent::WindowFocused(true));

        dispatch(&mut cx, WindowEvent::MouseEnter);
        dispatch(&mut cx, WindowEvent::MouseMove(10.0, 70.0));
        assert_eq!(cx.0.hovered, hovered);
        assert_eq!(open_tooltips(&cx), [hovered]);
    }

    /// A window with a link in a rich label between two views that can be tabbed to. The link is a
    /// span nested in another one, and counts its presses.
    fn link_between_views(display: Display) -> (BackendContext, [Entity; 3], Arc<AtomicUsize>) {
        let mut cx = BackendContext::new(Context::new());
        cx.0.windows.insert(Entity::root(), Default::default());
        cx.0.add_built_in_styles();
        let presses = Arc::new(AtomicUsize::new(0));
        let link = std::cell::Cell::new(Entity::null());
        let before = Element::new(&mut cx.0).size(Pixels(20.0)).navigable(true).entity();
        Label::rich(&mut cx.0, "lead ", |cx| {
            TextSpan::new(cx, "outer ", |cx| {
                let presses = presses.clone();
                link.set(
                    TextSpan::new(cx, "link", |_| {})
                        .display(display)
                        .pointer_events(PointerEvents::Auto)
                        .navigable(true)
                        .on_press(move |_| {
                            presses.fetch_add(1, Ordering::Relaxed);
                        })
                        .entity(),
                );
            })
            .display(display);
        });
        let after = Element::new(&mut cx.0).size(Pixels(20.0)).navigable(true).entity();
        cx.set_window_size(Entity::root(), 200.0, 100.0);
        EventManager::new().flush_events(&mut cx.0, |_| {});
        cx.process_style_updates();
        cx.process_visual_updates();
        (cx, [before, link.get(), after], presses)
    }

    #[test]
    fn a_navigable_span_is_a_tab_stop_whatever_its_display() {
        for display in [Display::None, Display::Flex] {
            let (mut cx, views, _) = link_between_views(display);
            let mut tab = |modifiers| {
                *cx.modifiers() = modifiers;
                dispatch(&mut cx, WindowEvent::KeyDown(Code::Tab, None));
                // The style system moves focus off hidden views.
                cx.process_style_updates();
                EventManager::new().flush_events(&mut cx.0, |_| {});
                views.iter().position(|view| *view == cx.focused())
            };
            let forward = [(); 4].map(|_| tab(Modifiers::empty()));
            assert_eq!(forward, [Some(0), Some(1), Some(2), Some(0)], "tab, {display:?}");
            let backward = [(); 4].map(|_| tab(Modifiers::SHIFT));
            assert_eq!(backward, [Some(2), Some(1), Some(0), Some(2)], "shift+tab, {display:?}");
        }
    }

    #[test]
    fn a_span_in_a_hidden_label_is_not_a_tab_stop() {
        let (mut cx, views, _) = link_between_views(Display::Flex);
        let label = cx.0.tree.get_parent(views[1]).and_then(|outer| cx.0.tree.get_parent(outer));
        cx.0.style.display.insert(label.unwrap(), Display::None);
        cx.0.needs_relayout();
        cx.process_visual_updates();
        assert_eq!(cx.0.cache.get_bounds(views[2]).y, 20.0, "the label should take no space");

        for modifiers in [Modifiers::empty(), Modifiers::SHIFT] {
            *cx.modifiers() = modifiers;
            for _ in 0..3 {
                dispatch(&mut cx, WindowEvent::KeyDown(Code::Tab, None));
                assert_ne!(cx.focused(), views[1], "{modifiers:?}");
            }
        }
    }

    #[test]
    fn views_in_a_hidden_parent_are_not_tab_stops() {
        fn hidden(cx: &mut Context) {
            Label::rich(cx, "lead ", |cx| {
                TextSpan::new(cx, "link", |_| {}).navigable(true);
            })
            .display(Display::None);
            VStack::new(cx, |cx| {
                Element::new(cx).navigable(true);
            })
            .display(Display::None);
        }

        // Tab wraps around to the first view in the tree and shift+tab to the last, so there are
        // hidden ones at both ends.
        let mut cx = BackendContext::new(Context::new());
        cx.0.windows.insert(Entity::root(), Default::default());
        hidden(&mut cx.0);
        let first = Element::new(&mut cx.0).navigable(true).entity();
        let last = Element::new(&mut cx.0).navigable(true).entity();
        hidden(&mut cx.0);
        cx.process_style_updates();

        for modifiers in [Modifiers::empty(), Modifiers::SHIFT] {
            *cx.modifiers() = modifiers;
            cx.with_current(first, |cx| cx.focus());
            let stops = [(); 4].map(|_| {
                dispatch(&mut cx, WindowEvent::KeyDown(Code::Tab, None));
                // The style system moves focus off hidden views.
                cx.process_style_updates();
                EventManager::new().flush_events(&mut cx.0, |_| {});
                cx.focused()
            });
            assert_eq!(stops, [last, first, last, first], "{modifiers:?}");
        }
    }

    #[test]
    fn tab_moves_both_ways_inside_a_hidden_focus_lock() {
        let mut cx = BackendContext::new(Context::new());
        cx.0.windows.insert(Entity::root(), Default::default());
        let items = std::cell::Cell::new([Entity::null(); 3]);
        VStack::new(&mut cx.0, |cx| {
            items.set([(); 3].map(|_| {
                // A hidden view inside the lock is still skipped.
                VStack::new(cx, |cx| {
                    Element::new(cx).navigable(true);
                })
                .display(Display::None);
                Element::new(cx).navigable(true).entity()
            }));
        })
        .display(Display::None)
        .lock_focus_to_within();

        let [first, middle, last] = items.get();
        for (modifiers, expected) in [(Modifiers::empty(), last), (Modifiers::SHIFT, first)] {
            *cx.modifiers() = modifiers;
            cx.with_current(middle, |cx| cx.focus());
            dispatch(&mut cx, WindowEvent::KeyDown(Code::Tab, None));
            assert_eq!(cx.focused(), expected, "{modifiers:?}");
        }
    }

    #[test]
    fn focus_goes_to_the_window_when_a_page_is_hidden_with_its_dialog() {
        let mut cx = BackendContext::new(Context::new());
        cx.0.windows.insert(Entity::root(), Default::default());
        cx.0.add_stylesheet(".closed { display: none; }").unwrap();
        let closed = Signal::new(false);
        let items = std::cell::Cell::new([Entity::null(); 2]);
        VStack::new(&mut cx.0, |cx| {
            let button = Button::new(cx, |cx| Label::new(cx, "open")).entity();
            cx.with_current(button, |cx| cx.focus());
            VStack::new(cx, |cx| {
                items.set([button, Element::new(cx).navigable(true).entity()]);
            })
            .lock_focus_to_within();
        })
        .toggle_class("closed", closed);
        cx.process_style_updates();
        let [button, item] = items.get();
        assert_eq!(cx.focused(), item, "the dialog should have focus");

        closed.set(true);
        crate::systems::binding_system(&mut cx.0);
        cx.process_style_updates();
        assert_eq!(cx.focused(), Entity::root(), "the hidden button is {button:?}");
    }

    #[test]
    fn a_dialog_takes_focus_when_its_hidden_parent_is_shown_in_the_same_update() {
        let mut cx = BackendContext::new(Context::new());
        cx.0.windows.insert(Entity::root(), Default::default());
        cx.0.add_stylesheet(".overlay { display: none; } .overlay.open { display: flex; }")
            .unwrap();
        let open = Signal::new(false);
        let outside = Element::new(&mut cx.0).navigable(true).entity();
        let item = Rc::new(std::cell::Cell::new(Entity::null()));
        let first_shown = item.clone();
        VStack::new(&mut cx.0, move |cx| {
            Binding::new(cx, open, move |cx| {
                if open.get() {
                    let item = first_shown.clone();
                    VStack::new(cx, move |cx| {
                        VStack::new(cx, |cx| {
                            Element::new(cx).navigable(true);
                        })
                        .display(Display::None);
                        item.set(Element::new(cx).navigable(true).entity());
                        Element::new(cx).navigable(true);
                    })
                    .lock_focus_to_within();
                }
            });
        })
        .class("overlay")
        .toggle_class("open", open);
        cx.process_style_updates();
        cx.with_current(outside, |cx| cx.focus());

        // The dialog is built before the styles that show its parent are applied.
        open.set(true);
        for _ in 0..2 {
            crate::systems::binding_system(&mut cx.0);
            cx.process_style_updates();
            EventManager::new().flush_events(&mut cx.0, |_| {});
        }
        assert_ne!(item.get(), Entity::null(), "the dialog should be open");
        assert_eq!(cx.focused(), item.get());
    }

    #[test]
    fn a_menu_opens_on_its_first_shown_item() {
        let mut cx = BackendContext::new(Context::new());
        cx.0.windows.insert(Entity::root(), Default::default());
        let item = Rc::new(std::cell::Cell::new(Entity::null()));
        let first_shown = item.clone();
        let menu = Submenu::new(
            &mut cx.0,
            |cx| Label::new(cx, "menu"),
            move |cx| {
                Label::rich(cx, "lead ", |cx| {
                    TextSpan::new(cx, "link", |_| {}).focusable(true);
                })
                .display(Display::None);
                first_shown.set(Element::new(cx).focusable(true).entity());
            },
        )
        .entity();
        cx.with_current(menu, |cx| cx.focus());

        dispatch(&mut cx, WindowEvent::KeyDown(Code::ArrowDown, None));
        crate::systems::binding_system(&mut cx.0);
        assert_ne!(item.get(), Entity::null(), "the menu should be open");
        assert_eq!(cx.focused(), item.get());
    }

    #[test]
    fn arrow_keys_move_between_the_links_in_a_menu() {
        for display in [Display::None, Display::Flex] {
            let mut cx = BackendContext::new(Context::new());
            cx.0.windows.insert(Entity::root(), Default::default());
            let links = Rc::new(RefCell::new(Vec::new()));
            let spans = links.clone();
            let menu = Submenu::new(
                &mut cx.0,
                |cx| Label::new(cx, "menu"),
                move |cx| {
                    let spans = spans.clone();
                    Label::rich(cx, "lead ", move |cx| {
                        for text in ["first", "second"] {
                            let span = TextSpan::new(cx, text, |_| {});
                            let span = span.display(display).focusable(true).entity();
                            spans.borrow_mut().push(span);
                        }
                    });
                },
            )
            .entity();
            cx.with_current(menu, |cx| cx.focus());

            // The first press opens the menu.
            let stops = [(); 3].map(|_| {
                dispatch(&mut cx, WindowEvent::KeyDown(Code::ArrowDown, None));
                crate::systems::binding_system(&mut cx.0);
                cx.process_style_updates();
                EventManager::new().flush_events(&mut cx.0, |_| {});
                links.borrow().iter().position(|link| *link == cx.focused())
            });
            assert_eq!(stops, [Some(0), Some(1), Some(0)], "{display:?}");
        }
    }

    #[test]
    fn a_navigable_span_keeps_focus_after_a_click_and_is_pressed_with_the_keyboard() {
        for display in [Display::None, Display::Flex] {
            let (mut cx, [_, link, _], presses) = link_between_views(display);
            let (x, y) = cx.0.cache.get_bounds(link).center();
            dispatch(&mut cx, WindowEvent::MouseMove(x, y));
            dispatch(&mut cx, WindowEvent::MouseDown(MouseButton::Left));
            dispatch(&mut cx, WindowEvent::MouseUp(MouseButton::Left));
            cx.process_style_updates();
            EventManager::new().flush_events(&mut cx.0, |_| {});
            assert_eq!((cx.focused(), presses.load(Ordering::Relaxed)), (link, 1), "{display:?}");

            for (code, count) in [(Code::Enter, 2), (Code::Space, 3)] {
                dispatch(&mut cx, WindowEvent::KeyDown(code, None));
                dispatch(&mut cx, WindowEvent::KeyUp(code, None));
                assert_eq!(presses.load(Ordering::Relaxed), count, "{code:?}, {display:?}");
            }
        }
    }

    /// Whether a view has `:focus` and `:focus-visible`, and whether its parent has `:focus-within`.
    fn focus_state(cx: &BackendContext, view: Entity) -> (bool, bool, bool) {
        let has = |entity, flag| {
            cx.0.style.pseudo_classes.get(entity).is_some_and(|classes| classes.contains(flag))
        };
        let parent = cx.0.tree.get_parent(view).unwrap();
        (
            has(view, PseudoClassFlags::FOCUS),
            has(view, PseudoClassFlags::FOCUS_VISIBLE),
            has(parent, PseudoClassFlags::FOCUS_WITHIN),
        )
    }

    fn focus(cx: &mut BackendContext, view: Entity, focus_visible: bool) {
        EventContext::new_with_current(&mut cx.0, view).focus_with_visibility(focus_visible);
        EventManager::new().flush_events(&mut cx.0, |_| {});
    }

    /// Two focusable views in a container, with the first focused the way a click (no ring) or a
    /// tab (ring) would focus it.
    fn focused_view(focus_visible: bool) -> (BackendContext, Entity, Entity) {
        let mut cx = BackendContext::new(Context::new());
        cx.0.windows.insert(Entity::root(), Default::default());
        let parent = Element::new(&mut cx.0).entity();
        let (view, other) = cx.0.with_current(parent, |cx| {
            (Element::new(cx).focusable(true).entity(), Element::new(cx).focusable(true).entity())
        });
        focus(&mut cx, view, focus_visible);
        (cx, view, other)
    }

    #[test]
    fn mouse_focused_view_gets_no_ring_when_the_window_gets_focus_back() {
        let (mut cx, view, _) = focused_view(false);
        assert_eq!(focus_state(&cx, view), (true, false, true));

        dispatch(&mut cx, WindowEvent::WindowFocused(false));
        assert_eq!(focus_state(&cx, view), (false, false, false));

        cx.0.style.reaccess.clear();
        dispatch(&mut cx, WindowEvent::WindowFocused(true));
        assert_eq!(focus_state(&cx, view), (true, false, true));
        assert!(cx.0.style.reaccess.contains(&view), "screen readers should hear focus is back");
    }

    #[test]
    fn keyboard_focused_view_gets_its_ring_back_when_the_window_gets_focus_back() {
        let (mut cx, view, _) = focused_view(true);
        assert_eq!(focus_state(&cx, view), (true, true, true));

        dispatch(&mut cx, WindowEvent::WindowFocused(false));
        assert_eq!(focus_state(&cx, view), (false, false, false));

        dispatch(&mut cx, WindowEvent::WindowFocused(true));
        assert_eq!(focus_state(&cx, view), (true, true, true));
    }

    #[test]
    fn repeated_window_focus_loss_still_restores_the_ring() {
        let (mut cx, view, _) = focused_view(true);

        dispatch(&mut cx, WindowEvent::WindowFocused(false));
        dispatch(&mut cx, WindowEvent::WindowFocused(false));
        dispatch(&mut cx, WindowEvent::WindowFocused(true));
        assert_eq!(focus_state(&cx, view), (true, true, true));
    }

    #[test]
    fn focus_moved_while_the_window_is_unfocused_keeps_its_own_visibility() {
        let (mut cx, view, other) = focused_view(true);

        dispatch(&mut cx, WindowEvent::WindowFocused(false));
        focus(&mut cx, other, false);
        cx.0.style.reaccess.clear();
        dispatch(&mut cx, WindowEvent::WindowFocused(true));
        assert_eq!(cx.focused(), other);
        assert_eq!(focus_state(&cx, other), (true, false, true));
        assert_eq!(focus_state(&cx, view), (false, false, true));
        assert!(cx.0.style.reaccess.contains(&other), "screen readers should hear focus is back");
    }

    /// Focuses a view with the visibility the focus already had, through the event context the
    /// way views do or through the context.
    fn focus_keeping_visibility(cx: &mut BackendContext, view: Entity, from_event_context: bool) {
        if from_event_context {
            EventContext::new_with_current(&mut cx.0, view).focus();
        } else {
            cx.0.with_current(view, |cx| cx.focus());
        }
        EventManager::new().flush_events(&mut cx.0, |_| {});
    }

    #[test]
    fn view_focused_while_the_window_is_unfocused_gets_the_keyboard_ring_back() {
        for from_event_context in [true, false] {
            let (mut cx, _, other) = focused_view(true);

            dispatch(&mut cx, WindowEvent::WindowFocused(false));
            focus_keeping_visibility(&mut cx, other, from_event_context);
            dispatch(&mut cx, WindowEvent::WindowFocused(true));
            assert_eq!(cx.focused(), other);
            assert_eq!(focus_state(&cx, other), (true, true, true), "{from_event_context}");
        }
    }

    #[test]
    fn view_focused_while_the_window_is_unfocused_gets_no_ring_after_a_mouse_focus() {
        for from_event_context in [true, false] {
            let (mut cx, _, other) = focused_view(false);

            dispatch(&mut cx, WindowEvent::WindowFocused(false));
            focus_keeping_visibility(&mut cx, other, from_event_context);
            dispatch(&mut cx, WindowEvent::WindowFocused(true));
            assert_eq!(cx.focused(), other);
            assert_eq!(focus_state(&cx, other), (true, false, true), "{from_event_context}");
        }
    }

    #[test]
    fn focus_falling_back_to_the_window_while_unfocused_keeps_the_keyboard_ring() {
        let mut cx = BackendContext::new(Context::new());
        cx.0.windows.insert(Entity::root(), Default::default());
        let window = Element::new(&mut cx.0).entity();
        cx.0.tree.set_window(window, true);
        cx.0.windows.insert(window, Default::default());
        let view = cx.0.with_current(window, |cx| Element::new(cx).focusable(true).entity());
        focus(&mut cx, view, true);

        dispatch(&mut cx, WindowEvent::WindowFocused(false));
        cx.0.remove(view);
        dispatch(&mut cx, WindowEvent::WindowFocused(true));
        assert_eq!(cx.focused(), window);
        let (focus, focus_visible, _) = focus_state(&cx, window);
        assert_eq!((focus, focus_visible), (true, true));
    }
}
