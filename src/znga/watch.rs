//! Watches (REQ-ZAGENT-003): groups and channels the person picked, what
//! to look for in their new messages, and the action to run on a match.
//!
//! Everything here is plain data and rules. The app side (asking the
//! engine about a description, running the action, the Watches page) is
//! in [`super::agent_ui`].

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

/// The most runs a watch makes in a day (REQ-ZAGENT-003.A5).
pub const DAILY_RUNS: usize = 30;
/// The most runs kept in each watch's log.
pub const LOG_KEEP: usize = 200;

/// A chat a watch covers: a group or a followed channel.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WatchedChat {
    pub id: String,
    pub title: String,
}

/// A group member a watch listens to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Member {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Watch {
    pub id: u64,
    pub name: String,
    pub chats: Vec<WatchedChat>,
    /// Checked on this computer, ignoring case.
    pub keywords: Vec<String>,
    /// Checked by Znga's engine, e.g. "someone asks for a price".
    pub description: String,
    /// Empty: anyone.
    pub from: Vec<Member>,
    /// The saved action it runs (REQ-ZAGENT-002).
    pub action: u64,
    pub on: bool,
    /// When it was made or last turned on: it reads only messages from
    /// then on, never the archive.
    pub since: i64,
}

impl Watch {
    pub fn new(id: u64, now: i64) -> Self {
        Self {
            id,
            name: String::new(),
            chats: Vec::new(),
            keywords: Vec::new(),
            description: String::new(),
            from: Vec::new(),
            action: 0,
            on: true,
            since: now,
        }
    }

    /// Whether it can be saved, or why not.
    pub fn validate(&self) -> Result<(), String> {
        if self.name.trim().is_empty() {
            return Err("Give the watch a name.".into());
        }
        if self.chats.is_empty() {
            return Err("Pick at least one group or channel.".into());
        }
        if self.keywords.iter().all(|k| k.trim().is_empty()) && self.description.trim().is_empty() {
            return Err("Add keywords, a description, or both.".into());
        }
        if self.action == 0 {
            return Err("Pick the action to run.".into());
        }
        Ok(())
    }

    pub fn covers(&self, chat: &str) -> bool {
        self.chats.iter().any(|c| c.id == chat)
    }

    /// Turns it on or off. Turning it on starts from now: messages that
    /// came while it was paused are never read.
    pub fn set_on(&mut self, on: bool, now: i64) {
        if on && !self.on {
            self.since = now;
        }
        self.on = on;
    }
}

/// Keywords from what the person typed: comma-separated.
pub fn parse_keywords(text: &str) -> Vec<String> {
    text.split(',')
        .map(|k| k.trim().to_owned())
        .filter(|k| !k.is_empty())
        .collect()
}

/// A new message, as a watch sees it.
#[derive(Clone, Debug)]
pub struct Incoming<'a> {
    pub chat: &'a str,
    pub message: &'a str,
    pub sender: &'a str,
    pub from_me: bool,
    pub text: &'a str,
    pub at: i64,
    /// A group or a followed channel, neither locked nor excluded.
    pub watchable: bool,
}

/// What a watch makes of a message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Its keywords match: run the action.
    Run,
    /// Its description must be asked of the engine first.
    Ask,
}

/// The phone-number or lid part of a WhatsApp id.
fn user(id: &str) -> &str {
    id.split(['@', ':']).next().unwrap_or(id)
}

/// Whether `watch` wants `message`, checked on this computer. `None`: it
/// runs nothing (REQ-ZAGENT-003.A1, A3, A4, A5).
pub fn matches(watch: &Watch, message: &Incoming) -> Option<Verdict> {
    if !watch.on
        || message.from_me
        || !message.watchable
        || !watch.covers(message.chat)
        || message.at < watch.since
    {
        return None;
    }
    if !watch.from.is_empty()
        && !watch
            .from
            .iter()
            .any(|m| user(&m.id) == user(message.sender))
    {
        return None;
    }
    let keywords: Vec<String> = watch
        .keywords
        .iter()
        .map(|k| k.trim().to_lowercase())
        .filter(|k| !k.is_empty())
        .collect();
    let text = message.text.to_lowercase();
    if !keywords.is_empty() && !keywords.iter().any(|k| text.contains(k.as_str())) {
        return None;
    }
    if watch.description.trim().is_empty() {
        Some(Verdict::Run)
    } else {
        Some(Verdict::Ask)
    }
}

