#[cfg(target_os = "windows")]
use crate::window::set_cloak;
use crate::{
    convert::{winit_key_code_to_code, winit_key_to_key},
    window::{WinState, Window},
};
#[cfg(feature = "accesskit")]
use accesskit_winit::Adapter;
#[cfg(all(
    feature = "clipboard",
    feature = "wayland",
    any(
        target_os = "linux",
        target_os = "dragonfly",
        target_os = "freebsd",
        target_os = "netbsd",
        target_os = "openbsd"
    )
))]
use copypasta::wayland_clipboard::create_clipboards_from_external;
use hashbrown::HashMap;
use log::warn;
use std::{error::Error, fmt::Display, path::PathBuf, sync::Arc};
use vizia_input::ImeState;

// #[cfg(feature = "accesskit")]
// use accesskit::{Action, NodeBuilder, NodeId, TreeUpdate};
// #[cfg(feature = "accesskit")]
// use accesskit_winit;
use vizia_core::context::EventProxy;
use vizia_core::events::ProxyEvent;
use vizia_core::prelude::*;
use vizia_core::{backend::*, events::EventManager};
use vizia_reactive::Runtime;
use winit::{
    application::ApplicationHandler,
    dpi::{LogicalPosition, LogicalSize, PhysicalPosition, PhysicalSize},
    error::EventLoopError,
    event::ElementState,
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy},
    keyboard::{NativeKeyCode, PhysicalKey},
    window::{CursorIcon, CustomCursor, WindowAttributes, WindowId, WindowLevel},
};

#[cfg(all(
    feature = "clipboard",
    feature = "wayland",
    any(
        target_os = "linux",
        target_os = "dragonfly",
        target_os = "freebsd",
        target_os = "netbsd",
        target_os = "openbsd"
    )
))]
use winit::raw_window_handle::{HasDisplayHandle, RawDisplayHandle};

// #[cfg(all(
//     feature = "clipboard",
//     feature = "wayland",
//     any(
//         target_os = "linux",
//         target_os = "dragonfly",
//         target_os = "freebsd",
//         target_os = "netbsd",
//         target_os = "openbsd"
//     )
// ))]
// use raw_window_handle::{HasRawDisplayHandle, RawDisplayHandle};
use vizia_window::{Anchor, AnchorTarget, WindowPosition};

#[derive(Debug)]
pub enum UserEvent {
    Event(ProxyEvent),
    #[cfg(feature = "accesskit")]
    AccessKitEvent(accesskit_winit::Event),
    #[cfg(feature = "tray")]
    TrayIconEvent(tray_icon::TrayIconEvent),
    #[cfg(feature = "tray")]
    TrayMenuEvent(tray_icon::menu::MenuEvent),
}

#[cfg(feature = "accesskit")]
impl From<accesskit_winit::Event> for UserEvent {
    fn from(action_request_event: accesskit_winit::Event) -> Self {
        UserEvent::AccessKitEvent(action_request_event)
    }
}

type IdleCallback = Option<Box<dyn Fn(&mut Context)>>;

#[cfg(feature = "tray")]
type TrayIconBuilderCallback = Box<dyn FnOnce() -> tray_icon::TrayIconBuilder + Send>;

#[derive(Debug)]
pub enum ApplicationError {
    EventLoopError(EventLoopError),
    LogError,
}

impl Display for ApplicationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ApplicationError::EventLoopError(ele) => write!(f, "{}", ele),
            ApplicationError::LogError => write!(f, "log error"),
        }
    }
}

impl std::error::Error for ApplicationError {}

/// Creating an application creates a `Context`. Create windows explicitly with `Window::new`.
///
/// # Example
/// ```no_run
/// # use vizia_core::prelude::*;
/// # use vizia_winit::application::Application;
/// # use vizia_winit::window::Window;
/// Application::new(|cx| {
///     Window::new(cx, |cx| {
///         Label::new(cx, "Hello, Vizia!");
///     });
/// })
/// .run();
///```
/// Calling `run()` on the `Application` enters the event loop.
pub struct Application {
    cx: BackendContext,
    event_manager: EventManager,
    pub(crate) event_loop: Option<EventLoop<UserEvent>>,
    on_idle: IdleCallback,
    control_flow: ControlFlow,
    event_loop_proxy: EventLoopProxy<UserEvent>,
    windows: HashMap<WindowId, WinState>,
    window_ids: HashMap<Entity, WindowId>,
    /// File drags from the OS received since the last pass of the event loop.
    pending_file_drags: Vec<PendingFileDrag>,
    custom_cursors: Arc<HashMap<CursorIcon, CustomCursor>>,
    exit_when_no_windows: bool,
    had_windows: bool,
    #[cfg(feature = "tray")]
    tray_icon_builder: Option<TrayIconBuilderCallback>,
    #[cfg(all(
        feature = "tray",
        not(any(
            target_os = "linux",
            target_os = "dragonfly",
            target_os = "freebsd",
            target_os = "netbsd",
            target_os = "openbsd"
        ))
    ))]
    tray_icon: Option<tray_icon::TrayIcon>,
    #[cfg(feature = "accesskit")]
    accesskit_adapter: Option<accesskit_winit::Adapter>,
    #[cfg(feature = "accesskit")]
    adapter_initialized: bool,
}

pub struct WinitEventProxy(EventLoopProxy<UserEvent>);

impl EventProxy for WinitEventProxy {
    fn send(&self, event: ProxyEvent) -> Result<(), ()> {
        self.0.send_event(UserEvent::Event(event)).map_err(|_| ())
    }

    fn make_clone(&self) -> Box<dyn EventProxy> {
        Box::new(WinitEventProxy(self.0.clone()))
    }
}

