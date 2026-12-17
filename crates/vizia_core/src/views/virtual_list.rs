use std::{
    collections::BTreeSet,
    ops::{Deref, Range},
    time::{Duration, Instant},
};

use crate::prelude::*;

/// A view for creating a list of items from a binding to an iteratable list. Rather than creating a view for each item, items are recycled in the list.
pub struct VirtualList {
    /// Whether the scrollbar should scroll to the cursor when pressed.
    scroll_to_cursor: Signal<bool>,
    /// Callback that is called when the list is scrolled.
    on_scroll: Option<Box<dyn Fn(&mut EventContext, f32, f32) + Send + Sync>>,
    /// The number of items in the list.
    num_items: Signal<usize>,
    /// The extent of each item in the list (height for vertical, width for horizontal).
    item_height: f32,
    /// The orientation of the list, either vertical or horizontal.
    orientation: Signal<Orientation>,
    /// The range of visible items in the list.
    visible_range: Signal<Range<usize>>,
    /// The horizontal scroll position of the list.
    scroll_x: Signal<f32>,
    /// The vertical scroll position of the list.
    scroll_y: Signal<f32>,
    /// Whether the horizontal scrollbar should be visible.
    show_horizontal_scrollbar: Signal<bool>,
    /// Whether the vertical scrollbar should be visible.
    show_vertical_scrollbar: Signal<bool>,
    /// The set of selected items in the list.
    selection: Signal<BTreeSet<usize>>,
    /// The selectable state of the list.
    selectable: Signal<Selectable>,
    /// The index of the currently focused item in the list.
    focused: Signal<Option<usize>>,
    /// Whether focused list items should show focus visibility.
    focus_visibility: Signal<bool>,
    /// The accessibility role of the list items.
    item_role: Signal<Role>,
    /// Whether the selection should follow the focus.
    selection_follows_focus: Signal<bool>,
    /// Whether pressing Space should select the focused item.
    space_selects_focused: Signal<bool>,
    /// Minimum number of selected items.
    min_selected: Signal<usize>,
    /// Maximum number of selected items.
    max_selected: Signal<usize>,
    /// Whether the first item should be focused when the list gains focus with no selection.
    focus_first_item_on_focus_in: Signal<bool>,
    /// Callback that is called when an item is selected.
    on_select: Option<Box<dyn Fn(&mut EventContext, usize)>>,
    /// Callback called when the focused list item changes.
    on_focus: Option<Box<dyn Fn(&mut EventContext, usize)>>,
    /// Returns the searchable text for each item index when type-ahead is enabled.
    type_ahead_text: Option<Box<dyn Fn(&mut EventContext, usize) -> Option<String>>>,
    /// Buffered type-ahead query built from rapid character input.
    type_ahead_buffer: String,
    /// Timestamp of the last accepted type-ahead character.
    type_ahead_last_input: Option<Instant>,
    /// Maximum elapsed time before resetting type-ahead buffer.
    type_ahead_timeout: Duration,
}

impl VirtualList {
    fn set_focused_with_callback(&mut self, cx: &mut EventContext, focused: Option<usize>) {
        let previous = self.focused.get();
        self.focused.set(focused);

        if previous != focused
            && let (Some(index), Some(callback)) = (focused, self.on_focus.as_ref())
        {
            callback(cx, index);
        }
    }

    fn find_type_ahead_match(
        &self,
        cx: &mut EventContext,
        query: &str,
        start_index: usize,
    ) -> Option<usize> {
        let get_text = self.type_ahead_text.as_ref()?;
        let num_items = self.num_items.get();
        if num_items == 0 {
            return None;
        }

        for offset in 0..num_items {
            let index = (start_index + offset) % num_items;
            let item_text = get_text(cx, index)
                .map(|text| text.trim_start().to_lowercase())
                .unwrap_or_default();

            if !item_text.is_empty() && item_text.starts_with(query) {
                return Some(index);
            }
        }

        None
    }

    fn try_type_ahead(&mut self, cx: &mut EventContext, typed: char) -> bool {
        if self.type_ahead_text.is_none() {
            return false;
        }

        let num_items = self.num_items.get();
        if num_items == 0 || typed.is_control() || typed.is_whitespace() {
            return false;
        }

        let now = Instant::now();
        let within_timeout = self
            .type_ahead_last_input
            .is_some_and(|last| now.saturating_duration_since(last) <= self.type_ahead_timeout);

        let ch = typed.to_lowercase().collect::<String>();
        let query = if within_timeout {
            let repeated_char_cycle = !self.type_ahead_buffer.is_empty()
                && self.type_ahead_buffer.chars().all(|c| c == typed.to_ascii_lowercase());

            if repeated_char_cycle {
                ch.clone()
            } else {
                format!("{}{}", self.type_ahead_buffer, ch)
            }
        } else {
            ch.clone()
        };

        let start_index = self.focused.get().map(|focused| (focused + 1) % num_items).unwrap_or(0);

        if let Some(index) = self.find_type_ahead_match(cx, &query, start_index) {
            self.type_ahead_buffer = query;
            self.type_ahead_last_input = Some(now);
            self.focus_visibility.set(true);
            self.set_focused_with_callback(cx, Some(index));

            if self.selection_follows_focus.get() {
                cx.emit(ListEvent::SelectFocused);
            }

            true
        } else {
            self.type_ahead_buffer.clear();
            self.type_ahead_last_input = Some(now);
            false
        }
    }

    fn evaluate_index(index: usize, start: usize, end: usize) -> usize {
        let len = end.saturating_sub(start);
        if len == 0 { 0 } else { start + ((index + len - (start % len)) % len) }
    }

    /// Builds a memo that resolves the item at `index` from the backing list,
    /// guarding against stale indices.
    ///
    /// Recycled items keep a captured `index` and re-evaluate whenever the
    /// backing list changes. When the list shrinks (or empties) the item can
    /// briefly reference an out-of-bounds index before the enclosing binding
    /// rebuilds and removes it, so the index is clamped to the current length
    /// and the previous value is reused while the list is transiently empty.
    fn resolve_item<L, T>(
        list: impl SignalWith<L> + Copy + 'static,
        index: usize,
        list_len: impl 'static + Fn(&L) -> usize,
        list_index: impl 'static + Fn(&L, usize) -> T,
    ) -> Memo<T>
    where
        L: 'static,
        T: Clone + PartialEq + 'static,
    {
        Memo::new(move |prev| {
            list.with(|list| {
                let len = list_len(list);
                if len == 0 {
                    // The list emptied while this recycled item still references
                    // a stale index; keep the previous value until it is removed.
                    prev.cloned().unwrap_or_else(|| list_index(list, 0))
                } else {
                    list_index(list, index.min(len - 1))
                }
            })
        })
    }

