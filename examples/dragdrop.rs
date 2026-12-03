//! Drag the coloured squares onto a drop zone to change its colour, or drag files in from the OS.
//!
//! Run with either backend:
//!
//! ```text
//! cargo run --example dragdrop
//! cargo run --example dragdrop --no-default-features --features baseview
//! ```
//!
//! baseview says where the files are as they move, so each zone lights up while they're over it.
//! winit 0.30 doesn't give a position, so the whole window lights up instead and the files land on
//! the window rather than a zone.

use std::path::PathBuf;
use vizia::prelude::*;

const STYLE: &str = r#"
    .content {
        border-width: 2px;
        border-color: transparent;
    }

    .content.files-over {
        border-color: #ffffff88;
    }

    .drop-zone {
        border-width: 2px;
        border-color: transparent;
    }

    .drop-zone.drag-over {
        border-color: white;
        cursor: copy;
    }

    .drag-preview {
        size: 28px;
        border-radius: 6px;
        border-width: 1px;
        border-color: #ffffff66;
        background-color: #ffffff22;
        backdrop-filter: blur(2px);
    }
"#;

#[derive(Clone, Copy)]
struct DropZone {
    color: Signal<Color>,
    files: Signal<String>,
}

#[derive(Clone, Copy)]
struct AppData {
    zones: [DropZone; 2],
    files_over: Signal<bool>,
    file_drag: Signal<String>,
    last_drop: Signal<String>,
}

enum AppEvent {
    SetDropZoneColor(usize, Color),
    SetDropZoneFiles(usize, Vec<PathBuf>),
}

impl Model for AppData {
    fn event(&mut self, _cx: &mut EventContext, event: &mut Event) {
        event.map(|app_event, _| match app_event {
            AppEvent::SetDropZoneColor(zone, color) => {
                self.zones[*zone].color.set(*color);
            }

            AppEvent::SetDropZoneFiles(zone, files) => {
                self.zones[*zone].files.set(file_names(files, "\n"));
            }
        });

        // Every file drag reaches the window, either bubbling up from the view under it or sent
        // straight to the window when the backend has no position.
        event.map(|window_event: &WindowEvent, _| {
            if let WindowEvent::FileDrag(drag) = window_event {
                let phase = drag.phase;
                self.files_over.set(matches!(phase, FileDragPhase::Enter | FileDragPhase::Move));

                let count = match drag.files.len() {
                    1 => "1 file".to_string(),
                    count => format!("{count} files"),
                };
                let position = match drag.position {
                    Some((x, y)) => format!("at ({x:.0}, {y:.0})"),
                    None => "with no position".to_string(),
                };
                self.file_drag.set(format!("{phase:?}: {count} {position}"));

                if phase == FileDragPhase::Drop {
                    println!("Dropped {count} {position}: {:?}", drag.files);
                    self.last_drop.set(format!("Last drop: {}", file_names(&drag.files, ", ")));
                }
            }
        });
    }
}

fn file_names(files: &[PathBuf], separator: &str) -> String {
    files
        .iter()
        .map(|file| file.file_name().unwrap_or(file.as_os_str()).to_string_lossy())
        .collect::<Vec<_>>()
        .join(separator)
}

fn content(cx: &mut Context) {
    cx.add_stylesheet(STYLE).expect("Failed to add stylesheet");

    let zones = [Color::gray(), Color::gray()]
        .map(|color| DropZone { color: Signal::new(color), files: Signal::new(String::new()) });
    let files_over = Signal::new(false);
    let file_drag = Signal::new("Drag some files over the window".to_string());
    let last_drop = Signal::new(String::new());
    AppData { zones, files_over, file_drag, last_drop }.build(cx);

    VStack::new(cx, |cx| {
        HStack::new(cx, |cx| {
            for color in [Color::red(), Color::green(), Color::blue()] {
                Element::new(cx)
                    .size(Pixels(50.0))
                    .background_color(color)
                    .on_drag(|ex| {
                        ex.set_drop_data(ex.current());
                    })
                    .on_drag_view(move |cx| {
                        Element::new(cx)
                            .class("drag-preview")
                            .size(Pixels(50.0))
                            .background_color(color)
                    });
            }
        })
        .size(Auto)
        .horizontal_gap(Pixels(20.0));

        HStack::new(cx, |cx| {
            for (index, zone) in zones.into_iter().enumerate() {
                drop_zone(cx, index, zone);
            }
        })
        .size(Auto)
        .horizontal_gap(Pixels(20.0));

        Label::new(cx, file_drag);
        Label::new(cx, last_drop);
    })
    .class("content")
    .toggle_class("files-over", files_over)
    .size(Stretch(1.0))
    .alignment(Alignment::Center)
    .vertical_gap(Pixels(20.0));
}

fn drop_zone(cx: &mut Context, index: usize, zone: DropZone) {
    let name = ["A", "B"][index];

    // The labels aren't hoverable, so the zone stays the view under the drag while it's over them,
    // rather than getting a leave and an enter each time the drag crosses one.
    VStack::new(cx, |cx| {
        Label::new(cx, format!("Zone {name}")).hoverable(false);
        Label::new(cx, zone.files).hoverable(false);
    })
    .class("drop-zone")
    .size(Pixels(200.0))
    .padding(Pixels(10.0))
    .vertical_gap(Pixels(10.0))
    .background_color(zone.color)
    .on_drag_enter(move |ex| {
        println!("Drag entered zone {name}");
        ex.toggle_class("drag-over", true);
    })
    .on_drag_leave(move |ex| {
        println!("Drag left zone {name}");
        ex.toggle_class("drag-over", false);
    })
    .on_drop(move |ex, data| {
        ex.toggle_class("drag-over", false);
        match data {
            DropData::Id(id) => {
                let color = ex.with_current(id, |ex| ex.background_color());
                ex.emit(AppEvent::SetDropZoneColor(index, color));
            }

            DropData::Files(files) => {
                println!("Dropped on zone {name}");
                ex.emit(AppEvent::SetDropZoneFiles(index, files));
            }

            _ => {}
        }
    });
}

#[cfg(all(feature = "winit", not(feature = "baseview")))]
fn main() -> Result<(), ApplicationError> {
    Application::new(|cx| {
        Window::new(cx, content).title("Drag and Drop").inner_size((600, 400));
    })
    .run()
}

#[cfg(all(feature = "baseview", not(feature = "winit")))]
fn main() -> Result<(), ApplicationError> {
    Application::new(content).title("Drag and Drop").inner_size((600, 400)).run()
}

#[cfg(not(any(feature = "winit", feature = "baseview")))]
fn main() {
    let _ = content;
    eprintln!("Run this example with the winit or baseview feature");
}