impl Application {
    pub fn new<F>(content: F) -> Self
    where
        F: 'static + FnOnce(&mut Context),
    {
        let context = Context::new();

        let event_loop =
            EventLoop::<UserEvent>::with_user_event().build().expect("Failed to create event loop");

        let mut cx = BackendContext::new(context);

        // Mark the current thread as the UI thread so that rayon workers
        // correctly enqueue effects via SYNC_RUNTIME instead of the
        // thread-local RUNTIME (which nobody drains).
        Runtime::init_on_ui_thread();

        let proxy = event_loop.create_proxy();
        cx.set_event_proxy(Box::new(WinitEventProxy(proxy.clone())));

        // Wake the event loop when a SyncSignal changes off the UI thread.
        let waker_proxy = proxy.clone();
        Runtime::set_sync_effect_waker(move || {
            let _ = waker_proxy.send_event(UserEvent::Event(ProxyEvent::new(())));
        });

        cx.renegotiate_language();
        cx.0.add_built_in_translations();
        (content)(cx.context());
        cx.0.add_built_in_styles();

        Self {
            cx,
            event_manager: EventManager::new(),
            event_loop: Some(event_loop),
            on_idle: None,
            control_flow: ControlFlow::Wait,
            event_loop_proxy: proxy,
            windows: HashMap::new(),
            window_ids: HashMap::new(),
            pending_file_drags: Vec::new(),
            custom_cursors: Arc::new(HashMap::new()),
            exit_when_no_windows: true,
            had_windows: false,
            #[cfg(feature = "tray")]
            tray_icon_builder: None,
            #[cfg(all(
                feature = "tray",
                not(any(
                    target_os = "linux",
                    target_os = "dragonfly",
                    target_os = "freebsd",
                    target_os = "netbsd",
                    target_os = "openbsd"
                ))
            ))]
            tray_icon: None,
            #[cfg(feature = "accesskit")]
            accesskit_adapter: None,
            #[cfg(feature = "accesskit")]
            adapter_initialized: false,
        }
    }

    fn create_window(
        &mut self,
        event_loop: &ActiveEventLoop,
        window_entity: Entity,
        window_description: &WindowDescription,
        #[allow(unused_variables)] owner: Option<Arc<winit::window::Window>>,
    ) -> Result<Arc<winit::window::Window>, Box<dyn Error>> {
        let window_attributes = apply_window_description(window_description);

        let window_state = WinState::new(
            event_loop,
            window_entity,
            window_attributes,
            window_description.skia_resource_cache_limit,
            owner,
        )?;
        let window = window_state.window.clone();

        if let Some(position) = window_description.position {
            window.set_outer_position(LogicalPosition::new(position.x, position.y));
        } else {
            let (anchor, mut parent_anchor) =
                match (window_description.anchor, window_description.parent_anchor) {
                    (Some(a), None) => (Some(a), Some(a)),
                    (None, Some(b)) => (Some(b.opposite()), Some(b)),
                    t => t,
                };

            if let Some(anchor) = anchor {
                let (y, x) = match anchor {
                    Anchor::TopLeft => (0.0, 0.0),
                    Anchor::TopCenter => (0.0, 0.5),
                    Anchor::TopRight => (0.0, 1.0),
                    Anchor::Left => (0.5, 0.0),
                    Anchor::Center => (0.5, 0.5),
                    Anchor::Right => (0.5, 1.0),
                    Anchor::BottomLeft => (1.0, 0.0),
                    Anchor::BottomCenter => (1.0, 0.5),
                    Anchor::BottomRight => (1.0, 1.0),
                };

                let window_size = window.inner_size();
                let anchor_target = window_description.anchor_target.unwrap_or_default();
                let parent = match anchor_target {
                    AnchorTarget::Monitor => window
                        .current_monitor()
                        .map(|monitor| (PhysicalPosition::default(), monitor.size())),
                    AnchorTarget::Window => self
                        .cx
                        .0
                        .tree
                        .get_parent_window(window_entity)
                        .and_then(|parent_window| self.window_ids.get(&parent_window))
                        .and_then(|id| self.windows.get(id))
                        .and_then(|WinState { window, .. }| {
                            let position = window
                                .outer_position()
                                .inspect_err(|e| warn!("can't get window position: {e:?}"));
                            Some((position.ok()?, window.inner_size()))
                        }),
                    AnchorTarget::Mouse => self
                        .cx
                        .0
                        .tree
                        .get_parent_window(window_entity)
                        .and_then(|parent_window| self.window_ids.get(&parent_window))
                        .and_then(|id| self.windows.get(id))
                        .and_then(|WinState { window, .. }| {
                            window
                                .outer_position()
                                .inspect_err(|e| warn!("can't get window position: {e:?}"))
                                .ok()
                        })
                        .map(|pos| {
                            (
                                PhysicalPosition::new(
                                    pos.x + self.cx.0.mouse.cursor_x as i32,
                                    pos.y + self.cx.0.mouse.cursor_y as i32,
                                ),
                                PhysicalSize::new(0, 0),
                            )
                        }),
                };

                if let Some((parent_position, parent_size)) = parent {
                    if anchor_target != AnchorTarget::Window {
                        parent_anchor = Some(anchor);
                    }

                    let (py, px) = match parent_anchor.unwrap_or_default() {
                        Anchor::TopLeft => (0.0, 0.0),
                        Anchor::TopCenter => (0.0, 0.5),
                        Anchor::TopRight => (0.0, 1.0),
                        Anchor::Left => (0.5, 0.0),
                        Anchor::Center => (0.5, 0.5),
                        Anchor::Right => (0.5, 1.0),
                        Anchor::BottomLeft => (1.0, 0.0),
                        Anchor::BottomCenter => (1.0, 0.5),
                        Anchor::BottomRight => (1.0, 1.0),
                    };

                    let x = (((parent_size.width as f32 * px) as i32
                        - (window_size.width as f32 * x) as i32)
                        as f32) as i32;
                    let y = (((parent_size.height as f32 * py) as i32
                        - (window_size.height as f32 * y) as i32)
                        as f32) as i32;
                    let offset = window_description.offset.unwrap_or_default();
                    let offset: PhysicalPosition<i32> = PhysicalPosition::from_logical(
                        LogicalPosition::new(offset.x, offset.y),
                        window.scale_factor(),
                    );

                    window.set_outer_position(PhysicalPosition::new(
                        parent_position.x + x + offset.x,
                        parent_position.y + y + offset.y,
                    ));
                }
            }
        }

        let window_id = window_state.window.id();
        self.windows.insert(window_id, window_state);
        self.window_ids.insert(window_entity, window_id);

        #[cfg(all(
            feature = "clipboard",
            feature = "wayland",
            any(
                target_os = "linux",
                target_os = "dragonfly",
                target_os = "freebsd",
                target_os = "netbsd",
                target_os = "openbsd"
            )
        ))]
        self.init_wayland_clipboard(window_entity, &window);

        self.had_windows = true;
        Ok(window)
    }

    #[cfg(all(
        feature = "clipboard",
        feature = "wayland",
        any(
            target_os = "linux",
            target_os = "dragonfly",
            target_os = "freebsd",
            target_os = "netbsd",
            target_os = "openbsd"
        )
    ))]
    fn init_wayland_clipboard(&mut self, window_entity: Entity, window: &winit::window::Window) {
        let Ok(display_handle) = window.display_handle() else {
            return;
        };

        if let RawDisplayHandle::Wayland(handle) = display_handle.as_raw() {
            // SAFETY: The display handle is from a live window and is valid for the provider's lifetime.
            let (_, clipboard) =
                unsafe { create_clipboards_from_external(handle.display.as_ptr()) };
            self.cx.set_clipboard_provider(window_entity, Box::new(clipboard));
        }
    }

    /// Sets the default built-in theming to be ignored.
    pub fn ignore_default_theme(mut self) -> Self {
        self.cx.context().ignore_default_theme = true;
        self
    }

    pub fn should_poll(mut self) -> Self {
        self.control_flow = ControlFlow::Poll;

        self
    }

    /// Takes a closure which will be called at the end of every loop of the application.
    ///
    /// The callback provides a place to run 'idle' processing and happens at the end of each loop but before drawing.
    /// If the callback pushes events into the queue in state then the event loop will re-run. Care must be taken not to
    /// push events into the queue every time the callback runs unless this is intended.
    ///
    /// # Example
    ///
    /// ```no_run
    /// # use vizia_core::prelude::*;
    /// # use vizia_winit::application::Application;
    /// # use vizia_winit::window::Window;
    /// #
    /// Application::new(|cx| {
    ///     Window::new(cx, |cx| {
    ///         // Build application here
    ///     });
    /// })
    /// .on_idle(|cx| {
    ///     // Code here runs at the end of every event loop after OS and vizia events have been handled
    /// })
    /// .run();
    /// ```
    pub fn on_idle<F: 'static + Fn(&mut Context)>(mut self, callback: F) -> Self {
        self.on_idle = Some(Box::new(callback));

        self
    }

    /// Controls whether the application exits automatically when all windows are closed.
    ///
    /// Defaults to `true`. The exit only triggers once at least one window has been opened and
    /// then all windows are closed, so applications that start without windows are not affected
    /// until their first window is created and subsequently closed.
    /// Set to `false` to keep the event loop running as a daemon even after all windows close.
    pub fn exit_when_no_windows(mut self, exit: bool) -> Self {
        self.exit_when_no_windows = exit;
        self
    }

    /// Adds a system tray icon to the application, built with the [`tray-icon`](https://docs.rs/tray-icon) crate.
    ///
    /// The provided closure is called once the event loop is running and should return a
    /// [`tray_icon::TrayIconBuilder`] describing the tray icon. The returned builder is built by
    /// vizia at the appropriate time for each platform:
    ///
    /// - On Windows the tray icon is created once the event loop has started.
    /// - On macOS the tray icon is created once the event loop has started, as required by the OS.
    /// - On Linux and the BSDs the closure is invoked on a dedicated thread which initializes
    ///   `gtk`, since the tray icon requires gtk while winit does not use it. This is why the
    ///   closure must be `Send`.
    ///
    /// [`tray_icon::TrayIconEvent`]s and [`tray_icon::menu::MenuEvent`]s are forwarded to the
    /// application and propagated through the entire tree, so they can be handled from any view
    /// or model with [`Event::map`](vizia_core::events::Event::map).
    ///
    /// # Example
    ///
    /// ```no_run
    /// # use vizia_core::prelude::*;
    /// # use vizia_winit::application::Application;
    /// # use vizia_winit::tray_icon;
    /// # let icon_rgba: Vec<u8> = vec![255; 32 * 32 * 4];
    /// Application::new(|cx| {
    ///     // Build application here
    /// })
    /// .with_tray_icon(move || {
    ///     let icon = tray_icon::Icon::from_rgba(icon_rgba, 32, 32).unwrap();
    ///     tray_icon::TrayIconBuilder::new().with_tooltip("My app").with_icon(icon)
    /// })
    /// .run();
    /// ```
    #[cfg(feature = "tray")]
    pub fn with_tray_icon<F>(mut self, build_tray: F) -> Self
    where
        F: FnOnce() -> tray_icon::TrayIconBuilder + Send + 'static,
    {
        // Forward tray icon and tray menu events to the event loop, waking it up in the process.
        let proxy = self.event_loop_proxy.clone();
        tray_icon::TrayIconEvent::set_event_handler(Some(move |event| {
            let _ = proxy.send_event(UserEvent::TrayIconEvent(event));
        }));

        let proxy = self.event_loop_proxy.clone();
        tray_icon::menu::MenuEvent::set_event_handler(Some(move |event| {
            let _ = proxy.send_event(UserEvent::TrayMenuEvent(event));
        }));

        self.tray_icon_builder = Some(Box::new(build_tray));
        self
    }

    #[cfg(all(
        feature = "tray",
        not(any(
            target_os = "linux",
            target_os = "dragonfly",
            target_os = "freebsd",
            target_os = "netbsd",
            target_os = "openbsd"
        ))
    ))]
    fn create_tray_icon(&mut self) {
        let Some(build_tray) = self.tray_icon_builder.take() else {
            return;
        };

        match (build_tray)().build() {
            Ok(tray_icon) => self.tray_icon = Some(tray_icon),
            Err(err) => warn!("Failed to create tray icon: {}", err),
        }

        // On macOS the main run loop must be woken up for the tray icon to show up immediately.
        #[cfg(target_os = "macos")]
        if let Some(run_loop) = objc2_core_foundation::CFRunLoop::main() {
            run_loop.wake_up();
        }
    }

    /// Returns a `ContextProxy` which can be used to send events from another thread.
    pub fn get_proxy(&self) -> ContextProxy {
        self.cx.0.get_proxy()
    }

    pub fn run(mut self) -> Result<(), ApplicationError> {
        // Winit doesn't use gtk on Linux but the tray icon requires it, so initialize gtk and
        // create the tray icon on a dedicated thread.
        #[cfg(all(
            feature = "tray",
            any(
                target_os = "linux",
                target_os = "dragonfly",
                target_os = "freebsd",
                target_os = "netbsd",
                target_os = "openbsd"
            )
        ))]
        if let Some(build_tray) = self.tray_icon_builder.take() {
            std::thread::spawn(move || {
                if let Err(err) = gtk::init() {
                    warn!("Failed to initialize gtk for the tray icon: {}", err);
                    return;
                }

                match (build_tray)().build() {
                    Ok(_tray_icon) => gtk::main(),
                    Err(err) => warn!("Failed to create tray icon: {}", err),
                }
            });
        }

        self.event_loop.take().unwrap().run_app(&mut self).map_err(ApplicationError::EventLoopError)
    }
}

