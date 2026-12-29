//! "Remind me later" for one message: when to remind, and the list kept in
//! settings.
//!
//! Only ids and times are kept, never what the message says. The text stays
//! in the message cache with the rest of the chat, and the reminder looks it
//! up again when it is due.

use chrono::{DateTime, Duration, NaiveDateTime, TimeZone};
use serde::{Deserialize, Serialize};

/// Kept per account. A new reminder beyond this is refused, not dropped.
pub const MAX_PER_ACCOUNT: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageReminder {
    pub chat_mid: String,
    pub message_id: String,
    /// When the message was sent, in milliseconds since the epoch (0 if unknown).
    #[serde(default)]
    pub created_time: i64,
    /// When to remind, in seconds since the epoch.
    pub due_at: i64,
}

impl MessageReminder {
    /// A reminder the client can act on: a real message id in a chat.
    pub fn valid(&self) -> bool {
        !self.chat_mid.trim().is_empty()
            && self.message_id.parse::<u128>().is_ok_and(|id| id > 0)
            && self.due_at > 0
    }

    pub fn is_due(&self, now: i64) -> bool {
        self.due_at <= now
    }
}

/// The choices offered in the message menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Preset {
    InOneHour,
    InThreeHours,
    TomorrowMorning,
}

/// The hour of "tomorrow morning", in local time.
const MORNING_HOUR: u32 = 9;

impl Preset {
    pub const ALL: [Preset; 3] = [
        Preset::InOneHour,
        Preset::InThreeHours,
        Preset::TomorrowMorning,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Preset::InOneHour => "1h",
            Preset::InThreeHours => "3h",
            Preset::TomorrowMorning => "tomorrow",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|preset| preset.id() == id)
    }

    pub fn label_key(self) -> &'static str {
        match self {
            Preset::InOneHour => "remind_in_one_hour",
            Preset::InThreeHours => "remind_in_three_hours",
            Preset::TomorrowMorning => "remind_tomorrow_morning",
        }
    }

    /// When the reminder is due, in seconds since the epoch. "Tomorrow
    /// morning" is 9:00 on the next calendar day in the zone of `now`.
    pub fn due_at<Tz: TimeZone>(self, now: &DateTime<Tz>) -> Option<i64> {
        match self {
            Preset::InOneHour => Some((now.clone() + Duration::hours(1)).timestamp()),
            Preset::InThreeHours => Some((now.clone() + Duration::hours(3)).timestamp()),
            Preset::TomorrowMorning => {
                let morning = now
                    .date_naive()
                    .succ_opt()?
                    .and_hms_opt(MORNING_HOUR, 0, 0)?;
                // A clock change at 9:00 is unheard of, but take the first
                // valid moment rather than giving up.
                let zone = now.timezone();
                first_valid(morning, |local| {
                    zone.from_local_datetime(&local)
                        .earliest()
                        .map(|due| due.timestamp())
                })
            }
        }
    }
}

/// The first local time from `start` that exists, a minute at a time, so a
/// time skipped by a clock change moves to just after the change.
fn first_valid(
    start: NaiveDateTime,
    resolve: impl Fn(NaiveDateTime) -> Option<i64>,
) -> Option<i64> {
    // Clock changes skip at most a few hours.
    (0..=24 * 60).find_map(|minutes| resolve(start + Duration::minutes(minutes)))
}

/// How the due time is shown: the clock alone today, "tomorrow" before the
/// clock, or the full date further out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum When {
    Today(String),
    Tomorrow(String),
    Later(String),
}

pub fn when<Tz: TimeZone>(due_at: i64, now: &DateTime<Tz>) -> When
where
    Tz::Offset: std::fmt::Display,
{
    let Some(due) = now.timezone().timestamp_opt(due_at, 0).single() else {
        return When::Later(due_at.to_string());
    };
    let clock = due.format("%H:%M").to_string();
    let today = now.date_naive();
    if due.date_naive() == today {
        When::Today(clock)
    } else if today.succ_opt() == Some(due.date_naive()) {
        When::Tomorrow(clock)
    } else {
        When::Later(due.format("%Y-%m-%d %H:%M").to_string())
    }
}