/// One run in a watch's log.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Run {
    pub watch: u64,
    pub at: i64,
    pub chat: String,
    pub chat_title: String,
    pub message: String,
    /// What came of it; empty while it runs.
    pub result: String,
    #[serde(default)]
    pub seen: bool,
}

/// What [`Watches::start`] decided.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Start {
    /// Go ahead; the run is in the log.
    Go,
    /// This message ran it already.
    Done,
    /// The day's runs are used up. `tell` is true the first time today.
    Capped { tell: bool },
}

/// The person's watches on one account, and their runs.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Watches {
    pub list: Vec<Watch>,
    pub runs: Vec<Run>,
    /// Messages being asked of the engine: (watch, chat, message).
    asking: HashSet<(u64, String, String)>,
    /// Watches told today they reached the cap: (watch, day start).
    told: HashSet<(u64, i64)>,
}

impl Watches {
    pub fn restore(&mut self, list: Vec<Watch>, runs: Vec<Run>) {
        self.list = list;
        self.runs = runs;
    }

    pub fn get(&self, id: u64) -> Option<&Watch> {
        self.list.iter().find(|w| w.id == id)
    }

    pub fn next_id(&self) -> u64 {
        self.list.iter().map(|w| w.id).max().unwrap_or(0) + 1
    }

    /// Saves a new (id 0) or edited watch.
    pub fn save(&mut self, mut watch: Watch) -> Result<u64, String> {
        watch.validate()?;
        if watch.id == 0 {
            watch.id = self.next_id();
        }
        let id = watch.id;
        match self.list.iter_mut().find(|w| w.id == id) {
            Some(old) => *old = watch,
            None => self.list.push(watch),
        }
        Ok(id)
    }

    pub fn delete(&mut self, id: u64) {
        self.list.retain(|w| w.id != id);
        self.runs.retain(|r| r.watch != id);
    }

    /// Runs `watch` made since `day_start`.
    pub fn runs_today(&self, watch: u64, day_start: i64) -> usize {
        self.runs
            .iter()
            .filter(|r| r.watch == watch && r.at >= day_start)
            .count()
    }

    fn ran(&self, watch: u64, chat: &str, message: &str) -> bool {
        self.runs
            .iter()
            .any(|r| r.watch == watch && r.chat == chat && r.message == message)
    }

    /// Which watches want `message`, and how (REQ-ZAGENT-003.A1, A3, A4).
    /// A message already run, or being asked about, is left out.
    pub fn observe(&mut self, message: &Incoming) -> Vec<(u64, Verdict)> {
        let mut out = Vec::new();
        for watch in &self.list {
            let Some(verdict) = matches(watch, message) else {
                continue;
            };
            let key = (
                watch.id,
                message.chat.to_owned(),
                message.message.to_owned(),
            );
            if self.ran(watch.id, message.chat, message.message) || self.asking.contains(&key) {
                continue;
            }
            if verdict == Verdict::Ask {
                self.asking.insert(key);
            }
            out.push((watch.id, verdict));
        }
        out
    }

    /// The engine answered about a message.
    pub fn answered(&mut self, watch: u64, chat: &str, message: &str) {
        self.asking
            .remove(&(watch, chat.to_owned(), message.to_owned()));
    }

    /// Starts a run, logging it, unless the message ran it already or the
    /// day's runs are used up (REQ-ZAGENT-003.A1, A5).
    pub fn start(
        &mut self,
        watch: u64,
        chat: &str,
        chat_title: &str,
        message: &str,
        now: i64,
        day_start: i64,
    ) -> Start {
        if self.ran(watch, chat, message) {
            return Start::Done;
        }
        if self.runs_today(watch, day_start) >= DAILY_RUNS {
            return Start::Capped {
                tell: self.told.insert((watch, day_start)),
            };
        }
        self.runs.push(Run {
            watch,
            at: now,
            chat: chat.to_owned(),
            chat_title: chat_title.to_owned(),
            message: message.to_owned(),
            result: String::new(),
            seen: false,
        });
        let kept: Vec<usize> = self
            .runs
            .iter()
            .enumerate()
            .filter(|(_, r)| r.watch == watch)
            .map(|(i, _)| i)
            .collect();
        if kept.len() > LOG_KEEP {
            let drop: HashSet<usize> = kept[..kept.len() - LOG_KEEP].iter().copied().collect();
            let mut index = 0;
            self.runs.retain(|_| {
                let keep = !drop.contains(&index);
                index += 1;
                keep
            });
        }
        Start::Go
    }

