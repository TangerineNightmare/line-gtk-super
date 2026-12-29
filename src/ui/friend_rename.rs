//! Rename a friend, as LINE's own "Edit display name" does: the new name is
//! stored on your LINE account, so it shows on your other devices too.

use super::*;

/// LINE's apps cap the name at about this length.
const MAX_CHARS: usize = 100;

pub(super) fn eligible(chat: &ChatInfo) -> bool {
    chat.mid.starts_with('u') && chat.kind != "bot"
}

pub(super) fn open(state: &AppState, mid: &str) {
    if !*state.session_ready.borrow() {
        toast(state, &crate::i18n::t("still_restoring"));
        return;
    }
    let Some(account) = state.self_mid.borrow().clone() else {
        return;
    };
    let current = state
        .chats
        .borrow()
        .iter()
        .find(|chat| chat.mid == mid)
        .map(|chat| chat.name.clone())
        .unwrap_or_default();
    let dialog = libadwaita::AlertDialog::new(
        Some(&crate::i18n::t("rename_friend_title")),
        Some(&crate::i18n::t("rename_friend_body")),
    );
    let entry = gtk::Entry::builder()
        .text(&current)
        .max_length(MAX_CHARS as i32)
        .activates_default(true)
        .build();
    entry.update_property(&[gtk::accessible::Property::Label(&crate::i18n::t(
        "rename_friend_title",
    ))]);
    dialog.set_extra_child(Some(&entry));
    dialog.add_response("cancel", &crate::i18n::t("cancel"));
    dialog.add_response("save", &crate::i18n::t("rename_friend_save"));
    dialog.set_response_appearance("save", libadwaita::ResponseAppearance::Suggested);
    dialog.set_default_response(Some("save"));
    dialog.set_close_response("cancel");
    let s = state.clone();
    let mid = mid.to_string();
    let field = entry.clone();
    dialog.connect_response(Some("save"), move |_, _| {
        let name = clean(&field.text());
        if name == current.trim() {
            return;
        }
        // The account may have changed while the dialog was open.
        if s.self_mid.borrow().as_deref() != Some(account.as_str()) {
            return;
        }
        match s.sidecar.request(
            "rename_friend",
            Some(serde_json::json!({ "mid": mid, "name": name })),
        ) {
            Ok(id) => {
                s.pending.borrow_mut().insert(id, Pending::RenameFriend);
            }
            Err(error) => failed(&s, &error.to_string()),
        }
    });
    dialog.present(Some(&state.window));
    entry.grab_focus();
}

/// Trimmed, on one line, and no longer than LINE accepts.
fn clean(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(MAX_CHARS)
        .collect()
}

pub(super) fn response(
    state: &AppState,
    ok: bool,
    result: &serde_json::Value,
    error: Option<&str>,
) {
    if ok {
        // The sidecar has already sent the new name to the chat list.
        let name = result["name"].as_str().unwrap_or_default();
        toast(
            state,
            &crate::i18n::tf("rename_friend_done", &[("name", name)]),
        );
    } else {
        failed(state, error.unwrap_or_default());
    }
}

fn failed(state: &AppState, error: &str) {
    tracing::warn!(%error, "rename friend failed");
    toast(state, &crate::i18n::t("rename_friend_failed"));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_trimmed_to_one_line() {
        assert_eq!(clean("  Big\n  Dave \t"), "Big Dave");
        assert_eq!(clean("   "), "");
        assert_eq!(clean(&"あ".repeat(150)).chars().count(), MAX_CHARS);
    }

    #[test]
    fn only_people_can_be_renamed() {
        let chat = |mid: &str, kind: &str| {
            serde_json::from_value::<ChatInfo>(serde_json::json!({
                "mid": mid, "name": "x", "kind": kind
            }))
            .unwrap()
        };
        assert!(eligible(&chat("u1", "dm")));
        assert!(!eligible(&chat("u1", "bot")));
        assert!(!eligible(&chat("c1", "group")));
    }
}