    fn recalc(&self, cx: &mut EventContext) {
        let num_items = self.num_items.get();
        if num_items == 0 {
            self.visible_range.set_if_changed(0..0);
            return;
        }

        let current = cx.current();
        let current_extent = match self.orientation.get() {
            Orientation::Horizontal => cx.cache.get_width(current),
            Orientation::Vertical => cx.cache.get_height(current),
        };
        if current_extent == f32::MAX {
            return;
        }

        let item_extent = self.item_height;
        let total_extent = item_extent * (num_items as f32);
        let visible_extent = current_extent / cx.scale_factor();

        let mut num_visible_items = (visible_extent / item_extent).ceil();
        num_visible_items += 1.0; // To account for partially-visible items.

        let visible_items_extent = item_extent * num_visible_items;
        let empty_extent = (total_extent - visible_items_extent).max(0.0);

        // The pixel offsets within the container to the visible area.
        let axis_scroll = match self.orientation.get() {
            Orientation::Horizontal => self.scroll_x.get(),
            Orientation::Vertical => self.scroll_y.get(),
        };
        let visible_start = empty_extent * axis_scroll;
        let visible_end = visible_start + visible_items_extent;

        // The indices of the first and last item of the visible area.
        let mut start_index = (visible_start / item_extent).trunc() as usize;
        let mut end_index = 1 + (visible_end / item_extent).trunc() as usize;

        // Ensure we always have (num_visible_items + 1) items when possible
        let desired_range_size = (num_visible_items as usize) + 1;
        end_index = end_index.min(num_items);

        let current_range_size = end_index.saturating_sub(start_index);

        if current_range_size < desired_range_size {
            match end_index == num_items {
                // Try to extend backwards if we're at the end of the list
                true => {
                    start_index =
                        start_index.saturating_sub(desired_range_size - current_range_size);
                }
                // Try to extend forwards if we have room
                false if end_index < num_items => {
                    end_index = (start_index + desired_range_size).min(num_items);
                }
                _ => {}
            }
        }

        self.visible_range.set_if_changed(start_index..end_index);
    }

    fn selection_limits(&self) -> (usize, usize) {
        let mut min_selected = self.min_selected.get();
        let mut max_selected = self.max_selected.get();

        match self.selectable.get() {
            Selectable::None => {
                min_selected = 0;
                max_selected = 0;
            }

            Selectable::Single => {
                min_selected = min_selected.min(1);
                max_selected = 1;
            }

            Selectable::Multi => {}
        }

        max_selected = max_selected.min(self.num_items.get());
        min_selected = min_selected.min(max_selected);

        (min_selected, max_selected)
    }

    fn normalize_selection_state(&mut self) {
        let (min_selected, max_selected) = self.selection_limits();
        let num_items = self.num_items.get();

        let mut selection = self.selection.get();
        selection.retain(|index| *index < num_items);

        while selection.len() > max_selected {
            if let Some(last) = selection.iter().next_back().copied() {
                selection.remove(&last);
            } else {
                break;
            }
        }

        if selection.len() < min_selected {
            for index in 0..num_items {
                selection.insert(index);
                if selection.len() >= min_selected {
                    break;
                }
            }
        }

        let mut focused = self.focused.get();
        if focused.is_some_and(|index| index >= num_items) {
            focused = num_items.checked_sub(1);
        }

        self.selection.set(selection);
        self.focused.set(focused);
    }
}

impl VirtualList {
    /// Creates a new [VirtualList] view.
    pub fn new<V: View, S, L, T>(
        cx: &mut Context,
        list: S,
        item_height: f32,
        item_content: impl 'static + Copy + Fn(&mut Context, usize, Memo<T>) -> Handle<V>,
    ) -> Handle<Self>
    where
        S: Res<L> + 'static,
        L: Deref<Target = [T]> + Clone + 'static,
        T: Clone + PartialEq + 'static,
    {
        Self::new_generic(
            cx,
            list,
            |list| list.len(),
            |list, index| {
                list.get(index).cloned().unwrap_or_else(|| {
                    list.last().cloned().expect("virtual list item requested from empty list")
                })
            },
            item_height,
            item_content,
        )
    }

    /// Creates a new [VirtualList] view using caller-provided item views and selection state.
    pub fn new_custom_items_with_selection<V: View, S, L, T>(
        cx: &mut Context,
        list: S,
        item_height: f32,
        item_content: impl 'static + Copy + Fn(&mut Context, usize, Memo<T>, Memo<bool>) -> Handle<V>,
    ) -> Handle<Self>
    where
        S: Res<L> + 'static,
        L: Deref<Target = [T]> + Clone + 'static,
        T: Clone + PartialEq + 'static,
    {
        Self::new_generic_custom_items_with_selection(
            cx,
            list,
            |list| list.len(),
            |list, index| {
                list.get(index).cloned().unwrap_or_else(|| {
                    list.last().cloned().expect("virtual list item requested from empty list")
                })
            },
            item_height,
            item_content,
        )
    }

    /// Creates a new [VirtualList] view using caller-provided item views directly,
    /// without an explicit selected-state memo.
    pub fn new_custom_items<V: View, S, L, T>(
        cx: &mut Context,
        list: S,
        item_height: f32,
        item_content: impl 'static + Copy + Fn(&mut Context, usize, Memo<T>) -> Handle<V>,
    ) -> Handle<Self>
    where
        S: Res<L> + 'static,
        L: Deref<Target = [T]> + Clone + 'static,
        T: Clone + PartialEq + 'static,
    {
        Self::new_custom_items_with_selection(cx, list, item_height, move |cx, index, item, _| {
            item_content(cx, index, item)
        })
    }

