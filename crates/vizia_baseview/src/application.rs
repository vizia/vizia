use crate::window::ViziaWindow;
use crate::window::{
    CurrentContext, create_dirty_surface, create_surface, gl_context, user_scaled_size,
};
use crate::window_settings::{FramePolicy, WindowParentingPolicy, WindowScalePolicy};
use baseview::dpi::LogicalSize;
use baseview::{HandlerError, Window, WindowContext};
use gl_rs as gl;
use gl_rs::types::GLint;
use raw_window_handle::HasWindowHandle;
use skia_safe::gpu::gl::FramebufferInfo;
use std::io;
use vizia_core::events::EventManager;

use crate::proxy::ProxyQueue;
use vizia_core::backend::*;
use vizia_core::prelude::*;

/// An error from opening or running a window.
#[derive(Debug)]
pub enum ApplicationError {
    /// baseview couldn't create, show or run the window, or the window's OpenGL or Skia setup
    /// failed.
    Baseview(baseview::Error),
}

impl From<baseview::Error> for ApplicationError {
    fn from(err: baseview::Error) -> Self {
        ApplicationError::Baseview(err)
    }
}

impl std::fmt::Display for ApplicationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ApplicationError::Baseview(err) => write!(f, "baseview error: {err}"),
        }
    }
}

impl std::error::Error for ApplicationError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            ApplicationError::Baseview(err) => Some(err),
        }
    }
}

///Creating a new application creates a root `Window` and a `Context`. Views declared within the closure passed to `Application::new()` are added to the context and rendered into the root window.
///
/// # Example
/// ```no_run
/// # use vizia_core::prelude::*;
/// # use vizia_baseview::Application;
///
/// Application::new(|cx|{
///    // Content goes here
/// })
/// .run();
///```
/// Calling `run()` on the `Application` causes the program to enter the event loop and for the main window to display.
pub struct Application<F>
where
    F: Fn(&mut Context) + Send + 'static,
{
    app: F,
    window_description: WindowDescription,
    window_scale_policy: WindowScalePolicy,
    frame_policy: FramePolicy,
    on_idle: Option<Box<dyn Fn(&mut Context) + Send>>,
    ignore_default_theme: bool,
}

impl<F> Application<F>
where
    F: Fn(&mut Context),
    F: 'static + Send,
{
    pub fn new(app: F) -> Self {
        Self {
            app,
            window_description: WindowDescription::new(),
            window_scale_policy: WindowScalePolicy::SystemScaleFactor,
            frame_policy: FramePolicy::default(),
            on_idle: None,
            ignore_default_theme: false,
        }
    }

    /// Sets the default built-in theming to be ignored.
    pub fn ignore_default_theme(mut self) -> Self {
        self.ignore_default_theme = true;
        self
    }

    /// Change the window's scale policy. Not part of [`new()`][Self::new] to keep the same
    /// signature as the winit backend. This should only be used for HiDPI scaling, use
    /// [`WindowDescription::scale_factor`] to set a separate arbitrary scale factor.
    pub fn with_scale_policy(mut self, scale_policy: WindowScalePolicy) -> Self {
        self.window_scale_policy = scale_policy;
        self
    }

    /// Controls how often the window's frame loop is driven.
    pub fn with_frame_policy(mut self, frame_policy: FramePolicy) -> Self {
        self.frame_policy = frame_policy;
        self
    }

    /// Sets the window title from a value that can be localized.
    ///
    /// Unlike the winit backend this resolves the title once during application setup.
    pub fn title<T: ToStringLocalized>(mut self, title: impl Res<T>) -> Self {
        let cx = Context::default();
        self.window_description.title = title.get_value(&cx).to_string_local(&cx);

        self
    }

    pub fn inner_size(mut self, size: impl Into<WindowSize>) -> Self {
        self.window_description.inner_size = size.into();

        self
    }

    /// Sets the minimum logical size of the window, or removes it with `None`. Defaults to
    /// 100x100.
    ///
    /// This is a size of the window itself, so a user scale factor doesn't change it. It only
    /// applies to a window opened with [`run()`][Self::run], since a parented window's size is up
    /// to its host.
    pub fn min_inner_size<S: Into<WindowSize>>(mut self, size: Option<S>) -> Self {
        self.window_description.min_inner_size = size.map(Into::into);

        self
    }

    /// Sets the maximum logical size of the window, or removes it with `None`. Defaults to no
    /// maximum.
    ///
    /// Like [`min_inner_size()`][Self::min_inner_size], this only applies to a window opened with
    /// [`run()`][Self::run]. Equal min and max sizes aren't applied, since baseview 0.4.2 treats
    /// equal limits as fixed, which drops them and stops `resize()` on macOS and X11.
    pub fn max_inner_size<S: Into<WindowSize>>(mut self, size: Option<S>) -> Self {
        self.window_description.max_inner_size = size.map(Into::into);

        self
    }

    /// A scale factor applied on top of any DPI scaling, defaults to 1.0.
    pub fn user_scale_factor(mut self, factor: f64) -> Self {
        self.window_description.user_scale_factor = factor;

        self
    }

    /// Sets the maximum number of bytes Skia may use for cached GPU resources.
    pub fn skia_resource_cache_limit(mut self, limit: usize) -> Self {
        self.window_description.skia_resource_cache_limit = limit;

        self
    }

    /// Open a new window that blocks the current thread until the window is destroyed.
    ///
    /// Do **not** use this in the context of audio plugins, unless it is compiled as a
    /// standalone application.
    ///
    /// Since this is a standalone process, it sets the process DPI awareness on Windows
    /// (see [`baseview::assume_standalone_in_process`]) before opening the window, so the window
    /// is rendered at the device DPI rather than bitmap-scaled by the OS. This is a no-op on
    /// other platforms.
    ///
    /// Returns an error if the window can't be opened, including when its OpenGL context or
    /// renderer can't be set up, or if its event loop fails.
    ///
    /// * `app` - The Vizia application builder.
    pub fn run(self) -> Result<(), ApplicationError> {
        // SAFETY: `run` is the standalone entry point, so this process owns its DPI mode. This
        // must happen before the first native window is created.
        unsafe { baseview::assume_standalone_in_process() };

        ViziaWindow::open_blocking(
            self.window_description,
            self.window_scale_policy,
            self.frame_policy,
            self.app,
            self.on_idle,
            self.ignore_default_theme,
        )
    }

    /// Open a new child window.
    ///
    /// This function does **not** block the current thread. This is only to be
    /// used in the context of audio plugins.
    ///
    /// This never changes the process DPI mode: the host owns it, and embedded editors must not
    /// set it.
    ///
    /// Returns an error if the window can't be opened, including when its OpenGL context or
    /// renderer can't be set up. A plugin can then tell its host it has no editor instead of
    /// taking the host down.
    ///
    /// * `parent` - The parent window.
    /// * `app` - The Vizia application builder.
    pub fn open_parented<P: HasWindowHandle>(self, parent: &P) -> Result<Window, ApplicationError> {
        ViziaWindow::open_parented(
            parent,
            self.window_description,
            self.window_scale_policy,
            self.frame_policy,
            self.app,
            self.on_idle,
            self.ignore_default_theme,
        )
    }

    /// Create a new window without showing it.
    ///
    /// Use [`Window::show`].
    ///
    /// Returns an error if the window can't be created, including when its OpenGL context or
    /// renderer can't be set up. On Windows a [`WindowParentingPolicy::Deferred`] window isn't
    /// created until [`Window::set_parent`] or [`Window::show`], so those return the error there
    /// instead, as a [`baseview::Error`]. `?` turns that into an [`ApplicationError`].
    ///
    /// * `parenting` - Parenting policy. Attached, deferred attach or detached.
    /// * `host` - Callbacks into the system hosting the window.
    pub fn create_window(
        self,
        parenting: WindowParentingPolicy,
        host: Option<baseview::host::Host>,
    ) -> Result<Window, ApplicationError> {
        ViziaWindow::create(
            parenting,
            host,
            self.window_description,
            self.window_scale_policy,
            self.frame_policy,
            self.app,
            self.on_idle,
            self.ignore_default_theme,
        )
    }

    /// Takes a closure which will be called at the end of every loop of the application.
    ///
    /// The callback provides a place to run 'idle' processing and happens at the end of each loop but before drawing.
    /// If the callback pushes events into the queue in context then the event loop will re-run. Care must be taken not to
    /// push events into the queue every time the callback runs unless this is intended.
    ///
    /// # Example
    /// ```no_run
    /// # use vizia_core::prelude::*;
    /// # use vizia_baseview::Application;
    /// Application::new(|cx|{
    ///     // Build application here
    /// })
    /// .on_idle(|cx|{
    ///     // Code here runs at the end of every event loop after OS and vizia events have been handled
    /// })
    /// .run();
    /// ```
    pub fn on_idle<I: 'static + Fn(&mut Context) + Send>(mut self, callback: I) -> Self {
        self.on_idle = Some(Box::new(callback));

        self
    }
}

