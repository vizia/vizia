use std::cell::Cell;
use std::marker::PhantomData;

use vizia_core::prelude::Runtime;

thread_local! {
    static REGISTRATIONS: Cell<usize> = const { Cell::new(0) };
}

/// Keeps the current thread registered as a UI thread for as long as it's alive.
///
/// That's what makes off-thread `SyncSignal` writes queue their effects for this thread, which
/// `on_frame_update` then drains, the same as `vizia_winit::Application::new` sets up.
///
/// The reactive runtime only knows whether a thread is registered, not how many windows on it
/// need that, and two plugin instances can open editors on the same host thread. So these are
/// counted per thread, and the thread is only unregistered when the last one on it is dropped.
#[must_use]
pub(crate) struct UiThreadRegistration {
    // It has to be released on the thread that took it.
    _not_send: PhantomData<*const ()>,
}

impl UiThreadRegistration {
    #[cfg_attr(debug_assertions, track_caller)]
    pub(crate) fn acquire() -> Self {
        Runtime::init_on_ui_thread();
        REGISTRATIONS.with(|count| count.set(count.get() + 1));
        Self { _not_send: PhantomData }
    }
}

impl Drop for UiThreadRegistration {
    fn drop(&mut self) {
        let remaining = REGISTRATIONS.with(|count| {
            let remaining = count.get() - 1;
            count.set(remaining);
            remaining
        });

        if remaining == 0 {
            Runtime::deinit_on_ui_thread();
        }
    }
}

#[cfg(test)]
static REGISTRY: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// The UI thread registry is global to the process, and an unregistered thread is rejected while
/// another thread is registered. Tests that touch the reactive runtime, or that register
/// threads, hold this so they don't see each other's registrations.
#[cfg(test)]
pub(crate) fn registry_lock() -> std::sync::MutexGuard<'static, ()> {
    REGISTRY.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::thread;

    /// Registers another thread until the returned sender is dropped.
    ///
    /// `is_ui_thread()` is true for every thread while nothing is registered, so without this
    /// an unregistered thread would look registered.
    fn register_another_thread() -> (mpsc::Sender<()>, thread::JoinHandle<()>) {
        let (registered_tx, registered_rx) = mpsc::channel();
        let (stop_tx, stop_rx) = mpsc::channel::<()>();
        let handle = thread::spawn(move || {
            let _registration = UiThreadRegistration::acquire();
            registered_tx.send(()).unwrap();
            let _ = stop_rx.recv();
        });
        registered_rx.recv().unwrap();
        (stop_tx, handle)
    }

    #[test]
    fn closing_one_of_two_windows_keeps_the_thread_registered() {
        let _registry = registry_lock();
        let (stop, other) = register_another_thread();

        let first = UiThreadRegistration::acquire();
        let second = UiThreadRegistration::acquire();
        drop(first);
        let registered = Runtime::is_ui_thread();
        drop(second);

        drop(stop);
        other.join().unwrap();
        assert!(registered);
    }

    #[test]
    fn closing_the_last_window_unregisters_the_thread() {
        let _registry = registry_lock();
        let (stop, other) = register_another_thread();

        let first = UiThreadRegistration::acquire();
        let second = UiThreadRegistration::acquire();
        drop(second);
        drop(first);
        let registered = Runtime::is_ui_thread();

        drop(stop);
        other.join().unwrap();
        assert!(!registered);
    }
}
