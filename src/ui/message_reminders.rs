//! "Remind me later" on a message.
//!
//! The message menu offers in an hour, in three hours or tomorrow at 9:00.
//! When the time comes a desktop notification names the chat, and clicking
//! it opens the chat at that message. Reminders are saved per account, so
//! one that came due while the app was closed, or while another account was
//! signed in, shows as soon as its account is ready again. One that comes due
//! while notifications are snoozed waits for the snooze to end.

use super::*;
use crate::desktop_notify::{ChatNotification, NotificationTicket};
use crate::message_reminders::{self as reminders, MessageReminder, Preset, When};
use std::cell::Cell;

/// Clicks on a reminder notification carry this before their own number.
pub(super) const TOKEN_PREFIX: &str = "reminder:";
/// Due reminders are looked for this often. Wall-clock time is compared,
/// so one that came due while the computer slept shows on the next look.
const CHECK_EVERY_SECONDS: u32 = 20;
/// Reminder notifications still waiting for a click.
const MAX_SHOWN: usize = 32;

struct Shown {
    account: String,
    chat_mid: String,
    message_id: String,
    // Clicks arrive through the ticket's signal subscription; keep it alive.
    _ticket: Option<NotificationTicket>,
    order: u64,
}

thread_local! {
    static CHECKER: RefCell<Option<glib::SourceId>> = const { RefCell::new(None) };
    static SHOWN: RefCell<HashMap<String, Shown>> = RefCell::new(HashMap::new());
    static NEXT_TOKEN: Cell<u64> = const { Cell::new(1) };
    /// Due times of the signed-in account's reminders, by message id, so the
    /// menu can offer "Cancel" without reaching for the settings.
    static DUE: RefCell<HashMap<String, i64>> = RefCell::new(HashMap::new());
    /// Open "Remind me later" submenus, by message id, so they follow changes.
    static MENUS: RefCell<HashMap<String, Vec<glib::WeakRef<gio::Menu>>>> =
        RefCell::new(HashMap::new());
}

fn now_epoch() -> i64 {
    chrono::Local::now().timestamp()
}

pub(super) fn eligible(message: &MessageInfo) -> bool {
    message.id.parse::<u128>().is_ok_and(|id| id > 0)
        && message.chat_event.is_none()
        && !["UNSENT", "CHATEVENT", "CHAT_EVENT"]
            .contains(&message.content_type.to_ascii_uppercase().as_str())
}

fn when_text(due_at: i64) -> String {
    match reminders::when(due_at, &chrono::Local::now()) {
        When::Today(time) => crate::i18n::tf("remind_when_today", &[("time", &time)]),
        When::Tomorrow(time) => crate::i18n::tf("remind_when_tomorrow", &[("time", &time)]),
        When::Later(time) => crate::i18n::tf("remind_when_later", &[("time", &time)]),
    }
}

fn fill(submenu: &gio::Menu, message_id: &str) {
    submenu.remove_all();
    let choices = gio::Menu::new();
    for preset in Preset::ALL {
        let item = gio::MenuItem::new(Some(&crate::i18n::t(preset.label_key())), None);
        item.set_action_and_target_value(
            Some("win.remind-message"),
            Some(&format!("{}:{message_id}", preset.id()).to_variant()),
        );
        choices.append_item(&item);
    }
    submenu.append_section(None, &choices);
    if let Some(due_at) = DUE.with(|due| due.borrow().get(message_id).copied()) {
        let cancel = gio::Menu::new();
        let label = crate::i18n::tf("remind_cancel", &[("when", &when_text(due_at))]);
        let item = gio::MenuItem::new(Some(&label), None);
        item.set_action_and_target_value(
            Some("win.cancel-message-reminder"),
            Some(&message_id.to_variant()),
        );
        cancel.append_item(&item);
        submenu.append_section(None, &cancel);
    }
}

pub(super) fn append_menu(menu: &gio::Menu, message: &MessageInfo) {
    if !eligible(message) {
        return;
    }
    let submenu = gio::Menu::new();
    fill(&submenu, &message.id);
    MENUS.with(|menus| {
        let mut menus = menus.borrow_mut();
        // Rows leave the virtual list all the time; forget their menus.
        if menus.len() > 256 {
            menus.retain(|_, list| {
                list.retain(|menu| menu.upgrade().is_some());
                !list.is_empty()
            });
        }
        menus
            .entry(message.id.clone())
            .or_default()
            .push(submenu.downgrade());
    });
    let section = gio::Menu::new();
    section.append_submenu(Some(&crate::i18n::t("remind_later")), &submenu);
    menu.append_section(None, &section);
}