/// Whether a reminder for this message fits: moving one always does.
pub fn has_room(list: &[MessageReminder], chat_mid: &str, message_id: &str) -> bool {
    find(list, chat_mid, message_id).is_some()
        || list.iter().filter(|r| r.valid()).count() < MAX_PER_ACCOUNT
}

/// Adds or moves the reminder for a message; one per message. Returns false,
/// changing nothing, when the list is full and the message has none yet.
pub fn put(list: &mut Vec<MessageReminder>, reminder: MessageReminder) -> bool {
    if !has_room(list, &reminder.chat_mid, &reminder.message_id) {
        return false;
    }
    list.retain(|existing| {
        !(existing.chat_mid == reminder.chat_mid && existing.message_id == reminder.message_id)
    });
    list.push(reminder);
    tidy(list);
    true
}

/// Removes the reminder for a message. Returns whether there was one.
pub fn remove(list: &mut Vec<MessageReminder>, chat_mid: &str, message_id: &str) -> bool {
    let before = list.len();
    list.retain(|existing| !(existing.chat_mid == chat_mid && existing.message_id == message_id));
    list.len() != before
}

pub fn find<'a>(
    list: &'a [MessageReminder],
    chat_mid: &str,
    message_id: &str,
) -> Option<&'a MessageReminder> {
    list.iter()
        .find(|existing| existing.chat_mid == chat_mid && existing.message_id == message_id)
}

/// Drops broken and repeated entries, soonest first, at most
/// [`MAX_PER_ACCOUNT`]. A repeat keeps its latest time.
pub fn tidy(list: &mut Vec<MessageReminder>) {
    list.retain(MessageReminder::valid);
    // Later entries were added later; keep the last one for each message.
    let mut seen = std::collections::HashSet::new();
    let mut kept = Vec::with_capacity(list.len());
    for reminder in list.drain(..).rev() {
        if seen.insert((reminder.chat_mid.clone(), reminder.message_id.clone())) {
            kept.push(reminder);
        }
    }
    kept.sort_by(|a, b| {
        a.due_at
            .cmp(&b.due_at)
            .then_with(|| a.message_id.cmp(&b.message_id))
    });
    kept.truncate(MAX_PER_ACCOUNT);
    *list = kept;
}