    /// Creates a new [VirtualList] view with a binding to the given source and a template for constructing the list items.
    pub fn new_generic<V: View, S, L, T>(
        cx: &mut Context,
        list: S,
        list_len: impl 'static + Copy + Fn(&L) -> usize,
        list_index: impl 'static + Copy + Fn(&L, usize) -> T,
        item_height: f32,
        item_content: impl 'static + Copy + Fn(&mut Context, usize, Memo<T>) -> Handle<V>,
    ) -> Handle<Self>
    where
        S: Res<L> + 'static,
        L: Clone + 'static,
        T: Clone + PartialEq + 'static,
    {
        let list = list.to_signal(cx);
        let num_items = list.map(list_len).to_signal(cx);
        let visible_range = Signal::new(0..0);
        let scroll_x = Signal::new(0.0);
        let scroll_y = Signal::new(0.0);
        let show_horizontal_scrollbar = Signal::new(true);
        let show_vertical_scrollbar = Signal::new(true);
        let orientation = Signal::new(Orientation::Vertical);
        let selection = Signal::new(BTreeSet::default());
        let selectable = Signal::new(Selectable::None);
        let focused = Signal::new(None);
        let focus_visibility = Signal::new(false);
        let item_role = Signal::new(Role::ListBoxOption);
        let selection_follows_focus = Signal::new(false);
        let scroll_to_cursor = Signal::new(false);
        let min_selected = Signal::new(0);
        let max_selected = Signal::new(usize::MAX);
        let focus_first_item_on_focus_in = Signal::new(true);

        Self {
            scroll_to_cursor,
            on_scroll: None,
            num_items,
            item_height,
            orientation,
            visible_range,
            scroll_x,
            scroll_y,
            show_horizontal_scrollbar,
            show_vertical_scrollbar,
            selection,
            selectable,
            focused,
            focus_visibility,
            item_role,
            selection_follows_focus,
            space_selects_focused: Signal::new(true),
            min_selected,
            max_selected,
            focus_first_item_on_focus_in,
            on_select: None,
            on_focus: None,
            type_ahead_text: None,
            type_ahead_buffer: String::new(),
            type_ahead_last_input: None,
            type_ahead_timeout: Duration::from_millis(1000),
        }
        .build(cx, |cx| {
            Keymap::from(vec![
                (
                    KeyChord::new(Modifiers::empty(), Code::ArrowDown),
                    KeymapEntry::new("Focus Next", |cx| cx.emit(ListEvent::FocusNext)).consume(),
                ),
                (
                    KeyChord::new(Modifiers::empty(), Code::ArrowUp),
                    KeymapEntry::new("Focus Previous", |cx| cx.emit(ListEvent::FocusPrev))
                        .consume(),
                ),
                (
                    KeyChord::new(Modifiers::empty(), Code::Home),
                    KeymapEntry::new("Focus First", |cx| cx.emit(ListEvent::FocusFirst)).consume(),
                ),
                (
                    KeyChord::new(Modifiers::empty(), Code::End),
                    KeymapEntry::new("Focus Last", |cx| cx.emit(ListEvent::FocusLast)).consume(),
                ),
                (
                    KeyChord::new(Modifiers::empty(), Code::Enter),
                    KeymapEntry::new("Select Focused", |cx| cx.emit(ListEvent::SelectFocused)),
                ),
            ])
            .build(cx);

            Binding::new(cx, orientation, move |cx| {
                let orientation = orientation.get();
                if orientation == Orientation::Horizontal {
                    cx.emit(KeymapEvent::RemoveAction(
                        KeyChord::new(Modifiers::empty(), Code::ArrowDown),
                        "Focus Next",
                    ));

                    cx.emit(KeymapEvent::RemoveAction(
                        KeyChord::new(Modifiers::empty(), Code::ArrowUp),
                        "Focus Previous",
                    ));

                    cx.emit(KeymapEvent::InsertAction(
                        KeyChord::new(Modifiers::empty(), Code::ArrowRight),
                        KeymapEntry::new("Focus Next", |cx| cx.emit(ListEvent::FocusNext))
                            .consume(),
                    ));

                    cx.emit(KeymapEvent::InsertAction(
                        KeyChord::new(Modifiers::empty(), Code::ArrowLeft),
                        KeymapEntry::new("Focus Previous", |cx| cx.emit(ListEvent::FocusPrev))
                            .consume(),
                    ));
                } else {
                    cx.emit(KeymapEvent::RemoveAction(
                        KeyChord::new(Modifiers::empty(), Code::ArrowRight),
                        "Focus Next",
                    ));

                    cx.emit(KeymapEvent::RemoveAction(
                        KeyChord::new(Modifiers::empty(), Code::ArrowLeft),
                        "Focus Previous",
                    ));

                    cx.emit(KeymapEvent::InsertAction(
                        KeyChord::new(Modifiers::empty(), Code::ArrowDown),
                        KeymapEntry::new("Focus Next", |cx| cx.emit(ListEvent::FocusNext))
                            .consume(),
                    ));

                    cx.emit(KeymapEvent::InsertAction(
                        KeyChord::new(Modifiers::empty(), Code::ArrowUp),
                        KeymapEntry::new("Focus Previous", |cx| cx.emit(ListEvent::FocusPrev))
                            .consume(),
                    ));
                }
            });

            ScrollView::new(cx, move |cx| {
                Binding::new(cx, orientation, move |cx| {
                    let orientation = orientation.get();
                    Binding::new(cx, num_items, move |cx| {
                        let num_items = num_items.get();

                        match orientation {
                            Orientation::Horizontal => cx.emit(ScrollEvent::SetX(0.0)),
                            Orientation::Vertical => cx.emit(ScrollEvent::SetY(0.0)),
                        }

                        let num_visible_items = visible_range.map(Range::len);

                        match orientation {
                            Orientation::Horizontal => {
                                HStack::new(cx, |cx| {
                                    Binding::new(cx, num_visible_items, move |cx| {
                                        for i in 0..num_visible_items.get().min(num_items) {
                                            let item_index = visible_range.map(move |range| {
                                                Self::evaluate_index(i, range.start, range.end)
                                            });
                                            Binding::new(cx, item_index, move |cx| {
                                                let index = item_index.get();
                                                let item = Self::resolve_item(
                                                    list, index, list_len, list_index,
                                                );

                                                ListItem::with_role(
                                                    cx,
                                                    index,
                                                    item,
                                                    selection,
                                                    focused,
                                                    focus_visibility,
                                                    item_role,
                                                    move |cx, index, item| {
                                                        item_content(cx, index, item)
                                                            .height(Percentage(100.0));
                                                    },
                                                )
                                                .min_size(Auto)
                                                .width(Pixels(item_height))
                                                .height(Percentage(100.0))
                                                .position_type(PositionType::Absolute)
                                                .bind(item_index, move |handle| {
                                                    let index = item_index.get();
                                                    handle.left(Pixels(index as f32 * item_height));
                                                });
                                            });
                                        }
                                    })
                                })
                                .width(Pixels(num_items as f32 * item_height))
                                .height(Stretch(1.0));
                            }

                            Orientation::Vertical => {
                                VStack::new(cx, |cx| {
                                    Binding::new(cx, num_visible_items, move |cx| {
                                        for i in 0..num_visible_items.get().min(num_items) {
                                            let item_index = visible_range.map(move |range| {
                                                Self::evaluate_index(i, range.start, range.end)
                                            });
                                            Binding::new(cx, item_index, move |cx| {
                                                let index = item_index.get();
                                                let item = Self::resolve_item(
                                                    list, index, list_len, list_index,
                                                );

                                                ListItem::with_role(
                                                    cx,
                                                    index,
                                                    item,
                                                    selection,
                                                    focused,
                                                    focus_visibility,
                                                    item_role,
                                                    move |cx, index, item| {
                                                        item_content(cx, index, item)
                                                            .height(Percentage(100.0));
                                                    },
                                                )
                                                .min_width(Auto)
                                                .height(Pixels(item_height))
                                                .position_type(PositionType::Absolute)
                                                .bind(item_index, move |handle| {
                                                    let index = item_index.get();
                                                    handle.top(Pixels(index as f32 * item_height));
                                                });
                                            });
                                        }
                                    })
                                })
                                .height(Pixels(num_items as f32 * item_height));
                            }
                        }
                    })
                })
            })
            .keyboard_scrollable(false)
            .show_horizontal_scrollbar(show_horizontal_scrollbar)
            .show_vertical_scrollbar(show_vertical_scrollbar)
            .scroll_to_cursor(scroll_to_cursor)
            .scroll_x(scroll_x)
            .scroll_y(scroll_y)
            .on_scroll(|cx, x, y| {
                if y.is_finite() && x.is_finite() {
                    cx.emit(ListEvent::Scroll(x, y));
                }
            });
        })
        .toggle_class("selectable", selectable.map(|s| *s != Selectable::None))
        .multiselectable(selectable.map(|s| *s == Selectable::Multi))
        .orientation(orientation)
        .navigable(true)
        .role(Role::ListBox)
    }

