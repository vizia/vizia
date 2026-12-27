use vizia_reactive::{Scope, SignalGet, UpdaterEffect};

use crate::{
    binding::BindingHandler, context::SIGNAL_REBUILDS, context::SignalRebuild, prelude::*,
};

/// A binding view that observes a reactive [`vizia_reactive`] signal and rebuilds its
/// contents whenever the signal value changes.
///
/// `Binding` subscribes to
/// the signal's reactive graph and is notified immediately when the signal is mutated,
/// even from inside a model's event handler.
///
/// # Example
/// ```ignore
/// pub struct AppData {
///     pub count: Signal<i32>,
/// }
///
/// impl Model for AppData {
///     fn event(&mut self, _cx: &mut EventContext, event: &mut Event) {
///         event.map(|e, _| match e {
///             AppEvent::Increment => self.count.update(|c| *c += 1),
///         });
///     }
/// }
///
/// // In the view tree:
/// Binding::new(cx, app_data.count, |cx| {
///     Label::new(cx, app_data.count.get(cx).to_string());
/// });
/// ```
pub struct Binding<T: 'static + Clone> {
    entity: Entity,
    content: Option<Box<dyn Fn(&mut Context)>>,
    /// Owns the reactive scope; dropping/disposing it cleans up the `UpdaterEffect`.
    scope: Scope,
    /// Child of `scope` that owns the signals and effects created by the most recent run of the
    /// content closure. It is replaced, and the old one disposed, on every rebuild.
    content_scope: Scope,
    marker: std::marker::PhantomData<T>,
}

impl<T: 'static + Clone> Binding<T> {
    /// Creates a new `Binding`.
    ///
    /// * `signal` — any value implementing [`SignalGet<T>`], typically a [`Signal<T>`].
    /// * `builder` — closure called immediately and on every subsequent signal change to
    ///   (re)build child views. Signals created by the closure are disposed when the binding
    ///   is rebuilt or removed.
    #[allow(clippy::new_ret_no_self)]
    pub fn new<S, F>(cx: &mut Context, signal: S, builder: F)
    where
        S: SignalGet<T> + 'static,
        F: 'static + Fn(&mut Context),
    {
        let entity = cx.entity_manager.create();
        let context_id = cx.context_id;
        cx.tree.add(entity, cx.current()).expect("Failed to add to tree");
        cx.tree.set_ignored(entity, true);
        cx.style.update_parent_window(&cx.tree, entity);

        // Parent the scope to the enclosing one so nested bindings are disposed with it.
        let scope = Scope::current().create_child();
        let content_scope = scope.create_child();

        // Create an UpdaterEffect under the scope.
        // `compute` reads the signal (subscribing to it); `on_change` queues a rebuild.
        scope.enter(|| {
            UpdaterEffect::new(
                move || signal.get(),
                move |_new_value| {
                    SIGNAL_REBUILDS.with_borrow_mut(|set| {
                        set.insert(SignalRebuild { context_id, entity });
                    });
                },
            )
        });

        let binding = Self {
            entity,
            content: Some(Box::new(builder)),
            scope,
            content_scope,
            marker: std::marker::PhantomData,
        };

        // Build initial content.
        binding.build_content(cx);

        cx.bindings.insert(entity, Box::new(binding));

        let _: Handle<Self> =
            Handle { current: entity, entity, p: Default::default(), cx }.ignore();
    }

    fn build_content(&self, cx: &mut Context) {
        if let Some(b) = &self.content {
            self.content_scope.enter(|| {
                cx.with_current(self.entity, |cx| {
                    (b)(cx);
                });
            });
        }
    }
}

impl<T: 'static + Clone> BindingHandler for Binding<T> {
    fn update(&mut self, cx: &mut Context) {
        cx.remove_children(cx.current());

        // Build the new content before disposing the old scope: the closure may remove entities
        // that are not children of this binding, and those must still be able to read their signals.
        let previous_scope = std::mem::replace(&mut self.content_scope, self.scope.create_child());
        self.build_content(cx);
        previous_scope.dispose();
    }

    fn remove(&self, _cx: &mut Context) {
        // Disposing the scope cleans up the UpdaterEffect and unsubscribes from the signal.
        self.scope.dispose();
    }

    fn debug(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("Binding")
    }
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, rc::Rc};

    use crate::{context::WindowState, prelude::*, systems::binding_system};

    fn context() -> Context {
        let mut cx = Context::default();
        cx.windows.insert(Entity::root(), WindowState::default());
        cx
    }

    #[test]
    fn signals_created_by_the_builder_are_disposed_on_rebuild_and_removal() {
        let mut cx = context();
        let trigger = Signal::new(0);
        let created = Rc::new(RefCell::new(Vec::<Signal<i32>>::new()));
        let created_in = created.clone();

        Binding::new(&mut cx, trigger, move |_| {
            trigger.get();
            created_in.borrow_mut().push(Signal::new(1));
        });
        let first = created.borrow()[0];
        assert_eq!(first.try_get_untracked(), Some(1));

        trigger.set(1);
        binding_system(&mut cx);
        let second = created.borrow()[1];
        assert_eq!(first.try_get_untracked(), None);
        assert_eq!(second.try_get_untracked(), Some(1));

        cx.remove_children(Entity::root());
        assert_eq!(second.try_get_untracked(), None);
        assert_eq!(trigger.try_get_untracked(), Some(1));
    }

    #[test]
    fn cached_resource_status_signals_outlive_the_binding_content() {
        let mut cx = context();
        let trigger = Signal::new(0);

        Binding::new(&mut cx, trigger, move |cx| {
            trigger.get();
            cx.resource_status_signal("image.png");
        });
        trigger.set(1);
        binding_system(&mut cx);

        // The status signal is cached in the context, so it must survive the rebuild.
        assert_eq!(cx.resource_status("image.png"), LoadingStatus::NotLoaded);
        cx.resource_manager.set_resource_status("image.png", LoadingStatus::Loaded);
        assert_eq!(cx.resource_status("image.png"), LoadingStatus::Loaded);
    }

    #[test]
    fn nested_binding_signals_are_disposed_when_the_outer_binding_rebuilds() {
        let mut cx = context();
        let outer = Signal::new(0);
        let inner = Signal::new(0);
        let created = Rc::new(RefCell::new(Vec::<Signal<i32>>::new()));
        let created_in = created.clone();

        Binding::new(&mut cx, outer, move |cx| {
            outer.get();
            let created_in = created_in.clone();
            Binding::new(cx, inner, move |_| {
                inner.get();
                created_in.borrow_mut().push(Signal::new(1));
            });
        });
        let first = created.borrow()[0];

        outer.set(1);
        binding_system(&mut cx);
        assert_eq!(first.try_get_untracked(), None);
        assert_eq!(created.borrow().len(), 2);
        assert_eq!(created.borrow()[1].try_get_untracked(), Some(1));

        // The inner binding must still rebuild after its parent was rebuilt.
        inner.set(1);
        binding_system(&mut cx);
        assert_eq!(created.borrow().len(), 3);
        assert_eq!(created.borrow()[1].try_get_untracked(), None);
        assert_eq!(created.borrow()[2].try_get_untracked(), Some(1));
    }
}
