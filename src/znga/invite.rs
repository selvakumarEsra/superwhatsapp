//! Calendar invites from chats (specs/znga-calendar.md): what looks like
//! an appointment (REQ-ZCAL-002), who to invite and their email addresses
//! (REQ-ZCAL-003).

use std::collections::BTreeMap;

use super::calendar::Event;

const DAYS: &[&str] = &[
    "today",
    "tomorrow",
    "tmrw",
    "tmr",
    "tonight",
    "monday",
    "tuesday",
    "wednesday",
    "thursday",
    "friday",
    "saturday",
    "sunday",
    "mon",
    "tue",
    "tues",
    "wed",
    "thu",
    "thur",
    "thurs",
    "fri",
    "sat",
    "sun",
    "weekend",
    "january",
    "february",
    "march",
    "april",
    "may",
    "june",
    "july",
    "august",
    "september",
    "october",
    "november",
    "december",
    "jan",
    "feb",
    "mar",
    "apr",
    "jun",
    "jul",
    "aug",
    "sep",
    "sept",
    "oct",
    "nov",
    "dec",
];
const TIMES: &[&str] = &[
    "noon",
    "midnight",
    "morning",
    "afternoon",
    "evening",
    "lunch",
    "dinner",
    "breakfast",
    "brunch",
];

/// Whether a message names a day and a time, as an appointment does
/// (REQ-ZCAL-002.A1). Cheap, so every incoming message can be checked
/// before anything is sent to the engine.
pub fn looks_like_appointment(text: &str) -> bool {
    if text.len() > 800 {
        return false;
    }
    let lower = text.to_lowercase();
    let words: Vec<&str> = lower
        .split(|c: char| !(c.is_alphanumeric() || c == ':' || c == '/' || c == '.'))
        .map(|w| w.trim_matches('.'))
        .filter(|w| !w.is_empty())
        .collect();
    let day = words.iter().any(|w| {
        DAYS.contains(w)
            || is_date(w)
            || ordinal_day(w)
            || matches!(*w, "next" if lower.contains("next week"))
    });
    let mut time = false;
    for (i, word) in words.iter().enumerate() {
        let next = words.get(i + 1).copied().unwrap_or_default();
        let before = if i > 0 { words[i - 1] } else { "" };
        if TIMES.contains(word)
            || is_clock(word)
            || hour(word).is_some() && matches!(next, "am" | "pm" | "o" | "oclock" | "o'clock")
            || hour(word).is_some() && matches!(before, "at" | "by" | "around" | "@")
            || hour_with_suffix(word)
        {
            time = true;
        }
    }
    day && time
}

fn hour(word: &str) -> Option<u32> {
    word.parse::<u32>().ok().filter(|h| (1..=12).contains(h))
}

/// "5pm", "10am", "7.30pm".
fn hour_with_suffix(word: &str) -> bool {
    let Some(stem) = word.strip_suffix("am").or_else(|| word.strip_suffix("pm")) else {
        return false;
    };
    let stem = stem.replace('.', ":");
    hour(&stem).is_some() || is_clock(&stem)
}

/// "17:00", "10:30".
fn is_clock(word: &str) -> bool {
    let Some((h, m)) = word.split_once(':') else {
        return false;
    };
    h.parse::<u32>().is_ok_and(|h| h < 24) && m.len() == 2 && m.parse::<u32>().is_ok_and(|m| m < 60)
}

/// "12/5", "05/12/2026".
fn is_date(word: &str) -> bool {
    let parts: Vec<&str> = word.split('/').collect();
    (2..=3).contains(&parts.len())
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
        && parts[0].parse::<u32>().is_ok_and(|d| (1..=31).contains(&d))
        && parts[1].parse::<u32>().is_ok_and(|m| (1..=31).contains(&m))
}

/// "5th", "21st".
fn ordinal_day(word: &str) -> bool {
    ["st", "nd", "rd", "th"].iter().any(|suffix| {
        word.strip_suffix(suffix)
            .is_some_and(|n| n.parse::<u32>().is_ok_and(|d| (1..=31).contains(&d)))
    })
}

/// "Add to Google Calendar" clicks in message menus (REQ-ZCAL-002.A4),
/// made while the chat is drawn and taken by Znga's tick.
pub mod menu {
    use std::cell::RefCell;

    thread_local! {
        static CLICKS: RefCell<Vec<(String, String)>> = RefCell::default();
    }

    pub fn click(chat: &str, message: &str) {
        CLICKS.with(|c| c.borrow_mut().push((chat.to_owned(), message.to_owned())));
    }

    pub(crate) fn take() -> Vec<(String, String)> {
        CLICKS.with(|c| std::mem::take(&mut *c.borrow_mut()))
    }
}