fn refresh_menus(message_id: &str) {
    let menus: Vec<gio::Menu> = MENUS.with(|menus| {
        let mut menus = menus.borrow_mut();
        let Some(list) = menus.get_mut(message_id) else {
            return Vec::new();
        };
        list.retain(|menu| menu.upgrade().is_some());
        list.iter().filter_map(|menu| menu.upgrade()).collect()
    });
    for menu in menus {
        fill(&menu, message_id);
    }
}

/// Mirrors the signed-in account's saved reminders for the menus.
fn sync_due(state: &AppState) {
    let account = state.self_mid.borrow().clone().unwrap_or_default();
    let fresh: HashMap<String, i64> = state
        .config
        .borrow()
        .message_reminders(&account)
        .iter()
        .map(|reminder| (reminder.message_id.clone(), reminder.due_at))
        .collect();
    let changed: Vec<String> = DUE.with(|due| {
        let mut due = due.borrow_mut();
        let mut changed: Vec<String> = due
            .iter()
            .filter(|(id, at)| fresh.get(*id) != Some(at))
            .map(|(id, _)| id.clone())
            .collect();
        changed.extend(
            fresh
                .iter()
                .filter(|(id, at)| due.get(*id) != Some(at))
                .map(|(id, _)| id.clone()),
        );
        *due = fresh;
        changed
    });
    for id in changed {
        refresh_menus(&id);
    }
}

fn find_message(state: &AppState, id: &str) -> Option<MessageInfo> {
    state
        .reply_messages
        .borrow()
        .get(id)
        .or(state.media_msgs.borrow().get(id))
        .cloned()
}

pub(super) fn wire(state: &AppState) {
    let action = gio::SimpleAction::new("remind-message", Some(glib::VariantTy::STRING));
    let s = state.clone();
    action.connect_activate(move |_, value| {
        let Some((preset, id)) = value
            .and_then(|value| value.str())
            .and_then(|value| value.split_once(':'))
        else {
            return;
        };
        if let Some(preset) = Preset::from_id(preset) {
            remind(&s, id, preset);
        }
    });
    state.window.add_action(&action);

    let action = gio::SimpleAction::new("cancel-message-reminder", Some(glib::VariantTy::STRING));
    let s = state.clone();
    action.connect_activate(move |_, value| {
        if let Some(id) = value.and_then(|value| value.str()) {
            cancel(&s, id, true);
        }
    });
    state.window.add_action(&action);
}

fn remind(state: &AppState, message_id: &str, preset: Preset) {
    let Some(account) = state.self_mid.borrow().clone() else {
        return;
    };
    // The menu belongs to a message of the open chat.
    let Some(chat_mid) = state.current_chat.borrow().clone() else {
        return;
    };
    let Some(message) = find_message(state, message_id).filter(eligible) else {
        toast(state, &crate::i18n::t("reply_original_unavailable"));
        return;
    };
    let Some(due_at) = preset.due_at(&chrono::Local::now()) else {
        toast(state, &crate::i18n::t("remind_save_failed"));
        return;
    };
    let reminder = MessageReminder {
        chat_mid: chat_mid.clone(),
        message_id: message.id.clone(),
        created_time: message.created_time,
        due_at,
    };
    let previous = reminders::find(
        state.config.borrow().message_reminders(&account),
        &chat_mid,
        &message.id,
    )
    .cloned();
    if !reminders::has_room(
        state.config.borrow().message_reminders(&account),
        &chat_mid,
        &message.id,
    ) {
        toast(state, &crate::i18n::t("remind_full"));
        return;
    }
    let saved = state
        .config
        .borrow_mut()
        .set_message_reminder(&state.data_dir, &account, reminder);
    if let Err(error) = saved {
        tracing::warn!(%error, "could not save a message reminder");
        toast(state, &crate::i18n::t("remind_save_failed"));
        return;
    }
    sync_due(state);
    start_checker(state);

    let notice = libadwaita::Toast::new(&glib::markup_escape_text(&crate::i18n::tf(
        "remind_set",
        &[("when", &when_text(due_at))],
    )));
    notice.set_button_label(Some(&crate::i18n::t("remind_undo")));
    let s = state.clone();
    notice.connect_button_clicked(move |_| {
        // Undo puts back what was there: nothing, or the earlier time.
        match previous.clone() {
            Some(earlier) => {
                let restored =
                    s.config
                        .borrow_mut()
                        .set_message_reminder(&s.data_dir, &account, earlier);
                if restored.is_err() {
                    toast(&s, &crate::i18n::t("remind_save_failed"));
                }
                sync_due(&s);
            }
            None => {
                let removed = s.config.borrow_mut().remove_message_reminder(
                    &s.data_dir,
                    &account,
                    &chat_mid,
                    &message.id,
                );
                if removed.is_err() {
                    toast(&s, &crate::i18n::t("remind_save_failed"));
                }
                sync_due(&s);
            }
        }
    });
    state.toast_overlay.add_toast(notice);
}

