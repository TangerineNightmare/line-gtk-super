//! Alt+Shift+Down/Up: open the next or previous visible chat with unread
//! messages. Adapted from WindyWin/Line-GTK ec52bf2.

use super::*;

pub(super) fn wire(state: &AppState) {
    for (name, accel, forward) in [
        ("next-unread-chat", "<Alt><Shift>Down", true),
        ("previous-unread-chat", "<Alt><Shift>Up", false),
    ] {
        let action = gio::SimpleAction::new(name, None);
        let s = state.clone();
        action.connect_activate(move |_, _| switch_unread_chat(&s, forward));
        state.app.add_action(&action);
        state
            .app
            .set_accels_for_action(&format!("app.{name}"), &[accel]);
    }
}

/// Opens the nearest visible chat with unread messages, skipping the open one.
/// It wraps around, because a chat that gets a new message moves to the top of
/// the list, above the one being read.
fn switch_unread_chat(state: &AppState, forward: bool) {
    let target = {
        let chats = state.chats.borrow();
        let current = state.current_chat.borrow().clone();
        let selected = current
            .as_deref()
            .and_then(|mid| chats.iter().position(|chat| chat.mid == mid))
            .map(|index| index as i32);
        let unread: Vec<i32> = chats
            .iter()
            .enumerate()
            .filter(|(index, chat)| {
                chat.unread > 0
                    && Some(*index as i32) != selected
                    && state
                        .chat_list
                        .row_at_index(*index as i32)
                        .is_some_and(|row| row.is_visible())
            })
            .map(|(index, _)| index as i32)
            .collect();
        next_unread_index(&unread, selected, forward)
            .and_then(|index| chats.get(index as usize).cloned())
    };
    if let Some(chat) = target {
        open_chat(state, &chat);
    }
}

/// Picks from `unread` (row indexes in list order) the first one after
/// `selected` in the given direction, wrapping around at either end.
fn next_unread_index(unread: &[i32], selected: Option<i32>, forward: bool) -> Option<i32> {
    let after = |index: &&i32| selected.is_none_or(|selected| **index > selected);
    let before = |index: &&i32| selected.is_none_or(|selected| **index < selected);
    if forward {
        unread.iter().find(after).or(unread.first()).copied()
    } else {
        unread.iter().rev().find(before).or(unread.last()).copied()
    }
}

#[cfg(test)]
mod tests {
    use super::next_unread_index;

    #[test]
    fn next_unread_index_moves_in_list_order_and_wraps() {
        let unread = [1, 4, 7];
        assert_eq!(next_unread_index(&unread, Some(4), true), Some(7));
        assert_eq!(next_unread_index(&unread, Some(4), false), Some(1));
        assert_eq!(next_unread_index(&unread, Some(2), true), Some(4));
        assert_eq!(next_unread_index(&unread, Some(2), false), Some(1));
        assert_eq!(next_unread_index(&unread, Some(7), true), Some(1));
        assert_eq!(next_unread_index(&unread, Some(9), true), Some(1));
        assert_eq!(next_unread_index(&unread, Some(1), false), Some(7));
        assert_eq!(next_unread_index(&unread, Some(0), false), Some(7));
        assert_eq!(next_unread_index(&unread, None, true), Some(1));
        assert_eq!(next_unread_index(&unread, None, false), Some(7));
        assert_eq!(next_unread_index(&[], Some(3), true), None);
        assert_eq!(next_unread_index(&[], None, false), None);
    }
}
