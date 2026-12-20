use gpui::prelude::*;
use gpui::{
    div, px, App, ClipboardItem, EventEmitter, FocusHandle, Focusable, KeyDownEvent, MouseButton,
    MouseDownEvent, Window,
};

use super::theme::{
    ACCENT_CYAN, ACCENT_CYAN_DIM, BG_ELEVATED, BORDER, BORDER_STRONG, FONT_MONO, TEXT_MUTED,
    TEXT_PRIMARY,
};

/// Events emitted by [`TextInput`].
#[derive(Debug, Clone)]
#[allow(dead_code)]
pub enum TextInputEvent {
    /// Emitted whenever the input text changes due to user editing or pasting.
    Changed(String),
    /// Emitted when the user presses Enter while the input is focused.
    Submit(String),
}

/// Crisp single-line text input entity supporting keyboard navigation, select-all, and clipboard.
pub struct TextInput {
    focus_handle: FocusHandle,
    value: String,
    placeholder: String,
    cursor: usize,
    selected_all: bool,
    monospace: bool,
}

impl TextInput {
    /// Creates a new [`TextInput`] with an initial value and placeholder text.
    pub fn new(
        cx: &mut Context<Self>,
        initial: impl Into<String>,
        placeholder: impl Into<String>,
    ) -> Self {
        let value = initial.into();
        let cursor = value.len();
        Self {
            focus_handle: cx.focus_handle(),
            value,
            placeholder: placeholder.into(),
            cursor,
            selected_all: false,
            monospace: false,
        }
    }

    /// Configures this input to render with the monospace font family.
    pub fn monospace(mut self) -> Self {
        self.monospace = true;
        self
    }

    /// Returns the current text value.
    pub fn value(&self) -> &str {
        &self.value
    }

    /// Programmatically replaces the text value and resets the cursor to the end.
    pub fn set_value(&mut self, value: impl Into<String>, cx: &mut Context<Self>) {
        self.value = value.into();
        self.cursor = self.value.len();
        self.selected_all = false;
        cx.notify();
    }

    fn insert_text(&mut self, text: &str, cx: &mut Context<Self>) {
        if text.is_empty() && !self.selected_all {
            return;
        }
        if self.selected_all {
            self.value.clear();
            self.cursor = 0;
            self.selected_all = false;
        }
        let pos = clamp_char_boundary(&self.value, self.cursor);
        self.value.insert_str(pos, text);
        self.cursor = pos + text.len();
        cx.emit(TextInputEvent::Changed(self.value.clone()));
        cx.notify();
    }

    fn delete_backward(&mut self, cx: &mut Context<Self>) {
        if self.selected_all {
            if !self.value.is_empty() {
                self.value.clear();
                self.cursor = 0;
                self.selected_all = false;
                cx.emit(TextInputEvent::Changed(self.value.clone()));
                cx.notify();
            } else {
                self.selected_all = false;
                cx.notify();
            }
            return;
        }

        let pos = clamp_char_boundary(&self.value, self.cursor);
        if pos > 0 {
            let prev = prev_char_boundary(&self.value, pos);
            self.value.drain(prev..pos);
            self.cursor = prev;
            cx.emit(TextInputEvent::Changed(self.value.clone()));
            cx.notify();
        }
    }

    fn delete_forward(&mut self, cx: &mut Context<Self>) {
        if self.selected_all {
            if !self.value.is_empty() {
                self.value.clear();
                self.cursor = 0;
                self.selected_all = false;
                cx.emit(TextInputEvent::Changed(self.value.clone()));
                cx.notify();
            } else {
                self.selected_all = false;
                cx.notify();
            }
            return;
        }

        let pos = clamp_char_boundary(&self.value, self.cursor);
        if pos < self.value.len() {
            let next = next_char_boundary(&self.value, pos);
            self.value.drain(pos..next);
            self.cursor = pos;
            cx.emit(TextInputEvent::Changed(self.value.clone()));
            cx.notify();
        }
    }

    fn handle_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let modifiers = &event.keystroke.modifiers;
        let secondary = modifiers.secondary(cx);
        let key = event.keystroke.key.as_str();

