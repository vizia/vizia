use crate::application::ApplicationRunner;
use crate::window_settings::{FramePolicy, WindowParentingPolicy, WindowScalePolicy};
use baseview::dpi::LogicalSize;
use baseview::gl::{GlConfig, GlContext};
use baseview::host::Host;
use baseview::{
    Event, EventStatus, HandlerError, Window, WindowContext, WindowHandler, WindowSettings,
};
use gl::types::GLint;
use gl_rs as gl;
use raw_window_handle::HasWindowHandle;
use skia_safe::gpu::gl::FramebufferInfo;
use skia_safe::gpu::{
    self, ContextOptions, DirectContext, SurfaceOrigin, backend_render_targets,
    ganesh::context_options,
};
use skia_safe::{ColorSpace, ColorType, PixelGeometry, Surface, SurfaceProps, SurfacePropsFlags};
use std::cell::RefCell;
use std::ffi::c_void;
use std::io;

use crate::ApplicationError;
use crate::proxy::ProxyQueue;
use crate::sync_waker::{SyncWakerGuard, register_window, wake};
use crate::ui_thread::UiThreadRegistration;
use vizia_core::backend::*;
use vizia_core::prelude::*;
use vizia_reactive::Scope;

/// Handles a vizia_baseview application
pub(crate) struct ViziaWindow {
    application: RefCell<ApplicationRunner>,
    #[allow(clippy::type_complexity)]
    on_idle: Option<Box<dyn Fn(&mut Context) + Send>>,
    // Droping this deregister the waker on drop.
    _sync_waker: Option<SyncWakerGuard>,
    /// Disposes the window's reactive scope before the UI thread is deregistered.
    _scope: WindowScope,
    // Last, so the thread stays registered while everything above is dropped.
    _ui_thread: UiThreadRegistration,
}

impl ViziaWindow {
    /// Sets up the window's renderer and builds its views.
    ///
    /// If a step fails this returns the error and leaves things as they were before the window
    /// was created: the GL context isn't left current, the window isn't left registered for
    /// wakes, and `ui_thread` is released after everything else here has been dropped.
    #[allow(clippy::too_many_arguments)]
    fn new(
        // First, so it's dropped last when this returns early.
        ui_thread: UiThreadRegistration,
        scope_guard: WindowScope,
        ignore_default_theme: bool,

        win_desc: WindowDescription,
        frame_policy: FramePolicy,
        window: WindowContext,
        builder: Option<Box<dyn FnOnce(&mut Context) + Send>>,
        on_idle: Option<Box<dyn Fn(&mut Context) + Send>>,
        is_parented: bool,
    ) -> Result<ViziaWindow, HandlerError> {
        let scope = scope_guard.0;
        let mut cx = build_context(scope, ignore_default_theme);

        // The runner owns the queue and drains it in `on_frame_update`.
        // proxies only hold a weak reference, so sending fails once the window is closed.
        let proxy_queue = ProxyQueue::default();
        cx.set_event_proxy(Box::new(proxy_queue.proxy(window.waker())));

        // Register the window as needing wake only if the policy is `OnDemand`.
        // `Continuous` draw runs every vsync frame anyway.
        let guard =
            (frame_policy == FramePolicy::OnDemand).then(|| register_window(window.waker()));
        Runtime::set_sync_effect_waker(wake);

        let context = gl_context(&window)?;

        // Everything below that's dropped on an early return is dropped before this, while the
        // context is still current.
        let current = CurrentContext::make_current(&context)?;

        // Build skia renderer
        gl::load_with(|s| context.get_proc_address_from_str(s));
        let mut gr_context = create_skia_context(|name| context.get_proc_address_from_str(name))?;
        gr_context.set_resource_cache_limit(win_desc.skia_resource_cache_limit);

        let fb_info = {
            let mut fboid: GLint = 0;
            unsafe { gl::GetIntegerv(gl::FRAMEBUFFER_BINDING, &mut fboid) };

            FramebufferInfo {
                fboid: fboid.try_into().unwrap(),
                format: skia_safe::gpu::gl::Format::RGBA8.into(),
                ..Default::default()
            }
        };

        let initial_size = window.size();
        let initial_width = initial_size.physical.width.max(1) as i32;
        let initial_height = initial_size.physical.height.max(1) as i32;

        let mut surface =
            create_surface((initial_width, initial_height), fb_info, &mut gr_context)?;

        let dirty_surface = create_dirty_surface(&mut surface, (initial_width, initial_height))?;

        // baseview determines the scale factor from the platform. The
        // `WindowScalePolicy::ScaleFactor(scale)`
        // value is only used as a fallback (via
        // `with_fallback_scale_factor` in `open_parented`/`open_blocking`) when the platform
        // cannot report one, so always read the actual scale factor here to keep vizia's layout consistent with the
        // real window.
        let window_scale_factor = window.scale_factor();
        let dpi_factor = window_scale_factor * win_desc.user_scale_factor;

        cx.add_main_window(Entity::root(), &win_desc, dpi_factor as f32);
        // The window can be created at a different size to `inner_size` when that's outside
        // its min and max size, so lay out at the size it actually has.
        cx.set_window_size(
            Entity::root(),
            initial_size.physical.width as f32,
            initial_size.physical.height as f32,
        );
        cx.add_window(Entity::root(), WindowView {});

        cx.0.windows.insert(
            Entity::root(),
            // ?: should `scale_factor: window_scale_factor as f32` be put here too?
            WindowState { window_description: win_desc.clone(), ..Default::default() },
        );

        cx.context().add_built_in_styles();
        if let Some(builder) = builder {
            scope.enter(|| (builder)(cx.context()));
        }

        let application = ApplicationRunner::new(
            cx,
            gr_context,
            window_scale_factor,
            frame_policy,
            proxy_queue,
            surface,
            dirty_surface,
            win_desc,
            is_parented,
            window,
        );
        current.make_not_current()?;

        Ok(ViziaWindow {
            application: RefCell::new(application),
            on_idle,
            _sync_waker: guard,
            _scope: scope_guard,
            _ui_thread: ui_thread,
        })
    }