impl ApplicationHandler<UserEvent> for Application {
    fn user_event(&mut self, _event_loop: &ActiveEventLoop, user_event: UserEvent) {
        match user_event {
            UserEvent::Event(event) => {
                self.cx.send_event(event.into_event());
            }

            #[cfg(feature = "tray")]
            UserEvent::TrayIconEvent(event) => {
                self.cx.send_event(
                    Event::new(event)
                        .target(Entity::root())
                        .origin(Entity::root())
                        .propagate(Propagation::Subtree),
                );
            }

            #[cfg(feature = "tray")]
            UserEvent::TrayMenuEvent(event) => {
                self.cx.send_event(
                    Event::new(event)
                        .target(Entity::root())
                        .origin(Entity::root())
                        .propagate(Propagation::Subtree),
                );
            }

            #[cfg(feature = "accesskit")]
            UserEvent::AccessKitEvent(access_event) => {
                match access_event.window_event {
                    accesskit_winit::WindowEvent::InitialTreeRequested => {
                        let tree_update = self.cx.init_accessibility_tree();
                        if let Some(adapter) = &mut self.accesskit_adapter {
                            adapter.update_if_active(|| {
                                self.adapter_initialized = true;
                                tree_update
                            });
                        }
                    }
                    accesskit_winit::WindowEvent::ActionRequested(action_request) => {
                        let node_id = action_request.target_node;

                        if action_request.action != Action::ScrollIntoView {
                            let entity = Entity::new(node_id.0, 0);

                            // Handle focus action from screen reader
                            if action_request.action == Action::Focus {
                                self.cx.0.with_current(entity, |cx| {
                                    cx.focus();
                                });
                            }

                            self.cx.send_event(
                                Event::new(WindowEvent::ActionRequest(action_request))
                                    .direct(entity),
                            );
                        }
                    }
                    accesskit_winit::WindowEvent::AccessibilityDeactivated => todo!(),
                }
            }
        }
    }

    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.windows.is_empty() {
            if self.custom_cursors.is_empty() {
                self.custom_cursors = Arc::new(load_default_cursors(event_loop));
            }
            self.cx.0.add_built_in_styles();

            // Create user-defined windows.
            for (window_entity, window_state) in self.cx.0.windows.clone().into_iter() {
                let owner = window_state.owner.and_then(|entity| {
                    self.window_ids
                        .get(&entity)
                        .and_then(|id| self.windows.get(id).map(|ws| ws.window.clone()))
                });

                let window = self
                    .create_window(
                        event_loop,
                        window_entity,
                        &window_state.window_description,
                        owner,
                    )
                    .expect("Failed to create window");

                #[cfg(feature = "accesskit")]
                if self.accesskit_adapter.is_none() {
                    self.accesskit_adapter = Some(Adapter::with_event_loop_proxy(
                        event_loop,
                        &window,
                        self.event_loop_proxy.clone(),
                    ));
                }

                self.cx.add_main_window(
                    window_entity,
                    &window_state.window_description,
                    window.scale_factor() as f32,
                );
                window.set_visible(window_state.window_description.visible);

                self.cx.0.with_current(window_entity, |cx| {
                    if let Some(content) = &window_state.content {
                        (content)(cx)
                    }
                });
                self.cx.mutate_window(window_entity, |cx, win: &mut Window| {
                    win.window = Some(window.clone());
                    win.custom_cursors = self.custom_cursors.clone();
                    if let Some(callback) = &win.on_create {
                        (callback)(&mut EventContext::new_with_current(
                            cx.context(),
                            window_entity,
                        ));
                    }
                });
                if self.windows.len() == 1
                    && let Some(theme) = window.theme()
                {
                    let theme = match theme {
                        winit::window::Theme::Light => ThemeMode::LightMode,
                        winit::window::Theme::Dark => ThemeMode::DarkMode,
                    };
                    self.cx.emit_origin(WindowEvent::ThemeChanged(theme));
                }
                self.cx.needs_refresh(window_entity);
            }
        }
    }

    fn window_event(
        &mut self,
        _event_loop: &ActiveEventLoop,
        window_id: WindowId,
        event: winit::event::WindowEvent,
    ) {
        let window = match self.windows.get_mut(&window_id) {
            Some(window) => window,
            None => return,
        };

        match event {
            winit::event::WindowEvent::Resized(size) => {
                sync_window_size(&mut self.cx, window, size);
                window.window().request_redraw();

                #[cfg(target_os = "windows")]
                {
                    self.event_manager.flush_events(self.cx.context(), |_| {});

                    self.cx.process_style_updates();

                    if self.cx.process_animations() {
                        window.window().request_redraw();
                    }

                    self.cx.process_visual_updates();

                    // #[cfg(feature = "accesskit")]

                    // self.cx.process_tree_updates(|tree_updates| {
                    //     for update in tree_updates.iter_mut() {
                    //         self.accesskit_adapter
                    //             .unwrap()
                    //             .update_if_active(|| update.take().unwrap());
                    //     }
                    // });

                    // for update in self.cx.0.tree_updates.iter_mut() {
                    //     self.accesskit_adapter
                    //         .as_mut()
                    //         .unwrap()
                    //         .update_if_active(|| update.take().unwrap());
                    // }

                    // self.cx.0.tree_updates.clear();

                    window.window().request_redraw();
                }
            }

            winit::event::WindowEvent::Moved(position) => {
                let window_entity = window.entity;
                self.cx.emit_window_event(
                    window_entity,
                    WindowEvent::WindowMoved(WindowPosition { x: position.x, y: position.y }),
                );

                #[cfg(target_os = "windows")]
                {
                    self.event_manager.flush_events(self.cx.context(), |_| {});

                    self.cx.process_style_updates();

                    if self.cx.process_animations() {
                        window.window().request_redraw();
                    }

                    self.cx.process_visual_updates();

                    // #[cfg(feature = "accesskit")]

                    // self.cx.process_tree_updates(|tree_updates| {
                    //     for update in tree_updates.iter_mut() {
                    //         self.accesskit_adapter
                    //             .unwrap()
                    //             .update_if_active(|| update.take().unwrap());
                    //     }
                    // });

                    // for update in self.cx.0.tree_updates.iter_mut() {
                    //     self.accesskit_adapter
                    //         .as_mut()
                    //         .unwrap()
                    //         .update_if_active(|| update.take().unwrap());
                    // }

                    // self.cx.0.tree_updates.clear();
                }
            }

            winit::event::WindowEvent::CloseRequested | winit::event::WindowEvent::Destroyed => {
                let window_entity = window.entity;
                self.cx.emit_window_event(window_entity, WindowEvent::WindowClose);
            }
            winit::event::WindowEvent::HoveredFile(path) => {
                let modifiers = *self.cx.modifiers();
                let pending = &mut self.pending_file_drags;
                queue_file_drag(
                    pending,
                    window.entity,
                    FileDragPhase::Enter,
                    Some(path),
                    modifiers,
                );
            }
            winit::event::WindowEvent::HoveredFileCancelled => {
                let modifiers = *self.cx.modifiers();
                let pending = &mut self.pending_file_drags;
                queue_file_drag(pending, window.entity, FileDragPhase::Leave, None, modifiers);
            }
            winit::event::WindowEvent::DroppedFile(path) => {
                let modifiers = *self.cx.modifiers();
                let pending = &mut self.pending_file_drags;
                queue_file_drag(pending, window.entity, FileDragPhase::Drop, Some(path), modifiers);
            }
            winit::event::WindowEvent::Focused(is_focused) => {
                self.cx.emit_window_event(window.entity, WindowEvent::WindowFocused(is_focused));

                self.cx.0.window_has_focus = is_focused;
                // #[cfg(feature = "accesskit")]
                // accesskit.update_if_active(|| TreeUpdate {
                //     nodes: vec![],
                //     tree: None,
                //     focus: is_focused.then_some(self.cx.focused().accesskit_id()).unwrap_or(NodeId(0)),
                // });
            }
            winit::event::WindowEvent::KeyboardInput { device_id: _, event, is_synthetic: _ } => {
                let code = match event.physical_key {
                    PhysicalKey::Code(code) => winit_key_code_to_code(code),
                    PhysicalKey::Unidentified(native) => match native {
                        NativeKeyCode::Windows(_scancode) => return,
                        _ => return,
                    },
                };

                let key = match &event.logical_key {
                    winit::keyboard::Key::Named(named_key) => winit_key_to_key(*named_key),
                    winit::keyboard::Key::Character(character) => {
                        Some(vizia_input::Key::Character(character.to_string()))
                    }
                    winit::keyboard::Key::Unidentified(_) => {
                        Some(vizia_input::Key::Named(vizia_input::NamedKey::Unidentified))
                    }
                    winit::keyboard::Key::Dead(_) => {
                        Some(vizia_input::Key::Named(vizia_input::NamedKey::Dead))
                    }
                };

                if event.state == ElementState::Pressed {
                    match &event.logical_key {
                        winit::keyboard::Key::Character(character) => {
                            if let Some(character) = character.as_str().chars().next() {
                                self.cx.emit_window_event(
                                    window.entity,
                                    WindowEvent::CharInput(character),
                                );
                            }
                        }
                        // Some platforms report space as a named key instead of character text.
                        winit::keyboard::Key::Named(winit::keyboard::NamedKey::Space) => {
                            self.cx.emit_window_event(window.entity, WindowEvent::CharInput(' '));
                        }
                        _ => {}
                    }
                }

                let event = match event.state {
                    winit::event::ElementState::Pressed => WindowEvent::KeyDown(code, key),
                    winit::event::ElementState::Released => WindowEvent::KeyUp(code, key),
                };

                self.cx.emit_window_event(window.entity, event);
            }
            winit::event::WindowEvent::ModifiersChanged(modifiers) => {
                self.cx.modifiers().set(Modifiers::SHIFT, modifiers.state().shift_key());

                self.cx.modifiers().set(Modifiers::ALT, modifiers.state().alt_key());

                self.cx.modifiers().set(Modifiers::CTRL, modifiers.state().control_key());

                self.cx.modifiers().set(Modifiers::SUPER, modifiers.state().super_key());
            }
            winit::event::WindowEvent::Ime(ime) => match ime {
                winit::event::Ime::Enabled => {
                    self.cx.0.set_ime_state(ImeState::StartComposition);
                    self.cx.emit_window_event(window.entity, WindowEvent::ImeActivate(true));
                }
                winit::event::Ime::Preedit(text, cursor) => {
                    self.cx.0.set_ime_state(ImeState::Composing {
                        preedit: Some(text.clone()),
                        cursor_pos: cursor,
                    });
                    self.cx.emit_window_event(window.entity, WindowEvent::ImePreedit(text, cursor));
                }
                winit::event::Ime::Commit(text) => {
                    self.cx.0.set_ime_state(ImeState::EndComposition);
                    self.cx.emit_window_event(window.entity, WindowEvent::ImeCommit(text));
                }
                winit::event::Ime::Disabled => {
                    self.cx.0.set_ime_state(ImeState::Inactive);
                    self.cx.emit_window_event(window.entity, WindowEvent::ImeActivate(false));
                }
            },
            winit::event::WindowEvent::CursorMoved { device_id: _, position } => {
                self.cx.emit_window_event(
                    window.entity,
                    WindowEvent::MouseMove(position.x as f32, position.y as f32),
                );
            }
            winit::event::WindowEvent::CursorEntered { device_id: _ } => {
                self.cx.emit_window_event(window.entity, WindowEvent::MouseEnter);
            }
            winit::event::WindowEvent::CursorLeft { device_id: _ } => {
                self.cx.emit_window_event(window.entity, WindowEvent::MouseLeave);
            }
            winit::event::WindowEvent::MouseWheel { device_id: _, delta, phase: _ } => {
                let out_event = match delta {
                    winit::event::MouseScrollDelta::LineDelta(x, y) => {
                        WindowEvent::MouseScroll(x, y)
                    }
                    winit::event::MouseScrollDelta::PixelDelta(pos) => {
                        WindowEvent::MouseScrollPixels(pos.x as f32, pos.y as f32)
                    }
                };

                self.cx.emit_window_event(window.entity, out_event);
            }
            winit::event::WindowEvent::MouseInput { device_id: _, state, button } => {
                let button = match button {
                    winit::event::MouseButton::Left => MouseButton::Left,
                    winit::event::MouseButton::Right => MouseButton::Right,
                    winit::event::MouseButton::Middle => MouseButton::Middle,
                    winit::event::MouseButton::Other(val) => MouseButton::Other(val),
                    winit::event::MouseButton::Back => MouseButton::Back,
                    winit::event::MouseButton::Forward => MouseButton::Forward,
                };

                let event = match state {
                    winit::event::ElementState::Pressed => WindowEvent::MouseDown(button),
                    winit::event::ElementState::Released => WindowEvent::MouseUp(button),
                };

                self.cx.emit_window_event(window.entity, event);
            }

            winit::event::WindowEvent::ScaleFactorChanged {
                scale_factor,
                inner_size_writer: _,
            } => {
                self.cx.set_scale_factor(window.entity, scale_factor);
                self.cx.needs_refresh(window.entity);
            }
            winit::event::WindowEvent::ThemeChanged(theme) => {
                let theme = match theme {
                    winit::window::Theme::Light => ThemeMode::LightMode,
                    winit::window::Theme::Dark => ThemeMode::DarkMode,
                };
                self.cx.emit_window_event(window.entity, WindowEvent::ThemeChanged(theme));
            }
            winit::event::WindowEvent::Occluded(_) => {}
            winit::event::WindowEvent::RedrawRequested => {
                let winit_size = window.window().inner_size();
                if sync_window_size(&mut self.cx, window, winit_size) {
                    self.cx.process_style_updates();
                    self.cx.process_visual_updates();
                }

                let _scope = vizia_core::profiling::scope("draw");
                window.make_current();
                if self.cx.draw(window.entity, &mut window.surface, &mut window.dirty_surface) {
                    window.swap_buffers();
                }

                // Un-cloak
                #[cfg(target_os = "windows")]
                if window.is_initially_cloaked {
                    window.is_initially_cloaked = false;
                    set_cloak(window.window(), false);
                }
            }

            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if self.custom_cursors.is_empty() {
            self.custom_cursors = Arc::new(load_default_cursors(event_loop));
        }

        event_loop.set_control_flow(self.control_flow);

        let update_scope = vizia_core::profiling::scope("update");

        Runtime::drain_pending_work();

        send_file_drags(&mut self.cx, &mut self.pending_file_drags);

        self.event_manager.flush_events(self.cx.context(), |_| {});

        self.cx.process_style_updates();

        if self.cx.process_animations() {
            for window in self.windows.values() {
                window.window().request_redraw();
            }
        }

        self.cx.process_visual_updates();

        #[cfg(feature = "accesskit")]
        {
            self.cx.process_tree_updates();

            if self.adapter_initialized {
                for update in self.cx.0.tree_updates.iter_mut() {
                    self.accesskit_adapter
                        .as_mut()
                        .unwrap()
                        .update_if_active(|| update.take().unwrap());
                }
            }

            self.cx.0.tree_updates.clear();
        }

        if let Some(idle_callback) = &self.on_idle {
            self.cx.set_current(Entity::root());
            (idle_callback)(self.cx.context());
        }
        drop(update_scope);

        if self.cx.has_queued_events() {
            self.event_loop_proxy
                .send_event(UserEvent::Event(ProxyEvent::new(())))
                .expect("Failed to send event");
        }

        for window in self.windows.values() {
            let needs_redraw = self.cx.0.windows.get(&window.entity).is_some_and(|window_state| {
                !window_state.redraw_list.is_empty() || window_state.dirty_rect.is_some()
            });
            if needs_redraw {
                window.window().request_redraw();
            }
        }

        if self.control_flow != ControlFlow::Poll {
            if let Some(timer_time) = self.cx.get_next_timer_time() {
                event_loop.set_control_flow(ControlFlow::WaitUntil(timer_time));
            } else {
                event_loop.set_control_flow(ControlFlow::Wait);
            }
        }

        let window_entities = self
            .cx
            .0
            .windows
            .iter()
            .filter_map(|(entity, state)| state.should_close.then_some(*entity))
            .collect::<Vec<_>>();

        for window_entity in window_entities {
            self.cx.0.remove(window_entity);
        }

        // Sync OS window state with the logical window map.
        self.windows.retain(|_, win| self.cx.0.windows.contains_key(&win.entity));
        self.window_ids.retain(|e, _| self.cx.0.windows.contains_key(e));

        // Create any logical windows that don't yet have an OS window.
        if self.windows.len() != self.cx.0.windows.len() {
            for (window_entity, window_state) in self.cx.0.windows.clone().iter() {
                if !self.window_ids.contains_key(window_entity) {
                    let owner = window_state.owner.and_then(|entity| {
                        self.window_ids
                            .get(&entity)
                            .and_then(|id| self.windows.get(id).map(|ws| ws.window.clone()))
                    });

                    let window = self
                        .create_window(
                            event_loop,
                            *window_entity,
                            &window_state.window_description,
                            owner,
                        )
                        .expect("Failed to create window");

                    #[cfg(feature = "accesskit")]
                    if self.accesskit_adapter.is_none() {
                        self.accesskit_adapter = Some(Adapter::with_event_loop_proxy(
                            event_loop,
                            &window,
                            self.event_loop_proxy.clone(),
                        ));
                    }

                    self.cx.add_main_window(
                        *window_entity,
                        &window_state.window_description,
                        window.scale_factor() as f32,
                    );
                    window.set_visible(window_state.window_description.visible);

                    self.cx.0.with_current(*window_entity, |cx| {
                        if let Some(content) = &window_state.content {
                            (content)(cx)
                        }
                    });

                    self.cx.mutate_window(*window_entity, |cx, win: &mut Window| {
                        win.window = Some(window.clone());
                        win.custom_cursors = self.custom_cursors.clone();
                        if let Some(callback) = &win.on_create {
                            (callback)(&mut EventContext::new_with_current(
                                cx.context(),
                                *window_entity,
                            ));
                        }
                    });
                }
            }
        }

        // Exit when all windows have been closed. The `had_windows` guard prevents
        // premature exit at startup for applications that begin without windows —
        // the exit only fires after at least one window has been opened and closed.
        if self.exit_when_no_windows
            && self.had_windows
            && self.windows.is_empty()
            && self.cx.0.windows.is_empty()
        {
            event_loop.exit();
        }
    }

    fn new_events(&mut self, _event_loop: &ActiveEventLoop, _cause: winit::event::StartCause) {
        // Create the tray icon once the event loop is actually running to prevent issues
        // such as https://github.com/tauri-apps/tray-icon/issues/90.
        #[cfg(all(
            feature = "tray",
            not(any(
                target_os = "linux",
                target_os = "dragonfly",
                target_os = "freebsd",
                target_os = "netbsd",
                target_os = "openbsd"
            ))
        ))]
        if matches!(_cause, winit::event::StartCause::Init) {
            self.create_tray_icon();
        }

        self.cx.process_timers();
        self.cx.emit_scheduled_events();
    }

    fn exiting(&mut self, _event_loop: &ActiveEventLoop) {
        Runtime::deinit_on_ui_thread();
    }
}