        if secondary && !modifiers.alt {
            match key {
                "a" => {
                    self.selected_all = !self.value.is_empty();
                    self.cursor = self.value.len();
                    cx.stop_propagation();
                    cx.notify();
                }
                "c" => {
                    if !self.value.is_empty() {
                        cx.write_to_clipboard(ClipboardItem::new_string(self.value.clone()));
                    }
                    cx.stop_propagation();
                }
                "x" => {
                    if self.selected_all && !self.value.is_empty() {
                        cx.write_to_clipboard(ClipboardItem::new_string(self.value.clone()));
                        self.value.clear();
                        self.cursor = 0;
                        self.selected_all = false;
                        cx.emit(TextInputEvent::Changed(self.value.clone()));
                        cx.notify();
                    }
                    cx.stop_propagation();
                }
                "v" => {
                    if let Some(pasted) = cx.read_from_clipboard().and_then(|item| item.text()) {
                        let cleaned = sanitize_single_line(&pasted);
                        self.insert_text(&cleaned, cx);
                    }
                    cx.stop_propagation();
                }
                "left" => {
                    self.cursor = 0;
                    self.selected_all = false;
                    cx.stop_propagation();
                    cx.notify();
                }
                "right" => {
                    self.cursor = self.value.len();
                    self.selected_all = false;
                    cx.stop_propagation();
                    cx.notify();
                }
                "backspace" => {
                    if self.selected_all {
                        self.delete_backward(cx);
                    } else {
                        let pos = clamp_char_boundary(&self.value, self.cursor);
                        if pos > 0 {
                            self.value.drain(0..pos);
                            self.cursor = 0;
                            cx.emit(TextInputEvent::Changed(self.value.clone()));
                            cx.notify();
                        }
                    }
                    cx.stop_propagation();
                }
                _ => {}
            }
            return;
        }

        match key {
            "backspace" => {
                self.delete_backward(cx);
                cx.stop_propagation();
            }
            "delete" => {
                self.delete_forward(cx);
                cx.stop_propagation();
            }
            "left" => {
                if self.selected_all {
                    self.cursor = 0;
                    self.selected_all = false;
                } else {
                    self.cursor = prev_char_boundary(&self.value, self.cursor);
                }
                cx.stop_propagation();
                cx.notify();
            }
            "right" => {
                if self.selected_all {
                    self.cursor = self.value.len();
                    self.selected_all = false;
                } else {
                    self.cursor = next_char_boundary(&self.value, self.cursor);
                }
                cx.stop_propagation();
                cx.notify();
            }
            "home" => {
                self.cursor = 0;
                self.selected_all = false;
                cx.stop_propagation();
                cx.notify();
            }
            "end" => {
                self.cursor = self.value.len();
                self.selected_all = false;
                cx.stop_propagation();
                cx.notify();
            }
            "enter" => {
                cx.emit(TextInputEvent::Submit(self.value.clone()));
                cx.stop_propagation();
            }
            "escape" => {
                self.selected_all = false;
                window.blur(cx);
                cx.stop_propagation();
                cx.notify();
            }
            "tab" | "up" | "down" => {}
            _ => {
                if !modifiers.platform && !modifiers.control {
                    if let Some(ch) = &event.keystroke.key_char {
                        let filtered = sanitize_single_line(ch);
                        if !filtered.is_empty() {
                            self.insert_text(&filtered, cx);
                            cx.stop_propagation();
                        }
                    }
                }
            }
        }
    }

    fn handle_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus_handle, cx);
        if event.click_count >= 2 {
            self.selected_all = !self.value.is_empty();
            self.cursor = self.value.len();
        } else {
            self.selected_all = false;
            self.cursor = self.value.len();
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn handle_mouse_down_out(
        &mut self,
        _event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.focus_handle.is_focused(window) {
            self.selected_all = false;
            window.blur(cx);
            cx.notify();
        }
    }
}

impl Focusable for TextInput {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl EventEmitter<TextInputEvent> for TextInput {}

impl Render for TextInput {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.focus_handle.is_focused(window);
        let cursor = clamp_char_boundary(&self.value, self.cursor);

