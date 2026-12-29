//! Forward a message to another chat.
//!
//! After the user picks a chat, the message waits there like anything they
//! typed or attached themselves: text in the composer, photos, videos and
//! files in the attachment drafts. Nothing is sent until they press Send.
//! A sticker has no draft form, so picking the chat sends it, and the picker
//! says so before the user picks.

use super::*;
use std::path::Path;

/// How long copies of forwarded attachments are kept.
const KEEP_COPIES: std::time::Duration = std::time::Duration::from_secs(7 * 24 * 60 * 60);

#[derive(Clone, Debug, PartialEq, Eq)]
enum Kind {
    Text(String),
    Sticker {
        sticker_id: String,
        package_id: String,
    },
    Media,
}

#[derive(Clone, Debug)]
enum Payload {
    Text(String),
    Sticker {
        sticker_id: String,
        package_id: String,
        image_path: Option<String>,
    },
    File(PathBuf),
}

fn has_real_id(message: &MessageInfo) -> bool {
    message.id.parse::<u128>().is_ok_and(|id| id > 0)
}

fn kind(message: &MessageInfo) -> Option<Kind> {
    if message.content_type.eq_ignore_ascii_case("UNSENT")
        || message.decryption_failed
        || message.chat_event.is_some()
    {
        return None;
    }
    let content_type = message.content_type.to_ascii_uppercase();
    match content_type.as_str() {
        "STICKER" => {
            let sticker_id = message.sticker_id.clone().filter(|id| !id.is_empty())?;
            let package_id = message
                .sticker_package_id
                .clone()
                .filter(|id| !id.is_empty())?;
            has_real_id(message).then_some(Kind::Sticker {
                sticker_id,
                package_id,
            })
        }
        "IMAGE" | "VIDEO" | "FILE" => has_real_id(message).then_some(Kind::Media),
        // Plain text only: other types carry a stand-in text such as
        // "Voice message" or a Flex card's alt text, not something to resend.
        "" | "NONE" | "TEXT" => {
            message_copy::text_eligible(message).then(|| Kind::Text(message.text.clone()))
        }
        _ => None,
    }
}

pub(super) fn eligible(message: &MessageInfo) -> bool {
    kind(message).is_some()
}

pub(super) fn append_menu(menu: &gio::Menu, message: &MessageInfo) {
    if !eligible(message) {
        return;
    }
    let section = gio::Menu::new();
    let item = gio::MenuItem::new(Some(&crate::i18n::t("forward_message")), None);
    item.set_action_and_target_value(Some("win.forward-message"), Some(&message.id.to_variant()));
    section.append_item(&item);
    menu.append_section(None, &section);
}

pub(super) fn wire(state: &AppState) {
    let action = gio::SimpleAction::new("forward-message", Some(glib::VariantTy::STRING));
    let s = state.clone();
    action.connect_activate(move |_, value| {
        let Some(id) = value.and_then(|value| value.str()) else {
            return;
        };
        // The download cache has the freshest paths; the view has the rest.
        let message = s
            .media_msgs
            .borrow()
            .get(id)
            .or(s.reply_messages.borrow().get(id))
            .cloned();
        let Some(message) = message else { return };
        // A message unsent after the menu opened is no longer forwardable.
        let message = unsend::masked(&s, &message);
        match kind(&message) {
            Some(Kind::Text(text)) => open(&s, Payload::Text(text)),
            Some(Kind::Sticker {
                sticker_id,
                package_id,
            }) => open(
                &s,
                Payload::Sticker {
                    sticker_id,
                    package_id,
                    image_path: message.image_path.clone(),
                },
            ),
            // Fetch the original first, from the chat it is in; the picker
            // opens once the file is here.
            Some(Kind::Media) => media::request_media_download(&s, &message, "forward"),
            None => {}
        }
    });
    state.window.add_action(&action);
}