    /// Creates a new [VirtualList] view with custom item semantics and selected-state memo.
    pub fn new_generic_custom_items_with_selection<V: View, S, L, T>(
        cx: &mut Context,
        list: S,
        list_len: impl 'static + Fn(&L) -> usize,
        list_index: impl 'static + Copy + Fn(&L, usize) -> T,
        item_height: f32,
        item_content: impl 'static + Copy + Fn(&mut Context, usize, Memo<T>, Memo<bool>) -> Handle<V>,
    ) -> Handle<Self>
    where
        S: Res<L> + 'static,
        L: Clone + 'static,
        T: Clone + PartialEq + 'static,
    {
        let list = list.to_signal(cx);
        let num_items = list.map(list_len).to_signal(cx);
        let visible_range = Signal::new(0..0);
        let scroll_x = Signal::new(0.0);
        let scroll_y = Signal::new(0.0);
        let show_horizontal_scrollbar = Signal::new(true);
        let show_vertical_scrollbar = Signal::new(true);
        let orientation = Signal::new(Orientation::Vertical);
        let selection = Signal::new(BTreeSet::default());
        let selectable = Signal::new(Selectable::None);
        let focused = Signal::new(None);
        let focus_visibility = Signal::new(false);
        let item_role = Signal::new(Role::ListBoxOption);
        let selection_follows_focus = Signal::new(false);
        let scroll_to_cursor = Signal::new(false);
        let min_selected = Signal::new(0);
        let max_selected = Signal::new(usize::MAX);
        let focus_first_item_on_focus_in = Signal::new(true);

        Self {
            scroll_to_cursor,
            on_scroll: None,
            num_items,
            item_height,
            orientation,
            visible_range,
            scroll_x,
            scroll_y,
            show_horizontal_scrollbar,
            show_vertical_scrollbar,
            selection,
            selectable,
            focused,
            focus_visibility,
            item_role,
            selection_follows_focus,
            space_selects_focused: Signal::new(true),
            min_selected,
            max_selected,
            focus_first_item_on_focus_in,
            on_select: None,
            on_focus: None,
            type_ahead_text: None,
            type_ahead_buffer: String::new(),
            type_ahead_last_input: None,
            type_ahead_timeout: Duration::from_millis(1000),
        }
        .build(cx, |cx| {
            Keymap::from(vec![
                (
                    KeyChord::new(Modifiers::empty(), Code::ArrowDown),
                    KeymapEntry::new("Focus Next", |cx| cx.emit(ListEvent::FocusNext)).consume(),
                ),
                (
                    KeyChord::new(Modifiers::empty(), Code::ArrowUp),
                    KeymapEntry::new("Focus Previous", |cx| cx.emit(ListEvent::FocusPrev))
                        .consume(),
                ),
                (
                    KeyChord::new(Modifiers::empty(), Code::Home),
                    KeymapEntry::new("Focus First", |cx| cx.emit(ListEvent::FocusFirst)).consume(),
                ),
                (
                    KeyChord::new(Modifiers::empty(), Code::End),
                    KeymapEntry::new("Focus Last", |cx| cx.emit(ListEvent::FocusLast)).consume(),
                ),
                (
                    KeyChord::new(Modifiers::empty(), Code::Enter),
                    KeymapEntry::new("Select Focused", |cx| cx.emit(ListEvent::SelectFocused)),
                ),
            ])
            .build(cx);

            Binding::new(cx, orientation, move |cx| {
                let orientation = orientation.get();
                if orientation == Orientation::Horizontal {
                    cx.emit(KeymapEvent::RemoveAction(
                        KeyChord::new(Modifiers::empty(), Code::ArrowDown),
                        "Focus Next",
                    ));

                    cx.emit(KeymapEvent::RemoveAction(
                        KeyChord::new(Modifiers::empty(), Code::ArrowUp),
                        "Focus Previous",
                    ));

                    cx.emit(KeymapEvent::InsertAction(
                        KeyChord::new(Modifiers::empty(), Code::ArrowRight),
                        KeymapEntry::new("Focus Next", |cx| cx.emit(ListEvent::FocusNext))
                            .consume(),
                    ));

                    cx.emit(KeymapEvent::InsertAction(
                        KeyChord::new(Modifiers::empty(), Code::ArrowLeft),
                        KeymapEntry::new("Focus Previous", |cx| cx.emit(ListEvent::FocusPrev))
                            .consume(),
                    ));
                } else {
                    cx.emit(KeymapEvent::RemoveAction(
                        KeyChord::new(Modifiers::empty(), Code::ArrowRight),
                        "Focus Next",
                    ));

                    cx.emit(KeymapEvent::RemoveAction(
                        KeyChord::new(Modifiers::empty(), Code::ArrowLeft),
                        "Focus Previous",
                    ));

                    cx.emit(KeymapEvent::InsertAction(
                        KeyChord::new(Modifiers::empty(), Code::ArrowDown),
                        KeymapEntry::new("Focus Next", |cx| cx.emit(ListEvent::FocusNext))
                            .consume(),
                    ));

                    cx.emit(KeymapEvent::InsertAction(
                        KeyChord::new(Modifiers::empty(), Code::ArrowUp),
                        KeymapEntry::new("Focus Previous", |cx| cx.emit(ListEvent::FocusPrev))
                            .consume(),
                    ));
                }
            });

            ScrollView::new(cx, move |cx| {
                Binding::new(cx, num_items, move |cx| {
                    let num_items = num_items.get();
                    cx.emit(ScrollEvent::SetY(0.0));
                    VStack::new(cx, |cx| {
                        let num_visible_items = visible_range.map(Range::len);
                        Binding::new(cx, num_visible_items, move |cx| {
                            for i in 0..num_visible_items.get().min(num_items) {
                                let item_index = visible_range.map(move |range| {
                                    Self::evaluate_index(i, range.start, range.end)
                                });
                                Binding::new(cx, item_index, move |cx| {
                                    let max_index = num_items.saturating_sub(1);
                                    let index = item_index.get().min(max_index);
                                    let item = list.map(move |list| list_index(list, index));
                                    let is_selected =
                                        selection.map(move |selection| selection.contains(&index));
                                    let is_focused = focused
                                        .map(move |focused| focused.is_some_and(|f| f == index));

                                    item_content(cx, index, item, is_selected)
                                        .focusable(true)
                                        .navigable(false)
                                        .focused_with_visibility(is_focused, focus_visibility)
                                        .on_press(move |cx| cx.emit(ListEvent::Select(index)))
                                        .min_width(Auto)
                                        .height(Pixels(item_height))
                                        .position_type(PositionType::Absolute)
                                        .bind(item_index, move |handle| {
                                            let index = item_index.get();
                                            handle.top(Pixels(index as f32 * item_height));
                                        });
                                });
                            }
                        })
                    })
                    .height(Pixels(num_items as f32 * item_height));
                })
            })
            .keyboard_scrollable(false)
            .show_horizontal_scrollbar(show_horizontal_scrollbar)
            .show_vertical_scrollbar(show_vertical_scrollbar)
            .scroll_to_cursor(scroll_to_cursor)
            .scroll_x(scroll_x)
            .scroll_y(scroll_y)
            .on_scroll(|cx, x, y| {
                if y.is_finite() && x.is_finite() {
                    cx.emit(ListEvent::Scroll(x, y));
                }
            });
        })
        .toggle_class("selectable", selectable.map(|s| *s != Selectable::None))
        .multiselectable(selectable.map(|s| *s == Selectable::Multi))
        .orientation(orientation)
        .navigable(true)
        .role(Role::ListBox)
    }

