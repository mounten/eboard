//! On-screen keyboard for touch-only devices (feature `osk`).
//!
//! It is not built from egui widgets: tapping a widget would take the focus away from the
//! `TextEdit` being typed into. Instead [`Osk::filter`] sits between the input devices and egui.
//! Presses on the keyboard never reach egui; releasing on the key that was pressed sends
//! `Event::Text` or `Event::Key` instead, as a hardware keyboard would. Backspace acts on press
//! and repeats while held; [`Osk::paint`] schedules the repaint that sends the next repeat.
//! Everything runs in egui points, so rotation and scale need no special handling.
//!
//! The keyboard is shown while egui wants text input (`PlatformOutput::ime`), and in
//! [`OskMode::Auto`] only while no hardware keyboard is attached. While it is shown, the bottom
//! safe-area inset makes room for it, so panels lay out above it.

use std::collections::BTreeSet;

use egui::{
    Event, Key, Modifiers, PointerButton, Pos2, Rect, TouchId, TouchPhase, Vec2, pos2, vec2,
};

use super::OskHint;
use crate::OskMode;

/// Largest key cell in points; on big screens the keyboard doesn't stretch further.
const MAX_KEY_WIDTH: f32 = 96.0;
const MAX_KEY_HEIGHT: f32 = 60.0;
/// Space around the key grid, in points.
const PADDING: f32 = 4.0;
/// Width of a row in key units.
const ROW_UNITS: f32 = 10.0;
/// A second tap on shift within this time (seconds) locks capitals.
const DOUBLE_TAP: f64 = 0.4;
/// Holding backspace this long (seconds) starts repeating it...
const REPEAT_DELAY: f64 = 0.5;
/// ...once per this interval.
const REPEAT_INTERVAL: f64 = 0.05;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    /// Types the character (letters follow shift).
    Char(char),
    Space,
    Backspace,
    Enter,
    Shift,
    /// Switches between letters and symbols.
    Page,
    /// Hides the keyboard by dropping the text focus (Escape).
    Hide,
    /// An empty cell, so keys line up in columns. Not drawn, not a key.
    Gap,
}

#[derive(Clone, Copy, Debug)]
struct KeyDef {
    action: Action,
    /// Width in key units.
    width: f32,
}

const fn key(action: Action, width: f32) -> KeyDef {
    KeyDef { action, width }
}

const fn chars<const N: usize>(text: [char; N]) -> [KeyDef; N] {
    let mut keys = [key(Action::Space, 1.0); N];
    let mut i = 0;
    while i < N {
        keys[i] = key(Action::Char(text[i]), 1.0);
        i += 1;
    }
    keys
}

const LETTERS_1: [KeyDef; 10] = chars(['q', 'w', 'e', 'r', 't', 'y', 'u', 'i', 'o', 'p']);
const LETTERS_2: [KeyDef; 9] = chars(['a', 's', 'd', 'f', 'g', 'h', 'j', 'k', 'l']);
const LETTERS_3: [KeyDef; 9] = {
    let middle = chars(['z', 'x', 'c', 'v', 'b', 'n', 'm']);
    let mut row = [key(Action::Shift, 1.5); 9];
    let mut i = 0;
    while i < 7 {
        row[i + 1] = middle[i];
        i += 1;
    }
    row[8] = key(Action::Backspace, 1.5);
    row
};
const SYMBOLS_1: [KeyDef; 10] = chars(['1', '2', '3', '4', '5', '6', '7', '8', '9', '0']);
const SYMBOLS_2: [KeyDef; 10] = chars(['@', '#', '$', '%', '&', '*', '-', '+', '(', ')']);
const SYMBOLS_3: [KeyDef; 9] = {
    let middle = chars(['=', '!', '"', '\'', ':', ';', '/', '?']);
    let mut row = [key(Action::Backspace, 2.0); 9];
    let mut i = 0;
    while i < 8 {
        row[i] = middle[i];
        i += 1;
    }
    row
};
const BOTTOM: [KeyDef; 6] = [
    key(Action::Page, 1.5),
    key(Action::Char(','), 1.0),
    key(Action::Space, 4.0),
    key(Action::Char('.'), 1.0),
    key(Action::Hide, 1.0),
    key(Action::Enter, 1.5),
];

const fn number_row(text: [char; 3], last: Action) -> [KeyDef; 4] {
    let [a, b, c] = chars(text);
    [a, b, c, key(last, 1.0)]
}

const NUMBER_1: [KeyDef; 4] = number_row(['7', '8', '9'], Action::Backspace);
const NUMBER_2: [KeyDef; 4] = number_row(['4', '5', '6'], Action::Char('-'));
const NUMBER_3: [KeyDef; 4] = number_row(['1', '2', '3'], Action::Hide);
const NUMBER_4: [KeyDef; 4] = number_row(['.', '0', 'e'], Action::Enter);

// Digits only, in the same places as on the numeric keypad.
const DIGITS_2: [KeyDef; 4] = number_row(['4', '5', '6'], Action::Gap);
const DIGITS_4: [KeyDef; 4] = [
    key(Action::Gap, 1.0),
    key(Action::Char('0'), 1.0),
    key(Action::Gap, 1.0),
    key(Action::Enter, 1.0),
];

// Phone keypad: 1 at the top.
const DIAL_1: [KeyDef; 4] = number_row(['1', '2', '3'], Action::Backspace);
const DIAL_2: [KeyDef; 4] = number_row(['4', '5', '6'], Action::Char('+'));
const DIAL_3: [KeyDef; 4] = number_row(['7', '8', '9'], Action::Hide);
const DIAL_4: [KeyDef; 4] = number_row(['*', '0', '#'], Action::Enter);

fn hint_id() -> egui::Id {
    egui::Id::unique("eboard_osk_hint")
}

