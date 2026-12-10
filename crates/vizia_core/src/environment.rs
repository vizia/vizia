//! A model for system specific state which can be accessed by any model or view.
use crate::prelude::*;

#[cfg(target_os = "linux")]
use mundy::Interest;
#[cfg(target_os = "linux")]
use mundy::Preferences;
use unic_langid::CharacterDirection;
use unic_langid::LanguageIdentifier;

/// And enum which represents the current built-in theme mode.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum ThemeMode {
    /// Follow the system theme.
    #[default]
    System,
    /// The built-in vizia dark theme.
    DarkMode,
    /// The built-in vizia light theme.
    LightMode,
}

use crate::{context::EventContext, events::Event};

/// The default distance, in logical pixels, which a scrollview scrolls for each notch of a mouse wheel.
///
/// This is about three lines of text, which is how far the Windows default scrolls.
pub const DEFAULT_SCROLL_SPEED: f32 = 60.0;

/// A model for system specific state which can be accessed by any model or view.
pub struct Environment {
    /// The locale used for localization.
    pub locale: Signal<LanguageIdentifier>,
    /// The text and layout direction used by the application.
    pub direction: Signal<Direction>,
    /// The maximum interval between two clicks to be recognised as a double-click.
    pub double_click_interval: Duration,
    /// The delay before a tooltip fades in.
    pub tooltip_delay: Duration,
    /// The user's theme preference (may be `System` to follow the OS).
    pub theme_mode: ThemeMode,
    /// The OS-reported system theme (always `DarkMode` or `LightMode`, never `System`).
    pub system_theme_mode: ThemeMode,
    /// The timer used to blink the caret of a textbox.
    pub(crate) caret_timer: Timer,
    /// The distance the mouse has to be dragged to start a drag operation.
    pub drag_distance: Signal<u32>,
    /// The distance, in logical pixels, which a scrollview scrolls for each notch of a mouse wheel.
    ///
    /// Assistive technologies such as eye-gaze scrolling send ordinary wheel events, so this lets users who rely
    /// on them scroll faster or slower. Scrolling by pixel deltas, such as a touchpad, is not affected.
    pub scroll_speed: Signal<f32>,
    /// Whether the layout debug overlay is enabled. When set, views which underwent layout in the
    /// most recent layout pass are outlined in orange until the next layout pass.
    pub debug_layout: bool,
}

fn direction_from_locale(locale: &LanguageIdentifier) -> Direction {
    match locale.character_direction() {
        CharacterDirection::RTL => Direction::RightToLeft,
        _ => Direction::LeftToRight,
    }
}

pub(crate) fn apply_direction_class(cx: &mut EventContext, direction: Direction) {
    let rtl = direction == Direction::RightToLeft;
    cx.with_current(Entity::root(), |cx| {
        cx.toggle_class("rtl", rtl);
    });
}

pub(crate) fn apply_theme_class(cx: &mut EventContext, is_dark: bool) {
    cx.with_current(Entity::root(), |cx| {
        cx.toggle_class("dark", is_dark);
    });
}

fn detect_theme() -> ThemeMode {
    #[cfg(target_os = "linux")]
    {
        let mundy_prefs =
            Preferences::once_blocking(Interest::ColorScheme, Duration::from_millis(100));

        if let Some(preferences) = mundy_prefs
            && preferences.color_scheme == mundy::ColorScheme::Dark
        {
            ThemeMode::DarkMode
        } else {
            ThemeMode::LightMode
        }
    }

    #[cfg(not(target_os = "linux"))]
    {
        ThemeMode::LightMode
    }
}

impl Environment {
    pub(crate) fn new(cx: &mut Context) -> Self {
        let locale: LanguageIdentifier =
            sys_locale::get_locale().and_then(|l| l.parse().ok()).unwrap_or_default();
        let caret_timer = cx.add_timer(Duration::from_millis(530), None, |cx, action| {
            if matches!(action, TimerAction::Tick(_)) {
                cx.emit(TextEvent::ToggleCaret);
            }
        });
        let direction = direction_from_locale(&locale);
        cx.style.debug_layout = false;
        Self {
            locale: Signal::new(locale.clone()),
            direction: Signal::new(direction),
            double_click_interval: Duration::from_millis(500),
            tooltip_delay: Duration::from_millis(1500),
            theme_mode: ThemeMode::default(),
            system_theme_mode: detect_theme(),
            caret_timer,
            drag_distance: Signal::new(4),
            scroll_speed: Signal::new(DEFAULT_SCROLL_SPEED),
            debug_layout: false,
        }
    }