pub(crate) struct ApplicationRunner {
    cx: BackendContext,
    event_manager: EventManager,
    window_context: WindowContext,
    proxy_queue: ProxyQueue,
    pub gr_context: skia_safe::gpu::DirectContext,
    should_redraw: bool,
    frame_policy: FramePolicy,

    /// The window's DPI scale factor, as reported by the platform. Updated on
    /// resize (e.g. when the window is dragged between displays). Only used when
    /// translating logical mouse coordinates to physical window coordinates; for
    /// any other use within VIZIA it must be multiplied by `user_scale_factor`.
    window_scale_factor: f64,
    // /// The scale factor applied on top of the `window_scale` to convert the window's logical size
    // /// to a physical size. If this is different from `*cx.user_scale_factor` after handling the
    // /// events then the window will be resized.
    // current_user_scale_factor: f64,
    // /// The window's current logical size, before `user_scale_factor` has been applied. Needed to
    // /// resize the window when changing the scale factor.
    // current_window_size: WindowSize,
    pub surface: skia_safe::Surface,
    pub dirty_surface: skia_safe::Surface,
    window_description: WindowDescription,
    /// The inner size and user scale factor to go back to if the resize the app asked for fails.
    /// On X11 that's only known in a later `resized`, so this is kept until a resize works.
    size_before_request: Option<(WindowSize, f64)>,
    /// `true` when the underlying baseview window was opened via
    /// [`Application::open_parented`] or [`Application::create_window`]
    /// (i.e. the vizia application is embedded inside a host such as a DAW).
    /// Gates lifecycle decisions that should be left to the host: when parented,
    /// vizia_baseview must not interpret Cmd+Q as a close request, because closing the
    /// child window without the host's knowledge leaves the host with
    /// an empty plug-in shell.
    is_parented: bool,
}

