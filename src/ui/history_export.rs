//! "Export history": writes the history saved on this machine for one chat to
//! a plain text file, in the layout of LINE's own "Save chat history" export:
//! a line per day, then `time<TAB>sender<TAB>text` for each message. Media is
//! written as a placeholder such as `[Photo]`; nothing is downloaded and
//! nothing is fetched from LINE, so older messages that were never saved here
//! are not in the file. The dialog says so before anything is written.

use super::*;

const ACTION: &str = "export-history";

pub(super) struct ExportUi {
    dialog: glib::WeakRef<libadwaita::AlertDialog>,
    account: String,
    chat_mid: String,
    chat_name: String,
    messages: RefCell<Vec<MessageInfo>>,
}

pub(super) fn wire(state: &AppState) {
    let action = gio::SimpleAction::new(ACTION, None);
    let s = state.clone();
    action.connect_activate(move |_, _| {
        if s.stack.visible_child_name().as_deref() == Some("shell")
            && s.window.visible_dialog().is_none()
        {
            open(&s);
        }
    });
    state.window.add_action(&action);
}

fn open(state: &AppState) {
    let Some(chat_mid) = state.current_chat.borrow().clone() else {
        toast(state, &crate::i18n::t("select_chat"));
        return;
    };
    if !*state.session_ready.borrow() {
        toast(state, &crate::i18n::t("still_restoring"));
        return;
    }
    let Some(account) = state.self_mid.borrow().clone() else {
        return;
    };
    let chat_name = peer_display_name(state, &chat_mid);
    let dialog = libadwaita::AlertDialog::new(
        Some(&crate::i18n::t("history_export_title")),
        Some(&crate::i18n::t("history_export_reading")),
    );
    dialog.add_response("cancel", &crate::i18n::t("cancel"));
    dialog.add_response("save", &crate::i18n::t("history_export_save"));
    dialog.set_response_appearance("save", libadwaita::ResponseAppearance::Suggested);
    dialog.set_response_enabled("save", false);
    dialog.set_default_response(Some("save"));
    dialog.set_close_response("cancel");
    let ui = Rc::new(ExportUi {
        dialog: dialog.downgrade(),
        account,
        chat_mid: chat_mid.clone(),
        chat_name,
        messages: RefCell::new(Vec::new()),
    });
    let s = state.clone();
    // The dialog owns the export; closing it drops what was read.
    let owned = ui.clone();
    dialog.connect_response(None, move |_, response| {
        if response == "save" {
            choose_file(&s, &owned);
        }
    });
    match state.sidecar.request(
        "export_chat_history",
        Some(serde_json::json!({ "chatMid": chat_mid })),
    ) {
        Ok(id) => {
            state.pending.borrow_mut().insert(
                id,
                Pending::HistoryExport {
                    ui: Rc::downgrade(&ui),
                },
            );
        }
        Err(_) => dialog.set_body(&crate::i18n::t("history_export_failed")),
    }
    dialog.present(Some(&state.window));
}

pub(super) fn response(state: &AppState, ui: &Rc<ExportUi>, ok: bool, result: &serde_json::Value) {
    let Some(dialog) = ui.dialog.upgrade() else {
        return;
    };
    if state.self_mid.borrow().as_deref() != Some(ui.account.as_str()) {
        dialog.close();
        return;
    }
    let messages = (ok && result["chatMid"].as_str() == Some(ui.chat_mid.as_str()))
        .then(|| serde_json::from_value::<Vec<MessageInfo>>(result["messages"].clone()).ok())
        .flatten();
    let Some(messages) = messages else {
        dialog.set_body(&crate::i18n::t("history_export_failed"));
        return;
    };
    let span = (
        messages.iter().find_map(|m| day_key(m.created_time)),
        messages.iter().rev().find_map(|m| day_key(m.created_time)),
    );
    let body = match span {
        _ if messages.is_empty() => {
            crate::i18n::tf("history_export_empty", &[("chat", &ui.chat_name)])
        }
        (Some(first), Some(last)) => crate::i18n::tf(
            "history_export_ready",
            &[
                ("n", &messages.len().to_string()),
                ("chat", &ui.chat_name),
                ("from", &day_label(first)),
                ("to", &day_label(last)),
            ],
        ),
        _ => crate::i18n::tf(
            "history_export_ready_undated",
            &[("n", &messages.len().to_string()), ("chat", &ui.chat_name)],
        ),
    };
    dialog.set_body(&body);
    dialog.set_response_enabled("save", !messages.is_empty());
    *ui.messages.borrow_mut() = messages;
}