    /// Returns the effective (resolved) theme, substituting the OS theme when the
    /// user preference is [`ThemeMode::System`].
    pub fn effective_theme(&self) -> ThemeMode {
        match self.theme_mode {
            ThemeMode::System => self.system_theme_mode,
            other => other,
        }
    }
}

/// Events for setting the state in the [Environment].
pub enum EnvironmentEvent {
    /// Set the locale used for the whole application.
    SetLocale(LanguageIdentifier),
    /// Set the text and layout direction used by the whole application.
    SetDirection(Direction),
    /// Set the default theme mode.
    // TODO: add SetSysTheme event when the winit `set_theme` fixed.
    SetThemeMode(ThemeMode),
    /// Reset the locale to use the system provided locale.
    UseSystemLocale,
    /// Alternate between dark and light theme modes.
    ToggleThemeMode,
    /// Set the maximum interval between two clicks to be recognised as a double-click.
    SetDoubleClickInterval(Duration),
    /// Set the delay before a tooltip fades in.
    SetTooltipDelay(Duration),
    /// Set the distance the mouse has to be dragged to start a drag operation.
    SetDragDistance(u32),
    /// Set the distance, in logical pixels, which a scrollview scrolls for each notch of a mouse wheel.
    SetScrollSpeed(f32),
    /// Enable or disable the layout debug overlay.
    SetDebugLayout(bool),
    /// Toggle the layout debug overlay on or off.
    ToggleDebugLayout,
}

impl Model for Environment {
    fn event(&mut self, cx: &mut EventContext, event: &mut Event) {
        event.take(|event, _| match event {
            EnvironmentEvent::SetLocale(locale) => {
                self.locale.set(locale.clone());
                let direction = direction_from_locale(&locale);
                self.direction.set(direction);
                apply_direction_class(cx, direction);
                cx.reload_styles().unwrap();
            }

            EnvironmentEvent::SetDirection(direction) => {
                self.direction.set_if_changed(direction);
                apply_direction_class(cx, direction);
                cx.reload_styles().unwrap();
            }

            EnvironmentEvent::SetThemeMode(theme) => {
                self.theme_mode = theme;
                let is_dark = self.effective_theme() == ThemeMode::DarkMode;
                apply_theme_class(cx, is_dark);
                cx.reload_styles().unwrap();
            }

            EnvironmentEvent::UseSystemLocale => {
                let locale: LanguageIdentifier =
                    sys_locale::get_locale().map(|l| l.parse().unwrap()).unwrap_or_default();
                let direction = direction_from_locale(&locale);
                self.locale.set(locale);
                self.direction.set(direction);
                apply_direction_class(cx, direction);
                cx.reload_styles().unwrap();
            }

            EnvironmentEvent::ToggleThemeMode => {
                let theme_mode = match self.theme_mode {
                    ThemeMode::System => ThemeMode::System,
                    ThemeMode::DarkMode => ThemeMode::LightMode,
                    ThemeMode::LightMode => ThemeMode::DarkMode,
                };

                self.theme_mode = theme_mode;

                let is_dark = self.effective_theme() == ThemeMode::DarkMode;
                apply_theme_class(cx, is_dark);

                cx.reload_styles().unwrap();
            }

            EnvironmentEvent::SetDoubleClickInterval(interval) => {
                self.double_click_interval = interval;
            }

            EnvironmentEvent::SetTooltipDelay(delay) => {
                self.tooltip_delay = delay;
            }

            EnvironmentEvent::SetDragDistance(distance) => {
                self.drag_distance.set_if_changed(distance);
            }

            EnvironmentEvent::SetScrollSpeed(speed) => {
                self.scroll_speed.set_if_changed(speed.max(0.0));
            }

            EnvironmentEvent::SetDebugLayout(enabled) => {
                self.debug_layout = enabled;
                cx.style.debug_layout = enabled;
                if !enabled {
                    cx.style.laid_out.clear();
                }
                cx.needs_redraw();
            }

            EnvironmentEvent::ToggleDebugLayout => {
                self.debug_layout = !self.debug_layout;
                cx.style.debug_layout = self.debug_layout;
                if !self.debug_layout {
                    cx.style.laid_out.clear();
                }
                cx.needs_redraw();
            }
        });

        event.map(|event, _| match event {
            WindowEvent::ThemeChanged(theme) => {
                self.system_theme_mode = *theme;
                if self.theme_mode == ThemeMode::System {
                    let is_dark = self.system_theme_mode == ThemeMode::DarkMode;
                    apply_theme_class(cx, is_dark);
                    cx.reload_styles().unwrap();
                }
            }
            _ => (),
        })
    }
}