fn cancel(state: &AppState, message_id: &str, announce: bool) {
    let Some(account) = state.self_mid.borrow().clone() else {
        return;
    };
    let chat_mid = state
        .config
        .borrow()
        .message_reminders(&account)
        .iter()
        .find(|r| r.message_id == message_id)
        .map(|r| r.chat_mid.clone());
    let Some(chat_mid) = chat_mid else {
        sync_due(state);
        return;
    };
    let removed = state.config.borrow_mut().remove_message_reminder(
        &state.data_dir,
        &account,
        &chat_mid,
        message_id,
    );
    match removed {
        Ok(_) if announce => toast(state, &crate::i18n::t("remind_cancelled")),
        Ok(_) => {}
        Err(error) => {
            tracing::warn!(%error, "could not remove a message reminder");
            toast(state, &crate::i18n::t("remind_save_failed"));
        }
    }
    sync_due(state);
}

/// Called once the account's session is ready: reminders that came due
/// while the app was closed show now.
pub(super) fn session_ready(state: &AppState) {
    sync_due(state);
    let s = state.clone();
    glib::idle_add_local_once(move || {
        check(&s);
        start_checker(&s);
    });
}

fn start_checker(state: &AppState) {
    if CHECKER.with(|checker| checker.borrow().is_some()) {
        return;
    }
    let s = state.clone();
    let source = glib::timeout_add_seconds_local(CHECK_EVERY_SECONDS, move || {
        check(&s);
        let account = s.self_mid.borrow().clone().unwrap_or_default();
        if s.config.borrow().message_reminders(&account).is_empty() {
            CHECKER.with(|checker| checker.borrow_mut().take());
            glib::ControlFlow::Break
        } else {
            glib::ControlFlow::Continue
        }
    });
    CHECKER.with(|checker| *checker.borrow_mut() = Some(source));
}

fn check(state: &AppState) {
    if !*state.session_ready.borrow() {
        return;
    }
    // While notifications are snoozed, due reminders wait and show when the
    // snooze ends. With notifications switched off they still show: a
    // reminder is something the user asked for, one message at a time.
    if notifications_muted_until_epoch(state) > 0 {
        return;
    }
    let Some(account) = state.self_mid.borrow().clone() else {
        return;
    };
    let due = reminders::due(
        state.config.borrow().message_reminders(&account),
        now_epoch(),
    );
    if due.is_empty() {
        return;
    }
    for reminder in due {
        // Gone from the settings first, so a failed popup cannot repeat
        // every few seconds.
        let removed = state.config.borrow_mut().remove_message_reminder(
            &state.data_dir,
            &account,
            &reminder.chat_mid,
            &reminder.message_id,
        );
        if let Err(error) = removed {
            tracing::warn!(%error, "could not clear a due message reminder");
            if let Some(list) = state
                .config
                .borrow_mut()
                .message_reminders
                .get_mut(&account)
            {
                reminders::remove(list, &reminder.chat_mid, &reminder.message_id);
            }
        }
        show(state, &account, &reminder);
    }
    sync_due(state);
}

fn notification_body(state: &AppState, reminder: &MessageReminder) -> String {
    // Message notifications show the text too.
    let Some(message) = find_message(state, &reminder.message_id) else {
        return crate::i18n::t("remind_notification_body");
    };
    // Never show the text of a message unsent since the reminder was set.
    let message = unsend::masked(state, &message);
    if message.content_type == "UNSENT" {
        return crate::i18n::t("remind_notification_body");
    }
    let text = preview_body_ui(&message);
    if text.trim().is_empty() {
        return crate::i18n::t("remind_notification_body");
    }
    let sender = if message.mine {
        crate::i18n::t("you")
    } else {
        message_senders::name(state, &message.from)
    };
    format!("{sender}: {text}")
}