    /// Creates a new [VirtualList] view with custom list accessors and caller-provided
    /// item views directly, without an explicit selected-state memo.
    pub fn new_generic_custom_items<V: View, S, L, T>(
        cx: &mut Context,
        list: S,
        list_len: impl 'static + Fn(&L) -> usize,
        list_index: impl 'static + Copy + Fn(&L, usize) -> T,
        item_height: f32,
        item_content: impl 'static + Copy + Fn(&mut Context, usize, Memo<T>) -> Handle<V>,
    ) -> Handle<Self>
    where
        S: Res<L> + 'static,
        L: Clone + 'static,
        T: Clone + PartialEq + 'static,
    {
        Self::new_generic_custom_items_with_selection(
            cx,
            list,
            list_len,
            list_index,
            item_height,
            move |cx, index, item, _| item_content(cx, index, item),
        )
    }
}

impl View for VirtualList {
    fn element(&self) -> Option<&'static str> {
        Some("virtual-list")
    }

    fn event(&mut self, cx: &mut EventContext, event: &mut Event) {
        event.take(|list_event, meta| match list_event {
            ListEvent::Select(index) => {
                let selectable = self.selectable.get();
                let (min_selected, max_selected) = self.selection_limits();
                let mut selection = self.selection.get();
                let mut focused = self.focused.get();

                match selectable {
                    Selectable::Single => {
                        if selection.contains(&index) {
                            if min_selected == 0 {
                                selection.clear();
                                focused = None;
                            }
                        } else {
                            selection.clear();
                            selection.insert(index);
                            focused = Some(index);
                            if let Some(on_select) = &self.on_select {
                                on_select(cx, index);
                            }
                        }
                    }

                    Selectable::Multi => {
                        // Mirror List behavior: click target receives focus in multi-select.
                        focused = Some(index);

                        if selection.contains(&index) {
                            if selection.len() > min_selected {
                                selection.remove(&index);
                                if let Some(on_select) = &self.on_select {
                                    on_select(cx, index);
                                }
                            }
                        } else if selection.len() < max_selected {
                            selection.insert(index);
                            if let Some(on_select) = &self.on_select {
                                on_select(cx, index);
                            }
                        }
                    }

                    Selectable::None => {}
                }

                self.selection.set(selection);
                self.set_focused_with_callback(cx, focused);

                meta.consume();
            }

            ListEvent::SelectFocused => {
                if let Some(focused) = self.focused.get() {
                    self.focus_visibility.set(true);
                    cx.emit(ListEvent::Select(focused))
                }
                meta.consume();
            }

            ListEvent::Focus(index) => {
                if index < self.num_items.get() {
                    self.focus_visibility.set(true);
                    self.set_focused_with_callback(cx, Some(index));
                }

                meta.consume();
            }

            ListEvent::ClearSelection => {
                let (min_selected, _) = self.selection_limits();
                if min_selected == 0 {
                    self.selection.set(BTreeSet::default());
                }
                meta.consume();
            }

            ListEvent::FocusNext => {
                let mut focused = self.focused.get();
                let num_items = self.num_items.get();
                let mut moved_focus = false;
                if let Some(f) = &mut focused {
                    if *f < num_items.saturating_sub(1) {
                        *f = f.saturating_add(1);
                        moved_focus = true;
                        if self.selection_follows_focus.get() {
                            cx.emit(ListEvent::SelectFocused);
                        }
                    }
                } else if num_items > 0 {
                    focused = Some(0);
                    moved_focus = true;
                    if self.selection_follows_focus.get() {
                        cx.emit(ListEvent::SelectFocused);
                    }
                }

                if moved_focus {
                    self.focus_visibility.set(true);
                }

                self.set_focused_with_callback(cx, focused);

                meta.consume();
            }

            ListEvent::FocusPrev => {
                let mut focused = self.focused.get();
                let num_items = self.num_items.get();
                let mut moved_focus = false;
                if let Some(f) = &mut focused {
                    if *f > 0 {
                        *f = f.saturating_sub(1);
                        moved_focus = true;
                        if self.selection_follows_focus.get() {
                            cx.emit(ListEvent::SelectFocused);
                        }
                    }
                } else if num_items > 0 {
                    focused = Some(num_items.saturating_sub(1));
                    moved_focus = true;
                    if self.selection_follows_focus.get() {
                        cx.emit(ListEvent::SelectFocused);
                    }
                }

                if moved_focus {
                    self.focus_visibility.set(true);
                }

                self.set_focused_with_callback(cx, focused);

                meta.consume();
            }

            ListEvent::FocusFirst => {
                if self.num_items.get() > 0 {
                    self.focus_visibility.set(true);
                    self.set_focused_with_callback(cx, Some(0));
                    if self.selection_follows_focus.get() {
                        cx.emit(ListEvent::SelectFocused);
                    }
                }

                meta.consume();
            }

            ListEvent::FocusLast => {
                let num_items = self.num_items.get();
                if num_items > 0 {
                    self.focus_visibility.set(true);
                    self.set_focused_with_callback(cx, Some(num_items.saturating_sub(1)));
                    if self.selection_follows_focus.get() {
                        cx.emit(ListEvent::SelectFocused);
                    }
                }

                meta.consume();
            }

            ListEvent::Scroll(x, y) => {
                self.scroll_x.set(x);
                self.scroll_y.set(y);

                self.recalc(cx);

                if let Some(callback) = &self.on_scroll {
                    (callback)(cx, x, y);
                }

                meta.consume();
            }
        });

        event.map(|window_event, meta| match window_event {
            WindowEvent::Press { mouse } => {
                self.focus_visibility.set(!*mouse);
            }

            WindowEvent::FocusIn if meta.target == cx.current() => {
                if meta.origin == Entity::root() {
                    self.focus_visibility.set(true);
                }

                let next_focused = focus_index_on_focus_in(
                    &self.selection.get(),
                    self.num_items.get(),
                    self.focus_first_item_on_focus_in.get(),
                );

                if let Some(index) = next_focused {
                    if self.focused.get() == Some(index) {
                        self.focused.set(None);
                    }
                    self.set_focused_with_callback(cx, Some(index));
                }
            }

            WindowEvent::CharInput(c) => {
                if *c == ' ' && meta.target == cx.current() && self.space_selects_focused.get() {
                    cx.emit(ListEvent::SelectFocused);
                    meta.consume();
                } else if self.try_type_ahead(cx, *c) {
                    meta.consume();
                }
            }

            WindowEvent::GeometryChanged(geo) => {
                if geo.intersects(GeoChanged::WIDTH_CHANGED | GeoChanged::HEIGHT_CHANGED) {
                    self.recalc(cx);
                }
            }

            _ => {}
        });
    }
}

