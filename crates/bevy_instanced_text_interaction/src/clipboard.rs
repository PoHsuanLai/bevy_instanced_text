//! Pluggable clipboard backend.
//!
//! Copy / cut / paste handlers go through the [`ClipboardProvider`]
//! resource so embedders running headlessly, in CI, on the web, or under
//! a custom protocol (Wayland-only paste, sandboxed multi-window IPC) can
//! plug in their own implementation.
//!
//! With the default `arboard` feature, [`SystemClipboard`] wraps
//! `arboard` and is used as the default `ClipboardResource`. Disable the
//! feature to drop the `arboard` dependency entirely; the resource then
//! defaults to a no-op [`NullClipboard`] until you insert your own:
//!
//! ```rust,no_run
//! use bevy::prelude::*;
//! use bevy_instanced_text_interaction::{ClipboardProvider, ClipboardResource};
//!
//! #[derive(Default)]
//! struct InMemoryClipboard(std::sync::Mutex<String>);
//! impl ClipboardProvider for InMemoryClipboard {
//!     fn get_text(&self) -> Option<String> {
//!         Some(self.0.lock().ok()?.clone())
//!     }
//!     fn set_text(&self, text: &str) {
//!         if let Ok(mut g) = self.0.lock() {
//!             *g = text.to_owned();
//!         }
//!     }
//! }
//!
//! App::new()
//!     .insert_resource(ClipboardResource::new(InMemoryClipboard::default()))
//!     .run();
//! ```

use bevy::prelude::*;

/// Backing implementation for clipboard get / set. Methods take `&self`
/// (interior mutability) so the resource can stay `Res` rather than
/// `ResMut` and not serialize handlers behind a single mutable borrow.
pub trait ClipboardProvider: Send + Sync + 'static {
    /// Read the current clipboard text, or `None` if unavailable
    /// (no clipboard backend, paste blocked, headless, etc.).
    fn get_text(&self) -> Option<String>;

    /// Write text to the clipboard. Failures are swallowed — clipboard
    /// writes are best-effort; a missing backend should never propagate
    /// to the caller.
    fn set_text(&self, text: &str);

    /// Write HTML to the clipboard alongside `alt_text` (the plain-text
    /// fallback consumers without rich-text awareness read). Default
    /// implementation falls back to `set_text(alt_text)`, so providers
    /// that don't support HTML don't have to implement it.
    fn set_html(&self, _html: &str, alt_text: &str) {
        self.set_text(alt_text);
    }
}

/// Resource holding the active clipboard backend. Inserted by
/// `InstancedTextInteractionPlugin` with [`SystemClipboard`] as the default
/// (or [`NullClipboard`] when the `arboard` feature is off).
/// Override by inserting a custom one before plugin setup.
#[derive(Resource)]
pub struct ClipboardResource(Box<dyn ClipboardProvider>);

impl ClipboardResource {
    pub fn new<P: ClipboardProvider>(provider: P) -> Self {
        Self(Box::new(provider))
    }

    pub fn get_text(&self) -> Option<String> {
        self.0.get_text()
    }

    pub fn set_text(&self, text: &str) {
        self.0.set_text(text);
    }

    pub fn set_html(&self, html: &str, alt_text: &str) {
        self.0.set_html(html, alt_text);
    }
}

impl Default for ClipboardResource {
    fn default() -> Self {
        #[cfg(feature = "arboard")]
        {
            Self::new(SystemClipboard::default())
        }
        #[cfg(all(feature = "clipboard-wasm", not(feature = "arboard")))]
        {
            Self::new(WasmClipboard)
        }
        #[cfg(not(any(feature = "arboard", feature = "clipboard-wasm")))]
        {
            Self::new(NullClipboard)
        }
    }
}

/// No-op clipboard. Returns `None` from `get_text` and discards
/// `set_text`. Used as the default when the `arboard` feature is
/// disabled, or as an explicit choice for tests / sandboxed hosts.
pub struct NullClipboard;

impl ClipboardProvider for NullClipboard {
    fn get_text(&self) -> Option<String> {
        None
    }
    fn set_text(&self, _text: &str) {}
}

/// WASM clipboard backed by `navigator.clipboard`.
///
/// `set_text` fires off an async `writeText` call and returns immediately.
/// `get_text` always returns `None` — the browser clipboard API is
/// async-only and cannot be read synchronously. To support paste on WASM,
/// listen for the browser `paste` event and feed the text directly into
/// the editor state.
#[cfg(feature = "clipboard-wasm")]
pub struct WasmClipboard;

#[cfg(feature = "clipboard-wasm")]
impl ClipboardProvider for WasmClipboard {
    fn get_text(&self) -> Option<String> {
        None
    }

    fn set_text(&self, text: &str) {
        let Some(window) = web_sys::window() else {
            return;
        };
        let navigator = window.navigator();
        let clipboard = navigator.clipboard();
        let promise = clipboard.write_text(text);
        drop(wasm_bindgen_futures::JsFuture::from(promise));
    }
}

/// `arboard`-backed clipboard holding a lazily initialized, persistent
/// `arboard::Clipboard` instance so X11 clipboard ownership survives across calls.
#[cfg(feature = "arboard")]
pub struct SystemClipboard {
    inner: std::sync::Mutex<Option<arboard::Clipboard>>,
}

#[cfg(feature = "arboard")]
impl SystemClipboard {
    pub fn new() -> Self {
        Self {
            inner: std::sync::Mutex::new(None),
        }
    }

    fn with_clipboard<R>(&self, f: impl FnOnce(&mut arboard::Clipboard) -> R) -> Option<R> {
        let mut guard = self.inner.lock().ok()?;
        if guard.is_none() {
            *guard = arboard::Clipboard::new().ok();
        }
        guard.as_mut().map(f)
    }
}

#[cfg(feature = "arboard")]
impl Default for SystemClipboard {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(feature = "arboard")]
impl ClipboardProvider for SystemClipboard {
    fn get_text(&self) -> Option<String> {
        self.with_clipboard(|c| c.get_text().ok()).flatten()
    }

    fn set_text(&self, text: &str) {
        self.with_clipboard(|c| {
            let _ = c.set_text(text.to_owned());
        });
    }

    fn set_html(&self, html: &str, alt_text: &str) {
        self.with_clipboard(|c| {
            let _ = c.set_html(html.to_owned(), Some(alt_text.to_owned()));
        });
    }
}
