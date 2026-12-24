use crate::GameEngine;
use crate::platform::Clipboard;
use web_time::Instant;
use winit::{event::WindowEvent, window::Window};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RoutedEvent {
    Ignored,
    Handled {
        redraw: bool,
        resized: bool,
        moved: bool,
        /// The event was input, so the window stays awake a while.
        input: bool,
    },
    RedrawRequested,
    /// The window asked to close and its scene agreed.
    CloseRequested,
    Destroyed,
}

/// The state of a window that its events change, apart from the engine.
pub(crate) struct WindowFlags<'a> {
    pub last_tick: &'a mut Option<Instant>,
    pub focused: &'a mut bool,
    pub occluded: &'a mut bool,
    pub minimized: &'a mut bool,
}

const REDRAW: RoutedEvent = RoutedEvent::Handled {
    redraw: true,
    resized: false,
    moved: false,
    input: false,
};

/// Translates a `winit` [`WindowEvent`] into isolated per-window [`GameEngine`] input/state.
pub(crate) fn route_window_event(
    window: &Window,
    engine: &mut GameEngine,
    clipboard: &mut Clipboard,
    flags: WindowFlags<'_>,
    event: &WindowEvent,
) -> RoutedEvent {
    #[cfg(any(target_os = "macos", windows))]
    crate::platform::point_at_files(window, engine, event, crate::platform::event_clock());
    match event {
        WindowEvent::CloseRequested => {
            if engine.close_requested() {
                RoutedEvent::CloseRequested
            } else {
                // The scene refused. Draw, so it can show why.
                RoutedEvent::Handled {
                    redraw: true,
                    resized: false,
                    moved: false,
                    input: true,
                }
            }
        }
        WindowEvent::Destroyed => RoutedEvent::Destroyed,
        WindowEvent::RedrawRequested => RoutedEvent::RedrawRequested,
        WindowEvent::Resized(size) => {
            *flags.minimized = size.width == 0 || size.height == 0;
            *flags.last_tick = None;
            RoutedEvent::Handled {
                redraw: !*flags.minimized,
                resized: true,
                moved: false,
                input: false,
            }
        }
        WindowEvent::Moved(_) => RoutedEvent::Handled {
            redraw: false,
            resized: false,
            moved: true,
            input: false,
        },
        WindowEvent::ScaleFactorChanged { .. } => {
            *flags.last_tick = None;
            RoutedEvent::Handled {
                redraw: true,
                resized: true,
                moved: false,
                input: false,
            }
        }
        WindowEvent::Occluded(value) => {
            *flags.occluded = *value;
            *flags.last_tick = None;
            RoutedEvent::Handled {
                redraw: !*value,
                resized: false,
                moved: false,
                input: false,
            }
        }
        WindowEvent::HoveredFile(path) => {
            engine.file_hovered(Some(path.clone()));
            REDRAW
        }
        WindowEvent::HoveredFileCancelled => {
            engine.file_hovered(None);
            REDRAW
        }
        WindowEvent::DroppedFile(path) => {
            engine.file_dropped(path.clone());
            REDRAW
        }
        other => {
            if let WindowEvent::Focused(value) = other {
                *flags.focused = *value;
            }
            let time = crate::platform::event_clock();
            let scale = window.scale_factor() as f32;
            let routed = engine.route_window_input(other, scale, time);
            if !routed.handled {
                return RoutedEvent::Ignored;
            }
            if routed.paste
                && let Some(text) = clipboard.text()
            {
                engine
                    .input
                    .push_at(time, crate::input::InputEvent::Paste(text));
            }
            RoutedEvent::Handled {
                redraw: true,
                resized: false,
                moved: false,
                input: true,
            }
        }
    }
}
