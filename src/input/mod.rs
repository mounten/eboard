//! Input: Linux evdev events → egui events.
//!
//! The decoders (`touch`, `pointer`, `keyboard`) are pure: they take raw `(type, code, value)`
//! triples and produce [`egui::Event`]s, so they are unit tested on any host. `devices` (Linux
//! only) finds, opens and reads `/dev/input/event*`.

mod codes;
mod cursor;
#[cfg(target_os = "linux")]
pub(crate) mod devices;
mod keyboard;
#[cfg(feature = "osk")]
mod osk;
mod pointer;
mod touch;

pub(crate) use keyboard::KeyboardDecoder;
#[cfg(feature = "osk")]
pub use osk::osk_hint;
pub(crate) use pointer::PointerDecoder;
#[cfg_attr(not(target_os = "linux"), expect(unused_imports))]
pub(crate) use touch::{AxisRange, TouchDecoder};

use egui::{Pos2, Vec2, pos2};

use crate::Rotation;

/// Preferred on-screen keyboard layout for a text editor, see [`osk_hint`].
///
/// More layouts may be added in minor releases, so `match`es need a wildcard arm.
#[cfg(feature = "osk")]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum OskHint {
    /// Letters, with a second page of digits and symbols.
    #[default]
    Text,
    /// Keypad for decimal numbers: digits, `-`, `.` and `e` (exponent).
    Numeric,
    /// Keypad with digits only, e.g. for PINs, counts and IDs.
    Digits,
    /// Phone keypad: digits, `*`, `#` and `+`, with 1 at the top.
    Dial,
}

/// State shared by all input devices, and the queue of events for the next egui pass.
pub(crate) struct Shared {
    /// Panel size in pixels, native orientation (touch coordinates are relative to it).
    pub panel_size: [f32; 2],
    pub rotation: Rotation,
    /// egui's current points-to-pixels factor (native scale × zoom).
    pub pixels_per_point: f32,
    pub modifiers: egui::Modifiers,
    /// Mouse cursor in points. `None` until a mouse is used.
    pub cursor: Option<Pos2>,
    /// The last pointer input came from a mouse (draw a cursor), not from touch.
    pub cursor_visible: bool,
    /// Text from egui's copy/cut commands, for Ctrl+V (there is no system clipboard).
    pub clipboard: String,
    pub events: Vec<egui::Event>,
}

impl Shared {
    pub(crate) fn new(panel_size: [u32; 2], rotation: Rotation) -> Self {
        Self {
            panel_size: panel_size.map(|v| v as f32),
            rotation,
            pixels_per_point: 1.0,
            modifiers: egui::Modifiers::default(),
            cursor: None,
            cursor_visible: false,
            clipboard: String::new(),
            events: Vec::new(),
        }
    }

    /// The screen as egui sees it, in points.
    pub(crate) fn screen_size_points(&self) -> Vec2 {
        let [w, h] = self.rotation.logical_size(self.panel_size);
        Vec2::new(w, h) / self.pixels_per_point
    }

    /// A position on the panel (pixels, native orientation) in egui points.
    pub(crate) fn panel_to_points(&self, panel_px: [f32; 2]) -> Pos2 {
        let [x, y] = self.rotation.panel_to_logical(panel_px, self.panel_size);
        pos2(x, y) / self.pixels_per_point
    }
}

/// Turns the events of one device into egui events. A device can have several (e.g. a keyboard
/// with a built-in pointing stick).
pub(crate) enum Decoder {
    Touch(TouchDecoder),
    Pointer(PointerDecoder),
    Keyboard(KeyboardDecoder),
}

impl Decoder {
    pub(crate) fn event(&mut self, ty: u16, code: u16, value: i32, shared: &mut Shared) {
        match self {
            Self::Touch(d) => d.event(ty, code, value, shared),
            Self::Pointer(d) => d.event(ty, code, value, shared),
            Self::Keyboard(d) => d.event(ty, code, value, shared),
        }
    }

    pub(crate) fn kind(&self) -> &'static str {
        match self {
            Self::Touch(_) => "touchscreen",
            Self::Pointer(_) => "mouse",
            Self::Keyboard(_) => "keyboard",
        }
    }
}

/// All input devices plus the shared state, as used by the run loop.
#[cfg(target_os = "linux")]
pub(crate) struct Input {
    devices: devices::InputDevices,
    shared: Shared,
    show_cursor: bool,
    /// What egui wants the mouse cursor to look like, from the last pass.
    cursor_icon: egui::CursorIcon,
    #[cfg(feature = "osk")]
    osk: osk::Osk,
}

#[cfg(target_os = "linux")]
impl Input {
    /// `None` if input is disabled in the options.
    pub(crate) fn new(options: &crate::Options, panel_size: [u32; 2]) -> Option<Self> {
        if !options.input.enabled {
            log::info!("Input disabled");
            return None;
        }
        Some(Self {
            devices: devices::InputDevices::open(&options.input),
            shared: Shared::new(panel_size, options.output.rotation),
            show_cursor: options.input.show_cursor,
            cursor_icon: egui::CursorIcon::Default,
            #[cfg(feature = "osk")]
            osk: osk::Osk::new(options.input.osk),
        })
    }

