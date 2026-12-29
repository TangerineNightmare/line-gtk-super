//! Unread count on the dock / taskbar icon through the Unity LauncherEntry
//! D-Bus signal. KDE Plasma's task manager, Ubuntu Dock, Dash to Dock and
//! Plank read it; desktops without support simply ignore the signal.

use gtk::gio;
use gtk::glib;
use gtk::prelude::*;

/// Must match the installed desktop file name (packaging installs
/// `dev.linegtk.LineGtk.desktop`), or docks cannot match the badge to the app.
pub const DESKTOP_ID: &str = "dev.linegtk.LineGtk.desktop";
const OBJECT_PATH: &str = "/dev/linegtk/LineGtk/LauncherEntry";
const INTERFACE: &str = "com.canonical.Unity.LauncherEntry";

/// What the dock shows: a number, and whether the icon asks for attention.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Badge {
    pub count: i64,
    pub urgent: bool,
}

/// One chat as the badge sees it.
#[derive(Debug, Clone, Copy, Default)]
pub struct BadgeChat {
    pub unread: i64,
    pub muted: bool,
    pub hidden: bool,
    /// An unread message in this chat mentions the account or replies to it.
    pub mentioned: bool,
}

impl Badge {
    /// Muted and hidden chats stay out of the count, like their notifications.
    /// `alerts_allowed` is false while notifications are off or snoozed: the
    /// number still shows, but the icon does not ask for attention.
    pub fn from_chats(chats: impl IntoIterator<Item = BadgeChat>, alerts_allowed: bool) -> Self {
        let mut badge = Badge::default();
        for chat in chats {
            if chat.hidden || chat.muted || chat.unread <= 0 {
                continue;
            }
            badge.count = badge.count.saturating_add(chat.unread);
            badge.urgent |= alerts_allowed && chat.mentioned;
        }
        badge
    }
}

/// Sends the badge on the session bus, only when it changes.
#[derive(Default)]
pub struct LauncherEntry {
    connection: Option<gio::DBusConnection>,
    connect_failed: bool,
    last: Option<Badge>,
}

impl LauncherEntry {
    pub fn set(&mut self, badge: Badge) {
        if self.last == Some(badge) {
            return;
        }
        let Some(connection) = self.connection() else {
            return;
        };
        match connection.emit_signal(
            None,
            OBJECT_PATH,
            INTERFACE,
            "Update",
            Some(&update_params(badge)),
        ) {
            Ok(()) => self.last = Some(badge),
            Err(error) => tracing::debug!(%error, "launcher entry update failed"),
        }
    }

    fn connection(&mut self) -> Option<gio::DBusConnection> {
        if self.connection.is_none() && !self.connect_failed {
            // The application's own session bus connection, when it has one.
            if let Some(connection) =
                gio::Application::default().and_then(|app| app.dbus_connection())
            {
                self.connection = Some(connection);
                return self.connection.clone();
            }
            match gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE) {
                Ok(connection) => self.connection = Some(connection),
                Err(error) => {
                    self.connect_failed = true;
                    tracing::debug!(%error, "no session bus for the dock badge");
                }
            }
        }
        self.connection.clone()
    }
}

/// `(sa{sv})`: the app's desktop URI and the badge properties.
fn update_params(badge: Badge) -> glib::Variant {
    let properties = glib::VariantDict::new(None);
    properties.insert_value("count", &badge.count.to_variant());
    properties.insert_value("count-visible", &(badge.count > 0).to_variant());
    properties.insert_value("urgent", &badge.urgent.to_variant());
    glib::Variant::tuple_from_iter([
        format!("application://{DESKTOP_ID}").to_variant(),
        properties.end(),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chat(unread: i64) -> BadgeChat {
        BadgeChat {
            unread,
            ..BadgeChat::default()
        }
    }

    #[test]
    fn counts_unread_across_chats() {
        let badge = Badge::from_chats([chat(3), chat(0), chat(2)], true);
        assert_eq!(
            badge,
            Badge {
                count: 5,
                urgent: false
            }
        );
    }

    #[test]
    fn muted_hidden_and_negative_chats_stay_out() {
        let chats = [
            BadgeChat {
                muted: true,
                ..chat(4)
            },
            BadgeChat {
                hidden: true,
                mentioned: true,
                ..chat(7)
            },
            chat(-2),
            chat(1),
        ];
        assert_eq!(
            Badge::from_chats(chats, true),
            Badge {
                count: 1,
                urgent: false
            }
        );
    }

    #[test]
    fn unread_mention_asks_for_attention_only_when_alerts_are_on() {
        let chats = [
            chat(1),
            BadgeChat {
                mentioned: true,
                ..chat(2)
            },
        ];
        assert!(Badge::from_chats(chats, true).urgent);
        let quiet = Badge::from_chats(chats, false);
        assert_eq!(quiet.count, 3);
        assert!(!quiet.urgent);
    }

    #[test]
    fn a_read_chat_with_an_old_mention_is_not_urgent() {
        let chats = [BadgeChat {
            mentioned: true,
            ..chat(0)
        }];
        assert_eq!(Badge::from_chats(chats, true), Badge::default());
    }

    #[test]
    fn update_signal_matches_the_unity_signature() {
        let params = update_params(Badge {
            count: 12,
            urgent: true,
        });
        assert_eq!(params.type_().as_str(), "(sa{sv})");
        let uri = params.child_value(0);
        assert_eq!(uri.str(), Some("application://dev.linegtk.LineGtk.desktop"));
        let properties = glib::VariantDict::new(Some(&params.child_value(1)));
        assert_eq!(properties.lookup::<i64>("count").ok().flatten(), Some(12));
        assert_eq!(
            properties.lookup::<bool>("count-visible").ok().flatten(),
            Some(true)
        );
        assert_eq!(
            properties.lookup::<bool>("urgent").ok().flatten(),
            Some(true)
        );
    }
}