/// Whether `text` is a plausible email address.
pub fn valid_email(text: &str) -> bool {
    let text = text.trim();
    let Some((local, domain)) = text.split_once('@') else {
        return false;
    };
    !local.is_empty()
        && !domain.starts_with('.')
        && domain.contains('.')
        && !domain.ends_with('.')
        && !text.contains(char::is_whitespace)
        && text.matches('@').count() == 1
}

/// The first email address in a message (REQ-ZCAL-003.A2).
pub fn email_in(text: &str) -> Option<String> {
    text.split(|c: char| c.is_whitespace() || matches!(c, ',' | ';' | '<' | '>' | '(' | ')' | '"'))
        .map(|w| w.trim_matches(|c: char| matches!(c, '.' | ':' | '!' | '?' | '\'' | '*' | '_')))
        .find(|w| valid_email(w))
        .map(|w| w.to_lowercase())
}

/// The phone-number part of a WhatsApp id, which names the same person
/// across their ids.
pub fn person_key(jid: &str) -> String {
    jid.split(['@', ':']).next().unwrap_or(jid).to_owned()
}

/// Znga's address book: emails the person confirmed, by person
/// (REQ-ZCAL-003.A4). Kept in `znga.json`.
pub type Book = BTreeMap<String, String>;

#[derive(Clone, Debug, PartialEq)]
pub struct Guest {
    pub name: String,
    /// Their WhatsApp id, for a guest from the chat.
    pub jid: Option<String>,
    pub email: String,
    /// The address came from their own messages.
    pub found_in_chat: bool,
    pub invited: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Editing,
    Sending,
    Sent { link: String, count: usize },
    Failed(String),
}

/// An invite being prepared in the Znga chat.
#[derive(Clone, Debug, PartialEq)]
pub struct Invite {
    pub id: u64,
    pub account: String,
    pub chat: String,
    pub chat_title: String,
    pub title: String,
    /// "YYYY-MM-DD HH:MM", local, as edited.
    pub start: String,
    pub minutes: String,
    pub place: String,
    pub notes: String,
    pub guests: Vec<Guest>,
    /// Group members who could be added: (id, name).
    pub members: Vec<(String, String)>,
    /// An extra address being typed.
    pub extra: String,
    pub state: State,
}

pub fn local_text(seconds: i64, zone: &jiff::tz::TimeZone) -> String {
    jiff::Timestamp::from_second(seconds)
        .map(|t| {
            t.to_zoned(zone.clone())
                .strftime("%Y-%m-%d %H:%M")
                .to_string()
        })
        .unwrap_or_default()
}

impl Invite {
    pub fn new(event: &Event, zone: &jiff::tz::TimeZone) -> Self {
        Self {
            id: 0,
            account: String::new(),
            chat: String::new(),
            chat_title: String::new(),
            title: event.title.clone(),
            start: local_text(event.start, zone),
            minutes: ((event.end - event.start).max(0) / 60).max(15).to_string(),
            place: event.place.clone(),
            notes: event.notes.clone(),
            guests: Vec::new(),
            members: Vec::new(),
            extra: String::new(),
            state: State::Editing,
        }
    }

    /// The event as edited, when its time reads.
    pub fn event(&self, zone: &jiff::tz::TimeZone) -> Result<Event, String> {
        let civil = jiff::civil::DateTime::strptime("%Y-%m-%d %H:%M", self.start.trim())
            .map_err(|_| "Write the start as YYYY-MM-DD HH:MM.".to_owned())?;
        let start = civil
            .to_zoned(zone.clone())
            .map_err(|_| "That start time does not exist here.".to_owned())?
            .timestamp()
            .as_second();
        let minutes: i64 = self
            .minutes
            .trim()
            .parse()
            .ok()
            .filter(|m| *m > 0 && *m <= 24 * 60 * 14)
            .ok_or("Write how long it lasts in minutes.")?;
        if self.title.trim().is_empty() {
            return Err("Give the event a title.".into());
        }
        Ok(Event {
            title: self.title.trim().to_owned(),
            start,
            end: start + minutes * 60,
            place: self.place.trim().to_owned(),
            notes: self.notes.trim().to_owned(),
        })
    }

    /// The ticked guests without a usable email, by name
    /// (REQ-ZCAL-003.A3).
    pub fn missing(&self) -> Vec<&str> {
        self.guests
            .iter()
            .filter(|g| g.invited && !valid_email(&g.email))
            .map(|g| g.name.as_str())
            .collect()
    }

    /// Whether Send invites can be pressed.
    pub fn ready(&self, zone: &jiff::tz::TimeZone) -> bool {
        self.missing().is_empty()
            && self.event(zone).is_ok()
            && !matches!(self.state, State::Sending)
    }

    pub fn invited(&self) -> Vec<&Guest> {
        self.guests
            .iter()
            .filter(|g| g.invited && valid_email(&g.email))
            .collect()
    }
}

