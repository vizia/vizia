use crate::prelude::*;
use indexmap::IndexMap;

/// A keymap that associates key chords with actions.
///
/// This is useful if you have an application that lets the user configure their key chords.
/// It allows you to check if a particular action is pressed rather than the actual keys.
/// The relationship between a key chord and an action is a many-to-many relationship.
///
/// # Examples
///
/// First we need to create something that represents an action in our application.
/// This is usually an enum.
///
/// ```
/// #[derive(PartialEq, Copy, Clone)]
/// enum Action {
///     One,
///     Two,
///     Three,
/// }
/// ```
///
/// Now we can create a new keymap inside of our application and configure our key chords.
/// We will bind `Action::One` to the key chord `A`, `Action::Two` to the key chord `CTRL+B`
/// and `Action::Three` to the key chord `CTRL+SHIFT+C`. Every action has an associated callback
/// function that gets triggered when the key chord is pressed.
///
/// ```
/// # use vizia_core::prelude::*;
/// #
/// # #[derive(PartialEq, Copy, Clone)]
/// # enum Action {
/// #     One,
/// #     Two,
/// #     Three,
/// # }
/// #
/// let keymap = Keymap::from(vec![
///     (KeyChord::new(Modifiers::empty(), Code::KeyA), KeymapEntry::new(Action::One, |_| debug!("Action One"))),
///     (KeyChord::new(Modifiers::CTRL, Code::KeyB), KeymapEntry::new(Action::Two, |_| debug!("Action Two"))),
///     (KeyChord::new(Modifiers::CTRL | Modifiers::SHIFT, Code::KeyC), KeymapEntry::new(Action::Three, |_| debug!("Action Three"))),
/// ]);
/// ```
///
/// # Event propagation
///
/// By default, a key press which matches an entry of the keymap continues to propagate to the ancestors
/// of the view the keymap is attached to. Call [`KeymapEntry::consume`] on an entry to consume the
/// key press instead. This prevents, for example, an arrow key used by a focused slider from also
/// scrolling a scrollview which contains it.
#[derive(Default)]
pub struct Keymap<T>
where
    T: 'static + Clone + PartialEq + Send + Sync,
{
    entries: IndexMap<KeyChord, Vec<KeymapEntry<T>>>,
}

impl<T> Keymap<T>
where
    T: 'static + Clone + PartialEq + Send + Sync,
{
    /// Creates a new keymap.
    ///
    /// # Examples
    ///
    /// ```
    /// # use vizia_core::prelude::*;
    /// #
    /// # #[derive(Debug, PartialEq, Copy, Clone)]
    /// # enum Action {
    /// #     One,
    /// #     Two,
    /// #     Three,
    /// # }
    /// #
    /// let keymap = Keymap::<Action>::new();
    /// ```
    pub fn new() -> Self {
        Self { entries: IndexMap::new() }
    }

    /// Inserts an entry into the keymap.
    ///
    /// This method is for internal use only.
    /// To insert an entry into the keymap at runtime use the [`KeymapEvent::InsertAction`] event.
    fn insert(&mut self, chord: KeyChord, keymap_entry: KeymapEntry<T>) {
        if let Some(actions) = self.entries.get_mut(&chord) {
            if !actions.contains(&keymap_entry) {
                actions.push(keymap_entry);
            }
        } else {
            self.entries.insert(chord, vec![keymap_entry]);
        }
    }

    /// Removes an entry of the keymap.
    ///
    /// This method is for internal use only.
    /// To remove an entry of the keymap at runtime use the [`KeymapEvent::RemoveAction`] event.
    fn remove(&mut self, chord: &KeyChord, action: &T) {
        if let Some(actions) = self.entries.get_mut(chord)
            && let Some(index) = actions.iter().position(|x| x == action)
        {
            if actions.len() == 1 {
                self.entries.swap_remove(chord);
            } else {
                actions.swap_remove(index);
            }
        }
    }

    /// Returns an iterator over every pressed keymap entry.
    ///
    /// # Examples
    ///
    /// ```
    /// # use vizia_core::prelude::*;
    /// #
    /// # #[derive(Debug, PartialEq, Copy, Clone)]
    /// # enum Action {
    /// #     One,
    /// # }
    /// #
    /// # let cx = &Context::default();
    /// # let keymap = Keymap::<Action>::new();
    /// #
    /// for entry in keymap.pressed_actions(cx, Code::KeyA) {
    ///     debug!("The action {:?} is being pressed!", entry.action());
    /// };
    pub fn pressed_actions(
        &self,
        cx: &Context,
        code: Code,
    ) -> impl Iterator<Item = &KeymapEntry<T>> {
        if let Some(actions) = self.entries.get(&KeyChord::new(cx.modifiers, code)) {
            actions.iter()
        } else {
            [].iter()
        }
    }

    /// Exports all keymap entries and their associated key chords.
    ///
    /// This is useful if you want to have a settings window and need to access every key chord
    /// and keymap entry of a keymap.
    ///
    /// # Examples
    ///
    /// ```
    /// # use vizia_core::prelude::*;
    /// #
    /// # #[derive(Debug, PartialEq, Copy, Clone)]
    /// # enum Action {
    /// #     One,
    /// # }
    /// #
    /// # let keymap = Keymap::<Action>::new();
    /// #
    /// let actions_chords = keymap.export();
    ///
    /// for (chord, entry) in actions_chords {
    ///     debug!("The key chord {:?} triggers the action {:?}!", chord, entry.action());
    /// }
    /// ```
    pub fn export(&self) -> Vec<(&KeyChord, &KeymapEntry<T>)> {
        let mut vec = Vec::new();
        for (chord, entries) in self.entries.iter() {
            for entry in entries {
                vec.push((chord, entry));
            }
        }
        vec
    }
}