fn choose_file(state: &AppState, ui: &Rc<ExportUi>) {
    let filter = gtk::FileFilter::new();
    filter.set_name(Some(&crate::i18n::t("history_export_filter")));
    filter.add_mime_type("text/plain");
    filter.add_suffix("txt");
    let filters = gio::ListStore::new::<gtk::FileFilter>();
    filters.append(&filter);
    let dialog = gtk::FileDialog::builder()
        .title(crate::i18n::t("history_export_title"))
        .modal(true)
        .initial_name(file_name(&ui.chat_name, chrono::Local::now().date_naive()))
        .filters(&filters)
        .default_filter(&filter)
        .build();
    let folder = state.config.borrow().download_dir_for("FILE");
    if folder.is_dir() {
        dialog.set_initial_folder(Some(&gio::File::for_path(&folder)));
    }
    let s = state.clone();
    let ui = ui.clone();
    dialog.save(
        Some(&state.window),
        None::<&gio::Cancellable>,
        move |result| {
            let Ok(file) = result else {
                return;
            };
            let Some(dest) = file.path() else {
                toast(&s, &crate::i18n::t("history_export_write_failed"));
                return;
            };
            if s.self_mid.borrow().as_deref() != Some(ui.account.as_str()) {
                return;
            }
            let text = render(&s, &ui);
            let count = ui.messages.borrow().len();
            let s = s.clone();
            glib::spawn_future_local(async move {
                let path = dest.display().to_string();
                match gio::spawn_blocking(move || write_file(&dest, &text)).await {
                    Ok(Ok(())) => toast(
                        &s,
                        &crate::i18n::tf(
                            "history_export_saved",
                            &[("n", &count.to_string()), ("path", &path)],
                        ),
                    ),
                    _ => toast(&s, &crate::i18n::t("history_export_write_failed")),
                }
            });
        },
    );
}

/// Replace the file in one step, so a failed write never leaves half a file.
fn write_file(dest: &std::path::Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    let dir = dest
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or(std::path::Path::new("."));
    let name = dest
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "history.txt".into());
    let temp = dir.join(format!(".{name}.{}.part", std::process::id()));
    let result = (|| {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        std::fs::rename(&temp, dest)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    result
}

/// The local calendar day of a LINE timestamp (ms or s), if it has one.
fn day_key(ts_ms: i64) -> Option<chrono::NaiveDate> {
    let secs = if ts_ms > 1_000_000_000_000 {
        ts_ms / 1000
    } else {
        ts_ms
    };
    if secs <= 0 {
        return None;
    }
    chrono::DateTime::from_timestamp(secs, 0).map(|d| d.with_timezone(&chrono::Local).date_naive())
}

fn day_label(day: chrono::NaiveDate) -> String {
    day.format(&crate::i18n::t("date_format")).to_string()
}

/// A suggested file name: the chat's name and today's date.
pub(super) fn file_name(chat_name: &str, today: chrono::NaiveDate) -> String {
    let name: String = chat_name
        .chars()
        .map(|c| if c == '/' || c.is_control() { ' ' } else { c })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let name: String = name.trim_start_matches('.').chars().take(80).collect();
    let name = name.trim();
    let name = if name.is_empty() { "LINE" } else { name };
    format!("{name} - {}.txt", today.format("%Y-%m-%d"))
}

/// One message as the file writes it.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Line {
    pub day: Option<chrono::NaiveDate>,
    pub clock: String,
    pub sender: String,
    pub text: String,
}