fn apply_window_description(description: &WindowDescription) -> WindowAttributes {
    let mut window_attributes = winit::window::Window::default_attributes();

    window_attributes = window_attributes.with_title(&description.title).with_inner_size(
        LogicalSize::new(description.inner_size.width, description.inner_size.height),
    );

    if let Some(min_inner_size) = description.min_inner_size {
        window_attributes = window_attributes
            .with_min_inner_size(LogicalSize::new(min_inner_size.width, min_inner_size.height));
    }

    if let Some(max_inner_size) = description.max_inner_size {
        window_attributes = window_attributes
            .with_max_inner_size(LogicalSize::new(max_inner_size.width, max_inner_size.height));
    }

    if let Some(position) = description.position {
        window_attributes =
            window_attributes.with_position(LogicalPosition::new(position.x, position.y));
    }

    window_attributes
        .with_resizable(description.resizable)
        .with_maximized(description.maximized)
        // Accesskit requires that the window start invisible until accesskit is initialized.
        .with_visible(false)
        .with_window_level(if description.always_on_top {
            WindowLevel::AlwaysOnTop
        } else {
            WindowLevel::Normal
        })
        .with_transparent(description.transparent)
        .with_decorations(description.decorations)
        .with_window_icon(description.icon.as_ref().map(|icon| {
            winit::window::Icon::from_rgba(
                icon.clone(),
                description.icon_width,
                description.icon_height,
            )
            .unwrap()
        }))
        .with_enabled_buttons(
            winit::window::WindowButtons::from_bits(description.enabled_window_buttons.bits())
                .unwrap(),
        )
}

