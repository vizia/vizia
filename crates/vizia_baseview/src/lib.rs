#![allow(clippy::type_complexity)]
mod application;
mod parent_window;
pub(crate) mod proxy;
mod sync_waker;
mod ui_thread;
mod window;
mod window_settings;

pub use parent_window::ParentWindow;

pub use application::{Application, ApplicationError};
// TODO: maybe re-export is not required...
pub use baseview;
pub use baseview::Window;
pub use window_settings::{FramePolicy, WindowParentingPolicy, WindowScalePolicy};