    /// Open a new child window.
    ///
    /// * `parent` - The parent window.
    /// * `app` - The Vizia application builder.
    pub fn open_parented<P, F>(
        parent: &P,
        win_desc: WindowDescription,
        scale_policy: WindowScalePolicy,
        frame_policy: FramePolicy,
        app: F,
        on_idle: Option<Box<dyn Fn(&mut Context) + Send>>,
        ignore_default_theme: bool,
    ) -> Result<Window, ApplicationError>
    where
        P: HasWindowHandle,
        F: Fn(&mut Context),
        F: 'static + Send,
    {
        let window_settings =
            window_settings(&win_desc, scale_policy, true).with_parent(Some(parent));

        let window = Window::create(
            window_settings,
            move |window: WindowContext| -> Result<ViziaWindow, HandlerError> {
                // Taken before anything else, so it's held across everything the window builds.
                let ui_thread = UiThreadRegistration::acquire();
                let scope_guard = WindowScope(Scope::new());

                ViziaWindow::new(
                    ui_thread,
                    scope_guard,
                    ignore_default_theme,
                    win_desc,
                    frame_policy,
                    window,
                    Some(Box::new(app)),
                    on_idle,
                    true, // is_parented
                )
            },
        )?;

        window.show()?;
        Ok(window)
    }