        let content = if !focused {
            if self.value.is_empty() {
                div()
                    .text_color(TEXT_MUTED)
                    .whitespace_nowrap()
                    .child(self.placeholder.clone())
            } else {
                div()
                    .text_color(TEXT_PRIMARY)
                    .whitespace_nowrap()
                    .child(self.value.clone())
            }
        } else if self.selected_all && !self.value.is_empty() {
            div()
                .px(px(2.))
                .rounded(px(3.))
                .bg(ACCENT_CYAN_DIM)
                .text_color(TEXT_PRIMARY)
                .whitespace_nowrap()
                .child(self.value.clone())
        } else {
            let (before, after) = self.value.split_at(cursor);
            let caret = div()
                .w(px(1.5))
                .h(px(15.))
                .bg(ACCENT_CYAN)
                .rounded(px(1.))
                .flex_shrink_0();

            div()
                .flex()
                .flex_row()
                .items_center()
                .when(!before.is_empty(), |el| {
                    el.child(
                        div()
                            .text_color(TEXT_PRIMARY)
                            .whitespace_nowrap()
                            .child(before.to_string()),
                    )
                })
                .child(caret)
                .when(!after.is_empty(), |el| {
                    el.child(
                        div()
                            .text_color(TEXT_PRIMARY)
                            .whitespace_nowrap()
                            .child(after.to_string()),
                    )
                })
                .when(self.value.is_empty() && !self.placeholder.is_empty(), |el| {
                    el.child(
                        div()
                            .text_color(TEXT_MUTED.alpha(0.6))
                            .whitespace_nowrap()
                            .child(self.placeholder.clone()),
                    )
                })
        };

        div()
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::handle_key_down))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::handle_mouse_down))
            .on_mouse_down_out(cx.listener(Self::handle_mouse_down_out))
            .flex()
            .flex_row()
            .items_center()
            .h(px(30.))
            .px(px(10.))
            .bg(BG_ELEVATED)
            .border_1()
            .border_color(if focused { ACCENT_CYAN } else { BORDER })
            .rounded(px(6.))
            .overflow_hidden()
            .cursor_text()
            .text_sm()
            .when(self.monospace, |el| el.font_family(FONT_MONO))
            .when(!focused, |el| el.hover(|s| s.border_color(BORDER_STRONG)))
            .child(content)
    }
}

/// Clamps `idx` to a valid UTF-8 character boundary within `s`.
fn clamp_char_boundary(s: &str, idx: usize) -> usize {
    let mut i = idx.min(s.len());
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

/// Returns the byte offset of the previous UTF-8 character boundary before `idx`.
fn prev_char_boundary(s: &str, idx: usize) -> usize {
    let mut i = idx.min(s.len());
    if i == 0 {
        return 0;
    }
    i -= 1;
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

/// Returns the byte offset of the next UTF-8 character boundary after `idx`.
fn next_char_boundary(s: &str, idx: usize) -> usize {
    let len = s.len();
    let mut i = idx.min(len);
    if i >= len {
        return len;
    }
    i += 1;
    while i < len && !s.is_char_boundary(i) {
        i += 1;
    }
    i
}

/// Strips control characters (including `\r` and `\n`) for single-line text input.
fn sanitize_single_line(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf8_char_boundary_navigation_handles_multibyte_text() {
        let s = "aé🎵z";
        // 'a' (0..1), 'é' (1..3), '🎵' (3..7), 'z' (7..8)
        assert_eq!(s.len(), 8);

        assert_eq!(next_char_boundary(s, 0), 1);
        assert_eq!(next_char_boundary(s, 1), 3);
        assert_eq!(next_char_boundary(s, 3), 7);
        assert_eq!(next_char_boundary(s, 7), 8);
        assert_eq!(next_char_boundary(s, 8), 8);

        assert_eq!(prev_char_boundary(s, 8), 7);
        assert_eq!(prev_char_boundary(s, 7), 3);
        assert_eq!(prev_char_boundary(s, 3), 1);
        assert_eq!(prev_char_boundary(s, 1), 0);
        assert_eq!(prev_char_boundary(s, 0), 0);

        // Mid-codepoint indices clamp safely to the previous valid boundary.
        assert_eq!(clamp_char_boundary(s, 2), 1);
        assert_eq!(clamp_char_boundary(s, 5), 3);
        assert_eq!(clamp_char_boundary(s, 99), 8);
    }

    #[test]
    fn sanitize_single_line_strips_newlines_and_control_chars() {
        assert_eq!(sanitize_single_line("127.0.0.1\r\n"), "127.0.0.1");
        assert_eq!(sanitize_single_line("line1\nline2\t!"), "line1line2!");
        assert_eq!(sanitize_single_line("hello é 🎵"), "hello é 🎵");
    }
}