impl Handle<'_, VirtualList> {
    /// Sets the accessibility role of the list items, which is a list box option by default.
    ///
    /// Use this when the list is part of a view with different semantics, such as Role::Row for the items of
    /// a table.
    pub fn item_role(self, role: Role) -> Self {
        self.modify(|list| list.item_role.set(role))
    }

    /// Sets the selected items of the list from a signal of indices.
    pub fn selection<R>(self, selection: impl Res<R> + 'static) -> Self
    where
        R: Deref<Target = [usize]> + Clone + 'static,
    {
        let selection = selection.to_signal(self.cx);
        self.bind(selection, move |handle| {
            selection.with(|selected_indices| {
                handle.modify(|list| {
                    let previous_focused = list.focused.get();
                    let mut selection = BTreeSet::default();
                    for idx in selected_indices.deref().iter().copied() {
                        selection.insert(idx);
                    }

                    let focused = previous_focused
                        .filter(|idx| *idx < list.num_items.get())
                        .or_else(|| selection.iter().next_back().copied());

                    list.selection.set(selection);
                    list.focused.set(focused);
                    list.normalize_selection_state();
                });
            });
        })
    }

    /// Sets the focused item of the list from a signal of an optional index.
    pub fn focused_index(self, focused: impl Res<Option<usize>> + 'static) -> Self {
        let focused = focused.to_signal(self.cx);
        self.bind(focused, move |handle| {
            let focused = focused.get();
            handle.modify(|list| {
                list.focused.set(normalize_focused_index(focused, list.num_items.get()));
            });
        })
    }

    /// Sets the callback triggered when a [ListItem] is selected.
    pub fn on_select<F>(self, callback: F) -> Self
    where
        F: 'static + Fn(&mut EventContext, usize),
    {
        self.modify(|list| list.on_select = Some(Box::new(callback)))
    }

    /// Sets the callback triggered when a [ListItem] receives focus.
    pub fn on_focus<F>(self, callback: F) -> Self
    where
        F: 'static + Fn(&mut EventContext, usize),
    {
        self.modify(|list| list.on_focus = Some(Box::new(callback)))
    }

    /// Set the selectable state of the [List].
    pub fn selectable<U: Into<Selectable> + Clone + 'static>(
        self,
        selectable: impl Res<U> + 'static,
    ) -> Self {
        let selectable = selectable.to_signal(self.cx);
        self.bind(selectable, move |handle| {
            let selectable = selectable.get();
            let s = selectable.into();
            handle.modify(|list| {
                list.selectable.set(s);
                list.normalize_selection_state();
            });
        })
    }

    /// Sets the minimum number of selected items.
    pub fn min_selected(self, min_selected: impl Res<usize> + 'static) -> Self {
        let min_selected = min_selected.to_signal(self.cx);
        self.bind(min_selected, move |handle| {
            let min_selected = min_selected.get();
            handle.modify(|list| {
                list.min_selected.set(min_selected);
                list.normalize_selection_state();
            });
        })
    }

    /// Sets the maximum number of selected items.
    pub fn max_selected(self, max_selected: impl Res<usize> + 'static) -> Self {
        let max_selected = max_selected.to_signal(self.cx);
        self.bind(max_selected, move |handle| {
            let max_selected = max_selected.get();
            handle.modify(|list| {
                list.max_selected.set(max_selected);
                list.normalize_selection_state();
            });
        })
    }

    /// Sets whether the selection should follow the focus.
    pub fn selection_follows_focus<U: Into<bool> + Clone + 'static>(
        self,
        flag: impl Res<U> + 'static,
    ) -> Self {
        let flag = flag.to_signal(self.cx);
        self.bind(flag, move |handle| {
            let selection_follows_focus = flag.get();
            let s = selection_follows_focus.into();
            handle.modify(|list| list.selection_follows_focus.set(s));
        })
    }

    /// Sets the orientation of the [VirtualList].
    pub fn horizontal<U: Into<bool> + Clone + 'static>(
        self,
        horizontal: impl Res<U> + 'static,
    ) -> Self {
        let horizontal = horizontal.to_signal(self.cx);
        self.bind(horizontal, move |handle| {
            let horizontal = horizontal.get();
            let horizontal = horizontal.into();
            handle.modify(|list| {
                list.orientation.set(if horizontal {
                    Orientation::Horizontal
                } else {
                    Orientation::Vertical
                });
            });
        })
    }

    /// Sets whether pressing Space should select the currently focused item.
    pub fn space_selects_focused<U: Into<bool> + Clone + 'static>(
        self,
        flag: impl Res<U> + 'static,
    ) -> Self {
        let flag = flag.to_signal(self.cx);
        self.bind(flag, move |handle| {
            let space_selects_focused = flag.get();
            let s = space_selects_focused.into();
            handle.modify(|list| list.space_selects_focused.set(s));
        })
    }

    /// Sets whether the scrollbar should move to the cursor when pressed.
    pub fn scroll_to_cursor(self, flag: bool) -> Self {
        self.modify(|virtual_list: &mut VirtualList| {
            virtual_list.scroll_to_cursor.set(flag);
        })
    }

    /// Sets whether the first item should be focused when the list gains focus with no selection.
    pub fn focus_first_item_on_focus_in(self, flag: impl Res<bool> + 'static) -> Self {
        let flag = flag.to_signal(self.cx);
        self.bind(flag, move |handle| {
            let focus_first_item_on_focus_in = flag.get();
            handle.modify(|list| {
                list.focus_first_item_on_focus_in.set(focus_first_item_on_focus_in);
            });
        })
    }

    /// Sets a callback which will be called when a scrollview is scrolled, either with the mouse wheel, touchpad, or using the scroll bars.
    pub fn on_scroll(
        self,
        callback: impl Fn(&mut EventContext, f32, f32) + 'static + Send + Sync,
    ) -> Self {
        self.modify(|list| list.on_scroll = Some(Box::new(callback)))
    }

    /// Set the horizontal scroll position of the [ScrollView]. Accepts a value or lens to an 'f32' between 0 and 1.
    pub fn scroll_x(self, scrollx: impl Res<f32> + 'static) -> Self {
        let scrollx = scrollx.to_signal(self.cx);
        self.bind(scrollx, move |handle| {
            let sx = scrollx.get();
            handle.modify(|list| list.scroll_x.set(sx));
        })
    }

    /// Set the vertical scroll position of the [ScrollView]. Accepts a value or lens to an 'f32' between 0 and 1.
    pub fn scroll_y(self, scrollx: impl Res<f32> + 'static) -> Self {
        let scrollx = scrollx.to_signal(self.cx);
        self.bind(scrollx, move |handle| {
            let sy = scrollx.get();
            handle.modify(|list| list.scroll_y.set(sy));
        })
    }

    /// Sets whether the horizontal scrollbar should be visible.
    pub fn show_horizontal_scrollbar(self, flag: impl Res<bool> + 'static) -> Self {
        let flag = flag.to_signal(self.cx);
        self.bind(flag, move |handle| {
            let s = flag.get();
            handle.modify(|list| list.show_horizontal_scrollbar.set(s));
        })
    }

    /// Sets whether the vertical scrollbar should be visible.
    pub fn show_vertical_scrollbar(self, flag: impl Res<bool> + 'static) -> Self {
        let flag = flag.to_signal(self.cx);
        self.bind(flag, move |handle| {
            let s = flag.get();
            handle.modify(|list| list.show_vertical_scrollbar.set(s));
        })
    }

    /// Enables type-ahead navigation by providing searchable text per item index.
    pub fn type_ahead_text<F>(self, callback: F) -> Self
    where
        F: 'static + Fn(&mut EventContext, usize) -> Option<String>,
    {
        self.modify(|list: &mut VirtualList| list.type_ahead_text = Some(Box::new(callback)))
    }
}