    /// Create a new window that is attached to a parent, waiting for a parent, or
    /// detached, without showing it.
    ///
    /// * `parenting` - Parenting policy. Attached, deferred attach or detached.
    /// * `host` - Callbacks into the system hosting the window.
    /// * `app` - The Vizia application builder.
    #[allow(clippy::too_many_arguments)]
    pub fn create<F>(
        parenting: WindowParentingPolicy,
        host: Option<Host>,
        win_desc: WindowDescription,
        scale_policy: WindowScalePolicy,
        frame_policy: FramePolicy,
        app: F,
        on_idle: Option<Box<dyn Fn(&mut Context) + Send>>,
        ignore_default_theme: bool,
    ) -> Result<Window, ApplicationError>
    where
        F: Fn(&mut Context),
        F: 'static + Send,
    {
        let is_parented = parenting.is_parented();

        let mut window_settings = window_settings(&win_desc, scale_policy, is_parented);
        match parenting {
            WindowParentingPolicy::Attached(parent) => window_settings.parent = Some(parent),
            WindowParentingPolicy::Deferred => window_settings.wait_for_parent = true,
            WindowParentingPolicy::Detached => {}
        }

        let window = Window::create_with_host(
            window_settings,
            move |window: WindowContext| -> Result<ViziaWindow, HandlerError> {
                // Taken before anything else, so it's held across everything the window builds.
                let ui_thread = UiThreadRegistration::acquire();
                let scope_guard = WindowScope(Scope::new());

                ViziaWindow::new(
                    ui_thread,
                    scope_guard,
                    ignore_default_theme,
                    win_desc,
                    frame_policy,
                    window,
                    Some(Box::new(app)),
                    on_idle,
                    is_parented,
                )
            },
            host,
        )?;

        Ok(window)
    }

    /// Open a new window that blocks the current thread until the window is destroyed.
    ///
    /// * `app` - The Vizia application builder.
    pub fn open_blocking<F>(
        win_desc: WindowDescription,
        scale_policy: WindowScalePolicy,
        frame_policy: FramePolicy,
        app: F,
        on_idle: Option<Box<dyn Fn(&mut Context) + Send>>,
        ignore_default_theme: bool,
    ) -> Result<(), ApplicationError>
    where
        F: Fn(&mut Context),
        F: 'static + Send,
    {
        let window_settings = window_settings(&win_desc, scale_policy, false);

        let window = Window::create(
            window_settings,
            move |window: WindowContext| -> Result<ViziaWindow, HandlerError> {
                // Taken before anything else, so it's held across everything the window builds.
                let ui_thread = UiThreadRegistration::acquire();
                let scope_guard = WindowScope(Scope::new());

                ViziaWindow::new(
                    ui_thread,
                    scope_guard,
                    ignore_default_theme,
                    win_desc,
                    frame_policy,
                    window,
                    Some(Box::new(app)),
                    on_idle,
                    false, // is_parented
                )
            },
        )?;

        window.run_until_closed()?;
        Ok(())
    }
}

impl WindowHandler for ViziaWindow {
    fn damage(&self, _area: baseview::DamageArea) {
        // Some hosts dispatch baseview callbacks from a different UI thread than
        // window construction; ensure this callback thread is registered.
        Runtime::init_on_ui_thread();
        if let Ok(mut application) = self.application.try_borrow_mut() {
            application.mark_damaged();
        }
    }

    fn draw(&self) -> Result<(), HandlerError> {
        // Some hosts dispatch baseview callbacks from a different UI thread than
        // window construction; ensure this callback thread is registered.
        Runtime::init_on_ui_thread();
        let Ok(mut application) = self.application.try_borrow_mut() else {
            return Ok(());
        };

        // Run the embedder's idle callback on every frame tick, not only after
        // an AppKit event. Mirrors what `vizia_winit` does in its
        // `about_to_wait` handler: the idle callback is the documented hook
        // for embedders to drain work queued from off-UI threads (e.g. a
        // plugin host delivering keys on the host thread), and invoking it
        // only from `on_event` means such work can stall indefinitely when
        // AppKit events are sparse — observed in a macOS VST3 host where
        // keystrokes queued from `IPlugView::onKeyDown` only drained when
        // the next mouse move or key event happened to arrive.
        application.handle_idle(&self.on_idle);

        // Compute needs redraw after the idle callback so
        // event queued during on idle now trigger the cb.
        let needs_redraw = application.on_frame_update()?;

        application.render()?;

        // Schedule the next frame according to the configured frame policy.
        application.schedule_next_frame(needs_redraw);

        Ok(())
    }

    fn resized(&self, new_size: baseview::WindowSize) -> Result<(), HandlerError> {
        Runtime::init_on_ui_thread();
        if let Ok(mut application) = self.application.try_borrow_mut() {
            if let Err(error) = application.handle_resized(new_size) {
                application.resize_failed();
                return Err(error);
            }
            application.request_redraw();
        }

        Ok(())
    }