#[allow(unused_variables)]
pub fn load_default_cursors(event_loop: &ActiveEventLoop) -> HashMap<CursorIcon, CustomCursor> {
    #[allow(unused_mut)]
    let mut custom_cursors = HashMap::new();

    #[cfg(target_os = "windows")]
    {
        let mut load_cursor = |cursor, bytes, x, y| {
            custom_cursors.insert(
                cursor,
                event_loop.create_custom_cursor(
                    CustomCursor::from_rgba(bytes, 32, 32, x, y)
                        .expect("Failed to create custom cursor"),
                ),
            );
        };

        load_cursor(
            CursorIcon::Alias, //
            include_bytes!("../resources/cursors/windows/aliasb"),
            0,
            0,
        );
        load_cursor(
            CursorIcon::Cell, //
            include_bytes!("../resources/cursors/windows/cell"),
            7,
            7,
        );
        load_cursor(
            CursorIcon::ColResize,
            include_bytes!("../resources/cursors/windows/col_resize"),
            10,
            8,
        );
        load_cursor(
            CursorIcon::Copy, //
            include_bytes!("../resources/cursors/windows/copy"),
            0,
            0,
        );
        load_cursor(
            CursorIcon::Grab, //
            include_bytes!("../resources/cursors/windows/grab"),
            6,
            0,
        );
        load_cursor(
            CursorIcon::Grabbing, //
            include_bytes!("../resources/cursors/windows/grabbing"),
            6,
            0,
        );
        load_cursor(
            CursorIcon::RowResize, //
            include_bytes!("../resources/cursors/windows/row_resize"),
            9,
            10,
        );
        load_cursor(
            CursorIcon::VerticalText, //
            include_bytes!("../resources/cursors/windows/vertical_text"),
            9,
            3,
        );
        load_cursor(
            CursorIcon::ZoomIn, //
            include_bytes!("../resources/cursors/windows/zoom_in"),
            6,
            6,
        );
        load_cursor(
            CursorIcon::ZoomOut, //
            include_bytes!("../resources/cursors/windows/zoom_out"),
            6,
            6,
        );
    }

    custom_cursors
}

