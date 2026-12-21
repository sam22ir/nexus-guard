// Background mode: a tray icon with the Nexus server status, close-to-tray,
// and the "start hidden at login" launch flag.
//
// The "keep running" choice is a per-session flag. The Settings view owns the
// saved value (localStorage) and pushes it here on startup and on change.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::thread;
use std::time::Duration;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, Wry};

/// Passed by the autostart entry so the app starts hidden in the tray.
pub const HIDDEN_ARG: &str = "--hidden";
const MAIN_WINDOW: &str = "main";
const STATUS_POLL: Duration = Duration::from_secs(10);

pub struct BackgroundState {
    keep_running: AtomicBool,
    status_item: Mutex<Option<MenuItem<Wry>>>,
    last_running: Mutex<Option<bool>>,
}

impl Default for BackgroundState {
    fn default() -> Self {
        Self {
            keep_running: AtomicBool::new(default_keep_running()),
            status_item: Mutex::new(None),
            last_running: Mutex::new(None),
        }
    }
}

/// On by default: closing the window hides it and the server keeps running.
pub fn default_keep_running() -> bool {
    true
}

/// True when the process was launched by the autostart entry.
pub fn is_hidden_launch(args: impl IntoIterator<Item = String>) -> bool {
    args.into_iter().any(|arg| arg == HIDDEN_ARG)
}

pub fn keeps_running(app: &AppHandle) -> bool {
    app.try_state::<BackgroundState>().map(|state| state.keep_running.load(Ordering::SeqCst)).unwrap_or(default_keep_running())
}

pub fn set_keep_running(app: &AppHandle, keep: bool) {
    if let Some(state) = app.try_state::<BackgroundState>() {
        state.keep_running.store(keep, Ordering::SeqCst);
    }
}

/// Build the tray icon and its menu, hide the window on a hidden launch, and
/// start a light poll that keeps the status line in step with the server.
pub fn setup(app: &tauri::App) -> tauri::Result<()> {
    let handle = app.handle();
    let open = MenuItem::with_id(handle, "open", "Open Nexus Guard", true, None::<&str>)?;
    let status = MenuItem::with_id(handle, "status", "Server stopped", false, None::<&str>)?;
    let separator = PredefinedMenuItem::separator(handle)?;
    let quit = MenuItem::with_id(handle, "quit", "Quit", true, None::<&str>)?;
    let menu = Menu::with_items(handle, &[&open, &status, &separator, &quit])?;

    let mut tray = TrayIconBuilder::with_id("nexus-tray")
        .tooltip("Nexus Guard")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id.as_ref() {
            "open" => show_main_window(app),
            "quit" => quit_app(app),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = event {
                show_main_window(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.build(app)?;

    app.manage(BackgroundState {
        keep_running: AtomicBool::new(default_keep_running()),
        status_item: Mutex::new(Some(status)),
        last_running: Mutex::new(None),
    });

    if is_hidden_launch(std::env::args()) {
        if let Some(window) = app.get_webview_window(MAIN_WINDOW) {
            let _ = window.hide();
        }
    }

    let poll_handle = handle.clone();
    thread::spawn(move || loop {
        refresh_status(&poll_handle);
        thread::sleep(STATUS_POLL);
    });
    Ok(())
}

pub fn show_main_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window(MAIN_WINDOW) {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

/// Stop the server through the existing shutdown path, then exit.
pub fn quit_app(app: &AppHandle) {
    crate::stop_nexus_server(app);
    app.exit(0);
}

/// Update the disabled status line when the server state has changed.
pub fn refresh_status(app: &AppHandle) {
    let Some(state) = app.try_state::<BackgroundState>() else { return };
    let running = crate::probe_http_agent(&crate::default_nexus_http_url());
    let Ok(mut last) = state.last_running.lock() else { return };
    if *last == Some(running) {
        return;
    }
    *last = Some(running);
    if let Ok(slot) = state.status_item.lock() {
        if let Some(item) = slot.as_ref() {
            let _ = item.set_text(status_line(running));
        }
    }
}

pub fn status_line(running: bool) -> &'static str {
    if running { "Server running" } else { "Server stopped" }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keep_running_is_on_by_default() {
        assert!(default_keep_running());
    }

    #[test]
    fn hidden_launch_is_detected_only_with_the_flag() {
        assert!(is_hidden_launch(["nexus-guard".to_string(), HIDDEN_ARG.to_string()]));
        assert!(!is_hidden_launch(["nexus-guard".to_string()]));
        assert!(!is_hidden_launch(["nexus-guard".to_string(), "--hidden-extra".to_string()]));
    }

    #[test]
    fn status_line_matches_server_state() {
        assert_eq!(status_line(true), "Server running");
        assert_eq!(status_line(false), "Server stopped");
    }
}