impl<T> Model for Keymap<T>
where
    T: 'static + Clone + PartialEq + Send + Sync,
{
    fn event(&mut self, cx: &mut EventContext, event: &mut Event) {
        event.map(|keymap_event, _| match keymap_event {
            KeymapEvent::InsertAction(chord, entry) => self.insert(*chord, entry.clone()),
            KeymapEvent::RemoveAction(chord, action) => self.remove(chord, action),
        });
        event.map(|window_event, meta| match window_event {
            WindowEvent::KeyDown(code, _) => {
                if let Some(entries) = self.entries.get(&KeyChord::new(*cx.modifiers, *code)) {
                    for entry in entries {
                        (entry.on_action())(cx)
                    }

                    if entries.iter().any(|entry| entry.consumes()) {
                        meta.consume();
                    }
                }
            }
            _ => {}
        })
    }
}

impl<T> From<Vec<(KeyChord, KeymapEntry<T>)>> for Keymap<T>
where
    T: 'static + Clone + PartialEq + Send + Sync,
{
    fn from(vec: Vec<(KeyChord, KeymapEntry<T>)>) -> Self {
        let mut keymap = Self::new();
        for (chord, entry) in vec {
            keymap.insert(chord, entry);
        }
        keymap
    }
}

/// An event used to interact with a [`Keymap`] at runtime.
pub enum KeymapEvent<T>
where
    T: 'static + Clone + PartialEq + Send + Sync,
{
    /// Inserts an entry into the [`Keymap`].
    ///
    /// # Examples
    ///
    /// ```
    /// # use vizia_core::prelude::*;
    /// #
    /// # #[derive(PartialEq, Copy, Clone)]
    /// # enum Action {
    /// #     One,
    /// # }
    /// #
    /// # let cx = &mut Context::default();
    /// #
    /// cx.emit(KeymapEvent::InsertAction(
    ///     KeyChord::new(Modifiers::empty(), Code::KeyA),
    ///     KeymapEntry::new(Action::One, |_| debug!("Action One")),
    /// ));
    /// ```
    InsertAction(KeyChord, KeymapEntry<T>),
    /// Removes an entry from the [`Keymap`].
    ///
    /// # Examples
    ///
    /// ```
    /// # use vizia_core::prelude::*;
    /// #
    /// # #[derive(PartialEq, Copy, Clone)]
    /// # enum Action {
    /// #     One,
    /// # }
    /// #
    /// # let cx = &mut Context::default();
    /// #
    /// cx.emit(KeymapEvent::RemoveAction(
    ///     KeyChord::new(Modifiers::empty(), Code::KeyA),
    ///     Action::One,
    /// ));
    /// ```
    RemoveAction(KeyChord, T),
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context::WindowState;
    use crate::events::EventManager;
    use std::{cell::Cell, rc::Rc};

    /// Counts the key presses which reach the view it is attached to.
    struct KeyCounter(Rc<Cell<u32>>);

    impl Model for KeyCounter {
        fn event(&mut self, _: &mut EventContext, event: &mut Event) {
            event.map(|window_event, _| {
                if let WindowEvent::KeyDown(..) = window_event {
                    self.0.set(self.0.get() + 1);
                }
            });
        }
    }

    /// Presses `code` in a view with `keymap` and returns how many times the key press reached its parent.
    fn presses_reaching_parent(keymap: Keymap<&'static str>, code: Code) -> u32 {
        let mut cx = Context::default();
        cx.windows.insert(Entity::root(), WindowState::default());
        let count = Rc::new(Cell::new(0));
        let count_in = count.clone();
        let child = Rc::new(Cell::new(Entity::null()));
        let child_in = child.clone();

        HStack::new(&mut cx, move |cx| {
            KeyCounter(count_in).build(cx);
            child_in.set(
                HStack::new(cx, move |cx| {
                    keymap.build(cx);
                })
                .entity(),
            );
        });

        cx.focused = child.get();
        // Key presses are sent to the focused view and propagate up through its ancestors.
        cx.send_event(
            Event::new(WindowEvent::KeyDown(code, None))
                .origin(Entity::root())
                .propagate(Propagation::Up),
        );
        EventManager::new().flush_events(&mut cx, |_| {});

        count.get()
    }

    /// A keymap with two entries, where only the one for `A` consumes the key press.
    fn keymap(entry_a: KeymapEntry<&'static str>) -> Keymap<&'static str> {
        Keymap::from(vec![
            (KeyChord::new(Modifiers::empty(), Code::KeyA), entry_a),
            (KeyChord::new(Modifiers::empty(), Code::KeyB), KeymapEntry::new("B", |_| {})),
        ])
    }

    #[test]
    fn handled_key_presses_propagate_by_default() {
        let keymap = keymap(KeymapEntry::new("A", |_| {}));
        assert_eq!(presses_reaching_parent(keymap, Code::KeyA), 1);
    }

    #[test]
    fn key_presses_are_consumed_by_entries_which_consume() {
        let keymap = keymap(KeymapEntry::new("A", |_| {}).consume());
        assert_eq!(presses_reaching_parent(keymap, Code::KeyA), 0);
    }

    #[test]
    fn consuming_is_per_entry() {
        let keymap = keymap(KeymapEntry::new("A", |_| {}).consume());
        assert_eq!(presses_reaching_parent(keymap, Code::KeyB), 1);
    }

    #[test]
    fn unhandled_key_presses_propagate() {
        let keymap = keymap(KeymapEntry::new("A", |_| {}).consume());
        assert_eq!(presses_reaching_parent(keymap, Code::KeyC), 1);
    }
}