/// Request a keyboard layout while this text editor has focus. Defaults to [`OskHint::Text`].
/// Call each pass with the editor's response. This does not restrict text input.
///
/// ```
/// # fn ui(ui: &mut egui::Ui, value: &mut String) {
/// use eboard::OskHint;
/// eboard::osk_hint(OskHint::Numeric, &ui.text_edit_singleline(value));
/// # }
/// ```
pub fn osk_hint(hint: OskHint, response: &egui::Response) {
    if response.has_focus() {
        response
            .ctx
            .data_mut(|data| data.insert_temp(hint_id(), Some((response.id, hint))));
    }
}

/// Takes the hint [`osk_hint`] left in the last pass, if it is for the editor that has focus now
/// (after the pass, so focus moved by Tab counts).
pub(crate) fn take_hint(ctx: &egui::Context) -> OskHint {
    ctx.memory_mut(|memory| {
        memory
            .data
            .remove_temp::<Option<(egui::Id, OskHint)>>(hint_id())
            .flatten()
            .filter(|(id, _)| Some(*id) == memory.focused())
            .map(|(_, hint)| hint)
            .unwrap_or_default()
    })
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Page {
    #[default]
    Letters,
    Symbols,
    Number,
    Digits,
    Dial,
}

impl Page {
    fn rows(self) -> [&'static [KeyDef]; 4] {
        match self {
            Self::Letters => [&LETTERS_1, &LETTERS_2, &LETTERS_3, &BOTTOM],
            Self::Symbols => [&SYMBOLS_1, &SYMBOLS_2, &SYMBOLS_3, &BOTTOM],
            Self::Number => [&NUMBER_1, &NUMBER_2, &NUMBER_3, &NUMBER_4],
            Self::Digits => [&NUMBER_1, &DIGITS_2, &NUMBER_3, &DIGITS_4],
            Self::Dial => [&DIAL_1, &DIAL_2, &DIAL_3, &DIAL_4],
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Shift {
    #[default]
    Off,
    /// The next letter is a capital.
    Once,
    /// Caps lock (double tap).
    Locked,
}

/// Who gets the current pointer gesture.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Owner {
    #[default]
    None,
    /// It started outside the keyboard.
    Egui,
    /// It started on the keyboard.
    Keyboard,
}

/// Where the keyboard is, for a screen size in points.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Layout {
    /// The whole keyboard area, across the bottom of the screen.
    rect: Rect,
    /// Top left of the key grid (centered when the keys hit their maximum size).
    origin: Pos2,
    unit: f32,
    row_height: f32,
}

impl Layout {
    fn new(screen: Vec2) -> Self {
        let fraction = if screen.y > screen.x { 0.33 } else { 0.40 };
        let row_height = ((screen.y * fraction - 2.0 * PADDING) / 4.0).clamp(1.0, MAX_KEY_HEIGHT);
        let unit = ((screen.x - 2.0 * PADDING) / ROW_UNITS).clamp(1.0, MAX_KEY_WIDTH);
        let height = 4.0 * row_height + 2.0 * PADDING;
        let rect = Rect::from_min_max(pos2(0.0, screen.y - height), pos2(screen.x, screen.y));
        let origin = pos2((screen.x - ROW_UNITS * unit) / 2.0, rect.top() + PADDING);
        Self {
            rect,
            origin,
            unit,
            row_height,
        }
    }

    /// The cells of all keys of `page`, row by row. Cells touch each other, so every tap on
    /// the key grid hits a key.
    fn keys(&self, page: Page) -> Vec<(Action, Rect)> {
        let mut keys = Vec::new();
        for (row, defs) in page.rows().iter().enumerate() {
            let units: f32 = defs.iter().map(|d| d.width).sum();
            let mut x = self.origin.x + (ROW_UNITS - units) / 2.0 * self.unit;
            let y = self.origin.y + row as f32 * self.row_height;
            for def in *defs {
                let width = def.width * self.unit;
                if def.action == Action::Gap {
                    x += width;
                    continue;
                }
                keys.push((
                    def.action,
                    Rect::from_min_size(pos2(x, y), vec2(width, self.row_height)),
                ));
                x += width;
            }
        }
        keys
    }
}

/// The on-screen keyboard: visibility, layout, and the input filter.
#[derive(Debug, Default)]
pub(crate) struct Osk {
    mode: OskMode,
    visible: bool,
    page: Page,
    shift: Shift,
    /// Time of the last shift tap, for double taps.
    last_shift_tap: Option<f64>,
    owner: Owner,
    /// Index into [`Layout::keys`] of the key held down.
    pressed: Option<usize>,
    /// The pointer is still on the pressed key (releasing types it).
    on_pressed: bool,
    /// Input time of the next backspace repeat, while backspace is held.
    repeat_at: Option<f64>,
    /// The (not pressed) pointer is over the keyboard; egui was told it is gone.
    pointer_inside: bool,
    /// Touches that started on the keyboard.
    touches: BTreeSet<u64>,
    /// Text input stopped in the last pass; hide if it is still off after the next one.
    hide_pending: bool,
}

impl Osk {
    pub(crate) fn new(mode: OskMode) -> Self {
        Self {
            mode,
            ..Self::default()
        }
    }

    pub(crate) fn is_visible(&self) -> bool {
        self.visible
    }

    /// Shows or hides the keyboard after an egui pass and picks the page for `hint`. Returns true
    /// if either changed, or if another pass is needed to decide (repaint).
    ///
    /// When text input stops, the keyboard stays for one more pass: moving focus to an editor
    /// earlier in the `Ui` leaves one pass without one, and hiding there would make the keyboard
    /// (and the app's content rect) flicker.
    pub(crate) fn update(&mut self, wants_text: bool, has_keyboard: bool, hint: OskHint) -> bool {
        let visible = match self.mode {
            OskMode::Off => false,
            OskMode::Auto => wants_text && !has_keyboard,
            OskMode::Always => wants_text,
        };
        if self.visible && !visible && !wants_text && !self.hide_pending {
            // Keep the page too: no editor has focus, so `hint` is only the default.
            self.hide_pending = true;
            return true;
        }
        self.hide_pending = false;
        let visibility_changed = visible != self.visible;
        if visibility_changed {
            *self = Self {
                mode: self.mode,
                visible,
                ..Self::default()
            };
        }
        if !visible {
            return visibility_changed;
        }
        let page = match hint {
            OskHint::Text if self.page == Page::Symbols => Page::Symbols,
            OskHint::Text => Page::Letters,
            OskHint::Numeric => Page::Number,
            OskHint::Digits => Page::Digits,
            OskHint::Dial => Page::Dial,
        };
        if page == self.page {
            return visibility_changed;
        }
        self.page = page;
        self.shift = Shift::Off;
        self.last_shift_tap = None;
        // Keep gesture ownership, but don't release a key on a different page.
        self.pressed = None;
        self.repeat_at = None;
        true
    }

    /// Height of the keyboard in points (0 while hidden), for the bottom safe-area inset.
    pub(crate) fn inset(&self, screen: Vec2) -> f32 {
        if self.visible {
            Layout::new(screen).rect.height()
        } else {
            0.0
        }
    }

    /// Takes the pointer and touch input meant for the keyboard out of `events`, and adds the
    /// text and keys typed on it. `screen` is the screen size in points, `time` egui's input time
    /// in seconds.
    pub(crate) fn filter(&mut self, events: Vec<Event>, screen: Vec2, time: f64) -> Vec<Event> {
        if !self.visible {
            return events;
        }
        let layout = Layout::new(screen);
        let keys = layout.keys(self.page);
        let hit = |pos: Pos2| keys.iter().position(|(_, rect)| rect.contains(pos));
        let inside = |pos: Pos2| layout.rect.contains(pos);

        let mut out = Vec::with_capacity(events.len());
        for event in events {
            match &event {
                Event::PointerMoved(pos) => match self.owner {
                    Owner::Keyboard => {
                        self.on_pressed = hit(*pos) == self.pressed;
                        if !self.on_pressed {
                            self.repeat_at = None;
                        }
                    }
                    Owner::Egui => out.push(event),
                    Owner::None if inside(*pos) => {
                        if !std::mem::replace(&mut self.pointer_inside, true) {
                            out.push(Event::PointerGone);
                        }
                    }
                    Owner::None => {
                        self.pointer_inside = false;
                        out.push(event);
                    }
                },
                Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed: true,
                    ..
                } => {
                    if self.owner == Owner::None && inside(*pos) {
                        self.owner = Owner::Keyboard;
                        self.pressed = hit(*pos);
                        self.on_pressed = true;
                        if let Some(index) = self.pressed
                            && keys[index].0 == Action::Backspace
                        {
                            self.press(Action::Backspace, time, &mut out);
                            self.repeat_at = Some(time + REPEAT_DELAY);
                        }
                    } else {
                        if self.owner == Owner::None {
                            self.owner = Owner::Egui;
                        }
                        out.push(event);
                    }
                }
                Event::PointerButton {
                    button: PointerButton::Primary,
                    pressed: false,
                    ..
                } => {
                    if self.owner == Owner::Keyboard {
                        if self.on_pressed
                            && let Some(index) = self.pressed
                            && keys[index].0 != Action::Backspace
                        {
                            self.press(keys[index].0, time, &mut out);
                        }
                        self.pressed = None;
                        self.repeat_at = None;
                    } else {
                        out.push(event);
                    }
                    self.owner = Owner::None;
                }
                Event::PointerButton { pos, .. } => {
                    // Other buttons: dropped on the keyboard unless egui owns the gesture.
                    if self.owner == Owner::Egui || !inside(*pos) {
                        out.push(event);
                    }
                }
                Event::PointerGone => {
                    self.owner = Owner::None;
                    self.pressed = None;
                    self.repeat_at = None;
                    self.pointer_inside = false;
                    out.push(event);
                }
                Event::Touch {
                    id: TouchId(id),
                    phase,
                    pos,
                    ..
                } => {
                    let captured = match phase {
                        TouchPhase::Start => inside(*pos) && self.touches.insert(*id),
                        TouchPhase::Move => self.touches.contains(id),
                        TouchPhase::End | TouchPhase::Cancel => self.touches.remove(id),
                    };
                    if !captured {
                        out.push(event);
                    }
                }
                _ => out.push(event),
            }
        }
        if let Some(at) = self.repeat_at
            && time >= at
        {
            push_key(&mut out, Key::Backspace, true);
            self.repeat_at = Some(time + REPEAT_INTERVAL);
        }
        out
    }

    /// Seconds from `time` until the next backspace repeat is due, while backspace is held.
    fn repeat_in(&self, time: f64) -> Option<f64> {
        self.repeat_at.map(|at| (at - time).max(0.0))
    }

    /// A key was tapped.
    fn press(&mut self, action: Action, time: f64, out: &mut Vec<Event>) {
        let key = |out: &mut Vec<Event>, key: Key| push_key(out, key, false);
        match action {
            Action::Char(c) => {
                let text = if self.shift == Shift::Off {
                    c.to_string()
                } else {
                    c.to_uppercase().collect()
                };
                out.push(Event::Text(text));
                if self.shift == Shift::Once {
                    self.shift = Shift::Off;
                }
            }
            Action::Space => out.push(Event::Text(" ".to_owned())),
            Action::Backspace => key(out, Key::Backspace),
            Action::Enter => key(out, Key::Enter),
            Action::Hide => key(out, Key::Escape),
            // Not in `Layout::keys`, so it can't be pressed.
            Action::Gap => {}
            Action::Page => {
                self.page = match self.page {
                    Page::Letters => Page::Symbols,
                    Page::Symbols | Page::Number | Page::Digits | Page::Dial => Page::Letters,
                };
            }
            Action::Shift => {
                let double_tap = self
                    .last_shift_tap
                    .is_some_and(|last| time - last < DOUBLE_TAP);
                self.shift = match self.shift {
                    Shift::Off => Shift::Once,
                    Shift::Once if double_tap => Shift::Locked,
                    Shift::Once | Shift::Locked => Shift::Off,
                };
                self.last_shift_tap = Some(time);
            }
        }
    }

    /// Draws the keyboard over everything except the mouse cursor, and asks for the repaint that
    /// sends the next backspace repeat.
    pub(crate) fn paint(&self, ctx: &egui::Context) {
        if !self.visible {
            return;
        }
        if let Some(delay) = self.repeat_in(ctx.input(|i| i.time)) {
            ctx.request_repaint_after_secs(delay as f32);
        }
        let screen = ctx.viewport_rect();
        let layout = Layout::new(screen.size());
        // `Context::layer_painter` would clip to the content rect, which ends above us.
        let painter = egui::Painter::new(
            ctx.clone(),
            egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("eboard_osk")),
            screen,
        );
        let visuals = &ctx.global_style().visuals;
        painter.rect_filled(layout.rect, 0.0, visuals.extreme_bg_color);
        painter.hline(
            layout.rect.x_range(),
            layout.rect.top(),
            visuals.window_stroke,
        );

        let font = egui::FontId::proportional((layout.row_height * 0.4).clamp(8.0, 24.0));
        let gap = (layout.unit.min(layout.row_height) * 0.06).clamp(1.0, 4.0);
        let color = visuals.text_color();
        for (index, (action, cell)) in layout.keys(self.page).into_iter().enumerate() {
            let held = self.pressed == Some(index) && self.on_pressed;
            let fill = if held {
                visuals.widgets.active.weak_bg_fill
            } else if action == Action::Shift && self.shift != Shift::Off {
                visuals.selection.bg_fill
            } else if matches!(action, Action::Char(_) | Action::Space) {
                visuals.widgets.inactive.weak_bg_fill
            } else {
                visuals.widgets.noninteractive.weak_bg_fill
            };
            let rect = cell.shrink(gap);
            painter.rect_filled(rect, 4.0, fill);
            let text = match action {
                Action::Char(c) if self.shift != Shift::Off => c.to_uppercase().collect(),
                Action::Char(c) => c.to_string(),
                Action::Page if self.page == Page::Letters => "?123".to_owned(),
                Action::Page => "ABC".to_owned(),
                _ => {
                    // Drawn, not text: the arrows aren't in egui's default fonts.
                    let size = (rect.height() * 0.4).min(rect.width() * 0.6);
                    paint_icon(&painter, action, self.shift, rect.center(), size, color);
                    continue;
                }
            };
            painter.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                text,
                font.clone(),
                color,
            );
        }
    }
}

