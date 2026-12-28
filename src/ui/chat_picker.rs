//! A searchable list of chats to pick one from, shared by "Open with LINE
//! GTK" and forwarding a message.

use super::*;

/// Show at most this many chats; searching narrows the rest.
const PICKER_LIMIT: usize = 200;

/// Presents the picker. `choose` gets the picked chat, the dialog and a line
/// inside the dialog for anything the user needs to know (a toast would sit
/// behind the dialog). The caller closes the dialog once it is done.
pub(super) fn open(
    state: &AppState,
    title_text: &str,
    subtitle: &str,
    choose: impl Fn(&str, &libadwaita::Dialog, &gtk::Label) + 'static,
) {
    let title = libadwaita::WindowTitle::new(title_text, subtitle);
    let header = libadwaita::HeaderBar::new();
    header.set_title_widget(Some(&title));

    let entry = gtk::SearchEntry::builder()
        .placeholder_text(crate::i18n::t("search_chats"))
        .hexpand(true)
        .margin_start(12)
        .margin_end(12)
        .margin_bottom(6)
        .build();
    entry.update_property(&[gtk::accessible::Property::Label(&crate::i18n::t(
        "search_chats",
    ))]);

    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["navigation-sidebar"])
        .build();
    let empty = gtk::Label::builder()
        .label(crate::i18n::t("chat_filter_empty"))
        .wrap(true)
        .vexpand(true)
        .css_classes(["dim-label"])
        .build();
    let notice = gtk::Label::builder()
        .wrap(true)
        .visible(false)
        .margin_start(12)
        .margin_end(12)
        .margin_bottom(6)
        .css_classes(["caption", "warning"])
        .build();
    let stack = gtk::Stack::new();
    stack.add_named(
        &gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .child(&list)
            .build(),
        Some("list"),
    );
    stack.add_named(&empty, Some("empty"));

    let toolbar = libadwaita::ToolbarView::new();
    toolbar.add_top_bar(&header);
    toolbar.add_top_bar(&entry);
    toolbar.add_top_bar(&notice);
    toolbar.set_content(Some(&stack));

    let dialog = libadwaita::Dialog::builder()
        .title(title_text)
        .content_width(420)
        .content_height(560)
        .child(&toolbar)
        .build();
    entry.set_key_capture_widget(Some(&dialog));

    let mids: Rc<RefCell<Vec<String>>> = Rc::default();
    let fill = {
        let s = state.clone();
        let list = list.clone();
        let stack = stack.clone();
        let mids = mids.clone();
        move |query: &str| {
            let query = query.trim().to_lowercase();
            while let Some(child) = list.first_child() {
                list.remove(&child);
            }
            let chats: Vec<ChatInfo> = s
                .chats
                .borrow()
                .iter()
                .filter(|chat| {
                    !hidden_chats::is_hidden(&s, &chat.mid)
                        && chat_filter::matches_search(chat, &query)
                })
                .take(PICKER_LIMIT)
                .cloned()
                .collect();
            for chat in &chats {
                list.append(&chat_row(&s, chat));
            }
            *mids.borrow_mut() = chats.into_iter().map(|chat| chat.mid).collect();
            stack.set_visible_child_name(if mids.borrow().is_empty() {
                "empty"
            } else {
                "list"
            });
        }
    };
    fill("");
    let fill = Rc::new(fill);
    {
        let fill = fill.clone();
        entry.connect_search_changed(move |entry| fill(&entry.text()));
    }
    let choose = Rc::new(choose);
    {
        let choose = choose.clone();
        let mids = mids.clone();
        let notice = notice.clone();
        let weak = dialog.downgrade();
        list.connect_row_activated(move |_, row| {
            let mid = mids.borrow().get(row.index() as usize).cloned();
            if let (Some(mid), Some(dialog)) = (mid, weak.upgrade()) {
                choose(&mid, &dialog, &notice);
            }
        });
    }
    {
        let mids = mids.clone();
        let notice = notice.clone();
        let weak = dialog.downgrade();
        entry.connect_activate(move |_| {
            let mid = mids.borrow().first().cloned();
            if let (Some(mid), Some(dialog)) = (mid, weak.upgrade()) {
                choose(&mid, &dialog, &notice);
            }
        });
    }

    dialog.present(Some(&state.window));
    entry.grab_focus();
}

fn chat_row(state: &AppState, chat: &ChatInfo) -> gtk::ListBoxRow {
    let avatar = libadwaita::Avatar::new(32, Some(chat.name.trim()), true);
    if let Some(picture) = state.chat_avatars.borrow().get(&chat.mid) {
        avatar.set_custom_image(picture.paintable().as_ref());
    }
    let name = gtk::Label::builder()
        .label(chat.name.as_str())
        .xalign(0.0)
        .hexpand(true)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .build();
    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(10)
        .margin_top(4)
        .margin_bottom(4)
        .build();
    content.append(&avatar);
    content.append(&name);
    let row = gtk::ListBoxRow::builder().child(&content).build();
    row.update_property(&[gtk::accessible::Property::Label(&chat.name)]);
    row
}

/// Opens the picked chat exactly as a click in the sidebar would, and returns
/// its name once it is the current chat. When opening is refused, the reason
/// goes in `notice` or the picker simply stays, so the user can retry.
pub(super) fn open_chat(state: &AppState, mid: &str, notice: &gtk::Label) -> Option<String> {
    // Mirrors the check in `open_chat`, whose own toast would be hidden here.
    if !*state.session_ready.borrow() && !cache_boot::active(state) {
        notice.set_text(&crate::i18n::t("still_restoring"));
        notice.set_visible(true);
        return None;
    }
    let index = state
        .chats
        .borrow()
        .iter()
        .position(|chat| chat.mid == mid)?;
    let name = state.chats.borrow()[index].name.clone();
    if let Some(row) = state.chat_list.row_at_index(index as i32) {
        state.chat_list.emit_by_name::<()>("row-activated", &[&row]);
        if row.is_visible() {
            state.chat_list.select_row(Some(&row));
        }
    }
    if state.current_chat.borrow().as_deref() != Some(mid) {
        return None;
    }
    Some(name)
}