/// The name the forwarded attachment is sent under. A file keeps the name
/// it was sent with; a photo or video keeps the type of the cached original.
fn attachment_name(suggested: &str, content_type: &str, cached: &Path) -> String {
    let name = Path::new(suggested)
        .file_name()
        .map(|name| name.to_string_lossy().trim().to_string())
        .filter(|name| !name.is_empty() && name != "." && name != "..")
        .unwrap_or_else(|| "line-file".into());
    if content_type.eq_ignore_ascii_case("FILE") {
        return name;
    }
    let Some(extension) = cached.extension().and_then(|ext| ext.to_str()) else {
        return name;
    };
    let stem = Path::new(&name)
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_else(|| name.clone());
    format!("{stem}.{}", extension.to_ascii_lowercase())
}

/// Removes forwarded copies older than `age`; each forward gets its own
/// subfolder under `parent`.
fn prune(parent: &std::path::Path, age: std::time::Duration) {
    let Ok(entries) = std::fs::read_dir(parent) else {
        return;
    };
    let now = std::time::SystemTime::now();
    for entry in entries.filter_map(Result::ok) {
        let Ok(meta) = std::fs::symlink_metadata(entry.path()) else {
            continue;
        };
        let old = meta
            .modified()
            .ok()
            .and_then(|time| now.duration_since(time).ok())
            .is_some_and(|elapsed| elapsed > age);
        if old && meta.is_dir() {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

/// Forwarded photos and files are copied here, one folder per forward, so
/// the attachment keeps a readable name. "Clear media cache" removes only the
/// files directly in the media folder, so a copy waiting in a draft survives
/// it; copies are removed a week after the forward ([`KEEP_COPIES`]).
fn copy_folder(state: &AppState) -> PathBuf {
    state.data_dir.join("cache/media/forwarded")
}

/// Called with the original of a photo, video or file once it is on disk.
pub(super) fn media_ready(state: &AppState, path: &str, suggested: &str, content_type: &str) {
    let source = PathBuf::from(path);
    let parent = copy_folder(state);
    let target = parent
        .join(format!("{}-{}", now_ms(), std::process::id()))
        .join(attachment_name(suggested, content_type, &source));
    let s = state.clone();
    glib::spawn_future_local(async move {
        let result = gio::spawn_blocking(move || {
            prune(&parent, KEEP_COPIES);
            if let Some(folder) = target.parent() {
                std::fs::create_dir_all(folder)?;
            }
            std::fs::copy(&source, &target).map(|_| target)
        })
        .await;
        match result {
            Ok(Ok(copy)) => open(&s, Payload::File(copy)),
            Ok(Err(e)) => toast(
                &s,
                &crate::i18n::tf("forward_failed", &[("error", &e.to_string())]),
            ),
            Err(_) => toast(&s, &crate::i18n::t("media_download_failed")),
        }
    });
}

/// One line about what is being forwarded, for the picker's title bar.
fn subtitle(payload: &Payload) -> String {
    match payload {
        Payload::Text(text) => {
            let line = text
                .lines()
                .find(|line| !line.trim().is_empty())
                .unwrap_or("");
            let mut short: String = line.trim().chars().take(60).collect();
            if line.trim().chars().count() > 60 || text.trim().lines().count() > 1 {
                short.push('…');
            }
            short
        }
        Payload::Sticker { .. } => crate::i18n::t("forward_sticker_sends_now"),
        Payload::File(path) => path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned(),
    }
}

fn open(state: &AppState, payload: Payload) {
    if state.stack.visible_child_name().as_deref() != Some("shell")
        || state.chats.borrow().is_empty()
    {
        toast(state, &crate::i18n::t("still_restoring"));
        return;
    }
    let s = state.clone();
    let subtitle = subtitle(&payload);
    chat_picker::open(
        state,
        &crate::i18n::t("forward_title"),
        &subtitle,
        move |mid, dialog, notice| choose(&s, &payload, mid, dialog, notice),
    );
}

/// Puts `forwarded` after the draft, on its own line, keeping the draft.
fn joined(draft: &str, forwarded: &str) -> String {
    if draft.trim().is_empty() {
        forwarded.to_string()
    } else if draft.ends_with('\n') {
        format!("{draft}{forwarded}")
    } else {
        format!("{draft}\n{forwarded}")
    }
}

fn choose(
    state: &AppState,
    payload: &Payload,
    mid: &str,
    dialog: &libadwaita::Dialog,
    notice: &gtk::Label,
) {
    // A sticker is sent at once, which needs a live connection.
    if matches!(payload, Payload::Sticker { .. }) && !*state.session_ready.borrow() {
        notice.set_text(&crate::i18n::t("still_restoring"));
        notice.set_visible(true);
        return;
    }
    let Some(name) = chat_picker::open_chat(state, mid, notice) else {
        return;
    };
    dialog.close();
    match payload {
        Payload::Text(text) => {
            // Bind the drafts to the chat just opened before touching them.
            composer_drafts::sync(state);
            let draft = state.composer.text().to_string();
            let spans = mentions::snapshot(state);
            mentions::restore_composer(state, &joined(&draft, text), -1, &spans);
            toast(
                state,
                &crate::i18n::tf("forward_text_ready", &[("chat", &name)]),
            );
        }
        Payload::File(path) => {
            let scope = composer_drafts::scope(state);
            composer_drafts::stage(state, &scope, path.clone());
            toast(
                state,
                &crate::i18n::tf("open_files_staged", &[("chat", &name)]),
            );
        }
        Payload::Sticker {
            sticker_id,
            package_id,
            image_path,
        } => send_sticker_now(state, sticker_id, package_id, None, image_path.as_deref()),
    }
    if state.composer.is_mapped() {
        state.composer.grab_focus();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(value: serde_json::Value) -> MessageInfo {
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn plain_text_stickers_and_attachments_can_be_forwarded() {
        let text = message(serde_json::json!({
            "id": "7", "contentType": "NONE", "text": "hello\n@Amy"
        }));
        assert_eq!(kind(&text), Some(Kind::Text("hello\n@Amy".into())));

        let sticker = message(serde_json::json!({
            "id": "8", "contentType": "STICKER", "text": "[Sticker]",
            "stickerId": "52002734", "stickerPackageId": "11537"
        }));
        assert_eq!(
            kind(&sticker),
            Some(Kind::Sticker {
                sticker_id: "52002734".into(),
                package_id: "11537".into()
            })
        );

        for content_type in ["IMAGE", "VIDEO", "FILE"] {
            let media = message(serde_json::json!({
                "id": "9", "contentType": content_type, "text": "report.pdf"
            }));
            assert_eq!(kind(&media), Some(Kind::Media), "{content_type}");
        }
    }

    #[test]
    fn messages_without_resendable_content_are_not_offered() {
        let cases = [
            // A sticker from an old cache, without its LINE id.
            serde_json::json!({ "id": "1", "contentType": "STICKER", "text": "[Sticker]" }),
            // Stand-in texts, not something the sender typed.
            serde_json::json!({ "id": "2", "contentType": "AUDIO", "text": "Voice message" }),
            serde_json::json!({ "id": "3", "contentType": "FLEX", "text": "[Flex message]" }),
            serde_json::json!({ "id": "4", "contentType": "CALL", "text": "" }),
            serde_json::json!({ "id": "5", "contentType": "UNSENT", "text": "" }),
            // Still being sent: there is nothing to download yet.
            serde_json::json!({ "id": "pending-1", "contentType": "IMAGE", "text": "[Image]" }),
            serde_json::json!({ "id": "6", "contentType": "NONE", "text": "" }),
        ];
        for case in cases {
            assert_eq!(kind(&message(case.clone())), None, "{case}");
        }
        let mut hidden = message(serde_json::json!({
            "id": "7", "contentType": "NONE", "text": "secret"
        }));
        hidden.decryption_failed = true;
        assert_eq!(kind(&hidden), None);
        hidden.decryption_failed = false;
        hidden.content_type = "UNSENT".into();
        assert_eq!(kind(&hidden), None);
    }

    #[test]
    fn forwarded_attachments_keep_a_readable_name() {
        let cached = Path::new("/cache/media/123.full.png");
        assert_eq!(attachment_name("123.jpg", "IMAGE", cached), "123.png");
        assert_eq!(
            attachment_name("123.mp4", "VIDEO", Path::new("/cache/media/123.mov")),
            "123.mov"
        );
        assert_eq!(
            attachment_name("Báo cáo Tết.pdf", "FILE", Path::new("/cache/out-1.bin")),
            "Báo cáo Tết.pdf"
        );
        // A name from the network never leaves the folder it is copied to.
        assert_eq!(
            attachment_name("../../etc/passwd", "FILE", cached),
            "passwd"
        );
        assert_eq!(attachment_name("", "FILE", cached), "line-file");
        assert_eq!(attachment_name("..", "FILE", cached), "line-file");
    }

    #[test]
    fn forwarded_text_follows_the_draft_on_its_own_line() {
        assert_eq!(joined("", "hello"), "hello");
        assert_eq!(joined("  \n", "hello"), "hello");
        assert_eq!(joined("see this", "hello"), "see this\nhello");
        assert_eq!(joined("see this\n", "hello"), "see this\nhello");
    }

    fn find<T: IsA<gtk::Widget>>(widget: &gtk::Widget) -> Option<T> {
        if let Some(found) = widget.downcast_ref::<T>() {
            return Some(found.clone());
        }
        let mut child = widget.first_child();
        while let Some(widget) = child {
            if let Some(found) = find::<T>(&widget) {
                return Some(found);
            }
            child = widget.next_sibling();
        }
        None
    }

    #[test]
    #[ignore = "requires a desktop display and isolated XDG directories"]
    fn fixture_forwarded_text_waits_in_the_chosen_chat() {
        use history::integration_tests::{fixture_state, settle};

        let (state, root) = fixture_state("forward");
        state.current_chat.replace(None);
        state.session_ready.replace(true);
        state.stack.set_visible_child_name("shell");
        state.window.present();
        let chats = [("c-first", "First"), ("c-second", "Second")].map(|(mid, name)| {
            serde_json::from_value::<ChatInfo>(serde_json::json!({
                "mid": mid, "name": name, "preview": "Hello", "kind": "group"
            }))
            .unwrap()
        });
        apply_chats(&state, chats.to_vec(), false);
        settle();

        open(&state, Payload::Text("forward me".into()));
        settle();
        let dialog = state.window.visible_dialog().unwrap();
        assert_eq!(dialog.title(), crate::i18n::t("forward_title"));
        let entry = find::<gtk::SearchEntry>(dialog.upcast_ref()).unwrap();
        entry.set_text("second");
        settle();
        entry.emit_by_name::<()>("activate", &[]);
        settle();
        assert_eq!(state.current_chat.borrow().as_deref(), Some("c-second"));
        assert!(state.window.visible_dialog().is_none());
        // The text waits in the composer; nothing was sent.
        assert_eq!(state.composer.text().as_str(), "forward me");

        let _ = state.sidecar.request("fixture_exit", None);
        state.window.destroy();
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn the_picker_says_what_is_being_forwarded() {
        assert_eq!(subtitle(&Payload::Text("hi".into())), "hi");
        assert_eq!(
            subtitle(&Payload::Text("\nfirst line\nsecond".into())),
            "first line…"
        );
        let long = "a".repeat(80);
        assert_eq!(
            subtitle(&Payload::Text(long)),
            format!("{}…", "a".repeat(60))
        );
        assert_eq!(
            subtitle(&Payload::File(PathBuf::from("/x/1-2/report.pdf"))),
            "report.pdf"
        );
    }
}