    fn on_event(&self, event: Event) -> EventStatus {
        // Some hosts dispatch baseview callbacks from a different UI thread than
        // window construction; ensure this callback thread is registered.
        Runtime::init_on_ui_thread();
        let Ok(mut application) = self.application.try_borrow_mut() else {
            return EventStatus::Ignored;
        };

        let status = application.handle_event(event);

        application.handle_idle(&self.on_idle);

        // Wake the loop so the event is rendered on the next frame.
        application.request_redraw();

        status
    }
}

/// Creates the context inside `scope`, so the signals created by `Context::new` (such as the
/// environment's) are disposed with it.
fn build_context(scope: Scope, ignore_default_theme: bool) -> BackendContext {
    scope.enter(|| {
        let mut cx = Context::new();
        cx.ignore_default_theme = ignore_default_theme;
        cx.add_built_in_styles();
        BackendContext::new(cx)
    })
}

struct WindowScope(Scope);

impl Drop for WindowScope {
    fn drop(&mut self) {
        self.0.dispose();
    }
}

pub(crate) fn gl_context(window: &WindowContext) -> Result<GlContext, HandlerError> {
    let context = window
        .gl_context()
        .ok_or_else(|| io::Error::other("Window was created without OpenGL support"))?;
    Ok(context)
}

/// Makes a GL context current until it's dropped or made not current.
///
/// A window that fails to open, draw or resize would otherwise leave its context current on its
/// thread, which is the host's thread for a parented window on macOS and Windows.
pub(crate) struct CurrentContext<'a> {
    context: Option<&'a GlContext>,
}

impl<'a> CurrentContext<'a> {
    pub(crate) fn make_current(context: &'a GlContext) -> Result<Self, HandlerError> {
        unsafe { context.make_current() }
            .map_err(|e| io::Error::other(format!("Failed to make GL context current: {e}")))?;
        Ok(Self { context: Some(context) })
    }

    pub(crate) fn make_not_current(mut self) -> Result<(), HandlerError> {
        let Some(context) = self.context.take() else { return Ok(()) };
        unsafe { context.make_not_current() }
            .map_err(|e| io::Error::other(format!("Failed to make GL context not current: {e}")))?;
        Ok(())
    }
}

impl Drop for CurrentContext<'_> {
    fn drop(&mut self) {
        if let Some(context) = self.context.take() {
            // This only runs when something has already failed, so that error is the one to report.
            let _ = unsafe { context.make_not_current() };
        }
    }
}

/// Builds the baseview settings for a window opened from `win_desc`.
///
/// A standalone window also gets the description's min and max size, like the winit backend,
/// and is created inside them. A parented window doesn't, since its host decides how big it can
/// be.
fn window_settings(
    win_desc: &WindowDescription,
    scale_policy: WindowScalePolicy,
    is_parented: bool,
) -> WindowSettings {
    let (min_size, max_size) = size_limits(win_desc, is_parented);

    WindowSettings::new()
        .with_title(win_desc.title.clone())
        .with_size(user_scaled_size(win_desc, is_parented))
        .with_min_size::<LogicalSize<f64>>(min_size)
        .with_max_size::<LogicalSize<f64>>(max_size)
        .with_fallback_scale_factor(match scale_policy {
            WindowScalePolicy::ScaleFactor(scale) => Some(scale),
            WindowScalePolicy::SystemScaleFactor => None,
        })
        .with_gl_config(GlConfig::default())
}

/// The min and max logical size the window is kept inside.
///
/// They're sizes of the window itself, which is what the OS enforces while the user resizes it,
/// so the user scale factor doesn't change them. baseview has no way to change them after the
/// window is open.
fn size_limits(
    win_desc: &WindowDescription,
    is_parented: bool,
) -> (Option<LogicalSize<f64>>, Option<LogicalSize<f64>>) {
    if is_parented {
        return (None, None);
    }

    // baseview 0.4.2 makes equal limits a fixed window whose resize() does nothing on macOS
    // and X11.
    if win_desc.min_inner_size == win_desc.max_inner_size {
        return (None, None);
    }

    let logical = |size: WindowSize| LogicalSize::new(size.width as f64, size.height as f64);

    (win_desc.min_inner_size.map(logical), win_desc.max_inner_size.map(logical))
}