    /// What came of a run (REQ-ZAGENT-003.A6).
    pub fn finish(&mut self, watch: u64, chat: &str, message: &str, result: String) {
        if let Some(run) = self
            .runs
            .iter_mut()
            .rev()
            .find(|r| r.watch == watch && r.chat == chat && r.message == message)
        {
            run.result = result;
        }
    }

    /// A watch's log, newest first.
    pub fn log(&self, watch: u64) -> Vec<&Run> {
        self.runs
            .iter()
            .rev()
            .filter(|r| r.watch == watch)
            .collect()
    }

    /// Results the person has not seen, for the rail's badge.
    pub fn unseen(&self) -> u32 {
        self.runs
            .iter()
            .filter(|r| !r.seen && !r.result.is_empty())
            .count() as u32
    }

    pub fn mark_seen(&mut self) -> bool {
        let mut changed = false;
        for run in &mut self.runs {
            if !run.seen && !run.result.is_empty() {
                run.seen = true;
                changed = true;
            }
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GROUP: &str = "shop@g.us";
    const CHANNEL: &str = "deals@newsletter";

    fn watch() -> Watch {
        Watch {
            id: 1,
            name: "Orders".into(),
            chats: vec![
                WatchedChat {
                    id: GROUP.into(),
                    title: "Shop".into(),
                },
                WatchedChat {
                    id: CHANNEL.into(),
                    title: "Deals".into(),
                },
            ],
            keywords: vec!["order".into(), "Price".into()],
            description: String::new(),
            from: Vec::new(),
            action: 7,
            on: true,
            since: 100,
        }
    }

    fn incoming<'a>(chat: &'a str, message: &'a str, text: &'a str) -> Incoming<'a> {
        Incoming {
            chat,
            message,
            sender: "4471234@s.whatsapp.net",
            from_me: false,
            text,
            at: 200,
            watchable: true,
        }
    }

    fn watches(watch: Watch) -> Watches {
        Watches {
            list: vec![watch],
            ..Watches::default()
        }
    }

    /// REQ-ZAGENT-003.A1
    #[test]
    fn req_zagent_003_a1() {
        let mut all = watches(watch());
        let m = incoming(GROUP, "m1", "I'd like to ORDER three mugs");
        assert_eq!(all.observe(&m), vec![(1, Verdict::Run)]);
        assert_eq!(all.start(1, GROUP, "Shop", "m1", 200, 0), Start::Go);
        // The same message again, and after a restart.
        assert!(all.observe(&m).is_empty());
        assert_eq!(all.start(1, GROUP, "Shop", "m1", 201, 0), Start::Done);
        let mut restarted = Watches::default();
        restarted.restore(all.list.clone(), all.runs.clone());
        assert!(
            restarted.observe(&m).is_empty(),
            "never twice after a restart"
        );
        // No keyword: nothing.
        assert!(all.observe(&incoming(GROUP, "m2", "hello all")).is_empty());
        // Older than the watch: the archive is never read.
        let old = Incoming {
            at: 50,
            ..incoming(GROUP, "m3", "order")
        };
        assert!(all.observe(&old).is_empty());
        // Not a chat it covers.
        assert!(
            all.observe(&incoming("other@g.us", "m4", "order"))
                .is_empty()
        );
    }

    /// REQ-ZAGENT-003.A2
    #[test]
    fn req_zagent_003_a2() {
        let mut all = watches(watch());
        let m = incoming(CHANNEL, "c1", "New price list is out");
        assert_eq!(all.observe(&m), vec![(1, Verdict::Run)]);
    }