fn render(state: &AppState, ui: &ExportUi) -> String {
    let unsent = state.unsent_ids.borrow();
    let lines: Vec<Line> = ui
        .messages
        .borrow()
        .iter()
        .map(|message| {
            let gone = unsent.contains(&(ui.account.clone(), message.id.clone()));
            let (sender, text) = describe(state, message, gone);
            Line {
                day: day_key(message.created_time),
                clock: messages::format_msg_time(message.created_time),
                sender,
                text,
            }
        })
        .collect();
    let now = chrono::Local::now();
    let saved = format!(
        "{} {}",
        day_label(now.date_naive()),
        now.format(&crate::i18n::t("time_format"))
    );
    let header = [
        crate::i18n::tf("history_export_heading", &[("chat", &ui.chat_name)]),
        crate::i18n::tf("history_export_saved_at", &[("time", &saved)]),
        crate::i18n::tf("history_export_note", &[("n", &lines.len().to_string())]),
    ];
    format_history(&header, &lines, &crate::i18n::t("date_format"))
}

/// The sender column and the text column of one message.
fn describe(state: &AppState, message: &MessageInfo, unsent: bool) -> (String, String) {
    if let Some(event) = &message.chat_event {
        return (String::new(), chat_events::text(state, event));
    }
    let sender = if message.mine {
        let me = state.self_display_name.borrow().trim().to_string();
        if me.is_empty() {
            crate::i18n::t("you")
        } else {
            me
        }
    } else {
        message_senders::name(state, &message.from)
    };
    let call = call_history::history_preview(message);
    (sender, message_text(message, unsent, call))
}

fn tag(label: &str, detail: &str) -> String {
    let detail = detail.trim();
    if detail.is_empty() {
        format!("[{label}]")
    } else {
        format!("[{label}] {detail}")
    }
}

/// Text the sidecar puts in place of a missing body, such as `[Image]`.
fn is_placeholder(text: &str, content_type: &str) -> bool {
    let text = text.trim();
    text.is_empty()
        || matches!(text, "[Image]" | "[Video]" | "[Sticker]" | "[Flex message]")
        || text.eq_ignore_ascii_case(&format!("[{content_type}]"))
}

/// What the text column says for a message; `call` is the call record's own
/// description, when there is one.
pub(super) fn message_text(message: &MessageInfo, unsent: bool, call: Option<String>) -> String {
    let t = crate::i18n::t;
    let kind = message.content_type.to_ascii_uppercase();
    if unsent || kind == "UNSENT" {
        return tag(&t("message_unsent"), "");
    }
    if message.decryption_failed {
        return tag(&t("history_export_encrypted"), "");
    }
    let text = message.text.trim();
    let caption = if is_placeholder(text, &kind) {
        ""
    } else {
        text
    };
    match kind.as_str() {
        "IMAGE" => tag(&t("preview_photo"), caption),
        "VIDEO" => tag(&t("preview_video"), caption),
        "STICKER" => tag(&t("preview_sticker"), ""),
        "AUDIO" => tag(&t("voice_message"), ""),
        "FILE" => tag(
            &t("preview_file"),
            message.file_name.as_deref().unwrap_or(caption),
        ),
        "LOCATION" => {
            let place = message.location.as_ref().map_or_else(String::new, |place| {
                [place.title.trim(), place.address.trim()]
                    .into_iter()
                    .filter(|part| !part.is_empty())
                    .collect::<Vec<_>>()
                    .join(", ")
            });
            tag(
                &t("location"),
                if place.is_empty() {
                    caption
                } else {
                    place.as_str()
                },
            )
        }
        "CALL" => tag(&call.unwrap_or_else(|| t("history_export_call")), ""),
        "FLEX" => {
            let alt = message
                .flex
                .as_ref()
                .map(|flex| flex.alt_text.trim())
                .filter(|alt| !alt.is_empty())
                .unwrap_or(caption);
            tag(&t("preview_flex"), alt)
        }
        _ if !caption.is_empty() => text.replace("\r\n", "\n"),
        _ => tag(&t("preview_message"), ""),
    }
}

