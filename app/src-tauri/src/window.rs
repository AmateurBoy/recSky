//! The frameless window: its page draws the header, which moves the window, the corner grip and the
//! buttons. Adapted from Lotsman (`src-tauri/src/main.rs`, MIT).

use crate::err;
use tauri::{AppHandle, LogicalSize, WebviewWindow};

/// The same as `minWidth` and `minHeight` in `tauri.conf.json`.
const MIN_WIDTH: f64 = 420.0;
const MIN_HEIGHT: f64 = 560.0;

/// Moves the window with the pointer from the press point (x, y on the screen). WebKitGTK ignores
/// `-webkit-app-region: drag`, so the page finds the press and calls this once the pointer has moved.
/// The move starts from the press point, as GTK's own title bars do. With the button already up
/// nothing happens: a move begun then would hold the pointer until the next click.
#[tauri::command]
pub fn window_start_drag(
    app: AppHandle,
    window: WebviewWindow,
    x: f64,
    y: f64,
) -> Result<(), String> {
    app.run_on_main_thread(move || {
        use gtk::prelude::*;
        let Ok(gtk_window) = window.gtk_window() else {
            return;
        };
        let Some(gdk_window) = gtk_window.window() else {
            return;
        };
        let held = gdk_window
            .display()
            .default_seat()
            .and_then(|seat| seat.pointer())
            .is_some_and(|pointer| {
                gdk_window
                    .device_position(&pointer)
                    .3
                    .contains(gtk::gdk::ModifierType::BUTTON1_MASK)
            });
        if held {
            gtk_window.begin_move_drag(1, x.round() as i32, y.round() as i32, 0);
        }
    })
    .map_err(err)
}

/// Width and height in logical pixels.
#[tauri::command]
pub fn window_get_size(window: WebviewWindow) -> Result<(f64, f64), String> {
    let scale = window.scale_factor().map_err(err)?;
    let size = window.inner_size().map_err(err)?.to_logical::<f64>(scale);
    Ok((size.width, size.height))
}

/// The corner grip: a frameless window has no edges to drag on Linux.
#[tauri::command]
pub fn window_set_size(window: WebviewWindow, width: f64, height: f64) -> Result<(), String> {
    if window.is_maximized().map_err(err)? {
        return Ok(());
    }
    window
        .set_size(LogicalSize::new(
            width.max(MIN_WIDTH),
            height.max(MIN_HEIGHT),
        ))
        .map_err(err)
}

#[tauri::command]
pub fn window_toggle_max(window: WebviewWindow) -> Result<(), String> {
    if window.is_maximized().map_err(err)? {
        window.unmaximize()
    } else {
        window.maximize()
    }
    .map_err(err)
}

#[tauri::command]
pub fn window_minimize(window: WebviewWindow) -> Result<(), String> {
    window.minimize().map_err(err)
}

/// Like the window manager's close button: while recording the page asks first.
#[tauri::command]
pub fn window_close(window: WebviewWindow) -> Result<(), String> {
    window.close().map_err(err)
}