fn normalize_focused_index(focused: Option<usize>, num_items: usize) -> Option<usize> {
    focused.filter(|index| *index < num_items)
}

fn focus_index_on_focus_in(
    selection: &BTreeSet<usize>,
    num_items: usize,
    focus_first_item_on_focus_in: bool,
) -> Option<usize> {
    selection
        .iter()
        .copied()
        .find(|index| *index < num_items)
        .or_else(|| focus_first_item_on_focus_in.then_some(0).filter(|_| num_items > 0))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn evaluate_indices(range: Range<usize>) -> Vec<usize> {
        (0..range.len())
            .map(|index| VirtualList::evaluate_index(index, range.start, range.end))
            .collect()
    }

    #[test]
    fn test_evaluate_index() {
        // Move forward by 0
        assert_eq!(evaluate_indices(0..4), [0, 1, 2, 3]);
        // Move forward by 1
        assert_eq!(evaluate_indices(1..5), [4, 1, 2, 3]);
        // Move forward by 2
        assert_eq!(evaluate_indices(2..6), [4, 5, 2, 3]);
        // Move forward by 3
        assert_eq!(evaluate_indices(3..7), [4, 5, 6, 3]);
        // Move forward by 4
        assert_eq!(evaluate_indices(4..8), [4, 5, 6, 7]);
        // Move forward by 5
        assert_eq!(evaluate_indices(5..9), [8, 5, 6, 7]);
        // Move forward by 6
        assert_eq!(evaluate_indices(6..10), [8, 9, 6, 7]);
        // Move forward by 7
        assert_eq!(evaluate_indices(7..11), [8, 9, 10, 7]);
        // Move forward by 8
        assert_eq!(evaluate_indices(8..12), [8, 9, 10, 11]);
        // Move forward by 9
        assert_eq!(evaluate_indices(9..13), [12, 9, 10, 11]);
    }

    #[test]
    fn keeps_focused_index_when_in_range() {
        assert_eq!(normalize_focused_index(Some(3), 5), Some(3));
    }

    #[test]
    fn clears_focused_index_when_out_of_range() {
        assert_eq!(normalize_focused_index(Some(5), 5), None);
    }

    #[test]
    fn focuses_selected_item_on_focus_in() {
        let mut selection = BTreeSet::new();
        selection.insert(3);

        assert_eq!(focus_index_on_focus_in(&selection, 5, false), Some(3));
    }

    #[test]
    fn can_leave_focus_empty_when_nothing_is_selected() {
        let selection = BTreeSet::new();

        assert_eq!(focus_index_on_focus_in(&selection, 5, false), None);
    }

    #[test]
    fn falls_back_to_first_item_when_enabled() {
        let selection = BTreeSet::new();

        assert_eq!(focus_index_on_focus_in(&selection, 5, true), Some(0));
    }

    /// Scrolling rebuilds the item bindings; the memos of replaced items must be disposed.
    #[test]
    fn scrolling_disposes_the_memos_of_replaced_items() {
        use crate::context::WindowState;
        use crate::systems::binding_system;
        use vizia_reactive::SignalUpdate;

        let mut cx = Context::default();
        cx.windows.insert(Entity::root(), WindowState::default());
        let created = Signal::new(Vec::<Memo<u32>>::new());

        let list = Signal::new((0..10u32).collect::<Vec<_>>());
        let entity = VirtualList::new(&mut cx, list, 24.0, move |cx, _, item| {
            created.update(|created| created.push(item));
            Label::new(cx, item)
        })
        .entity();
        let visible_range = cx
            .views
            .get(&entity)
            .and_then(|view| view.downcast_ref::<VirtualList>())
            .unwrap()
            .visible_range;

        let live = || {
            created.get_untracked().iter().filter(|memo| memo.try_get_untracked().is_some()).count()
        };
        for range in [0..3, 1..4, 2..5, 3..6, 0..3] {
            visible_range.set(range);
            binding_system(&mut cx);
            assert_eq!(live(), 3);
        }
        assert!(created.get_untracked().len() > 3);
    }

    /// Sends `events` to a fresh list of `num_items` items and returns the indices passed to
    /// `on_focus` and `on_select`, in order.
    fn focus_and_select_callbacks(
        num_items: u32,
        events: impl IntoIterator<Item = ListEvent>,
    ) -> (Vec<usize>, Vec<usize>) {
        use crate::context::WindowState;
        use crate::events::EventManager;
        use std::{cell::RefCell, rc::Rc};

        let mut cx = Context::default();
        cx.windows.insert(Entity::root(), WindowState::default());
        let focused = Rc::new(RefCell::new(Vec::new()));
        let selected = Rc::new(RefCell::new(Vec::new()));
        let (focused_in, selected_in) = (focused.clone(), selected.clone());

        let list = Signal::new((0..num_items).collect::<Vec<_>>());
        let list_entity = VirtualList::new(&mut cx, list, 24.0, |cx, _, item| Label::new(cx, item))
            .on_focus(move |_, index| focused_in.borrow_mut().push(index))
            .on_select(move |_, index| selected_in.borrow_mut().push(index))
            .selectable(Selectable::Single)
            .selection_follows_focus(true)
            .entity();

        for event in events {
            cx.emit_to(list_entity, event);
            EventManager::new().flush_events(&mut cx, |_| {});
        }

        (focused.take(), selected.take())
    }

    #[test]
    fn focus_next_on_an_empty_list_focuses_nothing() {
        assert_eq!(focus_and_select_callbacks(0, [ListEvent::FocusNext]), (vec![], vec![]));
    }

    #[test]
    fn focus_prev_on_an_empty_list_focuses_nothing() {
        assert_eq!(focus_and_select_callbacks(0, [ListEvent::FocusPrev]), (vec![], vec![]));
    }

    #[test]
    fn focus_next_without_focus_starts_at_the_first_item() {
        assert_eq!(
            focus_and_select_callbacks(3, [ListEvent::FocusNext, ListEvent::FocusNext]),
            (vec![0, 1], vec![0, 1])
        );
    }

    #[test]
    fn focus_prev_without_focus_starts_at_the_last_item() {
        assert_eq!(
            focus_and_select_callbacks(3, [ListEvent::FocusPrev, ListEvent::FocusPrev]),
            (vec![2, 1], vec![2, 1])
        );
    }
}
