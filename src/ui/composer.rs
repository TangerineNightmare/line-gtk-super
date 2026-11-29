use gtk::prelude::*;
use gtk::{gdk, glib};

// Keep text and cursor operations in character offsets, as mention spans expect.
pub(super) trait ComposerExt {
    fn text(&self) -> glib::GString;
    fn set_text(&self, text: &str);
    fn position(&self) -> i32;
    fn set_position(&self, position: i32);
}

impl ComposerExt for gtk::TextView {
    fn text(&self) -> glib::GString {
        let buffer = self.buffer();
        buffer.text(&buffer.start_iter(), &buffer.end_iter(), true)
    }

    fn set_text(&self, text: &str) {
        self.buffer().set_text(text);
    }

    fn position(&self) -> i32 {
        self.buffer().cursor_position()
    }

    fn set_position(&self, position: i32) {
        let buffer = self.buffer();
        let position = if position < 0 {
            buffer.char_count()
        } else {
            position.min(buffer.char_count())
        };
        buffer.place_cursor(&buffer.iter_at_offset(position));
    }
}

/// Enter (or Ctrl+Enter when `send_on_enter` is off) with no other modifier.
/// Caps Lock and Num Lock do not count as modifiers.
fn is_send_key(key: gdk::Key, modifiers: gdk::ModifierType, send_on_enter: bool) -> bool {
    use gdk::ModifierType as Mods;
    if !matches!(key, gdk::Key::Return | gdk::Key::KP_Enter) {
        return false;
    }
    let held = modifiers
        & (Mods::CONTROL_MASK
            | Mods::SHIFT_MASK
            | Mods::ALT_MASK
            | Mods::SUPER_MASK
            | Mods::HYPER_MASK
            | Mods::META_MASK);
    if send_on_enter {
        held.is_empty()
    } else {
        held == Mods::CONTROL_MASK
    }
}

pub(super) fn wire_send(
    view: &gtk::TextView,
    send_on_enter: impl Fn() -> bool + 'static,
    send: impl Fn() + 'static,
) -> gtk::EventControllerKey {
    let keys = gtk::EventControllerKey::new();
    let weak = view.downgrade();
    keys.connect_key_pressed(move |controller, key, _, modifiers| {
        if !is_send_key(key, modifiers, send_on_enter()) {
            return glib::Propagation::Proceed;
        }
        // Let the input method commit a composition without sending the message.
        if let Some(view) = weak.upgrade()
            && let Some(event) = controller.current_event()
            && view.im_context_filter_keypress(event)
        {
            return glib::Propagation::Stop;
        }
        send();
        glib::Propagation::Stop
    });
    view.add_controller(keys.clone());
    keys
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::rc::Rc;

    #[test]
    fn only_the_selected_enter_combination_sends() {
        use gdk::ModifierType as Mods;
        for key in [gdk::Key::Return, gdk::Key::KP_Enter] {
            for lock in [Mods::empty(), Mods::LOCK_MASK] {
                assert!(is_send_key(key, lock, true));
                assert!(!is_send_key(key, lock | Mods::SHIFT_MASK, true));
                assert!(!is_send_key(key, lock | Mods::CONTROL_MASK, true));
                assert!(is_send_key(key, lock | Mods::CONTROL_MASK, false));
                assert!(!is_send_key(key, lock, false));
                assert!(!is_send_key(
                    key,
                    lock | Mods::CONTROL_MASK | Mods::SHIFT_MASK,
                    false
                ));
            }
        }
        assert!(!is_send_key(gdk::Key::a, Mods::empty(), true));
    }

    #[test]
    #[ignore = "requires a GTK display; run with --ignored --test-threads=1"]
    fn multiline_composer_preserves_text_and_only_sends_on_enter() {
        gtk::init().unwrap();
        let view = gtk::TextView::new();
        let sent = Rc::new(Cell::new(0));
        let count = sent.clone();
        let keys = wire_send(&view, || true, move || count.set(count.get() + 1));
        for key in [gdk::Key::Return, gdk::Key::KP_Enter] {
            let handled = keys.emit_by_name::<bool>(
                "key-pressed",
                &[&key, &0u32, &gdk::ModifierType::SHIFT_MASK],
            );
            assert!(!handled, "Shift+Enter must reach GTK's newline binding");
            assert_eq!(sent.get(), 0);
        }

        // GTK's insertion action retains line breaks and Unicode cursor offsets.
        view.set_text("Hi 👋");
        view.set_position(-1);
        view.emit_insert_at_cursor("\nNext line");
        assert_eq!(view.text(), "Hi 👋\nNext line");
        assert_eq!(view.position(), 14);
        view.set_position(5);
        view.emit_insert_at_cursor("中");
        assert_eq!(view.text(), "Hi 👋\n中Next line");

        for (index, key) in [gdk::Key::Return, gdk::Key::KP_Enter]
            .into_iter()
            .enumerate()
        {
            assert!(
                keys.emit_by_name::<bool>(
                    "key-pressed",
                    &[&key, &0u32, &gdk::ModifierType::empty()],
                )
            );
            assert_eq!(sent.get(), index + 1);
        }
        view.set_text("");
        assert!(view.text().is_empty());
    }
}