    pub(crate) fn fds(&self) -> impl Iterator<Item = std::os::fd::BorrowedFd<'_>> {
        self.devices.fds()
    }

    /// Reads pending device events. Returns true if egui has new events to process or devices
    /// came or went (the on-screen keyboard may have to show or hide).
    pub(crate) fn dispatch(&mut self, pixels_per_point: f32) -> bool {
        self.shared.pixels_per_point = pixels_per_point;
        let before = self.shared.events.len();
        let devices_changed = self.devices.dispatch(&mut self.shared);
        devices_changed || self.shared.events.len() > before
    }

    pub(crate) fn take_events(&mut self) -> Vec<egui::Event> {
        std::mem::take(&mut self.shared.events)
    }

    /// Lets the on-screen keyboard take its input out of `raw_input.events` (turning taps into
    /// typing) and reserve its space with the bottom safe-area inset.
    pub(crate) fn prepare_raw_input(&mut self, _raw_input: &mut egui::RawInput) {
        #[cfg(feature = "osk")]
        {
            let raw_input = _raw_input;
            let screen = raw_input.screen_rect.unwrap_or(egui::Rect::ZERO).size();
            let time = raw_input.time.unwrap_or(0.0);
            raw_input.events = self
                .osk
                .filter(std::mem::take(&mut raw_input.events), screen, time);
            // Always `Some`: egui keeps the last insets it was given.
            raw_input.safe_area_insets = Some(egui::SafeAreaInsets(egui::epaint::MarginF32 {
                bottom: self.osk.inset(screen),
                ..Default::default()
            }));
        }
    }

    /// Picks up text egui copied, for later pastes, and the cursor icon, and shows or hides the
    /// on-screen keyboard and picks its page (`osk_hint`). Returns true if another pass is needed (the keyboard
    /// appeared, went away or changed page).
    pub(crate) fn handle_output(
        &mut self,
        _ctx: &egui::Context,
        output: &egui::PlatformOutput,
    ) -> bool {
        for command in &output.commands {
            match command {
                egui::OutputCommand::CopyText(text) => self.shared.clipboard.clone_from(text),
                // X11/Wayland's PRIMARY selection (middle-click paste); there is none here.
                egui::OutputCommand::TextSelectionSettled(_) => {}
                egui::OutputCommand::CopyImage(_) => {
                    log::debug!("Ignoring CopyImage: the clipboard only holds text");
                }
                egui::OutputCommand::OpenUrl(open) => {
                    log::info!("Ignoring OpenUrl {}: there is no browser", open.url);
                }
            }
        }
        // `cursor_image` (custom RGBA cursors) is not supported; egui falls back to the icon.
        self.cursor_icon = output.cursor_icon;
        #[cfg(feature = "osk")]
        {
            let was_visible = self.osk.is_visible();
            let changed = self.osk.update(
                output.ime.is_some(),
                self.devices.has_keyboard(),
                osk::take_hint(_ctx),
            );
            if was_visible != self.osk.is_visible() {
                log::debug!(
                    "On-screen keyboard {}",
                    if self.osk.is_visible() {
                        "shown"
                    } else {
                        "hidden"
                    }
                );
            }
            changed
        }
        #[cfg(not(feature = "osk"))]
        false
    }

    /// Draws the on-screen keyboard while it is shown.
    pub(crate) fn paint_osk(&self, _ctx: &egui::Context) {
        #[cfg(feature = "osk")]
        self.osk.paint(_ctx);
    }

    /// The mouse cursor in egui's current icon, on top of everything, while a mouse is in use.
    /// Appended to the pass's shapes, so it shows the icon of this pass.
    pub(crate) fn cursor_shapes(&self, viewport: egui::Rect) -> Vec<egui::epaint::ClippedShape> {
        if !self.show_cursor || !self.shared.cursor_visible {
            return Vec::new();
        }
        let Some(pos) = self.shared.cursor else {
            return Vec::new();
        };
        cursor::shapes(self.cursor_icon, pos)
            .into_iter()
            .map(|shape| egui::epaint::ClippedShape::new(viewport, shape))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panel_to_points_follows_rotation_and_scale() {
        let mut shared = Shared::new([720, 1280], Rotation::Deg90);
        shared.pixels_per_point = 2.0;
        assert_eq!(shared.screen_size_points(), Vec2::new(640.0, 360.0));
        // The panel's top-right corner is the logical top-left.
        assert_eq!(shared.panel_to_points([720.0, 0.0]), pos2(0.0, 0.0));
        assert_eq!(shared.panel_to_points([0.0, 1280.0]), pos2(640.0, 360.0));
    }
}