fn show(state: &AppState, account: &str, reminder: &MessageReminder) {
    let (chat_name, avatar) = state
        .chats
        .borrow()
        .iter()
        .find(|chat| chat.mid == reminder.chat_mid)
        .map(|chat| (chat.name.clone(), chat.avatar_path.clone()))
        .unwrap_or_else(|| ("LINE".into(), None));
    let title = crate::i18n::tf("remind_notification_title", &[("chat", &chat_name)]);
    let body = notification_body(state, reminder);
    let order = NEXT_TOKEN.with(|next| {
        let order = next.get();
        next.set(order + 1);
        order
    });
    let token = format!("{TOKEN_PREFIX}{}-{order}", std::process::id());
    let ticket = crate::desktop_notify::show_chat_notification(
        &ChatNotification {
            title: &title,
            body: &body,
            avatar_path: avatar.as_deref(),
            image_path: None,
            reply_token: Some(&token),
            allow_reply: false,
            suppress_sound: false,
            sticker: false,
            replace: None,
        },
        state.tray_tx.clone(),
    );
    let ticket = match ticket {
        Ok(ticket) => Some(ticket),
        Err(error) => {
            tracing::warn!(?error, "reminder notification falls back to GIO");
            let notification = gio::Notification::new(&title);
            notification.set_body(Some(&body));
            notification.set_priority(gio::NotificationPriority::High);
            notification.set_default_action_and_target_value(
                "app.open-notification",
                Some(&token.to_variant()),
            );
            notification.set_icon(&gio::ThemedIcon::new("line-gtk"));
            state.app.send_notification(Some(&token), &notification);
            None
        }
    };
    SHOWN.with(|shown| {
        let mut shown = shown.borrow_mut();
        while shown.len() >= MAX_SHOWN {
            let Some(oldest) = shown
                .iter()
                .min_by_key(|(_, entry)| entry.order)
                .map(|(token, _)| token.clone())
            else {
                break;
            };
            shown.remove(&oldest);
        }
        shown.insert(
            token,
            Shown {
                account: account.into(),
                chat_mid: reminder.chat_mid.clone(),
                message_id: reminder.message_id.clone(),
                _ticket: ticket,
                order,
            },
        );
    });
}

pub(super) fn is_token(token: &str) -> bool {
    token.starts_with(TOKEN_PREFIX)
}

/// A click on a reminder notification.
pub(super) fn open(state: &AppState, token: &str) {
    let shown = SHOWN.with(|shown| shown.borrow_mut().remove(token));
    present_main_window(state);
    let Some(shown) = shown else {
        return;
    };
    state.app.withdraw_notification(token);
    if !*state.session_ready.borrow() {
        toast(state, &crate::i18n::t("still_restoring"));
        return;
    }
    if state.self_mid.borrow().as_deref() != Some(shown.account.as_str()) {
        toast(state, &crate::i18n::t("remind_other_account"));
        return;
    }
    history::jump_to_search_message(state, &shown.chat_mid, &shown.message_id);
}

/// The notification closed without a click.
pub(super) fn retire(token: &str) {
    SHOWN.with(|shown| shown.borrow_mut().remove(token));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(id: &str, content_type: &str) -> MessageInfo {
        serde_json::from_value(serde_json::json!({
            "id": id,
            "contentType": content_type,
            "text": "hello",
        }))
        .unwrap()
    }

    #[test]
    fn only_sent_messages_can_have_a_reminder() {
        assert!(eligible(&message("1001", "NONE")));
        assert!(eligible(&message("1001", "IMAGE")));
        assert!(!eligible(&message("local-1", "NONE")));
        assert!(!eligible(&message("0", "NONE")));
        assert!(!eligible(&message("1001", "UNSENT")));
    }

    #[test]
    fn reminder_tokens_are_told_apart_from_message_tokens() {
        assert!(is_token("reminder:12-1"));
        assert!(!is_token("12-345-1"));
    }

    #[test]
    #[ignore = "requires a GTK display; run with --ignored --test-threads=1"]
    fn fixture_menu_offers_three_times_and_cancel_once_set() {
        libadwaita::init().unwrap();
        DUE.with(|due| due.borrow_mut().clear());
        let menu = gio::Menu::new();
        append_menu(&menu, &message("4242", "NONE"));
        let section = menu
            .item_link(0, "section")
            .and_downcast::<gio::Menu>()
            .unwrap();
        let submenu = section
            .item_link(0, "submenu")
            .and_downcast::<gio::Menu>()
            .unwrap();
        assert_eq!(submenu.n_items(), 1);
        let choices = submenu
            .item_link(0, "section")
            .and_downcast::<gio::Menu>()
            .unwrap();
        assert_eq!(choices.n_items(), 3);

        DUE.with(|due| {
            due.borrow_mut().insert("4242".into(), now_epoch() + 3600);
        });
        refresh_menus("4242");
        assert_eq!(submenu.n_items(), 2);
        DUE.with(|due| due.borrow_mut().clear());
        refresh_menus("4242");
        assert_eq!(submenu.n_items(), 1);
    }
}