/// LINE's export layout: a header, then each day under its date, one message
/// per line. A message that spans lines is quoted, with `"` doubled, as LINE
/// does, so every message still starts on its own line.
pub(super) fn format_history(header: &[String], lines: &[Line], date_format: &str) -> String {
    let mut out = String::new();
    for line in header {
        out.push_str(line);
        out.push('\n');
    }
    let mut day = None;
    for line in lines {
        if line.day.is_some() && line.day != day {
            day = line.day;
            out.push('\n');
            if let Some(day) = day {
                out.push_str(&day.format(date_format).to_string());
            }
            out.push('\n');
        }
        let one_line = |text: &str| text.replace(['\t', '\n', '\r'], " ");
        let text = if line.text.contains('\n') {
            format!("\"{}\"", line.text.replace('\t', " ").replace('"', "\"\""))
        } else {
            one_line(&line.text)
        };
        out.push_str(&format!(
            "{}\t{}\t{}\n",
            line.clock,
            one_line(&line.sender),
            text
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(d: u32) -> Option<chrono::NaiveDate> {
        chrono::NaiveDate::from_ymd_opt(2026, 12, d)
    }

    fn line(d: u32, clock: &str, sender: &str, text: &str) -> Line {
        Line {
            day: day(d),
            clock: clock.into(),
            sender: sender.into(),
            text: text.into(),
        }
    }

    #[test]
    fn days_head_their_messages_and_multiline_text_is_quoted() {
        let header = ["Chat".to_string(), "Saved".to_string()];
        let text = format_history(
            &header,
            &[
                line(21, "09:15", "An", "hello"),
                line(21, "09:16", "Me\tx", "two\nlines \"quoted\""),
                line(22, "08:00", "", "An joined"),
            ],
            "%d/%m/%Y",
        );
        assert_eq!(
            text,
            "Chat\nSaved\n\n21/12/2026\n09:15\tAn\thello\n\
             09:16\tMe x\t\"two\nlines \"\"quoted\"\"\"\n\n22/12/2026\n08:00\t\tAn joined\n"
        );
    }

    #[test]
    fn tabs_in_one_line_text_never_add_a_column() {
        let text = format_history(&[], &[line(1, "1:00", "A", "a\tb")], "%d");
        assert_eq!(text, "\n01\n1:00\tA\ta b\n");
    }

    fn message(kind: &str, text: &str) -> MessageInfo {
        serde_json::from_value(serde_json::json!({
            "id": "1", "contentType": kind, "text": text,
        }))
        .unwrap()
    }

    #[test]
    fn media_is_written_as_a_placeholder() {
        let t = crate::i18n::t;
        assert_eq!(
            message_text(&message("IMAGE", "[Image]"), false, None),
            format!("[{}]", t("preview_photo"))
        );
        assert_eq!(
            message_text(&message("STICKER", "[Sticker]"), false, None),
            format!("[{}]", t("preview_sticker"))
        );
        let mut file = message("FILE", "[FILE]");
        file.file_name = Some("report.pdf".into());
        assert_eq!(
            message_text(&file, false, None),
            format!("[{}] report.pdf", t("preview_file"))
        );
        assert_eq!(
            message_text(
                &message("CALL", ""),
                false,
                Some("Voice call · 1:02".into())
            ),
            "[Voice call · 1:02]"
        );
    }

    #[test]
    fn text_unsent_and_undecryptable_messages() {
        let t = crate::i18n::t;
        assert_eq!(
            message_text(&message("NONE", "hi\r\nthere"), false, None),
            "hi\nthere"
        );
        assert_eq!(
            message_text(&message("NONE", "hi"), true, None),
            format!("[{}]", t("message_unsent"))
        );
        let mut locked = message("NONE", "");
        locked.decryption_failed = true;
        assert_eq!(
            message_text(&locked, false, None),
            format!("[{}]", t("history_export_encrypted"))
        );
    }

    #[test]
    fn file_names_are_safe_and_dated() {
        let today = chrono::NaiveDate::from_ymd_opt(2026, 12, 28).unwrap();
        assert_eq!(
            file_name("Nhóm / bạn\n", today),
            "Nhóm bạn - 2026-12-28.txt"
        );
        assert_eq!(file_name("..", today), "LINE - 2026-12-28.txt");
        assert_eq!(file_name(&"a".repeat(200), today).len(), 80 + 17);
    }
}