/// The logical size the window is created at, or resized to, for the description's user scale
/// factor.
///
/// A window with min and max sizes can't be made outside them, so this clamps the size the same
/// way baseview does (max first, then min) to give the size the window actually ends up at.
pub(crate) fn user_scaled_size(
    win_desc: &WindowDescription,
    is_parented: bool,
) -> LogicalSize<f64> {
    let mut size = LogicalSize::new(
        // We have our own uniform non-DPI scaling factor that gets applied in addition to
        // the DPI scaling since both can change independently at runtime
        win_desc.inner_size.width as f64 * win_desc.user_scale_factor,
        win_desc.inner_size.height as f64 * win_desc.user_scale_factor,
    );

    let (min_size, max_size) = size_limits(win_desc, is_parented);

    if let Some(max_size) = max_size {
        size.width = size.width.min(max_size.width);
        size.height = size.height.min(max_size.height);
    }

    if let Some(min_size) = min_size {
        size.width = size.width.max(min_size.width);
        size.height = size.height.max(min_size.height);
    }

    size
}

pub struct WindowView {}

impl View for WindowView {
    fn element(&self) -> Option<&'static str> {
        Some("window")
    }
}

/// Creates Skia's GL interface and direct context for the GL context that's current, loading
/// GL functions with `load`.
fn create_skia_context(
    load: impl Fn(&str) -> *const c_void,
) -> Result<DirectContext, HandlerError> {
    let interface = skia_safe::gpu::gl::Interface::new_load_with(|name| {
        if name == "eglGetCurrentDisplay" {
            return std::ptr::null();
        }
        load(name)
    })
    .ok_or_else(|| io::Error::other("Could not create interface"))?;

    // https://github.com/rust-skia/rust-skia/issues/476
    let mut context_options = ContextOptions::new();
    context_options.skip_gl_error_checks = context_options::Enable::Yes;

    let gr_context = skia_safe::gpu::direct_contexts::make_gl(interface, &context_options)
        .ok_or_else(|| io::Error::other("Could not create direct context"))?;
    Ok(gr_context)
}

pub fn create_surface(
    size: (i32, i32),
    fb_info: FramebufferInfo,
    gr_context: &mut skia_safe::gpu::DirectContext,
) -> Result<Surface, HandlerError> {
    let backend_render_target = backend_render_targets::make_gl(size, None, 8, fb_info);

    let surface_props = SurfaceProps::new_with_text_properties(
        SurfacePropsFlags::default(),
        PixelGeometry::default(),
        0.5,
        0.0,
    );

    let surface = gpu::surfaces::wrap_backend_render_target(
        gr_context,
        &backend_render_target,
        SurfaceOrigin::BottomLeft,
        ColorType::RGBA8888,
        ColorSpace::new_srgb(),
        Some(surface_props).as_ref(),
        // None,
    )
    .ok_or_else(|| io::Error::other("Could not create skia surface"))?;
    Ok(surface)
}

/// Creates the surface the window's views are drawn to before it's copied to `surface`.
pub fn create_dirty_surface(
    surface: &mut Surface,
    size: (i32, i32),
) -> Result<Surface, HandlerError> {
    let dirty_surface = surface
        .new_surface_with_dimensions(size)
        .ok_or_else(|| io::Error::other("Could not create skia dirty surface"))?;
    Ok(dirty_surface)
}

#[cfg(test)]
mod tests {
    use super::*;
    use baseview::dpi::Size;

    fn description() -> WindowDescription {
        WindowDescription::new()
            .with_inner_size(800, 600)
            .with_min_inner_size(400, 300)
            .with_max_inner_size(1000, 700)
    }

    fn logical(width: f64, height: f64) -> Option<Size> {
        Some(Size::Logical(LogicalSize::new(width, height)))
    }