/// The reminders that are due now, soonest first.
pub fn due(list: &[MessageReminder], now: i64) -> Vec<MessageReminder> {
    let mut due: Vec<_> = list.iter().filter(|r| r.is_due(now)).cloned().collect();
    due.sort_by_key(|r| r.due_at);
    due
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::FixedOffset;

    fn hanoi() -> FixedOffset {
        FixedOffset::east_opt(7 * 3600).unwrap()
    }

    fn at(y: i32, m: u32, d: u32, h: u32, min: u32) -> DateTime<FixedOffset> {
        hanoi().with_ymd_and_hms(y, m, d, h, min, 0).unwrap()
    }

    fn reminder(chat: &str, id: &str, due_at: i64) -> MessageReminder {
        MessageReminder {
            chat_mid: chat.into(),
            message_id: id.into(),
            created_time: 1,
            due_at,
        }
    }

    #[test]
    fn presets_count_hours_and_tomorrow_is_nine_on_the_next_day() {
        let now = at(2026, 12, 28, 9, 43);
        assert_eq!(
            Preset::InOneHour.due_at(&now),
            Some(at(2026, 12, 28, 10, 43).timestamp())
        );
        assert_eq!(
            Preset::InThreeHours.due_at(&now),
            Some(at(2026, 12, 28, 12, 43).timestamp())
        );
        assert_eq!(
            Preset::TomorrowMorning.due_at(&now),
            Some(at(2026, 12, 29, 9, 0).timestamp())
        );
        // Late at night, across a month and a year.
        let late = at(2026, 12, 31, 23, 50);
        assert_eq!(
            Preset::TomorrowMorning.due_at(&late),
            Some(at(2027, 1, 1, 9, 0).timestamp())
        );
        assert_eq!(
            Preset::InOneHour.due_at(&late),
            Some(at(2027, 1, 1, 0, 50).timestamp())
        );
    }

    #[test]
    fn a_morning_skipped_by_a_clock_change_moves_past_it() {
        let start = chrono::NaiveDate::from_ymd_opt(2027, 3, 14)
            .unwrap()
            .and_hms_opt(9, 0, 0)
            .unwrap();
        // 9:00 to 9:59 do not exist that day.
        let resolve = |local: NaiveDateTime| {
            use chrono::Timelike;
            (local.hour() != 9).then(|| local.and_utc().timestamp())
        };
        assert_eq!(
            first_valid(start, resolve),
            Some(start.and_utc().timestamp() + 3600)
        );
        assert_eq!(first_valid(start, |_| None), None);
    }

    #[test]
    fn preset_ids_round_trip() {
        for preset in Preset::ALL {
            assert_eq!(Preset::from_id(preset.id()), Some(preset));
        }
        assert_eq!(Preset::from_id("forever"), None);
    }

    #[test]
    fn due_time_reads_as_today_tomorrow_or_a_date() {
        let now = at(2026, 12, 28, 9, 43);
        assert_eq!(
            when(at(2026, 12, 28, 10, 43).timestamp(), &now),
            When::Today("10:43".into())
        );
        assert_eq!(
            when(at(2026, 12, 29, 9, 0).timestamp(), &now),
            When::Tomorrow("09:00".into())
        );
        assert_eq!(
            when(at(2027, 1, 2, 9, 0).timestamp(), &now),
            When::Later("2027-01-02 09:00".into())
        );
    }

    #[test]
    fn one_reminder_per_message_and_setting_again_moves_it() {
        let mut list = Vec::new();
        put(&mut list, reminder("u1", "100", 50));
        put(&mut list, reminder("u1", "200", 40));
        put(&mut list, reminder("u1", "100", 90));
        // The same id in another chat is another message.
        put(&mut list, reminder("u2", "100", 10));
        assert_eq!(
            list.iter()
                .map(|r| (r.chat_mid.as_str(), r.message_id.as_str(), r.due_at))
                .collect::<Vec<_>>(),
            vec![("u2", "100", 10), ("u1", "200", 40), ("u1", "100", 90)]
        );
        assert_eq!(find(&list, "u1", "100").map(|r| r.due_at), Some(90));
        assert!(remove(&mut list, "u1", "100"));
        assert!(!remove(&mut list, "u1", "100"));
        assert!(find(&list, "u1", "100").is_none());
        assert_eq!(list.len(), 2);
    }

    #[test]
    fn tidy_drops_broken_entries_and_caps_the_list() {
        let mut list = vec![
            reminder("", "100", 5),
            reminder("u1", "local-1", 5),
            reminder("u1", "0", 5),
            reminder("u1", "100", 0),
            reminder("u1", "100", 7),
        ];
        tidy(&mut list);
        assert_eq!(list, vec![reminder("u1", "100", 7)]);

        let mut many: Vec<_> = (1..=MAX_PER_ACCOUNT as i64 + 5)
            .rev()
            .map(|n| reminder("u1", &n.to_string(), n))
            .collect();
        tidy(&mut many);
        assert_eq!(many.len(), MAX_PER_ACCOUNT);
        assert_eq!(many.first().map(|r| r.due_at), Some(1));
        assert_eq!(many.last().map(|r| r.due_at), Some(MAX_PER_ACCOUNT as i64));
    }

    #[test]
    fn a_full_list_refuses_new_reminders_but_moves_existing_ones() {
        let mut list: Vec<_> = (1..=MAX_PER_ACCOUNT as i64)
            .map(|n| reminder("u1", &n.to_string(), n))
            .collect();
        assert!(!has_room(&list, "u1", "9999"));
        assert!(!put(&mut list, reminder("u1", "9999", 5000)));
        assert!(find(&list, "u1", "9999").is_none());
        assert_eq!(list.len(), MAX_PER_ACCOUNT);
        assert!(put(&mut list, reminder("u1", "1", 6000)));
        assert_eq!(find(&list, "u1", "1").map(|r| r.due_at), Some(6000));
        assert_eq!(list.len(), MAX_PER_ACCOUNT);
    }

    #[test]
    fn overdue_reminders_are_due_soonest_first() {
        let list = vec![
            reminder("u1", "1", 30),
            reminder("u1", "2", 10),
            reminder("u1", "3", 99),
        ];
        let ids: Vec<_> = due(&list, 30).into_iter().map(|r| r.message_id).collect();
        assert_eq!(ids, vec!["2", "1"]);
        assert!(due(&list, 5).is_empty());
    }
}