    /// REQ-ZAGENT-003.A3
    #[test]
    fn req_zagent_003_a3() {
        let mut described = Watch {
            keywords: Vec::new(),
            description: "someone asks for a price".into(),
            ..watch()
        };
        assert_eq!(
            matches(&described, &incoming(GROUP, "m1", "hello all")),
            Some(Verdict::Ask),
            "a description alone asks about every message"
        );
        described.keywords = vec!["price".into()];
        assert_eq!(
            matches(&described, &incoming(GROUP, "m1", "hello all")),
            None,
            "with keywords, only messages that have one"
        );
        assert_eq!(
            matches(&described, &incoming(GROUP, "m2", "what's the price?")),
            Some(Verdict::Ask)
        );
        // One question per message while the engine thinks.
        let mut all = watches(described);
        let m = incoming(GROUP, "m2", "what's the price?");
        assert_eq!(all.observe(&m), vec![(1, Verdict::Ask)]);
        assert!(all.observe(&m).is_empty());
        all.answered(1, GROUP, "m2");
        assert_eq!(all.observe(&m).len(), 1);
    }

    /// REQ-ZAGENT-003.A4
    #[test]
    fn req_zagent_003_a4() {
        let only_ada = Watch {
            from: vec![Member {
                id: "4400000@s.whatsapp.net".into(),
                name: "Ada".into(),
            }],
            ..watch()
        };
        let m = incoming(GROUP, "m1", "order please");
        assert_eq!(matches(&only_ada, &m), None, "a member it does not cover");
        let from_ada = Incoming {
            sender: "4400000:3@s.whatsapp.net",
            ..m.clone()
        };
        assert_eq!(matches(&only_ada, &from_ada), Some(Verdict::Run));
        let mine = Incoming {
            from_me: true,
            ..m.clone()
        };
        assert_eq!(matches(&watch(), &mine), None, "the person's own message");
        let locked = Incoming {
            watchable: false,
            ..m
        };
        assert_eq!(matches(&watch(), &locked), None, "locked or excluded since");
    }

    /// REQ-ZAGENT-003.A5
    #[test]
    fn req_zagent_003_a5() {
        let mut paused = watch();
        paused.set_on(false, 150);
        assert_eq!(matches(&paused, &incoming(GROUP, "m1", "order")), None);
        paused.set_on(true, 300);
        assert_eq!(
            matches(&paused, &incoming(GROUP, "m1", "order")),
            None,
            "what came while paused is never read"
        );

        let mut all = watches(watch());
        let day = 1_000;
        for n in 0..DAILY_RUNS {
            let id = format!("m{n}");
            assert_eq!(
                all.start(1, GROUP, "Shop", &id, day + n as i64, day),
                Start::Go
            );
        }
        assert_eq!(
            all.start(1, GROUP, "Shop", "late", day + 99, day),
            Start::Capped { tell: true }
        );
        assert_eq!(
            all.start(1, GROUP, "Shop", "later", day + 100, day),
            Start::Capped { tell: false },
            "told once"
        );
        let next = day + 86_400;
        assert_eq!(
            all.start(1, GROUP, "Shop", "tomorrow", next, next),
            Start::Go
        );
    }

    /// REQ-ZAGENT-003.A6
    #[test]
    fn req_zagent_003_a6() {
        let mut all = watches(watch());
        all.start(1, GROUP, "Shop", "m1", 200, 0);
        all.start(1, GROUP, "Shop", "m2", 300, 0);
        assert_eq!(all.unseen(), 0, "still running");
        all.finish(1, GROUP, "m1", "Put a draft for Shop in Drafts.".into());
        let log = all.log(1);
        assert_eq!(log.len(), 2);
        assert_eq!((log[1].at, log[1].message.as_str()), (200, "m1"));
        assert_eq!(log[1].chat, GROUP, "links to its message");
        assert_eq!(log[1].result, "Put a draft for Shop in Drafts.");
        assert_eq!(all.unseen(), 1);
        assert!(all.mark_seen());
        assert_eq!(all.unseen(), 0);
        all.delete(1);
        assert!(all.log(1).is_empty());
    }

    #[test]
    fn a_watch_needs_a_name_chats_something_to_look_for_and_an_action() {
        assert_eq!(watch().validate(), Ok(()));
        assert!(
            Watch {
                name: " ".into(),
                ..watch()
            }
            .validate()
            .is_err()
        );
        assert!(
            Watch {
                chats: Vec::new(),
                ..watch()
            }
            .validate()
            .is_err()
        );
        assert!(
            Watch {
                keywords: Vec::new(),
                ..watch()
            }
            .validate()
            .is_err()
        );
        assert!(
            Watch {
                action: 0,
                ..watch()
            }
            .validate()
            .is_err()
        );
        assert_eq!(parse_keywords(" order, price ,,"), vec!["order", "price"]);
    }
}