impl ApplicationRunner {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        cx: BackendContext,
        gr_context: skia_safe::gpu::DirectContext,
        window_scale_factor: f64,
        frame_policy: FramePolicy,
        proxy_queue: ProxyQueue,
        surface: skia_safe::Surface,
        dirty_surface: skia_safe::Surface,
        window_description: WindowDescription,
        is_parented: bool,
        window_context: WindowContext,
    ) -> Self {
        ApplicationRunner {
            should_redraw: true,
            frame_policy,
            gr_context,
            event_manager: EventManager::new(),
            window_context,
            proxy_queue,
            window_scale_factor,
            cx,
            surface,
            dirty_surface,
            window_description,
            size_before_request: None,
            is_parented,
        }
    }

    /// Apply a new logical window size, before the user scale factor.
    ///
    /// Driven by `WindowEvent::SetSize(WindowSize)`.
    fn apply_inner_size(&mut self, new_inner_size: WindowSize) -> Result<(), HandlerError> {
        self.window_description.inner_size = new_inner_size;
        self.apply_window_description_size()
    }

    /// Apply a new user scale factor: resize the embedded window,
    /// then update vizia's tracked DPI factor + root viewport bounds and
    /// recreate the Skia render surfaces at the window's current size.
    ///
    /// Driven by `WindowEvent::SetUserScale(f64)`. baseview does send a
    /// `Resized` for this resize, but on macOS and Windows it arrives from
    /// inside `resize()` while `draw()` still holds the application borrow,
    /// so `ViziaWindow::resized` drops it. This runs the same handler with
    /// the window's new size instead. On X11 the resize is asynchronous, so
    /// the size here is still the old one: the new scale is laid out in the
    /// old size until the `Resized` from the next loop applies the new one.
    fn apply_user_scale(&mut self, new_user_scale: f64) -> Result<(), HandlerError> {
        self.window_description.user_scale_factor = new_user_scale;
        self.apply_window_description_size()
    }

    fn apply_window_description_size(&mut self) -> Result<(), HandlerError> {
        // baseview treats the user scale factor as part of its
        // logical size, so the size we hand to `Window::resize` is
        // already user-scaled. The HiDPI factor is applied on top by
        // baseview itself when computing pixel dims. A standalone window
        // can't be resized outside its min and max size, so the size is
        // clamped the same way here and the surfaces match the window.
        let scaled_logical = user_scaled_size(&self.window_description, self.is_parented);
        self.window_context.resize(scaled_logical)?;

        // Use the window's own size rather than working it out here, since
        // the platform may round or clamp the size.
        let new_size = self.window_context.size();
        self.handle_resized(new_size)?;
        if resize_finished(scaled_logical, new_size, cfg!(target_os = "linux")) {
            self.size_before_request = None;
        }
        Ok(())
    }

    /// Handle all reactivity within a frame. The window instance is used to resize the window when
    /// needed.
    pub fn on_frame_update(&mut self) -> Result<bool, HandlerError> {
        let update_scope = vizia_core::profiling::scope("update");

        // Pick up any effects enqueued by off-UI-thread `SyncSignal` writes since the last
        // frame. These sit in `SYNC_RUNTIME` until a UI-thread call processes them — this
        // is the analogue of the `drain_pending_work` call in `vizia_winit`'s frame loop.
        Runtime::drain_pending_work();

        for event in self.proxy_queue.take_events() {
            self.cx.send_event(event.into_event());
        }

        // Fire due timers and scheduled events before flushing so they're handled this
        // frame, mirroring `vizia_winit`'s `new_events`.
        self.cx.process_timers();
        self.cx.emit_scheduled_events();

        // Events. The flush callback can't borrow `&mut self`, so size /
        // scale change requests get latched into locals here and applied
        // after the drain.
        let mut pending_user_scale: Option<f64> = None;
        let mut pending_inner_size: Option<WindowSize> = None;
        self.event_manager.flush_events(self.cx.context(), |window_event| {
            // For some reason calling window.close() crashes baseview on macos
            // WindowEvent::WindowClose => *should_close = true,
            match window_event {
                WindowEvent::FocusIn => {
                    #[cfg(not(target_os = "linux"))] // not implemented for linux yet
                    if !self.window_context.has_focus() {
                        self.window_context.focus().expect("Failed to focus window");
                    }
                }
                WindowEvent::SetUserScale(factor) => {
                    pending_user_scale = Some(*factor);
                }
                WindowEvent::SetSize(size) => {
                    pending_inner_size = Some(*size);
                }
                WindowEvent::SetCursor(icon) => {
                    _ = self.window_context.set_mouse_cursor(translate_mouse_cursor(*icon))
                }
                _ => {}
            }
        });

        if pending_inner_size.is_some() || pending_user_scale.is_some() {
            let desc = &self.window_description;
            self.size_before_request.get_or_insert((desc.inner_size, desc.user_scale_factor));
        }

        let previous_size = self.window_context.size();
        let resized = match (pending_inner_size, pending_user_scale) {
            (Some(new_inner_size), Some(new_user_scale)) => {
                self.window_description.inner_size = new_inner_size;
                self.apply_user_scale(new_user_scale)
            }
            (Some(new_inner_size), None) => self.apply_inner_size(new_inner_size),
            (None, Some(new_user_scale)) => self.apply_user_scale(new_user_scale),
            (None, None) => Ok(()),
        };

        // The surfaces are still the previous size, so put the window back to it, like baseview
        // does when `resized` returns an error. Returning the error here would close the window.
        if resized.is_err() {
            self.resize_failed();
            let _ = self.window_context.resize(previous_size);
        }

        // if *cx.window_size() != self.current_window_size
        //     || cx.user_scale_factor() != self.current_user_scale_factor
        // {
        //     self.current_window_size = *cx.window_size();
        //     self.current_user_scale_factor = cx.user_scale_factor();

        //     // The user scale factor is not part of the HiDPI scaling, so baseview should treat it
        //     // as part of our logical size
        //     window.resize(baseview::Size {
        //         width: self.current_window_size.width as f64 * self.current_user_scale_factor,
        //         height: self.current_window_size.height as f64 * self.current_user_scale_factor,
        //     });

        //     // TODO: These calculations are now repeated in three places, should probably be moved
        //     //       to a function
        //     cx.set_scale_factor(Entity::root(), self.window_scale_factor * self.current_user_scale_factor);
        //     let new_physical_width =
        //         self.current_window_size.width as f32 * cx.style().scale_factor();
        //     let new_physical_height =
        //         self.current_window_size.height as f32 * cx.style().scale_factor();

        //     cx.set_window_size(new_physical_width, new_physical_height);

        //     if let Some(surface) = cx.get_surface_mut(Entity::root()) {
        //         if new_physical_width != 0.0 || new_physical_height != 0.0 {
        //             let fb_info = {
        //                 let mut fboid: GLint = 0;
        //                 unsafe { gl::GetIntegerv(gl::FRAMEBUFFER_BINDING, &mut fboid) };

        //                 FramebufferInfo {
        //                     fboid: fboid.try_into().unwrap(),
        //                     format: skia_safe::gpu::gl::Format::RGBA8.into(),
        //                     ..Default::default()
        //                 }
        //             };

        //             let backend_render_target = backend_render_targets::make_gl(
        //                 (new_physical_width as i32, new_physical_height as i32),
        //                 None,
        //                 8,
        //                 fb_info,
        //             );

        //             surface.0 = gpu::surfaces::wrap_backend_render_target(
        //                 &mut self.gr_context,
        //                 &backend_render_target,
        //                 SurfaceOrigin::BottomLeft,
        //                 ColorType::RGBA8888,
        //                 None,
        //                 None,
        //             )
        //             .expect("Could not create skia surface");

        //             surface.1 = surface
        //                 .0
        //                 .new_surface_with_dimensions((
        //                     new_physical_width.max(1.0) as i32,
        //                     new_physical_height.max(1.0) as i32,
        //                 ))
        //                 .unwrap();
        //         }
        //     }

        //     cx.needs_refresh();

        //     // hmmm why are we flushing events again?
        //     // self.event_manager.flush_events(cx.context());
        // }

        let context = gl_context(&self.window_context)?;
        let current = CurrentContext::make_current(&context)?;
        self.cx.process_style_updates();
        current.make_not_current()?;

        let animations_playing = self.cx.process_animations();

        self.cx.process_visual_updates();

        let has_redraw =
            self.cx.0.windows.iter().any(|(_, window_state)| !window_state.redraw_list.is_empty());
        if has_redraw {
            self.should_redraw = true;
        }
        drop(update_scope);

        Ok(animations_playing || self.cx.has_queued_events() || has_redraw)
    }

    pub fn render(&mut self) -> Result<(), HandlerError> {
        if self.should_redraw {
            let _scope = vizia_core::profiling::scope("draw");
            let context = gl_context(&self.window_context)?;
            let current = CurrentContext::make_current(&context)?;
            self.cx.draw(Entity::root(), &mut self.surface, &mut self.dirty_surface);
            self.gr_context.flush_and_submit().map_err(|e| {
                io::Error::other(format!("Failed to flush and submit GPU commands: {e}"))
            })?;
            self.should_redraw = false;
            context
                .swap_buffers()
                .map_err(|e| io::Error::other(format!("Failed to swap buffers: {e}")))?;
            current.make_not_current()?;
        }

        Ok(())
    }

    pub fn handle_event(&mut self, event: baseview::Event) -> baseview::EventStatus {
        let status = self.event_status(&event);

        if requests_exit(&event, self.is_parented) {
            self.cx.send_event(Event::new(WindowEvent::WindowClose));
            self.window_context.request_close();
        }

        let mut update_modifiers = |modifiers: vizia_input::KeyboardModifiers| {
            self.cx
                .modifiers()
                .set(Modifiers::SHIFT, modifiers.contains(vizia_input::KeyboardModifiers::SHIFT));
            self.cx
                .modifiers()
                .set(Modifiers::CTRL, modifiers.contains(vizia_input::KeyboardModifiers::CONTROL));
            self.cx
                .modifiers()
                .set(Modifiers::SUPER, modifiers.contains(vizia_input::KeyboardModifiers::META));
            self.cx
                .modifiers()
                .set(Modifiers::ALT, modifiers.contains(vizia_input::KeyboardModifiers::ALT));
        };

        match event {
            baseview::Event::Mouse(event) => match event {
                baseview::MouseEvent::CursorMoved { position, modifiers } => {
                    update_modifiers(modifiers);

                    // baseview v0.4 delivers cursor coordinates in physical pixels, so no
                    // additional DPI scaling should be applied here.
                    let cursor_x = position.x as f32;
                    let cursor_y = position.y as f32;
                    self.cx.emit_origin(WindowEvent::MouseMove(cursor_x, cursor_y));
                }
                baseview::MouseEvent::ButtonPressed { button, modifiers } => {
                    update_modifiers(modifiers);

                    let b = translate_mouse_button(button);
                    self.cx.emit_origin(WindowEvent::MouseDown(b));
                }
                baseview::MouseEvent::ButtonReleased { button, modifiers } => {
                    update_modifiers(modifiers);

                    let b = translate_mouse_button(button);
                    self.cx.emit_origin(WindowEvent::MouseUp(b));
                }
                baseview::MouseEvent::WheelScrolled { delta, modifiers } => {
                    update_modifiers(modifiers);

                    self.cx.emit_origin(translate_scroll_delta(
                        delta,
                        self.window_scale_factor as f32,
                    ));
                }

                baseview::MouseEvent::CursorEntered => {
                    self.cx.emit_origin(WindowEvent::MouseEnter);
                }

                baseview::MouseEvent::CursorLeft => {
                    self.cx.emit_origin(WindowEvent::MouseLeave);
                }

                baseview::MouseEvent::DragEntered { modifiers, .. }
                | baseview::MouseEvent::DragMoved { modifiers, .. }
                | baseview::MouseEvent::DragDropped { modifiers, .. } => {
                    update_modifiers(modifiers);
                    handle_file_drag(&mut self.cx, event);
                }

                baseview::MouseEvent::DragLeft => handle_file_drag(&mut self.cx, event),

                _ => {}
            },
            baseview::Event::Keyboard(event) => {
                let (s, pressed) = match event.state {
                    vizia_input::KeyState::Down => (MouseButtonState::Pressed, true),
                    vizia_input::KeyState::Up => (MouseButtonState::Released, false),
                };

                match event.code {
                    Code::ShiftLeft | Code::ShiftRight => {
                        self.cx.modifiers().set(Modifiers::SHIFT, pressed)
                    }
                    Code::ControlLeft | Code::ControlRight => {
                        self.cx.modifiers().set(Modifiers::CTRL, pressed)
                    }
                    Code::AltLeft | Code::AltRight => {
                        self.cx.modifiers().set(Modifiers::ALT, pressed)
                    }
                    Code::MetaLeft | Code::MetaRight => {
                        self.cx.modifiers().set(Modifiers::SUPER, pressed)
                    }
                    _ => (),
                }

                match s {
                    MouseButtonState::Pressed => {
                        if let vizia_input::Key::Character(written) = &event.key {
                            for chr in written.chars() {
                                self.cx.emit_origin(WindowEvent::CharInput(chr));
                            }
                        }

                        self.cx.emit_origin(WindowEvent::KeyDown(event.code, Some(event.key)));
                    }

                    MouseButtonState::Released => {
                        self.cx.emit_origin(WindowEvent::KeyUp(event.code, Some(event.key)));
                    }
                }
            }
            baseview::Event::Window(event) => handle_window_event(&mut self.cx, event),
            _ => {}
        }

        status
    }

    /// Recreates the surfaces and lays the window out at `new_size`.
    ///
    /// If this returns an error the window still has its previous surfaces, and
    /// [`resize_failed`](Self::resize_failed) has to be called.
    pub fn handle_resized(&mut self, new_size: baseview::WindowSize) -> Result<(), HandlerError> {
        let context = gl_context(&self.window_context)?;
        let current = CurrentContext::make_current(&context)?;

        let fb_info = {
            let mut fboid: GLint = 0;
            unsafe { gl::GetIntegerv(gl::FRAMEBUFFER_BINDING, &mut fboid) };

            FramebufferInfo {
                fboid: fboid.try_into().unwrap(),
                format: skia_safe::gpu::gl::Format::RGBA8.into(),
                ..Default::default()
            }
        };

        let width = new_size.physical.width.max(1) as i32;
        let height = new_size.physical.height.max(1) as i32;

        let mut surface = create_surface((width, height), fb_info, &mut self.gr_context)?;
        self.dirty_surface = create_dirty_surface(&mut surface, (width, height))?;
        if (self.surface.width(), self.surface.height()) != (width, height) {
            self.size_before_request = None;
        }
        self.surface = surface;

        // The window is already drawing to the new surfaces, so this isn't a failed resize.
        let _ = current.make_not_current();

        self.window_scale_factor = new_size.scale_factor;

        self.cx.set_scale_factor(
            Entity::root(),
            self.window_scale_factor * self.window_description.user_scale_factor,
        );

        self.cx.set_window_size(
            Entity::root(),
            new_size.physical.width as f32,
            new_size.physical.height as f32,
        );

        self.cx.needs_refresh(Entity::root());

        Ok(())
    }

    /// Goes back to the size and scale from before the app's request, if it's that resize which
    /// failed, and redraws the window at its previous size.
    pub fn resize_failed(&mut self) {
        if let Some((inner_size, user_scale_factor)) = self.size_before_request.take() {
            self.window_description.inner_size = inner_size;
            self.window_description.user_scale_factor = user_scale_factor;
            // The window size is kept relative to the scale, so it has to be set again too.
            self.cx.set_scale_factor(Entity::root(), self.window_scale_factor * user_scale_factor);
            self.cx.set_window_size(
                Entity::root(),
                self.surface.width() as f32,
                self.surface.height() as f32,
            );
            self.cx.needs_refresh(Entity::root());
        }

        self.mark_damaged();
        self.request_redraw();
    }

    pub fn handle_idle(&mut self, on_idle: &Option<Box<dyn Fn(&mut Context) + Send>>) {
        if let Some(idle_callback) = on_idle {
            self.cx.set_current(Entity::root());
            (idle_callback)(self.cx.context());
        }
    }

    /// How long until the next vizia timer or scheduled event needs to fire.
    fn next_timer_wake(&self) -> Option<Duration> {
        let next = self.cx.get_next_timer_time()?;
        Some(next.saturating_duration_since(Instant::now()))
    }

    /// Wake the event loop so [`WindowHandler::draw`] is called.
    pub(crate) fn request_redraw(&self) {
        self.window_context.request_redraw();
    }

    /// Force the next [`WindowHandler::draw`] to re-render the window even when
    /// no vizia-level redraw was requested. This doesn't request a redraw.
    pub(crate) fn mark_damaged(&mut self) {
        self.should_redraw = true;
    }

    /// Schedule the next frame according to the configured [`FramePolicy`].
    pub(crate) fn schedule_next_frame(&self, needs_redraw: bool) {
        if self.frame_policy == FramePolicy::Continuous || needs_redraw {
            self.window_context.request_redraw();
        } else if let Some(duration) = self.next_timer_wake() {
            self.window_context.request_redraw_after(duration);
        }
    }

    /// Element name of the view that currently has keyboard focus.
    pub fn focused_element(&self) -> Option<&'static str> {
        self.cx.focused_element()
    }

    /// Returns the [`EventStatus`](`baseview::EventStatus`) for this `event`
    fn event_status(&self, event: &baseview::Event) -> baseview::EventStatus {
        match event {
            // macOS and Windows only perform the drop if
            // the drag-enter/move callbacks report an acceptable operation.
            // The events can still be ignored inside `handle_event`.
            // (X11 ignores the return status.)
            baseview::Event::Mouse(
                baseview::MouseEvent::DragEntered { .. }
                | baseview::MouseEvent::DragMoved { .. }
                | baseview::MouseEvent::DragDropped { .. },
            ) => baseview::EventStatus::AcceptDrop(baseview::DropEffect::Copy),

            // If a text input currently holds focus, a native keyboard event is
            // intended for the plugin. Report it as `Captured` so the backend
            // does not forward the platform event further — otherwise the host
            // (e.g. a DAW) also processes the same keystroke, producing double
            // handling and a system beep on macOS.
            baseview::Event::Keyboard(_) if self.focused_element() == Some("textbox") => {
                baseview::EventStatus::Captured
            }

            _ => baseview::EventStatus::Ignored,
        }
    }
}