/// An email for a person: the book's, else one they wrote in the chat
/// (REQ-ZCAL-003.A2). `their_texts` are that person's own messages.
pub fn email_for<'a>(
    book: &Book,
    jid: &str,
    their_texts: impl Iterator<Item = &'a str>,
) -> (String, bool) {
    if let Some(email) = book.get(&person_key(jid)) {
        return (email.clone(), false);
    }
    let mut found = None;
    for text in their_texts {
        if let Some(email) = email_in(text) {
            found = Some(email);
        }
    }
    match found {
        Some(email) => (email, true),
        None => (String::new(), false),
    }
}

/// Who an invite starts with (REQ-ZCAL-003.A1): the other person of a
/// direct chat; in a group, the sender and those mentioned, never `me`.
pub fn guests_for(
    group: bool,
    chat: &str,
    sender: Option<&str>,
    mentioned: &[String],
    me: &[String],
) -> Vec<String> {
    let mine = |jid: &str| me.iter().any(|m| person_key(m) == person_key(jid));
    let mut out: Vec<String> = Vec::new();
    let mut push = |jid: &str| {
        if !jid.is_empty() && !mine(jid) && !out.iter().any(|o| person_key(o) == person_key(jid)) {
            out.push(jid.to_owned());
        }
    };
    if group {
        if let Some(sender) = sender {
            push(sender);
        }
        for jid in mentioned {
            push(jid);
        }
    } else {
        push(chat);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn appointments_are_told_apart_from_chatter() {
        for yes in [
            "Can we meet tomorrow at 5pm?",
            "Dentist on Friday 10:30",
            "dinner on saturday?",
            "Call at 3 tomorrow",
            "Meeting 12/5 at 14:00",
            "see you on the 21st at 7.30pm",
        ] {
            assert!(looks_like_appointment(yes), "{yes}");
        }
        for no in [
            "ok see you",
            "I'm 5 minutes away",
            "tomorrow is fine",
            "lol 10/10",
            "thanks for today",
        ] {
            assert!(!looks_like_appointment(no), "{no}");
        }
    }

    #[test]
    fn emails_are_found_and_checked() {
        assert_eq!(
            email_in("my email is Ada.L@Example.com, send it there").as_deref(),
            Some("ada.l@example.com")
        );
        assert_eq!(email_in("no address here @ all"), None);
        assert!(valid_email("a@b.co"));
        assert!(!valid_email("a@b"));
        assert!(!valid_email("a b@c.com"));
        assert!(!valid_email(""));
    }

    #[test]
    fn the_book_comes_first_then_the_chat() {
        let mut book = Book::new();
        let texts = ["hi", "mail me at ada@chat.example"];
        assert_eq!(
            email_for(&book, "4477@s.whatsapp.net", texts.into_iter()),
            ("ada@chat.example".into(), true)
        );
        book.insert("4477".into(), "ada@saved.example".into());
        assert_eq!(
            email_for(&book, "4477:3@s.whatsapp.net", texts.into_iter()),
            ("ada@saved.example".into(), false)
        );
        assert_eq!(
            email_for(&Book::new(), "1@s.whatsapp.net", ["hi"].into_iter()),
            (String::new(), false)
        );
    }

    #[test]
    fn guests_come_from_the_chat_and_never_include_me() {
        let me = vec!["999@s.whatsapp.net".to_owned()];
        assert_eq!(
            guests_for(false, "111@s.whatsapp.net", None, &[], &me),
            vec!["111@s.whatsapp.net"]
        );
        let group = guests_for(
            true,
            "g@g.us",
            Some("222@s.whatsapp.net"),
            &[
                "333@s.whatsapp.net".into(),
                "999:2@s.whatsapp.net".into(),
                "222@s.whatsapp.net".into(),
            ],
            &me,
        );
        assert_eq!(group, vec!["222@s.whatsapp.net", "333@s.whatsapp.net"]);
        assert!(guests_for(true, "g@g.us", Some("999@s.whatsapp.net"), &[], &me).is_empty());
    }

    #[test]
    fn an_invite_waits_for_every_ticked_guests_email() {
        let zone = jiff::tz::TimeZone::UTC;
        let event = Event {
            title: "Coffee".into(),
            start: 1_800_000_000,
            end: 1_800_003_600,
            place: String::new(),
            notes: String::new(),
        };
        let mut invite = Invite::new(&event, &zone);
        assert_eq!(invite.minutes, "60");
        invite.guests.push(Guest {
            name: "Ada".into(),
            jid: Some("1@s.whatsapp.net".into()),
            email: String::new(),
            found_in_chat: false,
            invited: true,
        });
        assert_eq!(invite.missing(), vec!["Ada"]);
        assert!(!invite.ready(&zone));
        invite.guests[0].email = "ada@example.com".into();
        assert!(invite.ready(&zone));
        assert_eq!(invite.event(&zone).unwrap(), event);
        invite.start = "tomorrow-ish".into();
        assert!(invite.event(&zone).is_err());
    }
}
