//! The two places the backend touches the desktop: emitting events to the
//! window, and opening native file dialogs.
//!
//! The Go version called `runtime.EventsEmit` from everywhere and needed a
//! hand-written Objective-C open panel on macOS plus a Wails path for every
//! other platform (`studio/dialog_darwin.go`, `studio/dialog_other.go`). Both
//! concerns are now two small implementations of a core trait.

use iec61850_studio_core::{EventSink, FileDialogs};
use tauri::{AppHandle, Emitter};
use tauri_plugin_dialog::DialogExt;

/// Emits backend events to the window (Go `App.emit`).
pub struct WindowEvents {
    app: AppHandle,
}

impl WindowEvents {
    /// Wraps an application handle.
    pub fn new(app: AppHandle) -> Self {
        Self { app }
    }
}

impl EventSink for WindowEvents {
    fn emit(&self, name: &str, payload: serde_json::Value) {
        // A closing window is the only expected failure, and dropping the
        // event is then correct.
        let _ = self.app.emit(name, payload);
    }
}

/// Opens and saves files through the host's own dialogs.
pub struct NativeDialogs {
    app: AppHandle,
}

impl NativeDialogs {
    /// Wraps an application handle.
    pub fn new(app: AppHandle) -> Self {
        Self { app }
    }
}

impl FileDialogs for NativeDialogs {
    fn open_file(&self, title: &str, extensions: &[&str]) -> Option<String> {
        let mut builder = self.app.dialog().file().set_title(title);
        if !extensions.is_empty() {
            builder = builder.add_filter(title, extensions);
        }
        builder
            .add_filter("Semua file", &["*"])
            .blocking_pick_file()
            .and_then(|p| p.into_path().ok())
            .map(|p| p.to_string_lossy().into_owned())
    }

    fn save_file(&self, title: &str, default_name: &str) -> Option<String> {
        self.app
            .dialog()
            .file()
            .set_title(title)
            .set_file_name(default_name)
            .blocking_save_file()
            .and_then(|p| p.into_path().ok())
            .map(|p| p.to_string_lossy().into_owned())
    }
}