/// Whether a resize to `requested` is over once `Window::resize` has returned and the window is
/// `actual`, so it can't fail any more.
///
/// On macOS and Windows it always is, even if the platform rounded the size or kept the old one.
/// On X11 (`is_async`) the window still has its old size, so the resize is only over if that's the
/// size asked for, in pixels. baseview doesn't resize the window then, and no `resized` follows
/// for it, though one still can for an earlier resize.
fn resize_finished(
    requested: LogicalSize<f64>,
    actual: baseview::WindowSize,
    is_async: bool,
) -> bool {
    !is_async || requested.to_physical::<u32>(actual.scale_factor) == actual.physical
}

/// Returns true if the provided event should cause an [`Application`] to
/// exit.
///
/// `WindowEvent::WillClose` is honoured in both standalone and parented
/// modes — it's a legitimate close signal from baseview / the host.
///
/// On macOS, Cmd+Q is recognized as a quit shortcut **only when the
/// application is standalone** (`is_parented == false`). When
/// vizia_baseview is embedded as a child window inside a host (the
/// usual audio-plug-in setup), the host owns the application
/// lifecycle: pressing Cmd+Q should quit the host, not close the
/// plug-in's child window. Most hosts on macOS bind Cmd+Q to their
/// own menu's "Quit" item, so AppKit's `performKeyEquivalent:`
/// dispatch claims the key before the plug-in's NSView sees it.
/// Hosts with looser key dispatch (Bitwig observed 2026-04-28) do
/// forward it through, in which case the previous unconditional
/// match would tear down the plug-in's GL surface and leave the
/// host with an empty plug-in shell.
pub fn requests_exit(
    event: &baseview::Event,
    #[cfg_attr(not(target_os = "macos"), allow(unused_variables))] is_parented: bool,
) -> bool {
    match event {
        baseview::Event::Window(baseview::WindowEvent::WillClose) => true,
        #[cfg(target_os = "macos")]
        baseview::Event::Keyboard(event) if !is_parented => {
            if event.code == vizia_input::Code::KeyQ
                && event.modifiers == vizia_input::KeyboardModifiers::META
                && event.state == vizia_input::KeyState::Down
            {
                return true;
            }

            false
        }
        _ => false,
    }
}