    #[test]
    fn context_signals_are_disposed_with_the_window_scope() {
        let _registry = crate::ui_thread::registry_lock();
        let scope = Scope::new();
        let mut cx = build_context(scope, false);
        let locale = cx.context().environment().locale;
        assert!(locale.try_get_untracked().is_some());

        scope.dispose();
        assert!(locale.try_get_untracked().is_none());
    }

    #[test]
    fn standalone_window_gets_the_size_limits() {
        let desc = description().with_inner_size(600, 400).with_scale_factor(1.5);
        let settings = window_settings(&desc, WindowScalePolicy::SystemScaleFactor, false);

        // The limits are the window's logical size, so the user scale doesn't change them.
        assert_eq!(settings.min_size, logical(400.0, 300.0));
        assert_eq!(settings.max_size, logical(1000.0, 700.0));
        assert_eq!(settings.size, Size::Logical(LogicalSize::new(900.0, 600.0)));
    }

    #[test]
    fn standalone_window_is_created_inside_the_size_limits() {
        let small = description().with_inner_size(200, 100);
        let large = description().with_scale_factor(1.5);
        let settings = |desc| window_settings(desc, WindowScalePolicy::SystemScaleFactor, false);

        assert_eq!(settings(&small).size, Size::Logical(LogicalSize::new(400.0, 300.0)));
        assert_eq!(settings(&large).size, Size::Logical(LogicalSize::new(1000.0, 700.0)));
    }

    #[test]
    fn equal_min_and_max_sizes_are_not_forwarded() {
        let desc = description().with_min_inner_size(500, 400).with_max_inner_size(500, 400);
        let settings = window_settings(&desc, WindowScalePolicy::SystemScaleFactor, false);

        assert_eq!(settings.min_size, None);
        assert_eq!(settings.max_size, None);
        assert_eq!(
            user_scaled_size(&desc.with_scale_factor(2.0), false),
            LogicalSize::new(1600.0, 1200.0)
        );
    }

    #[test]
    fn parented_window_leaves_its_size_to_the_host() {
        let desc = description().with_inner_size(200, 100);
        let settings = window_settings(&desc, WindowScalePolicy::SystemScaleFactor, true);

        assert_eq!(settings.min_size, None);
        assert_eq!(settings.max_size, None);
        assert_eq!(settings.size, Size::Logical(LogicalSize::new(200.0, 100.0)));
    }

    #[test]
    fn user_scale_resize_stays_inside_the_size_limits() {
        let size = |scale| user_scaled_size(&description().with_scale_factor(scale), false);

        assert_eq!(size(2.0), LogicalSize::new(1000.0, 700.0));
        assert_eq!(size(1.25), LogicalSize::new(1000.0, 700.0));
        assert_eq!(size(0.25), LogicalSize::new(400.0, 300.0));
        assert_eq!(size(1.125), LogicalSize::new(900.0, 675.0));
    }

    #[test]
    fn user_scale_resize_lets_the_min_size_win_like_baseview() {
        let desc = description().with_max_inner_size(300, 200);

        assert_eq!(user_scaled_size(&desc, false), LogicalSize::new(400.0, 300.0));
    }

    #[test]
    fn skia_setup_fails_with_an_error_when_gl_cannot_be_loaded() {
        let result = create_skia_context(|_| std::ptr::null());

        assert_eq!(
            result.err().map(|error| error.to_string()).as_deref(),
            Some("Could not create interface")
        );
    }

    #[test]
    fn a_dirty_surface_that_is_too_big_is_an_error() {
        let mut surface = skia_safe::surfaces::raster_n32_premul((8, 8)).unwrap();
        let mut create = |size| {
            create_dirty_surface(&mut surface, size)
                .map(|dirty| (dirty.width(), dirty.height()))
                .map_err(|error| error.to_string())
        };

        assert_eq!(
            create((i32::MAX, i32::MAX)),
            Err("Could not create skia dirty surface".to_string())
        );
        // The window's surface can still be used after that.
        assert_eq!(create((16, 12)), Ok((16, 12)));
    }

    #[test]
    fn parented_user_scale_resize_is_not_clamped() {
        let desc = description().with_scale_factor(2.0);

        assert_eq!(user_scaled_size(&desc, true), LogicalSize::new(1600.0, 1200.0));
    }
}
