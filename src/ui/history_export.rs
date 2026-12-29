//! "Export history": writes the history saved on this machine for one chat to
//! a plain text file, in the layout of LINE's own "Save chat history" export
//! (a line per day, then `time<TAB>sender<TAB>text` for each message), or to a
//! CSV file for spreadsheets. Media is written as a placeholder such as
//! `[Photo]` (in CSV, as its type); nothing is downloaded and
//! nothing is fetched from LINE, not even sender names, so older messages that
//! were never saved here are not in the file and a sender this machine never
//! learned a name for is written by the end of their ID. The dialog says so
//! before anything is written. The file is built and written off the UI
//! thread, readable only by the user.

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
    dialog.add_response("csv", &crate::i18n::t("history_export_save_csv"));
    dialog.add_response("save", &crate::i18n::t("history_export_save"));
    dialog.set_response_appearance("save", libadwaita::ResponseAppearance::Suggested);
    dialog.set_response_enabled("csv", false);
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
    dialog.connect_response(None, move |_, response| match response {
        "save" => choose_file(&s, &owned, Format::Text),
        "csv" => choose_file(&s, &owned, Format::Csv),
        _ => {}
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
    if ui.dialog.upgrade().is_none() {
        return;
    }
    if !(ok && result["chatMid"].as_str() == Some(ui.chat_mid.as_str())) {
        if let Some(dialog) = ui.dialog.upgrade() {
            dialog.set_body(&crate::i18n::t("history_export_failed"));
        }
        return;
    }
    // Names the sidecar already knew locally; names learned since win.
    if let Some(names) = result["names"].as_object() {
        let mut known = state.sender_names.borrow_mut();
        for (mid, name) in names {
            if let Some(name) = name.as_str().filter(|name| !name.trim().is_empty()) {
                known
                    .entry(mid.clone())
                    .or_insert_with(|| name.trim().to_string());
            }
        }
    }
    // A long history takes a while to decode: do it off the UI thread.
    let raw = result["messages"].clone();
    let s = state.clone();
    let ui = ui.clone();
    glib::spawn_future_local(async move {
        let messages =
            gio::spawn_blocking(move || serde_json::from_value::<Vec<MessageInfo>>(raw).ok())
                .await
                .ok()
                .flatten();
        loaded(&s, &ui, messages);
    });
}

fn loaded(state: &AppState, ui: &Rc<ExportUi>, messages: Option<Vec<MessageInfo>>) {
    let Some(dialog) = ui.dialog.upgrade() else {
        return;
    };
    if state.self_mid.borrow().as_deref() != Some(ui.account.as_str()) {
        dialog.close();
        return;
    }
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
    dialog.set_response_enabled("csv", !messages.is_empty());
    dialog.set_response_enabled("save", !messages.is_empty());
    *ui.messages.borrow_mut() = messages;
}

fn choose_file(state: &AppState, ui: &Rc<ExportUi>, format: Format) {
    let filter = gtk::FileFilter::new();
    filter.set_name(Some(&crate::i18n::t(format.filter_key())));
    filter.add_mime_type(format.mime_type());
    filter.add_suffix(format.extension());
    let filters = gio::ListStore::new::<gtk::FileFilter>();
    filters.append(&filter);
    let dialog = gtk::FileDialog::builder()
        .title(crate::i18n::t("history_export_title"))
        .modal(true)
        .initial_name(file_name(
            &ui.chat_name,
            chrono::Local::now().date_naive(),
            format,
        ))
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
            // Names and labels come from the UI state; the file itself is
            // put together and written off the UI thread.
            let job = prepare(&s, &ui, format);
            let count = job.lines.len();
            let s = s.clone();
            glib::spawn_future_local(async move {
                let path = dest.display().to_string();
                match gio::spawn_blocking(move || write_file(&dest, &job.render())).await {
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
/// The file is readable only by the user: it holds private conversations.
fn write_file(dest: &std::path::Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let dir = dest
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or(std::path::Path::new("."));
    let name = dest
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "history".into());
    let temp = dir.join(format!(".{name}.{}.part", std::process::id()));
    let result = (|| {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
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

/// The local time of a LINE timestamp in ms (cached messages may use s).
fn local_message_time(timestamp: i64) -> Option<chrono::DateTime<chrono::Local>> {
    if timestamp <= 0 {
        return None;
    }
    let time = if timestamp > 1_000_000_000_000 {
        chrono::DateTime::from_timestamp_millis(timestamp)
    } else {
        chrono::DateTime::from_timestamp(timestamp, 0)
    };
    time.map(|time| time.with_timezone(&chrono::Local))
}

/// The local calendar day of a LINE timestamp, if it has one.
fn day_key(timestamp: i64) -> Option<chrono::NaiveDate> {
    local_message_time(timestamp).map(|time| time.date_naive())
}

fn day_label(day: chrono::NaiveDate) -> String {
    day.format(&crate::i18n::t("date_format")).to_string()
}

/// The two kinds of file an export can write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Format {
    /// LINE's own text layout; the default.
    Text,
    /// One row per message, for spreadsheets.
    Csv,
}

impl Format {
    fn extension(self) -> &'static str {
        match self {
            Self::Text => "txt",
            Self::Csv => "csv",
        }
    }

    fn mime_type(self) -> &'static str {
        match self {
            Self::Text => "text/plain",
            Self::Csv => "text/csv",
        }
    }

    fn filter_key(self) -> &'static str {
        match self {
            Self::Text => "history_export_filter",
            Self::Csv => "history_export_filter_csv",
        }
    }
}

/// A suggested file name: the chat's name and today's date.
pub(super) fn file_name(chat_name: &str, today: chrono::NaiveDate, format: Format) -> String {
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
    format!(
        "{name} - {}.{}",
        today.format("%Y-%m-%d"),
        format.extension()
    )
}

/// What a message holds, before it is written in either format.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Part {
    /// The kind of message, such as "Photo"; for plain text, "Message".
    pub kind: String,
    /// The text, file name, place or description; may be empty.
    pub detail: String,
    /// Plain text: written as is rather than as `[kind] detail`.
    pub plain: bool,
}

impl Part {
    fn tagged(kind: String, detail: &str) -> Self {
        Self {
            kind,
            detail: detail.trim().to_string(),
            plain: false,
        }
    }

    /// The text column of the .txt layout.
    pub fn text(&self) -> String {
        if self.plain {
            self.detail.clone()
        } else if self.detail.is_empty() {
            format!("[{}]", self.kind)
        } else {
            format!("[{}] {}", self.kind, self.detail)
        }
    }
}

/// One message as the file writes it.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Line {
    /// Local time the message was sent.
    pub at: Option<chrono::NaiveDateTime>,
    /// That time in the interface's clock format.
    pub clock: String,
    pub sender: String,
    pub part: Part,
}

/// Everything a file needs, gathered on the UI thread.
struct Job {
    format: Format,
    header: Vec<String>,
    date_format: String,
    lines: Vec<Line>,
}

impl Job {
    fn render(&self) -> String {
        match self.format {
            Format::Csv => format_csv(&self.header, &self.lines),
            Format::Text => format_history(&self.header, &self.lines, &self.date_format),
        }
    }
}

fn prepare(state: &AppState, ui: &ExportUi, format: Format) -> Job {
    let unsent = state.unsent_ids.borrow();
    let mut senders: HashMap<String, String> = HashMap::new();
    let lines: Vec<Line> = ui
        .messages
        .borrow()
        .iter()
        .map(|message| {
            let gone = unsent.contains(&(ui.account.clone(), message.id.clone()));
            let (sender, part) = describe(state, message, gone, &mut senders);
            Line {
                at: local_message_time(message.created_time).map(|time| time.naive_local()),
                clock: messages::format_msg_time(message.created_time),
                sender,
                part,
            }
        })
        .collect();
    let date_format = crate::i18n::t("date_format");
    if format == Format::Csv {
        let header = [
            "history_export_csv_date",
            "history_export_csv_time",
            "history_export_csv_sender",
            "history_export_csv_type",
            "history_export_csv_content",
        ]
        .map(crate::i18n::t)
        .to_vec();
        return Job {
            format,
            header,
            date_format,
            lines,
        };
    }
    let now = chrono::Local::now();
    let saved = format!(
        "{} {}",
        day_label(now.date_naive()),
        now.format(&crate::i18n::t("time_format"))
    );
    let header = vec![
        crate::i18n::tf("history_export_heading", &[("chat", &ui.chat_name)]),
        crate::i18n::tf("history_export_saved_at", &[("time", &saved)]),
        crate::i18n::tf("history_export_note", &[("n", &lines.len().to_string())]),
    ];
    Job {
        format,
        header,
        date_format,
        lines,
    }
}

/// The sender column and the contents of one message.
fn describe(
    state: &AppState,
    message: &MessageInfo,
    unsent: bool,
    senders: &mut HashMap<String, String>,
) -> (String, Part) {
    if let Some(event) = &message.chat_event {
        let part = Part {
            kind: crate::i18n::t("history_export_event"),
            detail: chat_events::text(state, event),
            plain: true,
        };
        return (String::new(), part);
    }
    let sender = if message.mine {
        let me = state.self_display_name.borrow().trim().to_string();
        if me.is_empty() {
            crate::i18n::t("you")
        } else {
            me
        }
    } else {
        senders
            .entry(message.from.clone())
            .or_insert_with(|| message_senders::name(state, &message.from))
            .clone()
    };
    let call = call_history::history_preview(message);
    (sender, message_part(message, unsent, call))
}

/// Text the sidecar puts in place of a missing body, such as `[Image]`.
fn is_placeholder(text: &str, content_type: &str) -> bool {
    let text = text.trim();
    text.is_empty()
        || matches!(text, "[Image]" | "[Video]" | "[Sticker]" | "[Flex message]")
        || text.eq_ignore_ascii_case(&format!("[{content_type}]"))
}

/// What a message holds; `call` is the call record's own description, when
/// there is one.
pub(super) fn message_part(message: &MessageInfo, unsent: bool, call: Option<String>) -> Part {
    let t = crate::i18n::t;
    let kind = message.content_type.to_ascii_uppercase();
    if unsent || kind == "UNSENT" {
        return Part::tagged(t("message_unsent"), "");
    }
    if message.decryption_failed {
        return Part::tagged(t("history_export_encrypted"), "");
    }
    let text = message.text.trim();
    let caption = if is_placeholder(text, &kind) {
        ""
    } else {
        text
    };
    match kind.as_str() {
        "IMAGE" => Part::tagged(t("preview_photo"), caption),
        "VIDEO" => Part::tagged(t("preview_video"), caption),
        "STICKER" => Part::tagged(t("preview_sticker"), ""),
        "AUDIO" => Part::tagged(t("voice_message"), ""),
        "FILE" => Part::tagged(
            t("preview_file"),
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
            Part::tagged(
                t("location"),
                if place.is_empty() {
                    caption
                } else {
                    place.as_str()
                },
            )
        }
        "CALL" => Part::tagged(call.unwrap_or_else(|| t("history_export_call")), ""),
        "FLEX" => {
            let alt = message
                .flex
                .as_ref()
                .map(|flex| flex.alt_text.trim())
                .filter(|alt| !alt.is_empty())
                .unwrap_or(caption);
            Part::tagged(t("preview_flex"), alt)
        }
        _ if !caption.is_empty() => Part {
            kind: t("preview_message"),
            detail: text.replace("\r\n", "\n"),
            plain: true,
        },
        _ => Part::tagged(t("preview_message"), ""),
    }
}

/// LINE's export layout: a header, then each day under its date, one message
/// per line. A message that spans lines is quoted, with `"` doubled, as LINE
/// does, so every message still starts on its own line. A one-line message
/// that itself starts with `"` is quoted the same way, so it cannot be read as
/// the start of a quoted one.
pub(super) fn format_history(header: &[String], lines: &[Line], date_format: &str) -> String {
    let mut out = String::new();
    for line in header {
        out.push_str(line);
        out.push('\n');
    }
    let mut day = None;
    for line in lines {
        let this_day = line.at.map(|at| at.date());
        if this_day.is_some() && this_day != day {
            day = this_day;
            out.push('\n');
            if let Some(day) = day {
                out.push_str(&day.format(date_format).to_string());
            }
            out.push('\n');
        }
        let one_line = |text: &str| text.replace(['\t', '\n', '\r'], " ");
        let text = line.part.text();
        let text = if text.contains('\n') || text.starts_with('"') {
            format!("\"{}\"", text.replace('\t', " ").replace('"', "\"\""))
        } else {
            one_line(&text)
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

/// One CSV field. Quoted when it holds a comma, quote or line break, with `"`
/// doubled. Text that a spreadsheet would run as a formula (starting with
/// `=`, `+`, `-`, `@`, a tab or a carriage return) gets a leading `'`, since
/// messages come from other people.
fn csv_field(value: &str) -> String {
    let value = if value.starts_with(['=', '+', '-', '@', '\t', '\r']) {
        format!("'{value}")
    } else {
        value.to_string()
    };
    if value.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value
    }
}

/// One row per message: date (YYYY-MM-DD), time (HH:MM:SS), sender, kind
/// and content, in UTF-8 with a byte-order mark and CRLF rows, which is what
/// Excel needs to show non-Latin text correctly.
pub(super) fn format_csv(header: &[String], lines: &[Line]) -> String {
    let mut out = String::from("\u{feff}");
    let row = |out: &mut String, fields: &[&str]| {
        let fields: Vec<String> = fields.iter().map(|field| csv_field(field)).collect();
        out.push_str(&fields.join(","));
        out.push_str("\r\n");
    };
    let header: Vec<&str> = header.iter().map(String::as_str).collect();
    row(&mut out, &header);
    for line in lines {
        let date = line
            .at
            .map(|at| at.format("%Y-%m-%d").to_string())
            .unwrap_or_default();
        let time = line
            .at
            .map(|at| at.format("%H:%M:%S").to_string())
            .unwrap_or_default();
        row(
            &mut out,
            &[
                date.as_str(),
                time.as_str(),
                line.sender.as_str(),
                line.part.kind.as_str(),
                line.part.detail.as_str(),
            ],
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(d: u32, h: u32, m: u32) -> Option<chrono::NaiveDateTime> {
        chrono::NaiveDate::from_ymd_opt(2026, 12, d).and_then(|day| day.and_hms_opt(h, m, 0))
    }

    fn line(d: u32, clock: &str, sender: &str, part: Part) -> Line {
        let (h, m) = clock.split_once(':').unwrap();
        Line {
            at: at(d, h.parse().unwrap(), m.parse().unwrap()),
            clock: clock.into(),
            sender: sender.into(),
            part,
        }
    }

    fn plain(text: &str) -> Part {
        Part {
            kind: "Message".into(),
            detail: text.into(),
            plain: true,
        }
    }

    #[test]
    fn days_head_their_messages_and_multiline_text_is_quoted() {
        let header = ["Chat".to_string(), "Saved".to_string()];
        let text = format_history(
            &header,
            &[
                line(21, "09:15", "An", plain("hello")),
                line(21, "09:16", "Me\tx", plain("two\nlines \"quoted\"")),
                line(22, "08:00", "", plain("An joined")),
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
    fn one_line_text_starting_with_a_quote_is_quoted() {
        let text = format_history(&[], &[line(1, "1:00", "A", plain("\"hi\" she said"))], "%d");
        assert_eq!(text, "\n01\n1:00\tA\t\"\"\"hi\"\" she said\"\n");
    }

    #[test]
    fn written_files_are_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("lgtk-export-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let dest = dir.join("out.txt");
        std::fs::write(&dest, "old").unwrap();
        std::fs::set_permissions(&dest, std::fs::Permissions::from_mode(0o644)).unwrap();
        write_file(&dest, "new").unwrap();
        assert_eq!(std::fs::read_to_string(&dest).unwrap(), "new");
        let mode = std::fs::metadata(&dest).unwrap().permissions().mode() & 0o777;
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(mode, 0o600);
    }

    #[test]
    fn tabs_in_one_line_text_never_add_a_column() {
        let text = format_history(&[], &[line(1, "1:00", "A", plain("a\tb"))], "%d");
        assert_eq!(text, "\n01\n1:00\tA\ta b\n");
    }

    #[test]
    fn csv_rows_are_quoted_and_open_in_excel() {
        let header = ["Date", "Time", "Sender", "Type", "Content"].map(String::from);
        let photo = Part::tagged("Photo".into(), "");
        let text = format_csv(
            &header,
            &[
                line(21, "09:05", "Lê, An", plain("say \"hi\"\nbye")),
                line(21, "09:06", "Me", photo),
                line(22, "10:00", "@bot", plain("=SUM(A1)")),
            ],
        );
        assert_eq!(
            text,
            "\u{feff}Date,Time,Sender,Type,Content\r\n\
             2026-12-21,09:05:00,\"Lê, An\",Message,\"say \"\"hi\"\"\nbye\"\r\n\
             2026-12-21,09:06:00,Me,Photo,\r\n\
             2026-12-22,10:00:00,'@bot,Message,'=SUM(A1)\r\n"
        );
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
        let photo = message_part(&message("IMAGE", "[Image]"), false, None);
        assert_eq!(photo.text(), format!("[{}]", t("preview_photo")));
        assert_eq!(
            (photo.kind, photo.detail),
            (t("preview_photo"), String::new())
        );
        assert_eq!(
            message_part(&message("STICKER", "[Sticker]"), false, None).text(),
            format!("[{}]", t("preview_sticker"))
        );
        let mut file = message("FILE", "[FILE]");
        file.file_name = Some("report.pdf".into());
        let file = message_part(&file, false, None);
        assert_eq!(file.text(), format!("[{}] report.pdf", t("preview_file")));
        assert_eq!(file.detail, "report.pdf");
        assert_eq!(
            message_part(
                &message("CALL", ""),
                false,
                Some("Voice call · 1:02".into())
            )
            .text(),
            "[Voice call · 1:02]"
        );
    }

    #[test]
    fn text_unsent_and_undecryptable_messages() {
        let t = crate::i18n::t;
        assert_eq!(
            message_part(&message("NONE", "hi\r\nthere"), false, None).text(),
            "hi\nthere"
        );
        assert_eq!(
            message_part(&message("NONE", "hi"), true, None).text(),
            format!("[{}]", t("message_unsent"))
        );
        let mut locked = message("NONE", "");
        locked.decryption_failed = true;
        assert_eq!(
            message_part(&locked, false, None).text(),
            format!("[{}]", t("history_export_encrypted"))
        );
    }

    #[test]
    fn file_names_are_safe_and_dated() {
        let today = chrono::NaiveDate::from_ymd_opt(2026, 12, 28).unwrap();
        assert_eq!(
            file_name("Nhóm / bạn\n", today, Format::Text),
            "Nhóm bạn - 2026-12-28.txt"
        );
        assert_eq!(
            file_name("Nhóm", today, Format::Csv),
            "Nhóm - 2026-12-28.csv"
        );
        assert_eq!(
            file_name("..", today, Format::Text),
            "LINE - 2026-12-28.txt"
        );
        assert_eq!(
            file_name(&"a".repeat(200), today, Format::Text).len(),
            80 + 17
        );
    }
}