/// Reconciles the window size and publishes the resulting extent.
fn sync_window_size(
    cx: &mut BackendContext,
    window: &mut WinState,
    size: PhysicalSize<u32>,
) -> bool {
    let mut window_size = window.size;
    let changed = apply_size(cx, window.entity, &mut window_size, size, |size| window.resize(size));
    window.size = window_size;
    changed
}

/// Updates the backend's window size if required and requests a redraw.
///
/// Returns `true` only when the window extent is non-zero and if resize applies.
fn apply_size(
    cx: &mut BackendContext,
    entity: Entity,
    window_size: &mut PhysicalSize<u32>,
    size: PhysicalSize<u32>,
    resize: impl FnOnce(PhysicalSize<u32>) -> bool,
) -> bool {
    if size.width == 0 || size.height == 0 || size == *window_size {
        return false;
    }

    if !resize(size) {
        return false;
    }

    *window_size = size;
    cx.set_window_size(entity, size.width as f32, size.height as f32);
    cx.needs_resize_redraw(entity);
    true
}

/// Queues a file drag from the OS for its window.
///
/// winit 0.30 sends each dragged file as its own event, with no position, so the files a window
/// gets in a row for the same phase are grouped into one drag until the next pass of the event loop.
/// X11 can send the hovered files again if the pointer moves before winit has read them, so a path
/// already in the group isn't added twice.
fn queue_file_drag(
    pending: &mut Vec<PendingFileDrag>,
    window: Entity,
    phase: FileDragPhase,
    path: Option<PathBuf>,
    modifiers: Modifiers,
) {
    match pending.iter_mut().rev().find(|pending| pending.window == window) {
        Some(last) if last.drag.phase == phase && path.is_some() => {
            last.drag.files.extend(path.filter(|path| !last.drag.files.contains(path)));
        }
        _ => {
            let drag = FileDragEvent { phase, files: path.into_iter().collect(), position: None };
            pending.push(PendingFileDrag { window, drag, modifiers });
        }
    }
}