fn handle_window_event(cx: &mut BackendContext, event: baseview::WindowEvent) {
    match event {
        // Sent to the window the same way as the winit backend, so views hear about it whichever
        // view is current.
        baseview::WindowEvent::Focused => {
            cx.needs_refresh(Entity::root());
            cx.emit_window_event(Entity::root(), WindowEvent::WindowFocused(true));
        }
        baseview::WindowEvent::Unfocused => {
            cx.emit_window_event(Entity::root(), WindowEvent::WindowFocused(false));
        }
        baseview::WindowEvent::WillClose => {
            cx.send_event(Event::new(WindowEvent::WindowClose));
        }
        _ => {}
    }
}

/// Sends a file drag from the OS to the window. baseview gives the paths and the position on
/// enter, move and drop, but not on leave, so core fills those in from what came before.
fn handle_file_drag(cx: &mut BackendContext, event: baseview::MouseEvent) {
    let (phase, position, data) = match event {
        baseview::MouseEvent::DragEntered { position, data, .. } => {
            (FileDragPhase::Enter, position, data)
        }
        baseview::MouseEvent::DragMoved { position, data, .. } => {
            (FileDragPhase::Move, position, data)
        }
        baseview::MouseEvent::DragDropped { position, data, .. } => {
            (FileDragPhase::Drop, position, data)
        }
        baseview::MouseEvent::DragLeft => {
            let leave =
                FileDragEvent { phase: FileDragPhase::Leave, files: Vec::new(), position: None };
            cx.emit_window_event(Entity::root(), leave);
            return;
        }
        _ => return,
    };

    match data {
        baseview::DropData::Files(files) if !files.is_empty() => {
            // On macOS, baseview 0.4.2 reports drag positions in window coordinates from the
            // bottom left rather than the view's top left like `CursorMoved`, so y comes out
            // flipped (and offset in a parented view). RustAudio/baseview#371 fixes this in
            // baseview. Once vizia uses a baseview release that includes it, drag positions
            // match `CursorMoved` and this note can go.
            let position = Some((position.x as f32, position.y as f32));
            cx.emit_window_event(Entity::root(), FileDragEvent { phase, files, position });
        }

        // A drop without any files still ends the drag.
        _ if phase == FileDragPhase::Drop => {
            let leave =
                FileDragEvent { phase: FileDragPhase::Leave, files: Vec::new(), position: None };
            cx.emit_window_event(Entity::root(), leave);
        }

        _ => {}
    }
}