/// A press and a release of `key`, as a hardware keyboard sends them.
fn push_key(out: &mut Vec<Event>, key: Key, repeat: bool) {
    for pressed in [true, false] {
        out.push(Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat,
            modifiers: Modifiers::default(),
        });
    }
}

/// Draws the symbol of a special key, `size` points tall, centered on `c`.
fn paint_icon(
    painter: &egui::Painter,
    action: Action,
    shift: Shift,
    c: Pos2,
    size: f32,
    color: egui::Color32,
) {
    let stroke = egui::Stroke::new((size / 10.0).max(1.5), color);
    let p = |x: f32, y: f32| c + vec2(x, y) * size;
    match action {
        Action::Shift => {
            let head = vec![p(0.0, -0.5), p(0.5, 0.0), p(-0.5, 0.0)];
            let stem = vec![p(-0.22, 0.0), p(0.22, 0.0), p(0.22, 0.4), p(-0.22, 0.4)];
            if shift == Shift::Off {
                let mut outline = vec![p(0.0, -0.5), p(0.5, 0.0), p(0.22, 0.0), p(0.22, 0.4)];
                outline.extend([p(-0.22, 0.4), p(-0.22, 0.0), p(-0.5, 0.0)]);
                painter.add(egui::Shape::closed_line(outline, stroke));
            } else {
                // The arrow isn't convex: fill it as head + stem.
                painter.add(egui::Shape::convex_polygon(head, color, egui::Stroke::NONE));
                painter.add(egui::Shape::convex_polygon(stem, color, egui::Stroke::NONE));
            }
            if shift == Shift::Locked {
                painter.line_segment([p(-0.3, 0.6), p(0.3, 0.6)], stroke);
            }
        }
        Action::Backspace => {
            let outline = vec![
                p(-0.6, 0.0),
                p(-0.3, -0.35),
                p(0.5, -0.35),
                p(0.5, 0.35),
                p(-0.3, 0.35),
            ];
            painter.add(egui::Shape::closed_line(outline, stroke));
            painter.line_segment([p(-0.05, -0.15), p(0.25, 0.15)], stroke);
            painter.line_segment([p(-0.05, 0.15), p(0.25, -0.15)], stroke);
        }
        Action::Enter => {
            painter.add(egui::Shape::line(
                vec![p(0.5, -0.4), p(0.5, 0.15), p(-0.45, 0.15)],
                stroke,
            ));
            painter.add(egui::Shape::line(
                vec![p(-0.2, -0.1), p(-0.5, 0.15), p(-0.2, 0.4)],
                stroke,
            ));
        }
        Action::Hide => {
            painter.add(egui::Shape::line(
                vec![p(-0.4, -0.2), p(0.0, 0.2), p(0.4, -0.2)],
                stroke,
            ));
        }
        Action::Char(_) | Action::Space | Action::Page | Action::Gap => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LANDSCAPE: Vec2 = vec2(1024.0, 576.0);
    const PORTRAIT: Vec2 = vec2(576.0, 1024.0);

    fn shown() -> Osk {
        let mut osk = Osk::new(OskMode::Auto);
        assert!(osk.update(true, false, OskHint::Text));
        osk
    }

    /// Center of the key with this action on the current page.
    fn center(osk: &Osk, screen: Vec2, action: Action) -> Pos2 {
        Layout::new(screen)
            .keys(osk.page)
            .into_iter()
            .find(|(a, _)| *a == action)
            .unwrap_or_else(|| panic!("no {action:?} key"))
            .1
            .center()
    }

    fn button(pos: Pos2, pressed: bool) -> Event {
        Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::default(),
        }
    }

    fn touch(id: u64, phase: TouchPhase, pos: Pos2) -> Event {
        Event::Touch {
            device_id: egui::TouchDeviceId(0),
            id: TouchId(id),
            phase,
            pos,
            force: None,
        }
    }

    /// What the touch decoder emits for a tap of the first finger.
    fn tap_events(pos: Pos2) -> Vec<Event> {
        vec![
            touch(0, TouchPhase::Start, pos),
            Event::PointerMoved(pos),
            button(pos, true),
            touch(0, TouchPhase::End, pos),
            button(pos, false),
            Event::PointerGone,
        ]
    }

    fn tap(osk: &mut Osk, action: Action, time: f64) -> Vec<Event> {
        let pos = center(osk, LANDSCAPE, action);
        osk.filter(tap_events(pos), LANDSCAPE, time)
    }

    fn typed(events: &[Event]) -> String {
        events
            .iter()
            .filter_map(|e| match e {
                Event::Text(t) => Some(t.as_str()),
                _ => None,
            })
            .collect()
    }

    fn key_events(key: Key) -> Vec<Event> {
        [true, false]
            .map(|pressed| Event::Key {
                key,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers: Modifiers::default(),
            })
            .to_vec()
    }

    #[test]
    fn layout_fits_the_screen() {
        for screen in [
            LANDSCAPE,
            PORTRAIT,
            vec2(320.0, 240.0),
            vec2(1920.0, 1080.0),
        ] {
            let layout = Layout::new(screen);
            let fraction = layout.rect.height() / screen.y;
            assert!(fraction <= 0.41, "{screen:?}: {fraction}");
            assert_eq!(layout.rect.bottom(), screen.y);
            assert!(layout.unit <= MAX_KEY_WIDTH && layout.row_height <= MAX_KEY_HEIGHT);
            for page in [
                Page::Letters,
                Page::Symbols,
                Page::Number,
                Page::Digits,
                Page::Dial,
            ] {
                for (action, rect) in layout.keys(page) {
                    assert!(
                        layout.rect.contains_rect(rect.shrink(0.01)),
                        "{screen:?} {action:?} {rect:?}"
                    );
                }
            }
        }
        // Portrait: a third of the height, full-width keys.
        let portrait = Layout::new(PORTRAIT);
        assert!(portrait.rect.height() <= PORTRAIT.y * 0.33 + 0.01);
        assert_eq!(portrait.origin.x, PADDING);
    }

    #[test]
    fn hit_testing_finds_every_key() {
        let osk = shown();
        let layout = Layout::new(LANDSCAPE);
        let keys = layout.keys(Page::Letters);
        assert_eq!(keys.len(), 10 + 9 + 9 + 6);
        for (index, (_, rect)) in keys.iter().enumerate() {
            let found = keys.iter().position(|(_, r)| r.contains(rect.center()));
            assert_eq!(found, Some(index));
        }
        assert_eq!(keys[0].0, Action::Char('q'));
        // 'a' is half a key to the right of 'q'.
        assert_eq!(keys[10].1.left() - keys[0].1.left(), layout.unit / 2.0);
        let _ = osk;
    }

    #[test]
    fn typing_letters_space_and_keys() {
        let mut osk = shown();
        let mut events = tap(&mut osk, Action::Char('h'), 0.0);
        events.extend(tap(&mut osk, Action::Char('i'), 1.0));
        events.extend(tap(&mut osk, Action::Space, 2.0));
        events.extend(tap(&mut osk, Action::Char('.'), 3.0));
        assert_eq!(typed(&events), "hi .");
        // Only the emulated PointerGone of each tap reaches egui besides the text.
        assert!(
            events
                .iter()
                .all(|e| matches!(e, Event::Text(_) | Event::PointerGone))
        );

        let keys = |events: Vec<Event>| -> Vec<Event> {
            events
                .into_iter()
                .filter(|e| matches!(e, Event::Key { .. }))
                .collect()
        };
        assert_eq!(
            keys(tap(&mut osk, Action::Backspace, 4.0)),
            key_events(Key::Backspace)
        );
        assert_eq!(
            keys(tap(&mut osk, Action::Enter, 5.0)),
            key_events(Key::Enter)
        );
        assert_eq!(
            keys(tap(&mut osk, Action::Hide, 6.0)),
            key_events(Key::Escape)
        );
    }

    #[test]
    fn shift_once_and_caps_lock() {
        let mut osk = shown();
        tap(&mut osk, Action::Shift, 0.0);
        assert_eq!(osk.shift, Shift::Once);
        assert_eq!(typed(&tap(&mut osk, Action::Char('a'), 1.0)), "A");
        assert_eq!(typed(&tap(&mut osk, Action::Char('a'), 2.0)), "a");

        // Slow second tap: off again.
        tap(&mut osk, Action::Shift, 3.0);
        tap(&mut osk, Action::Shift, 4.0);
        assert_eq!(osk.shift, Shift::Off);

        // Double tap: caps lock until shift is tapped again.
        tap(&mut osk, Action::Shift, 5.0);
        tap(&mut osk, Action::Shift, 5.2);
        assert_eq!(osk.shift, Shift::Locked);
        assert_eq!(typed(&tap(&mut osk, Action::Char('b'), 6.0)), "B");
        assert_eq!(typed(&tap(&mut osk, Action::Char('c'), 7.0)), "C");
        tap(&mut osk, Action::Shift, 8.0);
        assert_eq!(typed(&tap(&mut osk, Action::Char('d'), 9.0)), "d");
    }

    #[test]
    fn numeric_page_follows_the_focused_editor() {
        let mut osk = shown();
        let ctx = egui::Context::default();
        let mut value = String::new();
        let mut text = String::new();
        for hint in [
            Some(OskHint::Numeric),
            Some(OskHint::Text),
            Some(OskHint::Numeric),
            None,
        ] {
            let numeric = hint == Some(OskHint::Numeric);
            let mut output = ctx.run_pass(Default::default(), |ctx| {
                ctx.root_ui(|ui| {
                    let number = ui.text_edit_singleline(&mut value);
                    let other = ui.text_edit_singleline(&mut text);
                    if numeric {
                        number.request_focus();
                    } else {
                        other.request_focus();
                    }
                    osk_hint(OskHint::Numeric, &number);
                    if let Some(OskHint::Text) = hint {
                        osk_hint(OskHint::Text, &other);
                    }
                });
            });
            output.textures_delta.clear();
            osk.update(true, false, take_hint(&ctx));
            if numeric {
                assert_eq!(osk.page, Page::Number);
                for c in "-1.0e7".chars() {
                    assert_eq!(typed(&tap(&mut osk, Action::Char(c), 0.0)), c.to_string());
                }
            } else {
                assert_eq!(osk.page, Page::Letters);
            }
        }
    }

    #[test]
    fn symbols_page() {
        let mut osk = shown();
        tap(&mut osk, Action::Page, 0.0);
        assert_eq!(osk.page, Page::Symbols);
        assert_eq!(typed(&tap(&mut osk, Action::Char('7'), 1.0)), "7");
        assert_eq!(typed(&tap(&mut osk, Action::Char('@'), 2.0)), "@");
        assert_eq!(typed(&tap(&mut osk, Action::Char('"'), 3.0)), "\"");
        tap(&mut osk, Action::Page, 4.0);
        assert_eq!(typed(&tap(&mut osk, Action::Char('q'), 5.0)), "q");
    }

    #[test]
    fn backspace_repeats_while_held() {
        let backspaces = |events: &[Event]| -> Vec<bool> {
            events
                .iter()
                .filter_map(|e| match e {
                    Event::Key {
                        key: Key::Backspace,
                        pressed: true,
                        repeat,
                        ..
                    } => Some(*repeat),
                    _ => None,
                })
                .collect()
        };
        let mut osk = shown();
        let bs = center(&osk, LANDSCAPE, Action::Backspace);
        let a = center(&osk, LANDSCAPE, Action::Char('a'));

        // Deletes on press, not again on release.
        let events = osk.filter(vec![button(bs, true)], LANDSCAPE, 0.0);
        assert_eq!(events, key_events(Key::Backspace));
        assert_eq!(osk.repeat_in(0.1), Some(REPEAT_DELAY - 0.1));
        assert_eq!(osk.filter(vec![], LANDSCAPE, 0.4), []);
        assert_eq!(backspaces(&osk.filter(vec![], LANDSCAPE, 0.5)), [true]);
        assert_eq!(osk.filter(vec![], LANDSCAPE, 0.52), []);
        assert_eq!(backspaces(&osk.filter(vec![], LANDSCAPE, 0.56)), [true]);
        let events = osk.filter(vec![button(bs, false)], LANDSCAPE, 0.58);
        assert_eq!(events, []);
        assert_eq!(osk.repeat_in(0.6), None);
        assert_eq!(osk.filter(vec![], LANDSCAPE, 2.0), []);

        // Sliding off stops the repeat, also when coming back.
        osk.filter(vec![button(bs, true)], LANDSCAPE, 3.0);
        osk.filter(vec![Event::PointerMoved(a)], LANDSCAPE, 3.1);
        osk.filter(vec![Event::PointerMoved(bs)], LANDSCAPE, 3.2);
        assert_eq!(osk.filter(vec![], LANDSCAPE, 4.0), []);
        assert_eq!(osk.filter(vec![button(bs, false)], LANDSCAPE, 4.1), []);

        // A tap is a single backspace (touch, as the decoder emits it).
        assert_eq!(backspaces(&tap(&mut osk, Action::Backspace, 5.0)), [false]);
        assert_eq!(osk.repeat_in(5.0), None);
    }

    #[test]
    fn sliding_off_the_key_cancels_it() {
        let mut osk = shown();
        let a = center(&osk, LANDSCAPE, Action::Char('a'));
        let s = center(&osk, LANDSCAPE, Action::Char('s'));
        let events = osk.filter(
            vec![button(a, true), Event::PointerMoved(s), button(s, false)],
            LANDSCAPE,
            0.0,
        );
        assert_eq!(events, []);
        // Back onto the key before releasing: typed.
        let events = osk.filter(
            vec![
                button(a, true),
                Event::PointerMoved(s),
                Event::PointerMoved(a),
                button(a, false),
            ],
            LANDSCAPE,
            1.0,
        );
        assert_eq!(typed(&events), "a");
    }

    #[test]
    fn gesture_from_the_keyboard_to_the_ui_is_consumed() {
        let mut osk = shown();
        let a = center(&osk, LANDSCAPE, Action::Char('a'));
        let above = pos2(500.0, 100.0);
        let events = osk.filter(
            vec![
                touch(0, TouchPhase::Start, a),
                Event::PointerMoved(a),
                button(a, true),
                touch(0, TouchPhase::Move, above),
                Event::PointerMoved(above),
                touch(0, TouchPhase::End, above),
                button(above, false),
            ],
            LANDSCAPE,
            0.0,
        );
        // The pointer entering the keyboard tells egui it's gone; nothing else gets through.
        assert_eq!(events, [Event::PointerGone]);
    }

    #[test]
    fn gesture_from_the_ui_onto_the_keyboard_passes() {
        let mut osk = shown();
        let a = center(&osk, LANDSCAPE, Action::Char('a'));
        let above = pos2(500.0, 100.0);
        let events = vec![
            touch(0, TouchPhase::Start, above),
            Event::PointerMoved(above),
            button(above, true),
            touch(0, TouchPhase::Move, a),
            Event::PointerMoved(a),
            touch(0, TouchPhase::End, a),
            button(a, false),
            Event::PointerGone,
        ];
        assert_eq!(osk.filter(events.clone(), LANDSCAPE, 0.0), events);
        // And taps above the keyboard work as usual.
        assert_eq!(
            osk.filter(tap_events(above), LANDSCAPE, 1.0),
            tap_events(above)
        );
    }

    #[test]
    fn visibility_and_inset() {
        let mut osk = Osk::new(OskMode::Auto);
        assert_eq!(osk.inset(LANDSCAPE), 0.0);
        let events = tap_events(pos2(500.0, 550.0));
        assert_eq!(osk.filter(events.clone(), LANDSCAPE, 0.0), events);

        assert!(osk.update(true, false, OskHint::Text));
        assert!(!osk.update(true, false, OskHint::Text));
        assert!(osk.is_visible());
        let inset = osk.inset(LANDSCAPE);
        assert!(inset > 0.0 && inset <= LANDSCAPE.y * 0.4 + 0.01);
        assert_eq!(inset, Layout::new(LANDSCAPE).rect.height());

        // A hardware keyboard hides it in `Auto`, not in `Always`.
        assert!(osk.update(true, true, OskHint::Text));
        assert_eq!(osk.inset(LANDSCAPE), 0.0);
        let mut always = Osk::new(OskMode::Always);
        assert!(always.update(true, true, OskHint::Text));
        let mut off = Osk::new(OskMode::Off);
        assert!(!off.update(true, false, OskHint::Text));

        // No text field focused: hidden after one more pass, and state is reset for next time.
        let mut osk = shown();
        tap(&mut osk, Action::Page, 0.0);
        assert!(osk.update(false, false, OskHint::Text));
        assert!(osk.is_visible());
        assert_eq!(osk.page, Page::Symbols);
        assert!(osk.update(false, false, OskHint::Text));
        assert!(!osk.is_visible());
        assert!(!osk.update(false, false, OskHint::Text));
        assert!(osk.update(true, false, OskHint::Text));
        assert_eq!(osk.page, Page::Letters);

        // Text input back after one pass without it: stays, nothing reset.
        let mut osk = shown();
        tap(&mut osk, Action::Page, 0.0);
        assert!(osk.update(false, false, OskHint::Text));
        assert!(!osk.update(true, false, OskHint::Text));
        assert!(osk.is_visible());
        assert_eq!(osk.page, Page::Symbols);

        // A hardware keyboard hides it at once.
        let mut osk = shown();
        assert!(osk.update(true, true, OskHint::Text));
        assert!(!osk.is_visible());
    }

    #[test]
    fn focus_moving_up_does_not_flicker() {
        let ctx = egui::Context::default();
        let screen = Rect::from_min_size(Pos2::ZERO, LANDSCAPE);
        let (mut upper, mut lower) = (String::new(), String::new());
        let mut osk = Osk::new(OskMode::Auto);
        let mut upper_rect = Rect::NOTHING;
        let mut pass =
            |events: Vec<Event>, focus_lower: bool, osk: &mut Osk, upper_rect: &mut Rect| {
                let input = egui::RawInput {
                    screen_rect: Some(screen),
                    events,
                    ..Default::default()
                };
                let mut output = ctx.run_pass(input, |ctx| {
                    ctx.root_ui(|ui| {
                        *upper_rect = ui.text_edit_singleline(&mut upper).rect;
                        let lower = ui.text_edit_singleline(&mut lower);
                        osk_hint(OskHint::Numeric, &lower);
                        if focus_lower {
                            lower.request_focus();
                        }
                    });
                });
                output.textures_delta.clear();
                let ime = output.platform_output.ime.is_some();
                (osk.update(ime, false, take_hint(&ctx)), ime)
            };
        // Focus the lower (numeric) editor; the keyboard shows on its page.
        for _ in 0..3 {
            pass(Vec::new(), true, &mut osk, &mut upper_rect);
        }
        assert!(osk.is_visible());
        assert_eq!(osk.page, Page::Number);

        // Tap the upper one, as the touch decoder sends a quick tap: everything in one pass.
        // egui then has a pass without text input; the keyboard must stay.
        let at = upper_rect.center();
        let touch = |phase| Event::Touch {
            device_id: egui::TouchDeviceId(0),
            id: TouchId(1),
            phase,
            pos: at,
            force: None,
        };
        let button = |pressed| Event::PointerButton {
            pos: at,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::default(),
        };
        let tap = vec![
            touch(TouchPhase::Start),
            Event::PointerMoved(at),
            button(true),
            touch(TouchPhase::End),
            button(false),
            Event::PointerGone,
        ];
        let mut gaps = 0;
        for events in [tap, Vec::new(), Vec::new()] {
            let (_, ime) = pass(events, false, &mut osk, &mut upper_rect);
            gaps += usize::from(!ime);
            assert!(osk.is_visible());
        }
        assert_eq!(osk.page, Page::Letters);
        assert!(gaps <= 1, "{gaps} passes without text input");
    }

    #[test]
    fn hint_picks_the_page() {
        // Shown straight on the numeric page, before the first pass that paints it.
        let mut osk = Osk::new(OskMode::Auto);
        assert!(osk.update(true, false, OskHint::Numeric));
        assert_eq!(osk.page, Page::Number);
        assert!(!osk.update(true, false, OskHint::Numeric));

        // A page change asks for a repaint; the symbols page stays for text.
        assert!(osk.update(true, false, OskHint::Text));
        assert_eq!(osk.page, Page::Letters);
        tap(&mut osk, Action::Page, 0.0);
        assert!(!osk.update(true, false, OskHint::Text));
        assert_eq!(osk.page, Page::Symbols);

        // Hidden: the hint changes nothing.
        let mut hidden = Osk::new(OskMode::Auto);
        assert!(!hidden.update(false, false, OskHint::Numeric));
        assert_eq!(hidden.page, Page::Letters);
    }

    #[test]
    fn digits_and_dial_pages() {
        let mut osk = Osk::new(OskMode::Auto);
        assert!(osk.update(true, false, OskHint::Digits));
        assert_eq!(osk.page, Page::Digits);
        for c in "0123456789".chars() {
            assert_eq!(typed(&tap(&mut osk, Action::Char(c), 0.0)), c.to_string());
        }
        for (action, key) in [
            (Action::Backspace, Key::Backspace),
            (Action::Enter, Key::Enter),
            (Action::Hide, Key::Escape),
        ] {
            let events = tap(&mut osk, action, 0.0);
            let pressed: Vec<_> = events
                .into_iter()
                .filter(|e| matches!(e, Event::Key { .. }))
                .collect();
            assert_eq!(pressed, key_events(key), "{action:?}");
        }
        // Gaps are not keys, but the keyboard still swallows taps on them.
        let layout = Layout::new(LANDSCAPE);
        let keys_on_page = layout.keys(Page::Digits);
        assert_eq!(keys_on_page.len(), 13);
        assert!(
            keys_on_page
                .iter()
                .all(|(action, _)| *action != Action::Gap)
        );
        let zero = center(&osk, LANDSCAPE, Action::Char('0'));
        let left_of_zero = zero - vec2(layout.unit, 0.0);
        assert!(layout.rect.contains(left_of_zero));
        let events = osk.filter(tap_events(left_of_zero), LANDSCAPE, 0.0);
        assert!(
            events.iter().all(|e| matches!(e, Event::PointerGone)),
            "{events:?}"
        );
        // Columns line up with the numeric keypad.
        let numeric = layout.keys(Page::Number);
        for c in ['7', '5', '1', '0'] {
            let rect = |keys: &[(Action, Rect)]| {
                keys.iter()
                    .find(|(a, _)| *a == Action::Char(c))
                    .map(|(_, r)| *r)
            };
            assert_eq!(rect(&keys_on_page), rect(&numeric), "{c}");
        }

        assert!(osk.update(true, false, OskHint::Dial));
        assert_eq!(osk.page, Page::Dial);
        for c in "0123456789*#+".chars() {
            assert_eq!(typed(&tap(&mut osk, Action::Char(c), 0.0)), c.to_string());
        }
        // Phone order: 1 at the top.
        let dial = layout.keys(Page::Dial);
        let y = |c| {
            dial.iter()
                .find(|(a, _)| *a == Action::Char(c))
                .map(|(_, r)| r.top())
                .unwrap()
        };
        assert!(y('1') < y('4') && y('4') < y('7') && y('7') < y('0'));
    }

    /// Renders a text field with the keyboard to `target/osk_snapshot.png` for a visual check:
    /// `cargo test osk_snapshot -- --ignored`.
    #[cfg(all(feature = "soft", feature = "default_fonts"))]
    #[test]
    #[ignore = "writes a file for manual inspection"]
    fn osk_snapshot() {
        use crate::render::Renderer as _;
        use crate::render::soft::{SoftRenderer, png};

        let size_px = [1280u32, 720];
        let ppp = 1.25;
        let screen = vec2(size_px[0] as f32, size_px[1] as f32) / ppp;
        let mut osk = shown();
        tap(&mut osk, Action::Shift, 0.0);
        let ctx = egui::Context::default();
        let mut renderer = SoftRenderer::new();
        let mut text = "Hello".to_owned();
        for time in [0.0, 0.1] {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, screen)),
                time: Some(time),
                safe_area_insets: Some(egui::SafeAreaInsets(egui::epaint::MarginF32 {
                    bottom: osk.inset(screen),
                    ..Default::default()
                })),
                viewports: std::iter::once((
                    egui::ViewportId::ROOT,
                    egui::ViewportInfo {
                        native_pixels_per_point: Some(ppp),
                        ..Default::default()
                    },
                ))
                .collect(),
                ..Default::default()
            };
            let output = ctx.run_pass(input, |ctx| {
                ctx.root_ui(|ui| {
                    let content = ctx.content_rect();
                    ui.scope_builder(egui::UiBuilder::new().max_rect(content), |ui| {
                        egui::CentralPanel::default().show(ui, |ui| {
                            ui.heading("On-screen keyboard");
                            ui.text_edit_singleline(&mut text);
                        });
                    });
                });
                osk.paint(ctx);
            });
            let primitives = ctx.tessellate(output.shapes, output.pixels_per_point);
            let mut textures = output.textures_delta;
            let clear = ctx
                .global_style()
                .visuals
                .panel_fill
                .to_normalized_gamma_f32();
            renderer.paint(size_px, ppp, clear, &primitives, &mut textures);
        }
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/osk_snapshot.png");
        std::fs::write(&path, png::encode(renderer.canvas())).unwrap();
        println!("wrote {}", path.display());
    }
}