/// A file drag from the OS waiting for the end of the event loop pass.
struct PendingFileDrag {
    window: Entity,
    drag: FileDragEvent,
    /// The modifiers held when the drag's first path arrived. A drag's paths all come from the same
    /// native event, so they share them.
    modifiers: Modifiers,
}

/// Sends the file drags queued since the last pass of the event loop to their windows, in order.
fn send_file_drags(cx: &mut BackendContext, pending: &mut Vec<PendingFileDrag>) {
    for PendingFileDrag { window, drag, modifiers } in pending.drain(..) {
        // Events take the current modifiers when they're sent, so send it with the ones it
        // arrived with and put the current ones back.
        let current = std::mem::replace(cx.modifiers(), modifiers);
        cx.emit_window_event(window, drag);
        *cx.modifiers() = current;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        cell::{Cell, RefCell},
        rc::Rc,
    };
    use winit::dpi::PhysicalSize;

    fn test_context() -> (BackendContext, Entity) {
        let window = Entity::root();
        let mut cx = BackendContext::new(Context::default());
        cx.context().add_built_in_styles();
        cx.context().tree.set_window(window, true);
        cx.context().windows.insert(window, WindowState::default());
        cx.add_main_window(window, &vizia_window::WindowDescription::new(), 1.0);
        cx.set_window_size(window, 400.0, 200.0);
        cx.context().windows.get_mut(&window).unwrap().redraw_list.clear();
        (cx, window)
    }

    fn assert_viewport(cx: &mut BackendContext, window: Entity, expected: PhysicalSize<u32>) {
        let bounds = cx.cache().get_bounds(window);
        assert_eq!((bounds.w, bounds.h), (expected.width as f32, expected.height as f32));
    }

    #[test]
    fn size_syncs_before_layout() {
        for live in [PhysicalSize::new(700, 620), PhysicalSize::new(1000, 620)] {
            let (mut cx, window) = test_context();
            let mut size = PhysicalSize::new(400, 200);
            let mut resize_calls = Vec::new();

            assert!(apply_size(&mut cx, window, &mut size, live, |size| {
                resize_calls.push(size);
                true
            }));

            assert_eq!(size, live);
            assert_eq!(resize_calls, vec![live]);
            assert_viewport(&mut cx, window, live);
            assert!(cx.0.windows[&window].redraw_list.contains(&window));

            cx.process_style_updates();
            cx.process_visual_updates();
            assert_viewport(&mut cx, window, live);
        }
    }

    #[test]
    fn size_sync_skips_unchanged_extent() {
        let (mut cx, window) = test_context();
        let mut size = PhysicalSize::new(400, 200);
        let resize_calls = Cell::new(0);

        assert!(!apply_size(&mut cx, window, &mut size, PhysicalSize::new(400, 200), |_| {
            resize_calls.set(resize_calls.get() + 1);
            true
        }));

        assert_eq!(resize_calls.get(), 0);
        assert_viewport(&mut cx, window, size);
        assert!(cx.0.windows[&window].redraw_list.is_empty());
    }

    #[test]
    fn size_sync_skips_zero_extent() {
        for live in [PhysicalSize::new(0, 620), PhysicalSize::new(700, 0), PhysicalSize::new(0, 0)]
        {
            let (mut cx, window) = test_context();
            let mut size = PhysicalSize::new(400, 200);
            let resize_calls = Cell::new(0);

            assert!(!apply_size(&mut cx, window, &mut size, live, |_| {
                resize_calls.set(resize_calls.get() + 1);
                true
            }));

            assert_eq!(resize_calls.get(), 0);
            assert_eq!(size, PhysicalSize::new(400, 200));
            assert_viewport(&mut cx, window, size);
            assert!(cx.0.windows[&window].redraw_list.is_empty());
        }
    }

    #[test]
    fn failed_size_sync_allows_a_later_attempt() {
        let (mut cx, window) = test_context();
        let mut size = PhysicalSize::new(400, 200);
        let live = PhysicalSize::new(700, 620);
        let resize_calls = Cell::new(0);

        assert!(!apply_size(&mut cx, window, &mut size, live, |_| {
            resize_calls.set(resize_calls.get() + 1);
            false
        }));
        assert_eq!(size, PhysicalSize::new(400, 200));
        assert_viewport(&mut cx, window, size);
        assert!(cx.0.windows[&window].redraw_list.is_empty());

        assert!(apply_size(&mut cx, window, &mut size, live, |_| {
            resize_calls.set(resize_calls.get() + 1);
            true
        }));
        assert_eq!(resize_calls.get(), 2);
        assert_eq!(size, live);
        assert_viewport(&mut cx, window, live);
    }

    #[test]
    fn file_drags_are_grouped_per_window_for_each_pass() {
        use FileDragPhase::{Drop as Dropped, Enter, Leave};

        let root = Entity::root();
        let mut cx = BackendContext::new(Context::default());
        let other = Element::new(cx.context()).entity();
        for window in [root, other] {
            cx.context().tree.set_window(window, true);
            cx.context().windows.insert(window, WindowState::default());
        }
        let received = Rc::new(RefCell::new(Vec::new()));
        let log = received.clone();
        cx.context().add_global_listener(move |_, event| {
            event.map(|window_event: &WindowEvent, meta| match window_event {
                WindowEvent::FileDrag(drag) => {
                    log.borrow_mut().push((meta.target, drag.phase, drag.files.clone()))
                }
                WindowEvent::Drop(data) => log.borrow_mut().push((
                    meta.target,
                    Dropped,
                    match data {
                        DropData::Files(files) => files.clone(),
                        DropData::File(file) => vec![file.clone()],
                        _ => Vec::new(),
                    },
                )),
                _ => {}
            });
        });
        let path = |name: &str| Some(PathBuf::from(name));
        let paths = |names: &[&str]| names.iter().map(PathBuf::from).collect::<Vec<_>>();
        let mut pending = Vec::new();

        // The files of each window arrive one at a time.
        for (window, phase, file) in [
            (root, Enter, path("a.txt")),
            (root, Enter, path("b.txt")),
            (other, Enter, path("x.txt")),
            (root, Enter, path("c.txt")),
            (other, Leave, None),
            (other, Enter, path("y.txt")),
        ] {
            queue_file_drag(&mut pending, window, phase, file, Modifiers::empty());
        }
        send_file_drags(&mut cx, &mut pending);
        // The drop comes in a later pass.
        for file in ["a.txt", "b.txt", "c.txt"] {
            queue_file_drag(&mut pending, root, Dropped, path(file), Modifiers::empty());
        }
        send_file_drags(&mut cx, &mut pending);
        EventManager::new().flush_events(cx.context(), |_| {});

        assert!(pending.is_empty());
        assert_eq!(
            *received.borrow(),
            [
                (root, Enter, paths(&["a.txt", "b.txt", "c.txt"])),
                (other, Enter, paths(&["x.txt"])),
                (other, Leave, paths(&["x.txt"])),
                (other, Enter, paths(&["y.txt"])),
                (root, Dropped, paths(&["a.txt", "b.txt", "c.txt"])),
                (root, Dropped, paths(&["a.txt", "b.txt", "c.txt"])),
                (root, Leave, paths(&["a.txt", "b.txt", "c.txt"])),
            ]
        );
    }

    #[test]
    fn file_drags_keep_the_modifiers_held_when_they_arrived() {
        use FileDragPhase::Drop as Dropped;

        let root = Entity::root();
        let mut cx = BackendContext::new(Context::default());
        cx.context().windows.insert(root, WindowState::default());
        let received = Rc::new(RefCell::new(Vec::new()));
        let log = received.clone();
        cx.context().add_global_listener(move |cx, event| {
            event.map(|window_event: &WindowEvent, _| match window_event {
                WindowEvent::FileDrag(drag) => {
                    log.borrow_mut().push((format!("{:?}", drag.phase), *cx.modifiers()))
                }
                WindowEvent::Drop(_) => log.borrow_mut().push(("on_drop".into(), *cx.modifiers())),
                _ => {}
            });
        });

        // Shift is held as the files are dropped, then released in the same pass. The second path
        // joins the first's drop, which keeps the modifiers it arrived with.
        let mut pending = Vec::new();
        queue_file_drag(&mut pending, root, Dropped, Some("a.txt".into()), Modifiers::SHIFT);
        queue_file_drag(&mut pending, root, Dropped, Some("b.txt".into()), Modifiers::empty());
        send_file_drags(&mut cx, &mut pending);
        EventManager::new().flush_events(cx.context(), |_| {});

        let shift = |phase: &str| (phase.to_string(), Modifiers::SHIFT);
        assert_eq!(
            *received.borrow(),
            [shift("Enter"), shift("Drop"), shift("on_drop"), shift("Leave")]
        );
        assert_eq!(*cx.modifiers(), Modifiers::empty());
    }

    #[test]
    fn hovered_files_repeated_in_one_pass_are_not_doubled() {
        let root = Entity::root();
        let mut cx = BackendContext::new(Context::default());
        cx.context().windows.insert(root, WindowState::default());
        let received = Rc::new(RefCell::new(Vec::new()));
        let log = received.clone();
        cx.context().add_global_listener(move |_, event| {
            event.map(|window_event: &WindowEvent, _| {
                if let WindowEvent::FileDrag(drag) = window_event {
                    log.borrow_mut().push((drag.phase, drag.files.clone()));
                }
            });
        });

        // X11 can send the hovered files again if the pointer moves before winit has read them.
        let mut pending = Vec::new();
        for file in ["a.txt", "b.txt", "a.txt", "b.txt"] {
            let path = Some(PathBuf::from(file));
            queue_file_drag(&mut pending, root, FileDragPhase::Enter, path, Modifiers::empty());
        }
        send_file_drags(&mut cx, &mut pending);
        EventManager::new().flush_events(cx.context(), |_| {});

        let files = ["a.txt", "b.txt"].map(PathBuf::from).to_vec();
        assert_eq!(*received.borrow(), [(FileDragPhase::Enter, files)]);
    }
}