fn translate_scroll_delta(delta: baseview::ScrollDelta, window_scale: f32) -> WindowEvent {
    match delta {
        baseview::ScrollDelta::Lines { x, y } => WindowEvent::MouseScroll(x, y),
        // Baseview 0.4 forwards AppKit points. ScrollView measures overflow in physical pixels.
        baseview::ScrollDelta::Pixels { x, y } => {
            WindowEvent::MouseScrollPixels(x * window_scale, y * window_scale)
        }
    }
}

fn translate_mouse_button(button: baseview::MouseButton) -> MouseButton {
    match button {
        baseview::MouseButton::Left => MouseButton::Left,
        baseview::MouseButton::Right => MouseButton::Right,
        baseview::MouseButton::Middle => MouseButton::Middle,
        baseview::MouseButton::Other(id) => MouseButton::Other(id as u16),
        baseview::MouseButton::Back => MouseButton::Other(4),
        baseview::MouseButton::Forward => MouseButton::Other(5),
        _ => MouseButton::Other(0),
    }
}

fn translate_mouse_cursor(icon: CursorIcon) -> baseview::MouseCursor {
    match icon {
        CursorIcon::Default | CursorIcon::Arrow => baseview::MouseCursor::Default,
        CursorIcon::None => baseview::MouseCursor::Hidden,
        CursorIcon::Cell => baseview::MouseCursor::Cell,
        CursorIcon::Crosshair => baseview::MouseCursor::Crosshair,
        CursorIcon::Text => baseview::MouseCursor::Text,
        CursorIcon::VerticalText => baseview::MouseCursor::VerticalText,
        CursorIcon::ContextMenu => baseview::MouseCursor::Default,
        CursorIcon::Help => baseview::MouseCursor::Help,
        CursorIcon::Hand => baseview::MouseCursor::Hand,
        CursorIcon::Progress => baseview::MouseCursor::PtrWorking,
        CursorIcon::Wait => baseview::MouseCursor::Working,
        CursorIcon::Alias => baseview::MouseCursor::Alias,
        CursorIcon::Copy => baseview::MouseCursor::Copy,
        CursorIcon::Move => baseview::MouseCursor::Move,
        CursorIcon::NoDrop => baseview::MouseCursor::NotAllowed,
        CursorIcon::NotAllowed => baseview::MouseCursor::NotAllowed,
        CursorIcon::Grab => baseview::MouseCursor::Hand,
        CursorIcon::Grabbing => baseview::MouseCursor::HandGrabbing,
        CursorIcon::ZoomIn => baseview::MouseCursor::ZoomIn,
        CursorIcon::ZoomOut => baseview::MouseCursor::ZoomOut,
        CursorIcon::NResize => baseview::MouseCursor::NResize,
        CursorIcon::EResize => baseview::MouseCursor::EResize,
        CursorIcon::SResize => baseview::MouseCursor::SResize,
        CursorIcon::WResize => baseview::MouseCursor::WResize,
        CursorIcon::NeResize => baseview::MouseCursor::NeResize,
        CursorIcon::NwResize => baseview::MouseCursor::NwResize,
        CursorIcon::SeResize => baseview::MouseCursor::SeResize,
        CursorIcon::SwResize => baseview::MouseCursor::SwResize,
        CursorIcon::EwResize => baseview::MouseCursor::EwResize,
        CursorIcon::NsResize => baseview::MouseCursor::NsResize,
        CursorIcon::NeswResize => baseview::MouseCursor::NeswResize,
        CursorIcon::NwseResize => baseview::MouseCursor::NwseResize,
        CursorIcon::AllScroll => baseview::MouseCursor::AllScroll,
        CursorIcon::ColResize => baseview::MouseCursor::ColResize,
        CursorIcon::RowResize => baseview::MouseCursor::RowResize,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, rc::Rc};

    #[test]
    fn wheel_deltas_keep_their_units_and_precision() {
        let lines = baseview::ScrollDelta::Lines { x: 0.125, y: -0.125 };
        assert!(matches!(
            translate_scroll_delta(lines, 2.0),
            WindowEvent::MouseScroll(0.125, -0.125)
        ));

        let pixels = baseview::ScrollDelta::Pixels { x: -2.75, y: 0.5 };
        assert!(matches!(
            translate_scroll_delta(pixels, 1.0),
            WindowEvent::MouseScrollPixels(-2.75, 0.5)
        ));
        assert!(matches!(
            translate_scroll_delta(pixels, 2.0),
            WindowEvent::MouseScrollPixels(-5.5, 1.0)
        ));
    }

    #[test]
    fn window_focus_changes_reach_the_root_in_order() {
        let _registry = crate::ui_thread::registry_lock();
        let mut cx = BackendContext::new(Context::default());
        let child = Element::new(cx.context()).entity();
        let received = Rc::new(RefCell::new(Vec::new()));
        let log = received.clone();
        cx.context().add_global_listener(move |_, event| {
            event.map(|window_event: &WindowEvent, meta| {
                if let WindowEvent::WindowFocused(focused) = window_event {
                    log.borrow_mut().push((*focused, meta.origin, meta.target));
                }
            });
        });

        // The events go to the window, not whichever view happens to be current.
        cx.set_current(child);
        for event in [
            baseview::WindowEvent::Focused,
            baseview::WindowEvent::Unfocused,
            baseview::WindowEvent::Focused,
        ] {
            handle_window_event(&mut cx, event);
        }
        EventManager::new().flush_events(cx.context(), |_| {});

        let root = Entity::root();
        assert_eq!(
            *received.borrow(),
            [(true, root, root), (false, root, root), (true, root, root)]
        );
    }

    #[test]
    fn file_drags_reach_the_window_with_their_paths_and_position() {
        use FileDragPhase::{Drop as Dropped, Enter, Leave, Move};
        use std::path::PathBuf;

        let _registry = crate::ui_thread::registry_lock();
        let root = Entity::root();
        let mut cx = BackendContext::new(Context::default());
        cx.context().windows.insert(root, WindowState::default());
        let received = Rc::new(RefCell::new(Vec::new()));
        let log = received.clone();
        cx.context().add_global_listener(move |_, event| {
            event.map(|window_event: &WindowEvent, meta| match window_event {
                WindowEvent::FileDrag(drag) => log.borrow_mut().push((meta.target, drag.clone())),
                WindowEvent::Drop(DropData::Files(files)) => log.borrow_mut().push((
                    meta.target,
                    FileDragEvent { phase: Dropped, files: files.clone(), position: None },
                )),
                _ => {}
            });
        });

        let files = ["one.txt", "two.txt", "three.txt"].map(PathBuf::from).to_vec();
        let data = || baseview::DropData::Files(files.clone());
        let at = |x| baseview::dpi::PhysicalPosition::new(x, 20.0);
        let modifiers = vizia_input::KeyboardModifiers::empty();
        for event in [
            baseview::MouseEvent::DragEntered { position: at(10.0), modifiers, data: data() },
            baseview::MouseEvent::DragMoved { position: at(12.0), modifiers, data: data() },
            baseview::MouseEvent::DragLeft,
            baseview::MouseEvent::DragEntered { position: at(14.0), modifiers, data: data() },
            baseview::MouseEvent::DragDropped { position: at(16.0), modifiers, data: data() },
            // A drop without any files still ends the drag.
            baseview::MouseEvent::DragEntered { position: at(18.0), modifiers, data: data() },
            baseview::MouseEvent::DragDropped {
                position: at(20.0),
                modifiers,
                data: baseview::DropData::None,
            },
        ] {
            handle_file_drag(&mut cx, event);
        }
        EventManager::new().flush_events(cx.context(), |_| {});

        let drag = |phase, position| FileDragEvent { phase, files: files.clone(), position };
        let at = |x| Some((x, 20.0));
        assert_eq!(
            *received.borrow(),
            [
                (root, drag(Enter, at(10.0))),
                (root, drag(Move, at(12.0))),
                (root, drag(Leave, at(12.0))),
                (root, drag(Enter, at(14.0))),
                (root, drag(Dropped, at(16.0))),
                // The three paths arrive as one drop.
                (root, drag(Dropped, None)),
                (root, drag(Leave, at(16.0))),
                (root, drag(Enter, at(18.0))),
                (root, drag(Leave, at(18.0))),
            ]
        );
    }

    #[test]
    fn a_resize_is_finished_unless_x11_still_has_to_apply_it() {
        let window = |width, height, scale_factor| {
            let physical = baseview::dpi::PhysicalSize::new(width, height);
            baseview::WindowSize::from_physical(physical, scale_factor)
        };
        let desc = |width, height, user_scale| {
            WindowDescription::new()
                .with_inner_size(width, height)
                .with_max_inner_size(800, 600)
                .with_scale_factor(user_scale)
        };
        let parented = |desc: WindowDescription| user_scaled_size(&desc, true);
        let standalone = |desc: WindowDescription| user_scaled_size(&desc, false);

        for (requested, actual, on_x11) in [
            // The same size, from a different inner size and user scale.
            (parented(desc(400, 300, 2.0)), window(800, 600, 1.0), true),
            (parented(desc(400, 300, 2.0)), window(1200, 900, 1.5), true),
            // The same size after clamping, and after rounding 601.5x451.5 to whole pixels.
            (standalone(desc(1000, 700, 1.0)), window(800, 600, 1.0), true),
            (parented(desc(401, 301, 1.0)), window(602, 452, 1.5), true),
            // Still the old size, in both directions or just one.
            (parented(desc(400, 300, 1.0)), window(800, 600, 1.0), false),
            (parented(desc(400, 600, 1.0)), window(800, 600, 1.0), false),
            (parented(desc(800, 300, 1.0)), window(800, 600, 1.0), false),
        ] {
            assert_eq!(resize_finished(requested, actual, true), on_x11, "{requested:?}, X11");
            assert!(resize_finished(requested, actual, false), "{requested:?}, not X11");
        }
    }

    #[test]
    fn size_limit_builders_set_the_window_description() {
        let app = Application::new(|_| {})
            .min_inner_size(Some((300, 200)))
            .max_inner_size(Some((1200, 900)));

        assert_eq!(app.window_description.min_inner_size, Some(WindowSize::new(300, 200)));
        assert_eq!(app.window_description.max_inner_size, Some(WindowSize::new(1200, 900)));

        let app = app.min_inner_size(None::<WindowSize>).max_inner_size(None::<WindowSize>);

        assert_eq!(app.window_description.min_inner_size, None);
        assert_eq!(app.window_description.max_inner_size, None);
    }
}
