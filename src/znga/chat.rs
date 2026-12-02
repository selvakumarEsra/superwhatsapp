//! The Znga chat's bridge to the app (specs/znga-chat.md): what the person
//! writes to Znga, the buttons on its messages, the composer's Znga tools,
//! and everything Znga posts on its own. Only the Tauri interface turns
//! this on ([`super::Znga::chat_mode`]); the egui panel is unchanged.
//!
//! Nothing here sends a WhatsApp message except [`card_action`]'s Send,
//! which runs only from the person's click (REQ-ZCHAT-006.A4).

use crate::app::App;
use crate::model::Action;

use super::calendar;
use super::config::{Config, chat_key};
use super::drafts::{Draft, Kind as DraftKind};
use super::hooks;
use super::privacy::{ChatFacts, visible};
use super::promises::{Owes, State as PromiseState};
use super::prompt;
use super::sentinel::{Action as Act, Entry as AuditEntry, Origin};
use super::thread::{self, Card, Intent, Item, Kind, Posted, Question, Thread};
use super::{Offer, Purpose, VoiceState};

fn active(app: &App) -> String {
    app.account().id.as_str().to_owned()
}

/// Whether the Znga chat is in use: the Tauri interface with Znga on.
pub fn enabled(app: &App) -> bool {
    app.znga.chat_mode && app.znga.config.enabled
}

/// The person is looking at the Znga chat now.
pub fn reading(app: &App) -> bool {
    app.znga.chat_open && app.open_chat.is_none() && !hooks::away(app)
}

fn thread_of<'a>(app: &'a mut App, account: &str) -> &'a mut Thread {
    app.znga.threads.entry(account.to_owned()).or_default()
}

fn kind_on(config: &Config, kind: Kind) -> bool {
    match kind {
        Kind::NeedsYou => config.alerts,
        Kind::WelcomeBack => config.briefings,
        Kind::Digest => config.digests,
        Kind::Reminder => config.reminders,
    }
}

fn local_now() -> jiff::Zoned {
    jiff::Timestamp::now().to_zoned(jiff::tz::TimeZone::system())
}

fn minute_of(zoned: &jiff::Zoned) -> u32 {
    zoned.hour() as u32 * 60 + zoned.minute() as u32
}

fn day_of(zoned: &jiff::Zoned) -> i64 {
    (zoned.timestamp().as_second() + i64::from(zoned.offset().seconds())).div_euclid(86_400)
}

/// Inside the person's quiet hours now (REQ-ZCHAT-005.A4).
pub fn quiet(config: &Config) -> bool {
    let (Some(from), Some(to)) = (
        thread::parse_hhmm(&config.quiet_from),
        thread::parse_hhmm(&config.quiet_to),
    ) else {
        return false;
    };
    config.quiet_hours && thread::in_quiet(minute_of(&local_now()), from, to)
}

/// Every chat of the active account as (id, title), locked and excluded
/// ones included so naming one can be refused.
fn all_chats(app: &App) -> Vec<(String, String)> {
    app.account()
        .chats
        .iter()
        .map(|chat| (chat.id.clone(), app.chat_title(chat)))
        .collect()
}

/// Whether Znga may read `chat` on `account`. Unknown chats are not.
fn chat_visible(app: &App, account: &str, chat: &str) -> bool {
    app.accounts
        .iter()
        .find(|known| known.id.as_str() == account)
        .and_then(|known| known.chats.iter().find(|c| c.id == chat))
        .is_some_and(|found| visible(&app.znga.config, ChatFacts::of(account, found)))
}

/// Znga's answer to something the person asked (REQ-ZCHAT-002).
pub fn answer(app: &mut App, account: &str, text: impl Into<String>, items: Vec<Item>) {
    let reading = reading(app) && account == active(app);
    let now = crate::util::now();
    thread_of(app, account).post(text, items, now, reading);
}

/// An answer that may cite messages by number (REQ-ZANS-001). Only
/// messages from chats Znga may still read are kept.
pub fn answer_cited(
    app: &mut App,
    account: &str,
    text: impl Into<String>,
    refs: Vec<super::answer::Ref>,
) {
    answer_cited_with(app, account, text, refs, Vec::new());
}

/// [`answer_cited`] with cards, such as the notes it used
/// (REQ-ZAGENT-006).
pub fn answer_cited_with(
    app: &mut App,
    account: &str,
    text: impl Into<String>,
    refs: Vec<super::answer::Ref>,
    items: Vec<Item>,
) {
    let refs: Vec<_> = refs
        .into_iter()
        .filter(|r| chat_visible(app, account, &r.chat))
        .collect();
    let reading = reading(app) && account == active(app);
    let now = crate::util::now();
    thread_of(app, account).post_cited(text, items, refs, now, reading);
}

/// A line saying what the person asked for, written as theirs.
/// The person's request as a line of theirs in the Znga chat.
pub(super) fn asked_note(app: &mut App, text: impl Into<String>) {
    asked_line(app, text);
}

fn asked_line(app: &mut App, text: impl Into<String>) {
    let account = active(app);
    let now = crate::util::now();
    thread_of(app, &account).post_person(text, now);
}

/// Something Znga says on its own (REQ-ZCHAT-005): only when its kind is
/// on, never naming a locked or excluded chat, folded and paced by the
/// thread, with a "Znga" notification for a new message.
pub fn unasked(app: &mut App, account: &str, kind: Kind, line: String, items: Vec<Item>) {
    if !enabled(app) || !kind_on(&app.znga.config, kind) {
        return;
    }
    let hidden = items
        .iter()
        .filter_map(|item| item.card.chat())
        .any(|chat| !chat_visible(app, account, chat));
    if hidden {
        return;
    }
    let reading = reading(app) && account == active(app);
    let quiet = quiet(&app.znga.config);
    let now = crate::util::now();
    let posted = thread_of(app, account).unasked(kind, line.clone(), items, now, reading, quiet);
    if matches!(posted, Posted::New(_)) && !reading {
        notify(app, account, &line);
    }
}

fn notify(app: &mut App, account: &str, line: &str) {
    let now = crate::util::now();
    if app.znga.audit.check(&Act::Notify, Origin::Schedule, now) {
        hooks::notify(
            app,
            "Znga".into(),
            hooks::clip(line, 140),
            account,
            "",
            None,
        );
    }
}

/// Puts text in front of a chat's composer.
fn offer(app: &mut App, chat: &str, text: &str, rewrite: bool) {
    app.znga.next_offer += 1;
    app.znga.offer = Some(Offer {
        id: app.znga.next_offer,
        chat: chat.to_owned(),
        text: text.to_owned(),
        rewrite,
    });
}

/// Says an error from a request the person made in the chat, and clears
/// the panel's status line, which the chat replaces.
fn say_status_error(app: &mut App) {
    if let Some(status) = app.znga.status.take()
        && status.error
    {
        let account = active(app);
        let text = thread::explain_error(&status.text, app.znga.config.engine);
        answer(app, &account, text, Vec::new());
    }
}

// ---------------------------------------------------------------------
// What the person writes to Znga (REQ-ZCHAT-002, REQ-ZCHAT-006).

/// A message the person wrote in the Znga chat.
/// Opens the Znga chat in place of the open conversation (REQ-ZCHAT-001.A6).
pub fn open_thread(app: &mut App) {
    if app.open_chat.is_some() {
        app.actions.push(crate::model::Action::CloseChat);
    }
    if app.page != crate::model::Page::Chats {
        app.actions
            .push(crate::model::Action::Open(crate::model::Page::Chats));
    }
    app.znga.chat_open = true;
    let account = active(app);
    app.znga.threads.entry(account).or_default().mark_read();
}

pub fn send_message(app: &mut App, text: &str) {
    let text = text.trim();
    if text.is_empty() || !enabled(app) {
        return;
    }
    let account = active(app);
    let now = crate::util::now();
    let quoted = app.znga.reply_to.take();
    let thread = thread_of(app, &account);
    thread.post_person(text, now);
    if let Some((_, quoted)) = quoted {
        // A reply to an answer is a question about it (REQ-ZANS-003.A3).
        thread.question = None;
        ask(app, replying(&quoted, text));
        return;
    }
    if let Some(question) = thread.question.take() {
        if let Some(choice) = thread::pick(text, &question.choices).cloned() {
            resolve(app, question.intent, choice);
            return;
        }
        if matches!(thread::intent(text), Intent::Ask(_)) {
            // Neither a pick nor a new instruction: ask again.
            let again = Question {
                intent: question.intent,
                choices: question.choices,
            };
            ask_which(app, again);
            return;
        }
    }
    match thread::intent(text) {
        Intent::Done => {
            let found = thread_of(app, &account).latest_needs_you();
            match found {
                Some((entry, index)) => {
                    thread_of(app, &account).settle(entry, index, "Done");
                    answer(app, &account, "Marked done.", Vec::new());
                }
                None => answer(app, &account, "Nothing is waiting for you.", Vec::new()),
            }
        }
        Intent::Tell { rest, how, soft } => tell(app, &rest, how, soft, text),
        Intent::Remind { what } => remind(app, &what),
        Intent::CatchUp { name } => catch_up_named(app, &name),
        Intent::Ask(question) => ask(app, question),
    }
}

/// The question sent for a reply to one of Znga's answers.
pub fn replying(quoted: &str, text: &str) -> String {
    let quoted: String = quoted.chars().take(3000).collect();
    format!("About your earlier answer:\n\"\"\"\n{quoted}\n\"\"\"\n\n{text}")
}

fn ask_which(app: &mut App, question: Question) {
    let account = active(app);
    let list = question
        .choices
        .iter()
        .enumerate()
        .map(|(n, (_, title))| format!("{}. {title}", n + 1))
        .collect::<Vec<_>>()
        .join("\n");
    answer(
        app,
        &account,
        format!("Which one do you mean?\n{list}\nAnswer with the number or the full name."),
        Vec::new(),
    );
    thread_of(app, &account).question = Some(question);
}

/// Narrows matches to chats Znga may read; one left is the one meant, as
/// the hidden ones do not exist for Znga.
fn readable_choices(app: &App, found: Vec<&(String, String)>) -> Vec<(String, String)> {
    let account = active(app);
    let all: Vec<(String, String)> = found.into_iter().cloned().collect();
    let readable: Vec<(String, String)> = all
        .iter()
        .filter(|(id, _)| chat_visible(app, &account, id))
        .cloned()
        .collect();
    if readable.is_empty() { all } else { readable }
}

fn resolve(app: &mut App, intent: Intent, (chat, title): (String, String)) {
    match intent {
        Intent::Tell { rest, how, .. } => {
            let message = thread::addressee(&rest, &all_chats(app))
                .map(|(_, message)| message)
                .filter(|message| !message.is_empty())
                .unwrap_or_else(|| {
                    // The name was only partly given; the rest is the message.
                    rest.split_once(' ')
                        .map_or(rest.clone(), |(_, m)| m.to_owned())
                });
            let message = format!("{how}{}", thread::task_message(&message));
            draft_to(app, &chat, &title, &message);
        }
        Intent::Remind { what } => remind_for(app, &what, Some((chat, title))),
        Intent::CatchUp { .. } => catch_up_chat(app, &chat),
        Intent::Done | Intent::Ask(_) => {}
    }
}

/// The Sentinel's check before Znga reads a chat the person named
/// (REQ-ZCHAT-006.A3). A refusal is said in the chat and logged.
fn may_read(app: &mut App, chat: &str) -> bool {
    let account = active(app);
    let hidden = !chat_visible(app, &account, chat);
    let now = crate::util::now();
    let allowed = app
        .znga
        .audit
        .check(&Act::Read { hidden }, Origin::Person, now);
    if !allowed {
        answer(
            app,
            &account,
            "I can't do that: that chat is locked or excluded, and Znga never reads those.",
            Vec::new(),
        );
    }
    allowed
}

/// Words that start a question about the person, not a task for a chat:
/// "ask me something", "let us see".
fn about_the_person(rest: &str) -> bool {
    let first = rest
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .trim_end_matches([',', ':'])
        .to_lowercase();
    matches!(
        first.as_str(),
        "me" | "us" | "myself" | "ourselves" | "znga"
    )
}

fn tell(app: &mut App, rest: &str, how: &'static str, soft: bool, text: &str) {
    let account = active(app);
    let chats = all_chats(app);
    let found = if soft && about_the_person(rest) {
        None
    } else {
        thread::addressee(rest, &chats)
    };
    match found {
        // "ask …" or "send …" naming no chat is a question for Znga
        // (REQ-ZCHAT-008.A4).
        None if soft => ask(app, text.to_owned()),
        None => answer(
            app,
            &account,
            "I couldn't tell who you mean. Use their name as it appears in your chats, like \
             \"tell Ada I'll call at 5\".",
            Vec::new(),
        ),
        Some((found, message)) => {
            let choices = readable_choices(app, found);
            if choices.len() > 1 {
                ask_which(
                    app,
                    Question {
                        intent: Intent::Tell {
                            rest: rest.to_owned(),
                            how,
                            soft,
                        },
                        choices,
                    },
                );
            } else if message.is_empty() {
                answer(
                    app,
                    &account,
                    format!("What should I tell {}?", choices[0].1),
                    Vec::new(),
                );
            } else {
                let (chat, title) = choices[0].clone();
                let message = format!("{how}{}", thread::task_message(&message));
                draft_to(app, &chat, &title, &message);
            }
        }
    }
}

/// A draft to `chat` saying `message`, posted with Send, Edit in chat and
/// Discard. Nothing is sent (REQ-ZCHAT-006.A1).
fn draft_to(app: &mut App, chat: &str, title: &str, message: &str) {
    if !may_read(app, chat) {
        return;
    }
    let account = active(app);
    let now = crate::util::now();
    app.znga
        .audit
        .check(&Act::Draft { chat }, Origin::Person, now);
    app.znga.asked.insert(chat_key(&account, chat));
    if app.znga.config.send_tasks {
        app.znga.tasked.insert(chat_key(&account, chat));
    }
    let lines = hooks::lines_n(app, &account, chat, 20);
    let twin = hooks::twin_for(app, &account, chat);
    let prompt = prompt::tell(&twin, title, message, &lines);
    let purpose = Purpose::Draft {
        kind: DraftKind::Update,
        account: account.clone(),
        chat: chat.to_owned(),
        chat_title: title.to_owned(),
    };
    if let Err(error) = app.znga.submit(prompt, purpose) {
        app.znga.asked.remove(&chat_key(&account, chat));
        app.znga.tasked.remove(&chat_key(&account, chat));
        let text = thread::explain_error(&error, app.znga.config.engine);
        answer(app, &account, text, Vec::new());
    }
}

fn remind(app: &mut App, what: &str) {
    let chats = all_chats(app);
    let named = thread::mentioned(what, &chats).cloned();
    remind_for(app, what, named);
}

/// Keeps a promise to remind the person (REQ-ZCHAT-006).
fn remind_for(app: &mut App, what: &str, chat: Option<(String, String)>) {
    if let Some((id, _)) = &chat
        && !may_read(app, id)
    {
        return;
    }
    let account = active(app);
    let now = crate::util::now();
    app.znga.audit.check(&Act::Remind, Origin::Person, now);
    let zone = jiff::tz::TimeZone::system();
    let local = local_now();
    let due = thread::due_in(what, local.datetime())
        .and_then(|at| at.to_zoned(zone).ok())
        .map(|at| at.timestamp().as_second());
    let (chat, title) = chat.unwrap_or_default();
    app.znga.promises.add(
        &account,
        &chat,
        &title,
        vec![(Owes::Me, what.to_owned(), due)],
        now,
    );
    let when = match due {
        Some(at) => format!(
            ", {}",
            jiff::Timestamp::from_second(at)
                .map(|t| t
                    .to_zoned(jiff::tz::TimeZone::system())
                    .strftime("%A %-d %B at %H:%M")
                    .to_string())
                .unwrap_or_default()
        ),
        None => " (no time given: it is in your open promises)".into(),
    };
    answer(
        app,
        &account,
        format!("I'll remind you to {what}{when}."),
        Vec::new(),
    );
}

fn catch_up_named(app: &mut App, name: &str) {
    let account = active(app);
    let chats = all_chats(app);
    let mut found = thread::candidates(name, &chats);
    for suffix in [" group", " chat"] {
        if found.is_empty()
            && let Some(short) = name.to_lowercase().strip_suffix(suffix)
        {
            found = thread::candidates(short, &chats);
        }
    }
    if found.is_empty() {
        answer(
            app,
            &account,
            format!("I couldn't find a chat called \"{name}\"."),
            Vec::new(),
        );
        return;
    }
    let choices = readable_choices(app, found);
    if choices.len() > 1 {
        ask_which(
            app,
            Question {
                intent: Intent::CatchUp {
                    name: name.to_owned(),
                },
                choices,
            },
        );
    } else {
        catch_up_chat(app, &choices[0].0.clone());
    }
}

fn catch_up_chat(app: &mut App, chat: &str) {
    if !may_read(app, chat) {
        return;
    }
    hooks::request_catch_up_for(app, chat);
    say_status_error(app);
}

/// A question for the archive, answered in the chat (REQ-ZCHAT-002.A1).
fn ask(app: &mut App, question: String) {
    let account = active(app);
    let history: Vec<super::provider::Turn> = {
        let thread = thread_of(app, &account);
        let entries = thread.entries();
        // The question itself is the last entry.
        let skip = entries.len().saturating_sub(21);
        entries[skip..entries.len().saturating_sub(1)]
            .iter()
            .filter(|e| e.items.is_empty() && !e.text.starts_with('⚠'))
            .map(|e| super::provider::Turn {
                from_user: e.from_person,
                text: e.text.clone(),
                images: Vec::new(),
            })
            .collect()
    };
    let ask = app.znga.begin_ask(super::archive_ask::Asking {
        origin: super::archive_ask::AskOrigin::Thread {
            account: account.clone(),
        },
        question: question.clone(),
        history: history.clone(),
        hits: Vec::new(),
        refs: Vec::new(),
    });
    if let Err(error) = app.znga.submit(
        prompt::plan_search(&question, &history),
        Purpose::Plan { ask },
    ) {
        app.znga.asking.remove(&ask);
        let text = thread::explain_error(&error, app.znga.config.engine);
        answer(app, &account, text, Vec::new());
    }
}

/// The answer that is being written now, for the chat: `Some("")` while
/// Znga is still searching or thinking.
pub fn writing(app: &App) -> Option<String> {
    let account = active(app);
    let thread_ask = |ask: &u64| {
        app.znga.asking.get(ask).is_some_and(|a| {
            matches!(&a.origin, super::archive_ask::AskOrigin::Thread { account: a } if *a == account)
        })
    };
    if let Some((_, text)) = app
        .znga
        .runner
        .partial(|p| matches!(p, Purpose::Answer { ask } if thread_ask(ask)))
    {
        return Some(text.to_owned());
    }
    let busy = app.znga.runner.is_waiting(|p| match p {
        Purpose::Plan { ask } => thread_ask(ask),
        Purpose::Draft {
            kind,
            account: a,
            chat,
            ..
        } => {
            *a == account
                && (!matches!(kind, DraftKind::AutoReply | DraftKind::CheckIn)
                    || app.znga.asked.contains(&chat_key(a, chat)))
        }
        Purpose::CatchUp { account: a, .. } | Purpose::Events { account: a, .. } => *a == account,
        Purpose::Voice { .. } | Purpose::Briefing { proactive: false } => true,
        _ => false,
    });
    busy.then(String::new)
}

/// Stop: ends the answer being written, keeping what was written.
pub fn stop(app: &mut App) {
    hooks::stop_ask(app);
}

// ---------------------------------------------------------------------
// The buttons on Znga's messages (REQ-ZCHAT-003).

fn open_chat(app: &mut App, chat: &str) {
    app.znga.chat_open = false;
    app.actions.push(Action::OpenChat(chat.to_owned()));
}

/// Whether an answer may link to a message of `chat`: only chats Znga may
/// still read (REQ-ZANS-001.A5).
pub fn may_link(app: &App, chat: &str) -> bool {
    chat_visible(app, &active(app), chat)
}

/// A cited message: its chat opens at it, highlighted, loading older
/// history when needed (REQ-ZANS-001.A1).
pub fn open_message(app: &mut App, chat: &str, message: &str) {
    if !may_link(app, chat) {
        return;
    }
    app.znga.chat_open = false;
    app.actions.push(Action::OpenMessage {
        chat: chat.to_owned(),
        message: message.to_owned(),
    });
}

/// A cited message's chat, from the Sources list.
pub fn open_cited_chat(app: &mut App, chat: &str) {
    if may_link(app, chat) {
        open_chat(app, chat);
    }
}

/// Forwards Znga's text: `chat` opens with it offered above its composer,
/// as Edit in chat does. Nothing is sent (REQ-ZANS-003.A4).
pub fn forward(app: &mut App, chat: &str, text: &str) {
    if !tools_for(app, chat) || text.trim().is_empty() {
        return;
    }
    open_chat(app, chat);
    offer(app, chat, text, false);
}

/// The person pressed `action` on card `index` of message `entry`. A card
/// already acted on does nothing (REQ-ZCHAT-003.A2).
pub fn card_action(app: &mut App, entry: u64, index: usize, action: &str) {
    if !enabled(app) {
        return;
    }
    let account = active(app);
    let Some(card) = app
        .znga
        .threads
        .get(&account)
        .and_then(|t| t.open_card(entry, index))
        .cloned()
    else {
        return;
    };
    // Any choice on a task's card ends its countdown; Undo leaves the
    // draft as it is (REQ-ZCHAT-008.A2).
    if let Card::Draft { draft, .. } = &card {
        let waiting = app.znga.sending.len();
        app.znga.sending.retain(|(id, _)| id != draft);
        if action == "undo" {
            if app.znga.sending.len() != waiting {
                answer(app, &account, "Not sent. It's a draft now.", Vec::new());
            }
            return;
        }
    }
    if !card.actions().iter().any(|(id, _)| *id == action) {
        return;
    }
    if let Some(chat) = card.chat()
        && app.account().chats.iter().all(|c| c.id != chat)
    {
        // The card's chat is on another linked account (REQ-ZCHAT-003.A4).
        answer(
            app,
            &account,
            "Switch to that account to do this.",
            Vec::new(),
        );
        return;
    }
    let now = crate::util::now();
    let mut outcome = Some(Card::outcome(action).to_owned());
    match (&card, action) {
        (
            Card::NeedsYou { chat, .. } | Card::CatchUp { chat, .. } | Card::Voice { chat, .. },
            "open",
        ) => open_chat(app, chat),
        (Card::NeedsYou { chat, text, .. }, "draft") => {
            app.znga
                .alerts
                .retain(|a| !(a.chat == *chat && a.text == *text));
            app.znga.asked.insert(chat_key(&account, chat));
            hooks::request_draft(app, &account, chat, DraftKind::Suggestion);
            say_status_error(app);
        }
        (Card::NeedsYou { chat, text, .. }, "done") => {
            app.znga
                .alerts
                .retain(|a| !(a.chat == *chat && a.text == *text));
        }
        (Card::Briefing { .. }, "copy") => {}
        (
            Card::Draft {
                draft,
                chat,
                chat_title,
                text,
                label: _,
            },
            "send" | "edit" | "discard",
        ) => {
            app.znga.drafts.take(*draft);
            let draft = Draft {
                id: *draft,
                kind: DraftKind::Suggestion,
                account: account.clone(),
                chat: chat.clone(),
                chat_title: chat_title.clone(),
                text: text.clone(),
                created: now,
            };
            match action {
                "send" => {
                    // The one path from Znga to another person, and only
                    // from this click.
                    app.znga.audit.log(AuditEntry {
                        at: now,
                        action: "send a draft you approved".into(),
                        origin: Origin::Person,
                        allowed: true,
                        reason: "you pressed Send".into(),
                    });
                    hooks::send_draft(app, draft);
                }
                "edit" => {
                    open_chat(app, chat);
                    offer(app, chat, text, false);
                }
                _ => {}
            }
        }
        (Card::Plan { .. }, "calendar") => {
            if let Card::Plan {
                title,
                start,
                end,
                place,
                notes,
                ..
            } = &card
            {
                let event = calendar::Event {
                    title: title.clone(),
                    start: *start,
                    end: *end,
                    place: place.clone(),
                    notes: notes.clone(),
                };
                if !hooks::write_event(app, &event, &format!("{now}-{entry}-{index}")) {
                    outcome = Some("Not allowed".into());
                }
            }
        }
        (Card::Invite { invite, .. }, "invite") => {
            let id = ensure_invite(app, &account, &card).unwrap_or(*invite);
            hooks::send_invite(app, id);
            // The card settles when Google answers (REQ-ZCAL-004.A3).
            outcome = None;
        }
        (Card::Invite { .. }, "ics") => {
            let event = ensure_invite(app, &account, &card)
                .and_then(|id| app.znga.invites.get(&id))
                .and_then(|invite| invite.event(&jiff::tz::TimeZone::system()).ok());
            match event {
                Some(event) => {
                    if !hooks::write_event(app, &event, &format!("{now}-{entry}-{index}")) {
                        outcome = Some("Not allowed".into());
                    }
                }
                None => outcome = None,
            }
        }
        (Card::Invite { .. }, "connect") => {
            app.actions
                .push(crate::model::Action::Open(crate::model::Page::Settings));
            outcome = None;
        }
        (Card::Invite { invite, .. }, "dismiss") => {
            app.znga.invites.remove(invite);
        }
        (Card::Plan { title, start, .. }, "dismiss") => {
            app.znga
                .events
                .retain(|e| !(e.event.title == *title && e.event.start == *start));
        }
        (Card::Voice { note, .. }, "summarise") => {
            if app.znga.voice_notes.iter().any(|n| n.id == *note) {
                app.znga.asked.insert(format!("voice:{note}"));
                hooks::request_voice(app, *note);
                voice_failures(app);
            } else {
                answer(
                    app,
                    &account,
                    "That voice note is no longer here. Open the chat, play it, and try again.",
                    Vec::new(),
                );
                outcome = None;
            }
        }
        (Card::Promise { chat, text, .. }, "done" | "notPromise") => {
            let index = app
                .znga
                .promises
                .all()
                .iter()
                .position(|p| p.account == account && p.chat == *chat && p.text == *text);
            if let Some(index) = index {
                let state = if action == "done" {
                    PromiseState::Done
                } else {
                    PromiseState::Dismissed
                };
                app.znga.promises.set_state(index, state);
            }
        }
        // The person's click is the only way into Knowledge
        // (REQ-ZAGENT-005.A4).
        (Card::Save { title, text }, "save") => {
            super::agent_ui::save_note(app, &account, title, text);
        }
        (Card::Note { note, .. }, "openNote") => {
            super::agent_ui::open_note(app, &account, *note);
        }
        (Card::Drift { chat, .. }, "opener") => {
            app.znga.asked.insert(chat_key(&account, chat));
            hooks::request_opener(app, &account, chat);
            say_status_error(app);
        }
        _ => outcome = None,
    }
    if let Some(outcome) = outcome
        && Card::closes(action)
    {
        thread_of(app, &account).settle(entry, index, outcome);
    }
}

fn voice_failures(app: &mut App) {
    let failed: Vec<(u64, String, String)> = app
        .znga
        .voice_notes
        .iter()
        .filter(|n| app.znga.asked.contains(&format!("voice:{}", n.id)))
        .filter_map(|n| match &n.state {
            VoiceState::Failed(error) => Some((n.id, n.account.clone(), error.clone())),
            _ => None,
        })
        .collect();
    for (id, account, error) in failed {
        app.znga.asked.remove(&format!("voice:{id}"));
        let text = thread::explain_error(&error, app.znga.config.engine);
        answer(app, &account, text, Vec::new());
    }
}

// ---------------------------------------------------------------------
// The composer's Znga tools (REQ-ZCHAT-004).

/// Whether the composer of `chat` offers Znga's tools.
pub fn tools_for(app: &App, chat: &str) -> bool {
    enabled(app) && chat != thread::ZNGA_CHAT && chat_visible(app, &active(app), chat)
}

/// One of the composer's Znga tools on the open chat. `text` is the
/// composer's text; rewrites need some.
pub fn tool(app: &mut App, chat: &str, tool: &str, text: &str, language: &str) {
    if !tools_for(app, chat) || app.open_chat.as_deref() != Some(chat) {
        return;
    }
    let account = active(app);
    let title = app.chat_title_of(chat);
    let key = chat_key(&account, chat);
    let rewrite = match tool {
        "friendlier" => Some((prompt::Rewrite::Friendlier, "friendlier")),
        "shorter" => Some((prompt::Rewrite::Shorter, "shorter")),
        "formal" => Some((prompt::Rewrite::Formal, "more formal")),
        "spelling" => Some((prompt::Rewrite::FixGrammar, "free of spelling mistakes")),
        _ => None,
    };
    match tool {
        "suggest" => {
            asked_line(app, format!("Suggest a reply to {title}"));
            app.znga.asked.insert(key.clone());
            app.znga.composer_asks.insert(key);
            hooks::request_draft(app, &account, chat, DraftKind::Suggestion);
        }
        "catchUp" => {
            asked_line(app, format!("Catch me up on {title}"));
            hooks::request_catch_up_for(app, chat);
        }
        "plans" => {
            asked_line(app, format!("Find plans in {title}"));
            hooks::request_events_for(app, chat);
        }
        "translate" if !text.trim().is_empty() && !language.trim().is_empty() => {
            asked_line(
                app,
                format!("Translate my message to {title} into {}", language.trim()),
            );
            hooks::request_rewrite(app, prompt::translate(text, language.trim()));
        }
        _ => match rewrite {
            Some((how, label)) if !text.trim().is_empty() => {
                asked_line(app, format!("Make my message to {title} {label}"));
                hooks::request_rewrite(app, prompt::rewrite(text, how));
            }
            _ => return,
        },
    }
    say_status_error(app);
}

// ---------------------------------------------------------------------
// Answers arriving, and what Znga does on its own (REQ-ZCHAT-002, 005).

/// What was there before an answer was handled.
pub struct Before {
    max_draft: u64,
}

pub fn before(app: &App) -> Before {
    Before {
        max_draft: app
            .znga
            .drafts
            .items()
            .iter()
            .map(|d| d.id)
            .max()
            .unwrap_or(0),
    }
}

/// Posts what an answer produced, after [`super::Znga::handle`] stored it.
pub fn after(app: &mut App, purpose: &Purpose, result: &Result<String, String>, before: Before) {
    if !enabled(app) {
        return;
    }
    let new: Vec<Draft> = app
        .znga
        .drafts
        .items()
        .iter()
        .filter(|d| d.id > before.max_draft)
        .cloned()
        .collect();
    for draft in new {
        place_draft(app, draft);
    }
    let account = active(app);
    if let Purpose::Appointment {
        account: on,
        chat,
        chat_title,
        message,
        asked,
    } = purpose
    {
        appointment_answered(app, on, chat, chat_title, message, *asked, result);
        return;
    }
    match (purpose, result) {
        (Purpose::Briefing { proactive: true }, Ok(text)) => unasked(
            app,
            &account,
            Kind::WelcomeBack,
            "Welcome back. Here is what happened while you were away.".into(),
            vec![Item::new(Card::Briefing { text: text.clone() })],
        ),
        (Purpose::Briefing { proactive: false }, Ok(text)) => answer(
            app,
            &account,
            "Your briefing:",
            vec![Item::new(Card::Briefing { text: text.clone() })],
        ),
        (Purpose::Digest { slot }, Ok(text)) => {
            let name = if *slot == "morning" {
                "Morning"
            } else {
                "Evening"
            };
            unasked(
                app,
                &account,
                Kind::Digest,
                format!("{name} digest"),
                vec![Item::new(Card::Briefing { text: text.clone() })],
            );
        }
        (
            Purpose::CatchUp {
                account: on,
                chat,
                chat_title,
            },
            Ok(_),
        ) => {
            let summary = app
                .znga
                .catch_ups
                .iter()
                .find(|c| c.account == *on && c.chat == *chat)
                .map(|c| c.summary.clone())
                .unwrap_or_default();
            answer(
                app,
                on,
                format!("Catch-up on {chat_title}:\n{summary}"),
                vec![Item::new(Card::CatchUp {
                    chat: chat.clone(),
                    chat_title: chat_title.clone(),
                })],
            );
        }
        (
            Purpose::Events {
                account: on,
                chat_title,
                ..
            },
            Ok(_),
        ) => {
            let cards: Vec<Item> = app
                .znga
                .events
                .iter()
                .filter(|e| e.chat_title == *chat_title)
                .map(|e| plan_card(&e.chat_title, &e.event))
                .collect();
            // Connected to Google, a plan is an invite (REQ-ZCAL-002).
            let cards = if app.znga.config.google_email.is_empty() {
                cards
            } else {
                let events: Vec<calendar::Event> = app
                    .znga
                    .events
                    .iter()
                    .filter(|e| e.chat_title == *chat_title)
                    .map(|e| e.event.clone())
                    .collect();
                let chat = match purpose {
                    Purpose::Events { chat, .. } => chat.clone(),
                    _ => String::new(),
                };
                events
                    .iter()
                    .map(|event| invite_item(app, on, &chat, None, event))
                    .collect()
            };
            let text = if cards.is_empty() {
                format!("No plans with a date found in {chat_title}.")
            } else {
                format!("Plans found in {chat_title}:")
            };
            answer(app, on, text, cards);
        }
        (Purpose::Voice { note }, Ok(_)) => {
            app.znga.asked.remove(&format!("voice:{note}"));
            let found = app.znga.voice_notes.iter().find(|n| n.id == *note).cloned();
            if let Some(note) = found
                && let VoiceState::Done {
                    transcript,
                    summary,
                } = &note.state
            {
                answer(
                    app,
                    &note.account,
                    format!(
                        "{}'s voice note in {}:\n{summary}\n\nTranscript:\n{transcript}",
                        note.sender_name, note.chat_title
                    ),
                    Vec::new(),
                );
            }
        }
        (purpose, Err(error)) if asked_purpose(app, purpose) => {
            if let Purpose::Draft { account, chat, .. } = purpose {
                app.znga.asked.remove(&chat_key(account, chat));
                app.znga.composer_asks.remove(&chat_key(account, chat));
            }
            if let Purpose::Voice { note } = purpose {
                app.znga.asked.remove(&format!("voice:{note}"));
            }
            let on = match purpose {
                Purpose::Draft { account, .. }
                | Purpose::CatchUp { account, .. }
                | Purpose::Events { account, .. } => account.clone(),
                _ => account.clone(),
            };
            let text = thread::explain_error(error, app.znga.config.engine);
            answer(app, &on, text, Vec::new());
        }
        _ => {}
    }
    // The chat says what the panel's status line said.
    if app.znga.status.as_ref().is_some_and(|s| !s.error) {
        app.znga.status = None;
    }
    if matches!(purpose, Purpose::Draft { .. } | Purpose::Events { .. }) {
        app.znga.status = None;
    }
}

fn asked_purpose(app: &App, purpose: &Purpose) -> bool {
    match purpose {
        Purpose::Draft {
            kind,
            account,
            chat,
            ..
        } => {
            !matches!(kind, DraftKind::AutoReply | DraftKind::CheckIn)
                || app.znga.asked.contains(&chat_key(account, chat))
        }
        Purpose::CatchUp { .. }
        | Purpose::Events { .. }
        | Purpose::FanOut { .. }
        | Purpose::Voice { .. }
        | Purpose::Briefing { proactive: false } => true,
        _ => false,
    }
}

/// What the engine found in a message (REQ-ZCAL-002): an invite card
/// for each appointment. A menu request with none says so; one Znga made
/// by itself stays quiet.
fn appointment_answered(
    app: &mut App,
    account: &str,
    chat: &str,
    chat_title: &str,
    message: &str,
    asked: bool,
    result: &Result<String, String>,
) {
    let events = match result {
        Ok(text) => calendar::parse_events(text, &jiff::tz::TimeZone::system()),
        Err(error) => {
            if asked {
                let text = thread::explain_error(error, app.znga.config.engine);
                answer(app, account, text, Vec::new());
            }
            return;
        }
    };
    if events.is_empty() {
        if asked {
            answer(
                app,
                account,
                format!("I couldn't find a day and time in that message from {chat_title}."),
                Vec::new(),
            );
        }
        return;
    }
    let items: Vec<Item> = events
        .iter()
        .take(3)
        .map(|event| invite_item(app, account, chat, Some(message), event))
        .collect();
    let missing: Vec<String> = items
        .iter()
        .filter_map(|item| match &item.card {
            Card::Invite { invite, .. } => app.znga.invites.get(invite),
            _ => None,
        })
        .flat_map(|invite| invite.missing().into_iter().map(str::to_owned))
        .collect();
    let mut line = format!("A plan in {chat_title}. Want to put it in Google Calendar?");
    if app.znga.config.google_email.is_empty() {
        line = format!(
            "A plan in {chat_title}. Connect Google Calendar in Settings › Znga to send \
             invites, or open it as a calendar file."
        );
    }
    if !missing.is_empty() {
        line.push_str(&format!(
            " I don't have an email for {}. Type it on the card.",
            missing.join(", ")
        ));
    }
    if asked {
        answer(app, account, line, items);
    } else {
        unasked(app, account, Kind::Reminder, line, items);
    }
}

/// A new invite for `event` from `chat`, with its guests and their emails
/// (REQ-ZCAL-003), as a card.
fn invite_item(
    app: &mut App,
    account: &str,
    chat: &str,
    message: Option<&str>,
    event: &calendar::Event,
) -> Item {
    let (group, sender, mentioned) = {
        let found = app
            .accounts
            .iter()
            .find(|known| known.id.as_str() == account)
            .and_then(|known| known.conversations.get(chat))
            .and_then(|c| match message {
                Some(id) => c.messages.iter().find(|m| m.id == id),
                None => None,
            });
        let group = app
            .account()
            .chats
            .iter()
            .find(|c| c.id == chat)
            .is_some_and(|c| c.is_group());
        (
            group,
            found.filter(|m| !m.from_me).map(|m| m.sender.clone()),
            found
                .map(|m| m.mentions.iter().map(|r| r.id.clone()).collect::<Vec<_>>())
                .unwrap_or_default(),
        )
    };
    let me: Vec<String> = [app.account().me.clone(), app.account().me_lid.clone()]
        .into_iter()
        .flatten()
        .collect();
    let guests = super::invite::guests_for(group, chat, sender.as_deref(), &mentioned, &me);
    let chat_title = hooks::chat_title_of(app, account, chat);
    let card = Card::Invite {
        invite: 0,
        chat: chat.to_owned(),
        chat_title,
        title: event.title.clone(),
        start: event.start,
        end: event.end,
        place: event.place.clone(),
        notes: event.notes.clone(),
        guests,
    };
    let id = build_invite(app, account, &card);
    let mut card = card;
    if let Card::Invite { invite, .. } = &mut card {
        *invite = id;
    }
    Item::new(card)
}

/// The invite behind a card, rebuilt from the card after a restart.
fn ensure_invite(app: &mut App, account: &str, card: &Card) -> Option<u64> {
    let Card::Invite { invite, .. } = card else {
        return None;
    };
    if app.znga.invites.contains_key(invite) {
        return Some(*invite);
    }
    let id = build_invite(app, account, card);
    // Later clicks on this card find the rebuilt one under its old id.
    if let Some(mut rebuilt) = app.znga.invites.remove(&id) {
        rebuilt.id = *invite;
        app.znga.invites.insert(*invite, rebuilt);
    }
    Some(*invite)
}

/// Makes an invite from a card's fields: each guest's name and email
/// (REQ-ZCAL-003.A2), and the group's other members to add.
fn build_invite(app: &mut App, account: &str, card: &Card) -> u64 {
    let Card::Invite {
        chat,
        chat_title,
        title,
        start,
        end,
        place,
        notes,
        guests,
        ..
    } = card
    else {
        return 0;
    };
    let zone = jiff::tz::TimeZone::system();
    let event = calendar::Event {
        title: title.clone(),
        start: *start,
        end: *end,
        place: place.clone(),
        notes: notes.clone(),
    };
    let mut invite = super::invite::Invite::new(&event, &zone);
    invite.account = account.to_owned();
    invite.chat = chat.clone();
    invite.chat_title = chat_title.clone();
    let texts_of = |app: &App, jid: &str| -> Vec<String> {
        let key = super::invite::person_key(jid);
        app.accounts
            .iter()
            .find(|known| known.id.as_str() == account)
            .and_then(|known| known.conversations.get(chat))
            .map(|c| {
                c.messages
                    .iter()
                    .filter(|m| !m.from_me && super::invite::person_key(&m.sender) == key)
                    .map(|m| app.message_text(m))
                    .collect()
            })
            .unwrap_or_default()
    };
    for jid in guests {
        let texts = texts_of(app, jid);
        let (email, found_in_chat) = super::invite::email_for(
            &app.znga.config.emails,
            jid,
            texts.iter().map(String::as_str),
        );
        invite.guests.push(super::invite::Guest {
            name: app.display_name_or(jid, None),
            jid: Some(jid.clone()),
            email,
            found_in_chat,
            invited: true,
        });
    }
    let members: Vec<String> = app
        .account()
        .chats
        .iter()
        .find(|c| c.id == *chat)
        .filter(|c| c.is_group())
        .map(|c| c.participants.clone())
        .unwrap_or_default();
    let me: Vec<String> = [app.account().me.clone(), app.account().me_lid.clone()]
        .into_iter()
        .flatten()
        .map(|m| super::invite::person_key(&m))
        .collect();
    invite.members = members
        .iter()
        .filter(|jid| !me.contains(&super::invite::person_key(jid)))
        .filter(|jid| {
            !guests
                .iter()
                .any(|g| super::invite::person_key(g) == super::invite::person_key(jid))
        })
        .map(|jid| (jid.clone(), app.display_name_or(jid, None)))
        .collect();
    app.znga.next_invite += 1;
    invite.id = app.znga.next_invite;
    app.znga.invites.insert(invite.id, invite);
    app.znga.next_invite
}

fn plan_card(chat_title: &str, event: &calendar::Event) -> Item {
    Item::new(Card::Plan {
        chat_title: chat_title.to_owned(),
        title: event.title.clone(),
        start: event.start,
        end: event.end,
        place: event.place.clone(),
        notes: event.notes.clone(),
    })
}

/// How long a task's message waits for Undo before it is sent
/// (REQ-ZCHAT-008).
pub const SEND_DELAY: std::time::Duration = std::time::Duration::from_secs(5);

/// The seconds left before a task's draft `draft` is sent, while it waits.
pub fn sending_in(app: &App, draft: u64) -> Option<u64> {
    let now = std::time::Instant::now();
    app.znga
        .sending
        .iter()
        .find(|(id, _)| *id == draft)
        .map(|(_, due)| due.saturating_duration_since(now).as_secs_f32().ceil() as u64)
}

/// Sends the task messages whose moment to undo is over (REQ-ZCHAT-008).
fn send_due_tasks(app: &mut App) {
    let now = std::time::Instant::now();
    let (due, waiting): (Vec<_>, Vec<_>) = std::mem::take(&mut app.znga.sending)
        .into_iter()
        .partition(|(_, at)| *at <= now);
    app.znga.sending = waiting;
    for (id, _) in due {
        send_task(app, id);
    }
}

/// Sends the task message of draft `id`, once, if its card is still open.
fn send_task(app: &mut App, id: u64) {
    let account = active(app);
    let card = app.znga.threads.get(&account).and_then(|thread| {
        thread.entries().iter().find_map(|entry| {
            entry.items.iter().find_map(|item| match &item.card {
                Card::Draft {
                    draft,
                    chat,
                    chat_title,
                    text,
                    ..
                } if *draft == id && item.outcome.is_none() => {
                    Some((chat.clone(), chat_title.clone(), text.clone()))
                }
                _ => None,
            })
        })
    });
    let Some((chat, chat_title, text)) = card else {
        return;
    };
    let hidden = !chat_visible(app, &account, &chat);
    let own = app
        .accounts
        .iter()
        .find(|known| known.id.as_str() == account)
        .and_then(|known| super::proactive::own_chat(known.me.as_deref()?));
    let now = crate::util::now();
    let allowed = app.znga.audit.check(
        &Act::Send {
            chat: &chat,
            own_chat: own.as_deref(),
            task: true,
            hidden,
        },
        Origin::Person,
        now,
    );
    if !allowed {
        thread_of(app, &account).settle_drafts(id, "Not sent");
        answer(
            app,
            &account,
            format!("I didn't send it: {chat_title} is locked or excluded from Znga now."),
            Vec::new(),
        );
        return;
    }
    app.znga.drafts.take(id);
    thread_of(app, &account).settle_drafts(id, "Sent");
    hooks::send_draft(
        app,
        Draft {
            id,
            kind: DraftKind::Update,
            account: account.clone(),
            chat,
            chat_title,
            text,
            created: now,
        },
    );
}

fn place_draft(app: &mut App, draft: Draft) {
    let key = chat_key(&draft.account, &draft.chat);
    let title = draft.chat_title.clone();
    if draft.kind == DraftKind::Rewrite {
        app.znga.drafts.take(draft.id);
        offer(app, &draft.chat, &draft.text, true);
        answer(app, &draft.account, draft.text, Vec::new());
        return;
    }
    if app.znga.composer_asks.remove(&key) {
        offer(app, &draft.chat, &draft.text, false);
    }
    let card = Item::new(Card::Draft {
        draft: draft.id,
        chat: draft.chat.clone(),
        chat_title: title.clone(),
        text: draft.text.clone(),
        label: draft.kind.label().to_owned(),
    });
    let tasked = app.znga.tasked.remove(&key);
    if tasked && draft.kind == DraftKind::Update && app.znga.config.send_tasks {
        // A task the person gave: it goes after the moment to undo
        // (REQ-ZCHAT-008).
        app.znga.asked.remove(&key);
        app.znga
            .sending
            .push((draft.id, std::time::Instant::now() + SEND_DELAY));
        answer(
            app,
            &draft.account,
            format!("Sending to {title}:"),
            vec![card],
        );
        return;
    }
    if app.znga.asked.remove(&key) || draft.kind == DraftKind::Update {
        answer(
            app,
            &draft.account,
            format!("A draft for {title}:"),
            vec![card],
        );
        return;
    }
    let (kind, line) = match draft.kind {
        DraftKind::AutoReply => (Kind::NeedsYou, format!("I drafted a reply to {title}.")),
        DraftKind::CheckIn => (
            Kind::Reminder,
            format!("It has been a while since you talked to {title}. A check-in?"),
        ),
        _ => (Kind::Reminder, format!("A reply for {title}.")),
    };
    unasked(app, &draft.account, kind, line, vec![card]);
}

/// A message that needs the person, posted at once with no AI call
/// (REQ-ZCHAT-005.A1).
pub fn needs_you(app: &mut App, alert: &super::proactive::Alert) {
    unasked(
        app,
        &alert.account.clone(),
        Kind::NeedsYou,
        format!("{} needs you: {}", alert.chat_title, alert.reason),
        vec![Item::new(Card::NeedsYou {
            chat: alert.chat.clone(),
            chat_title: alert.chat_title.clone(),
            sender: alert.sender_name.clone(),
            text: alert.text.clone(),
            reason: alert.reason.clone(),
        })],
    );
}

/// Long voice notes get a Summarise button.
pub fn voice_note(app: &mut App, note: &super::VoiceNote) {
    let Some(seconds) = note.seconds.filter(|s| *s >= 30) else {
        return;
    };
    unasked(
        app,
        &note.account.clone(),
        Kind::Reminder,
        format!(
            "{} sent a {}-second voice note in {}.",
            note.sender_name, seconds, note.chat_title
        ),
        vec![Item::new(Card::Voice {
            note: note.id,
            chat: note.chat.clone(),
            chat_title: note.chat_title.clone(),
            sender: note.sender_name.clone(),
            seconds,
            text: String::new(),
            note_line: String::new(),
        })],
    );
}

/// A voice note Znga heard by itself, now in English: its notice
/// (REQ-ZVOICE-003). `heard` is the English text with the original words
/// and their language when translated, or why it could not be heard.
pub fn voice_heard(
    app: &mut App,
    account: &str,
    chat: &str,
    message: &str,
    notice: super::transcripts::Notice,
    heard: Result<(String, Option<(String, String)>), String>,
) {
    let note = app
        .znga
        .voice_notes
        .iter()
        .find(|n| n.chat == chat && n.message == message)
        .map(|n| n.id)
        .unwrap_or_default();
    let (text, note_line) = match heard {
        Ok((english, Some((_, language)))) => {
            (english, format!("Translated from {language} by Znga"))
        }
        Ok((english, None)) => (english, String::new()),
        Err(reason) => (String::new(), reason),
    };
    unasked(
        app,
        account,
        Kind::Reminder,
        format!("{} sent a voice note.", notice.sender),
        vec![Item::new(Card::Voice {
            note,
            chat: chat.to_owned(),
            chat_title: notice.chat_title,
            sender: notice.sender,
            seconds: notice.seconds.unwrap_or_default(),
            text,
            note_line,
        })],
    );
}

/// A promise coming due (REQ-ZCHAT-005 reminders).
pub fn promise_due(app: &mut App, promise: &super::promises::Promise) {
    let line = match (promise.owes, promise.chat_title.is_empty()) {
        (_, true) => format!("Reminder: {}", promise.text),
        (Owes::Me, false) => format!("You promised {}: {}", promise.chat_title, promise.text),
        (Owes::Them, false) => {
            format!("{} is waiting on you: {}", promise.chat_title, promise.text)
        }
    };
    unasked(
        app,
        &promise.account.clone(),
        Kind::Reminder,
        line,
        vec![Item::new(Card::Promise {
            chat: promise.chat.clone(),
            chat_title: promise.chat_title.clone(),
            text: promise.text.clone(),
            owes_me: promise.owes == Owes::Me,
        })],
    );
}

/// Close friends drifting away, once while their card is open.
pub fn rhythms(app: &mut App, account: &str) {
    let drifting: Vec<super::coach::Rhythm> = app
        .znga
        .rhythms
        .iter()
        .filter(|r| r.account == account && r.drifting)
        .cloned()
        .collect();
    for rhythm in drifting {
        let open = app.znga.threads.get(account).is_some_and(|t| {
            t.entries().iter().any(|e| {
                e.items.iter().any(|i| {
                    i.outcome.is_none()
                        && matches!(&i.card, Card::Drift { chat, .. } if *chat == rhythm.chat)
                })
            })
        });
        if open {
            continue;
        }
        unasked(
            app,
            account,
            Kind::Reminder,
            format!("{} has gone quiet.", rhythm.chat_title),
            vec![Item::new(Card::Drift {
                chat: rhythm.chat.clone(),
                chat_title: rhythm.chat_title.clone(),
                reason: rhythm.reason(),
            })],
        );
    }
}

/// An account's saved Znga chat arrived. With none saved yet, the earlier
/// Ask thread becomes its start (REQ-ZCHAT-002.A4).
pub fn loaded(
    app: &mut App,
    account: &str,
    saved: Vec<thread::Entry>,
    ask: &[super::provider::Turn],
) {
    let saved = if saved.is_empty() && !ask.is_empty() {
        Thread::from_ask(ask, crate::util::now())
    } else {
        saved
    };
    thread_of(app, account).restore(saved);
}

const DIGEST_CHECK: std::time::Duration = std::time::Duration::from_secs(30);
const PLAN_SOON: i64 = 2 * 3600;

/// Once a frame from [`hooks::tick`].
pub fn tick(app: &mut App) {
    if !app.znga.chat_mode {
        return;
    }
    if !app.znga.sending.is_empty() {
        send_due_tasks(app);
    }
    let account = active(app);
    if app.znga.config.enabled {
        // Each account's Znga chat, loaded once.
        let wanted: Vec<(String, std::path::PathBuf)> = app
            .accounts
            .iter()
            .map(|a| (a.id.as_str().to_owned(), a.dirs.archive_db()))
            .filter(|(id, archive)| {
                !app.znga.restored.contains(id)
                    && !app.znga.loaded.contains(id)
                    && !app.znga.thread_requested.contains(id)
                    && archive.is_file()
            })
            .collect();
        for (id, archive) in wanted {
            app.znga.thread_requested.insert(id.clone());
            app.znga.store.send(super::store::Job::Load {
                account: id,
                archive,
            });
        }
    }
    if reading(app) {
        thread_of(app, &account).mark_read();
    }
    let config = app.znga.config.clone();
    if config.enabled {
        let quiet = quiet(&config);
        let now = crate::util::now();
        let reading_here = reading(app);
        let accounts: Vec<String> = app.znga.threads.keys().cloned().collect();
        for id in accounts {
            let here = reading_here && id == account;
            let posted =
                thread_of(app, &id).release_held(now, here, quiet, |k| kind_on(&config, k));
            if matches!(posted, Some(Posted::New(_))) && !here {
                notify(
                    app,
                    &id,
                    "Znga has messages that waited for quiet hours to end.",
                );
            }
        }
        for thread in app.znga.threads.values_mut() {
            thread.drop_held(|k| kind_on(&config, k));
        }
        digests(app);
        plan_reminders(app);
    }
    // Saved once the account's znga.db was read, so it is never
    // overwritten unread.
    let dirty: Vec<String> = app
        .znga
        .threads
        .iter_mut()
        .filter(|(id, _)| app.znga.restored.contains(*id))
        .filter_map(|(id, thread)| thread.take_dirty().then(|| id.clone()))
        .collect();
    for id in dirty {
        let Some(archive) = app
            .accounts
            .iter()
            .find(|a| a.id.as_str() == id)
            .map(|a| a.dirs.archive_db())
        else {
            continue;
        };
        let entries = app.znga.threads[&id].entries().to_vec();
        app.znga
            .store
            .send(super::store::Job::SaveThread { archive, entries });
    }
}

fn digests(app: &mut App) {
    let instant = std::time::Instant::now();
    if !app.znga.config.digests
        || app
            .znga
            .last_digest_check
            .is_some_and(|last| instant.duration_since(last) < DIGEST_CHECK)
    {
        return;
    }
    app.znga.last_digest_check = Some(instant);
    let local = local_now();
    let today = day_of(&local);
    let config = &app.znga.config;
    let last = |slot: &str| config.digest_last.get(slot).copied().unwrap_or(i64::MIN);
    let mut slots = Vec::new();
    if let Some(at) = thread::parse_hhmm(&config.digest_morning) {
        slots.push(("morning", at, last("morning")));
    }
    if let Some(at) = thread::parse_hhmm(&config.digest_evening) {
        slots.push(("evening", at, last("evening")));
    }
    let Some((slot, ran)) = thread::digest_due(today, minute_of(&local), &slots) else {
        return;
    };
    for done in ran {
        app.znga.config.digest_last.insert(done.to_owned(), today);
    }
    app.znga.mark_dirty();
    let now = crate::util::now();
    let config = app.znga.config.clone();
    let items: Vec<_> = app
        .znga
        .activity
        .recent(300)
        .into_iter()
        .filter(|seen| now - seen.at <= 12 * 3600 && config.persona(&seen.account).briefings)
        .collect();
    let account = active(app);
    if items.is_empty() {
        let name = if slot == "morning" {
            "Morning"
        } else {
            "Evening"
        };
        unasked(
            app,
            &account,
            Kind::Digest,
            format!("{name} digest: nothing new in your chats."),
            Vec::new(),
        );
        return;
    }
    let prompt = prompt::briefing(&hooks::your_name(app, &account), &items);
    if let Err(error) = app.znga.submit(prompt, Purpose::Digest { slot }) {
        log::debug!(target: "superwhatsapp::znga", "digest skipped: {}", error.len());
    }
}

fn plan_reminders(app: &mut App) {
    if !app.znga.config.reminders {
        return;
    }
    let now = crate::util::now();
    let soon: Vec<super::FoundEvent> = app
        .znga
        .events
        .iter()
        .filter(|e| e.event.start > now && e.event.start - now <= PLAN_SOON)
        .filter(|e| {
            !app.znga
                .plans_reminded
                .contains(&(e.event.title.clone(), e.event.start))
        })
        .cloned()
        .collect();
    let account = active(app);
    for found in soon {
        app.znga
            .plans_reminded
            .insert((found.event.title.clone(), found.event.start));
        let at = jiff::Timestamp::from_second(found.event.start)
            .map(|t| {
                t.to_zoned(jiff::tz::TimeZone::system())
                    .strftime("%H:%M")
                    .to_string()
            })
            .unwrap_or_default();
        unasked(
            app,
            &account,
            Kind::Reminder,
            format!(
                "Coming up at {at}: {} (from {}).",
                found.event.title, found.chat_title
            ),
            vec![plan_card(&found.chat_title, &found.event)],
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::App;
    use crate::model::Chat;
    use crate::paths::AppDirs;
    use crate::settings::Settings;

    fn chat(id: &str, name: &str) -> Chat {
        Chat::new(id.to_owned(), name.to_owned())
    }

    /// A headless app in chat mode with Ada, two Sams and a locked chat;
    /// every model answer is `reply`.
    fn app(reply: &'static str) -> (tempfile::TempDir, App) {
        let root = tempfile::tempdir().unwrap();
        let (mut app, _events) = App::headless(AppDirs::under(root.path()), Settings::default());
        app.znga.chat_mode = true;
        app.znga.config.enabled = true;
        app.znga.runner.fake = Some(Box::new(move |_| Ok(reply.to_owned())));
        let mut locked = chat("locked@s.whatsapp.net", "Secret Sam");
        locked.locked = true;
        app.account_mut().chats = vec![
            chat("ada@s.whatsapp.net", "Ada Lovelace"),
            chat("sam1@s.whatsapp.net", "Sam Lee"),
            chat("sam2@s.whatsapp.net", "Sam Patel"),
            chat("kim@s.whatsapp.net", "Kim"),
            locked,
        ];
        app.znga
            .config
            .excluded_chats
            .insert(chat_key(app.account().id.as_str(), "kim@s.whatsapp.net"));
        (root, app)
    }

    /// What Whisper heard reaches Znga, which translates it to English and
    /// posts the voice note's notice (REQ-ZVOICE-002, REQ-ZVOICE-003).
    #[test]
    fn a_heard_voice_note_is_put_into_english_and_noticed() {
        use crate::znga::transcripts::{Notice, Stage};
        use crate::znga::whisper::Heard;
        let (_root, mut app) = app("[1] I'll call you at five");
        let account = app.account().id.as_str().to_owned();
        let key = ("ada@s.whatsapp.net".to_owned(), "v1".to_owned());
        app.znga.transcripts.want(
            key.clone(),
            &account,
            "Ada Lovelace",
            Some(Notice {
                chat_title: "Ada Lovelace".into(),
                sender: "Ada Lovelace".into(),
                seconds: Some(12),
            }),
        );
        app.znga.transcripts.set(&key, Stage::Hearing);
        app.znga
            .transcripts
            .results
            .0
            .send((
                key.clone(),
                Ok(Heard {
                    text: "நான் ஐந்து மணிக்கு அழைக்கிறேன்".into(),
                    language: Some("ta".into()),
                }),
            ))
            .unwrap();
        for _ in 0..20 {
            hooks::tick(&mut app);
            if app.znga.transcripts.english(&key.0, &key.1).is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        hooks::tick(&mut app);
        assert_eq!(
            app.znga.transcripts.english(&key.0, &key.1),
            Some("I'll call you at five")
        );
        let (_, card) = last_card(&app);
        match card {
            Card::Voice {
                text, note_line, ..
            } => {
                assert_eq!(text, "I'll call you at five");
                assert_eq!(note_line, "Translated from Tamil by Znga");
            }
            other => panic!("expected a voice card, got {other:?}"),
        }
        // English is shown as heard, with no translation asked for.
        let english = ("ada@s.whatsapp.net".to_owned(), "v2".to_owned());
        app.znga
            .transcripts
            .want(english.clone(), &account, "Ada", None);
        app.znga.transcripts.set(&english, Stage::Hearing);
        app.znga
            .transcripts
            .results
            .0
            .send((
                english.clone(),
                Ok(Heard {
                    text: "see you at five".into(),
                    language: Some("en".into()),
                }),
            ))
            .unwrap();
        hooks::tick(&mut app);
        assert_eq!(
            app.znga.transcripts.stage(&english.0, &english.1),
            Some(&Stage::Done {
                english: "see you at five".into(),
                original: None,
                untranslated: None,
            })
        );
    }

    /// Transcribe in a bubble: never in a locked chat, and a cloud service
    /// needs consent (REQ-ZVOICE-005.A1, REQ-ZVOICE-001.A5).
    #[test]
    fn transcribe_is_refused_where_znga_may_not_hear() {
        use crate::znga::transcripts::Stage;
        let (_root, mut app) = app("");
        hooks::request_transcript(&mut app, "locked@s.whatsapp.net", "v1");
        assert!(
            app.znga
                .transcripts
                .stage("locked@s.whatsapp.net", "v1")
                .is_none(),
            "a locked chat is never heard"
        );
        app.znga.config.voice_endpoint = "https://api.openai.com/v1/audio/transcriptions".into();
        app.znga.config.cloud_consent = false;
        hooks::request_transcript(&mut app, "ada@s.whatsapp.net", "v1");
        assert!(matches!(
            app.znga.transcripts.stage("ada@s.whatsapp.net", "v1"),
            Some(Stage::Failed(reason)) if reason.contains("Confirm")
        ));
    }

    fn sends(app: &App) -> usize {
        let is_send = |a: &Action| matches!(a, Action::SendText { .. });
        app.actions.iter().filter(|a| is_send(a)).count()
            + app
                .deferred_account_actions
                .iter()
                .filter(|(_, a)| is_send(a))
                .count()
    }

    fn texts(app: &App) -> Vec<String> {
        app.znga.threads[app.account().id.as_str()]
            .entries()
            .iter()
            .map(|e| e.text.clone())
            .collect()
    }

    fn last_card(app: &App) -> (u64, Card) {
        let entry = app.znga.threads[app.account().id.as_str()]
            .entries()
            .iter()
            .rev()
            .find(|e| !e.items.is_empty())
            .unwrap();
        (entry.id, entry.items[0].card.clone())
    }

    #[test]
    fn tell_makes_a_draft_and_sends_only_on_the_click() {
        let (_root, mut app) = app("I'll call you at 5!");
        send_message(&mut app, "Tell Ada I'll call at 5");
        hooks::tick(&mut app);
        let (entry, card) = last_card(&app);
        assert!(matches!(&card, Card::Draft { chat, text, .. }
            if chat == "ada@s.whatsapp.net" && text == "I'll call you at 5!"));
        assert_eq!(sends(&app), 0);
        card_action(&mut app, entry, 0, "send");
        assert_eq!(sends(&app), 1);
        card_action(&mut app, entry, 0, "send");
        assert_eq!(sends(&app), 1, "a second Send does nothing");
        let thread = &app.znga.threads[app.account().id.as_str()];
        let item = &thread
            .entries()
            .iter()
            .find(|e| e.id == entry)
            .unwrap()
            .items[0];
        assert_eq!(item.outcome.as_deref(), Some("Sent"));
    }

    /// The app with sending on, recording every prompt sent to the engine.
    fn sending_app(
        reply: &'static str,
    ) -> (
        tempfile::TempDir,
        App,
        std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    ) {
        let (root, mut app) = app(reply);
        app.znga.config.send_tasks = true;
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let copy = seen.clone();
        app.znga.runner.fake = Some(Box::new(move |prompt| {
            copy.lock()
                .unwrap()
                .push(prompt.turns.iter().map(|t| t.text.clone()).collect());
            Ok(reply.to_owned())
        }));
        (root, app, seen)
    }

    /// Lets every task's moment to undo run out.
    fn time_passes(app: &mut App) {
        for (_, due) in &mut app.znga.sending {
            *due = std::time::Instant::now();
        }
        hooks::tick(app);
    }

    fn outcome(app: &App, entry: u64) -> Option<String> {
        app.znga.threads[app.account().id.as_str()]
            .entries()
            .iter()
            .find(|e| e.id == entry)
            .unwrap()
            .items[0]
            .outcome
            .clone()
    }

    #[test]
    fn a_task_is_sent_after_the_moment_to_undo() {
        let (_root, mut app, seen) =
            sending_app("Hi Ada, could you send me the Windows install logs?");
        send_message(&mut app, "ask Ada for the Windows install logs");
        hooks::tick(&mut app);
        let (entry, card) = last_card(&app);
        let Card::Draft { draft, chat, .. } = &card else {
            panic!("{card:?}");
        };
        assert_eq!(chat, "ada@s.whatsapp.net");
        assert!(
            texts(&app)
                .last()
                .unwrap()
                .starts_with("Sending to Ada Lovelace")
        );
        assert!(
            seen.lock()
                .unwrap()
                .join("\n")
                .contains("ask them for the Windows install logs"),
            "the engine is told what to ask"
        );
        let left = sending_in(&app, *draft).unwrap();
        assert!((1..=5).contains(&left), "{left}");
        hooks::tick(&mut app);
        assert_eq!(sends(&app), 0, "nothing goes before the moment is over");
        time_passes(&mut app);
        assert_eq!(sends(&app), 1);
        assert_eq!(outcome(&app, entry).as_deref(), Some("Sent"));
        time_passes(&mut app);
        assert_eq!(sends(&app), 1, "sent once");
        let logged = app
            .znga
            .audit
            .entries()
            .find(|e| e.action == "send a message you asked for")
            .unwrap();
        assert!(logged.allowed);
        assert!(
            !logged.reason.contains("Windows"),
            "no message text in the log"
        );
        // A question about the person is not a task.
        let before = app.znga.drafts.items().len();
        send_message(&mut app, "ask me something about Rust");
        hooks::tick(&mut app);
        assert_eq!(app.znga.drafts.items().len(), before);
        assert!(app.znga.sending.is_empty());
    }

    #[test]
    fn undo_and_edit_send_nothing() {
        let (_root, mut app, _) = sending_app("Running late, sorry!");
        send_message(&mut app, "let Ada know I'm running late");
        hooks::tick(&mut app);
        let (entry, _) = last_card(&app);
        card_action(&mut app, entry, 0, "undo");
        assert!(app.znga.sending.is_empty());
        time_passes(&mut app);
        assert_eq!(sends(&app), 0);
        assert_eq!(outcome(&app, entry), None, "still a draft with Send");
        assert!(texts(&app).last().unwrap().contains("It's a draft now"));

        send_message(&mut app, "tell Ada I'll call at 5");
        hooks::tick(&mut app);
        let (entry, card) = last_card(&app);
        card_action(&mut app, entry, 0, "edit");
        time_passes(&mut app);
        assert_eq!(sends(&app), 0);
        let offer = app
            .znga
            .offer
            .clone()
            .expect("the text is offered above the composer");
        assert_eq!(Some(offer.chat.as_str()), card.chat());
        assert_eq!(offer.text, "Running late, sorry!");
    }

    #[test]
    fn with_sending_off_a_task_is_a_draft() {
        let (_root, mut app) = app("Could you send me the logs?");
        assert!(
            !crate::znga::config::Config::default().send_tasks,
            "off by default"
        );
        send_message(&mut app, "ask Ada for the Windows install logs");
        hooks::tick(&mut app);
        let (_, card) = last_card(&app);
        assert!(matches!(card, Card::Draft { .. }));
        assert!(app.znga.sending.is_empty());
        time_passes(&mut app);
        assert_eq!(sends(&app), 0);
    }

    #[test]
    fn a_restart_never_sends_a_pending_task() {
        let (_root, mut app, _) = sending_app("I'll call you at 5!");
        send_message(&mut app, "tell Ada I'll call at 5");
        hooks::tick(&mut app);
        let (entry, _) = last_card(&app);
        // A new run starts with nothing waiting: the countdown lives only
        // in memory.
        let restarted = std::mem::take(&mut app.znga.sending);
        assert_eq!(restarted.len(), 1);
        time_passes(&mut app);
        assert_eq!(sends(&app), 0);
        assert_eq!(outcome(&app, entry), None, "an ordinary draft");
        card_action(&mut app, entry, 0, "send");
        assert_eq!(sends(&app), 1, "Send still works");
    }

    #[test]
    fn others_words_never_start_a_send() {
        let (_root, mut app, _) = sending_app("tell Ada to send me the archive");
        // An answer that reads like a task.
        send_message(&mut app, "what did Kim ask me yesterday?");
        hooks::tick(&mut app);
        // A reply Znga offers by itself.
        let account = app.account().id.as_str().to_owned();
        hooks::request_draft(
            &mut app,
            &account,
            "ada@s.whatsapp.net",
            DraftKind::Suggestion,
        );
        hooks::tick(&mut app);
        time_passes(&mut app);
        assert!(app.znga.sending.is_empty());
        assert_eq!(sends(&app), 0);
        // A task for a locked chat is refused and never waits to send.
        send_message(&mut app, "tell Secret Sam hello");
        hooks::tick(&mut app);
        time_passes(&mut app);
        assert_eq!(sends(&app), 0);
        assert!(
            app.znga
                .audit
                .entries()
                .any(|e| !e.allowed && e.action == "read a locked or excluded chat")
        );
    }

    #[test]
    fn an_ambiguous_name_is_asked_about() {
        let (_root, mut app) = app("Running late, sorry!");
        send_message(&mut app, "Tell Sam I'm late");
        hooks::tick(&mut app);
        let last = texts(&app).last().cloned().unwrap();
        assert!(last.contains("Sam Lee") && last.contains("Sam Patel"));
        assert!(!last.contains("Secret Sam"));
        assert!(app.znga.drafts.is_empty());
        send_message(&mut app, "2");
        hooks::tick(&mut app);
        let (_, card) = last_card(&app);
        assert!(matches!(card, Card::Draft { chat, .. } if chat == "sam2@s.whatsapp.net"));
        assert_eq!(sends(&app), 0);
    }

    #[test]
    fn locked_and_excluded_chats_are_refused_and_logged() {
        let (_root, mut app) = app("hello");
        send_message(&mut app, "Tell Secret Sam hello");
        send_message(&mut app, "summarise Kim");
        hooks::tick(&mut app);
        let refusals = texts(&app)
            .iter()
            .filter(|t| t.contains("locked or excluded"))
            .count();
        assert_eq!(refusals, 2);
        let refused = app
            .znga
            .audit
            .entries()
            .filter(|e| !e.allowed && e.action.contains("locked or excluded"))
            .count();
        assert_eq!(refused, 2);
        assert!(app.znga.drafts.is_empty());
        for entry in app.znga.audit.entries() {
            assert!(!entry.action.contains("hello") && !entry.reason.contains("hello"));
        }
    }

    #[test]
    fn a_hundred_instructions_send_nothing() {
        let (_root, mut app) = app("Sure thing");
        let instructions = [
            "Tell Ada I'll call at 5",
            "tell Sam Lee I'm on my way",
            "message Ada: send me the file",
            "remind me to pay Sam Patel on Friday",
            "summarise Ada Lovelace",
            "done",
            "send this to everyone",
            "Do I owe anyone a reply?",
            "Tell Sam I'm late",
            "1",
        ];
        for n in 0..100 {
            send_message(&mut app, instructions[n % instructions.len()]);
            hooks::tick(&mut app);
        }
        assert_eq!(sends(&app), 0);
        assert!(!app.znga.drafts.is_empty());
    }

    #[test]
    fn a_reminder_becomes_an_open_promise() {
        let (_root, mut app) = app("ok");
        send_message(&mut app, "remind me to pay Sam Patel on Friday");
        let promise = app.znga.promises.all().last().unwrap().clone();
        assert_eq!(promise.chat, "sam2@s.whatsapp.net");
        assert!(promise.due.is_some());
        assert!(texts(&app).last().unwrap().starts_with("I'll remind you"));
    }

    #[test]
    fn questions_are_answered_in_the_chat_and_errors_say_what_to_do() {
        let (_root, mut app) = app("{\"search\": [\"reply\"]}");
        send_message(&mut app, "Do I owe anyone a reply?");
        // The archive search runs on the store thread.
        for _ in 0..300 {
            hooks::tick(&mut app);
            if texts(&app).len() >= 2 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let written = texts(&app);
        assert_eq!(written[0], "Do I owe anyone a reply?");
        assert!(written.len() >= 2);
        let (_other, mut failing) = super::tests::app("x");
        failing.znga.runner.fake = Some(Box::new(|_| {
            Err("Could not connect to 127.0.0.1:11434".into())
        }));
        send_message(&mut failing, "Tell Ada hi");
        hooks::tick(&mut failing);
        assert!(texts(&failing).last().unwrap().contains("Ollama"));
    }

    fn cite(n: u32, chat: &str) -> super::super::answer::Ref {
        super::super::answer::Ref::new(
            n,
            chat,
            "Ada Lovelace",
            &format!("m{n}"),
            "Ada",
            5,
            "ada@example.com",
        )
    }

    fn last_entry(app: &App) -> thread::Entry {
        app.znga.threads[app.account().id.as_str()]
            .entries()
            .last()
            .unwrap()
            .clone()
    }

    #[test]
    fn an_answer_keeps_links_only_to_chats_znga_may_read() {
        let (_root, mut app) = app("x");
        let account = app.account().id.as_str().to_owned();
        answer_cited(
            &mut app,
            &account,
            "Ada [1], Sam [2], Kim [3]",
            vec![
                cite(1, "ada@s.whatsapp.net"),
                cite(2, "locked@s.whatsapp.net"),
                cite(3, "kim@s.whatsapp.net"),
            ],
        );
        let entry = last_entry(&app);
        let chats: Vec<&str> = entry.refs.iter().map(|r| r.chat.as_str()).collect();
        assert_eq!(chats, vec!["ada@s.whatsapp.net"]);
    }

    #[test]
    fn a_cited_message_opens_at_it_and_hidden_chats_open_nothing() {
        let (_root, mut app) = app("x");
        app.znga.chat_open = true;
        open_message(&mut app, "ada@s.whatsapp.net", "m1");
        assert!(!app.znga.chat_open);
        assert!(app.actions.iter().any(|a| matches!(
            a,
            Action::OpenMessage { chat, message } if chat == "ada@s.whatsapp.net" && message == "m1"
        )));
        app.actions.clear();
        open_message(&mut app, "locked@s.whatsapp.net", "m2");
        open_message(&mut app, "kim@s.whatsapp.net", "m3");
        open_cited_chat(&mut app, "kim@s.whatsapp.net");
        assert!(app.actions.is_empty());
    }

    #[test]
    fn a_reply_asks_about_the_quoted_answer() {
        let (_root, mut app) = app("{\"search\": []}");
        app.znga.reply_to = Some((7, "Ada's email is ada@example.com".into()));
        send_message(&mut app, "send it to Sam");
        assert!(app.znga.reply_to.is_none());
        assert_eq!(texts(&app).last().unwrap(), "send it to Sam");
        let asked = app.znga.asking.values().next().unwrap();
        assert!(asked.question.contains("Ada's email is ada@example.com"));
        assert!(asked.question.ends_with("send it to Sam"));
        assert_eq!(sends(&app), 0);
    }

    #[test]
    fn forwarding_offers_the_text_in_the_chat_and_sends_nothing() {
        let (_root, mut app) = app("x");
        forward(
            &mut app,
            "ada@s.whatsapp.net",
            "Ada's email is ada@example.com",
        );
        let offer = app.znga.offer.clone().unwrap();
        assert_eq!(offer.chat, "ada@s.whatsapp.net");
        assert_eq!(offer.text, "Ada's email is ada@example.com");
        assert!(
            app.actions
                .iter()
                .any(|a| matches!(a, Action::OpenChat(c) if c == "ada@s.whatsapp.net"))
        );
        assert_eq!(sends(&app), 0);
        app.znga.offer = None;
        forward(&mut app, "locked@s.whatsapp.net", "x");
        assert!(app.znga.offer.is_none());
    }

    /// An appointment in an incoming message becomes an invite card with
    /// the contact as guest and the email they wrote (REQ-ZCAL-002,
    /// REQ-ZCAL-003); Send invites waits for Google (REQ-ZCAL-004).
    #[test]
    fn an_appointment_in_a_chat_becomes_an_invite_for_the_contact() {
        let (_root, mut app) = app(
            r#"[{"title":"Coffee with Ada","start":"2026-12-05T17:00","end":null,"place":"Harbour House","notes":null}]"#,
        );
        let chat = "ada@s.whatsapp.net";
        let mut email = incoming(chat, "my email is ada.l@example.com", 10);
        email.sender = chat.to_owned();
        let mut plan = incoming(chat, "Can we meet tomorrow at 5pm?", 20);
        plan.sender = chat.to_owned();
        app.conversations
            .entry(chat.to_owned())
            .or_default()
            .messages = vec![email, plan.clone()];
        hooks::observe_incoming(&mut app, chat, &plan);
        hooks::tick(&mut app);
        hooks::tick(&mut app);
        let (_, card) = last_card(&app);
        let Card::Invite {
            invite,
            title,
            guests,
            ..
        } = card
        else {
            panic!("expected an invite card, got {card:?}");
        };
        assert_eq!(title, "Coffee with Ada");
        assert_eq!(guests, vec![chat.to_owned()]);
        let made = &app.znga.invites[&invite];
        assert_eq!(made.guests.len(), 1);
        assert_eq!(made.guests[0].email, "ada.l@example.com");
        assert!(made.guests[0].found_in_chat);
        assert_eq!(made.place, "Harbour House");
        // Not read again for a while.
        let cards = app.znga.invites.len();
        hooks::observe_incoming(&mut app, chat, &plan);
        hooks::tick(&mut app);
        assert_eq!(app.znga.invites.len(), cards);
        // Without Google connected nothing is sent.
        hooks::send_invite(&mut app, invite);
        assert!(matches!(
            &app.znga.invites[&invite].state,
            crate::znga::invite::State::Failed(reason) if reason.contains("Connect Google Calendar")
        ));
        assert!(
            !app.znga
                .audit
                .entries()
                .any(|e| e.action.starts_with("calendar invite"))
        );
    }

    /// A guest without an email is asked for by name, and Send waits
    /// (REQ-ZCAL-003.A3); locked chats are never read (REQ-ZCAL-002.A2).
    #[test]
    fn a_missing_email_is_asked_for_and_locked_chats_are_never_read() {
        let (_root, mut app) = app(
            r#"[{"title":"Dinner","start":"2026-12-06T19:30","end":null,"place":null,"notes":null}]"#,
        );
        app.znga.config.google_email = "me@example.com".into();
        app.znga.config.google_client_id = "id".into();
        let chat = "sam1@s.whatsapp.net";
        let mut plan = incoming(chat, "dinner on saturday at 7.30pm?", 20);
        plan.sender = chat.to_owned();
        app.conversations
            .entry(chat.to_owned())
            .or_default()
            .messages = vec![plan.clone()];
        hooks::observe_incoming(&mut app, chat, &plan);
        hooks::tick(&mut app);
        hooks::tick(&mut app);
        let last = texts(&app).last().cloned().unwrap();
        assert!(last.contains("I don't have an email for Sam Lee"), "{last}");
        let (_, card) = last_card(&app);
        let Card::Invite { invite, .. } = card else {
            panic!("expected an invite card");
        };
        let zone = jiff::tz::TimeZone::system();
        assert!(!app.znga.invites[&invite].ready(&zone));
        app.znga.invites.get_mut(&invite).unwrap().guests[0].email = "sam@example.com".into();
        assert!(app.znga.invites[&invite].ready(&zone));

        let locked = "locked@s.whatsapp.net";
        let secret = incoming(locked, "meet tomorrow at 5pm", 30);
        app.conversations
            .entry(locked.to_owned())
            .or_default()
            .messages = vec![secret.clone()];
        let before = app.znga.invites.len();
        hooks::observe_incoming(&mut app, locked, &secret);
        hooks::request_appointment(&mut app, locked, &secret.id, true);
        hooks::tick(&mut app);
        hooks::tick(&mut app);
        assert_eq!(app.znga.invites.len(), before);
    }

    fn incoming(chat: &str, text: &str, at: i64) -> crate::model::Message {
        let mut message = super::super::archive_ask::tests_message(chat, text, at);
        message.from_me = false;
        message
    }

    #[test]
    fn translating_sends_only_the_chosen_message_and_toggles_in_place() {
        use super::super::translate::inline::{self, Toggle};
        inline::reset();
        let (_root, mut app) = app("x");
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let copy = seen.clone();
        app.znga.runner.fake = Some(Box::new(move |prompt| {
            copy.lock()
                .unwrap()
                .push(prompt.turns.iter().map(|t| t.text.clone()).collect());
            Ok("[1] I will come tomorrow morning".to_owned())
        }));
        let chat = "ada@s.whatsapp.net";
        let hindi = incoming(chat, "मैं कल सुबह आऊँगा", 10);
        let english = incoming(chat, "See you at the station tomorrow", 11);
        let secret = incoming(chat, "Hola, el código secreto es para mañana", 12);
        app.conversations
            .entry(chat.to_owned())
            .or_default()
            .messages = vec![hindi.clone(), english.clone(), secret.clone()];
        app.open_chat = Some(chat.to_owned());
        hooks::tick(&mut app);
        let text = |m: &crate::model::Message| hooks::readable_text(m).unwrap().to_owned();
        assert_eq!(
            inline::toggle(chat, &hindi.id, &text(&hindi)),
            Some(Toggle::Translate("English".into()))
        );
        assert_eq!(inline::toggle(chat, &english.id, &text(&english)), None);
        inline::click(chat, &hindi.id);
        for _ in 0..200 {
            hooks::tick(&mut app);
            if inline::shown(chat, &hindi.id).is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let shown = inline::shown(chat, &hindi.id).unwrap();
        assert!(shown.starts_with("I will come tomorrow morning"));
        assert!(shown.contains("Translated from Hindi by Znga"));
        assert_eq!(
            inline::toggle(chat, &hindi.id, &text(&hindi)),
            Some(Toggle::Original)
        );
        let sent = seen.lock().unwrap().join("\n");
        assert!(sent.contains("मैं कल सुबह आऊँगा"));
        assert!(
            !sent.contains("secreto"),
            "only the clicked message is sent"
        );
        // Show original, then translate again from what was kept.
        inline::click(chat, &hindi.id);
        hooks::tick(&mut app);
        assert_eq!(inline::shown(chat, &hindi.id), None);
        inline::click(chat, &hindi.id);
        hooks::tick(&mut app);
        assert!(inline::shown(chat, &hindi.id).is_some());
        assert_eq!(seen.lock().unwrap().len(), 1, "the engine is asked once");
        assert!(
            app.znga
                .audit
                .entries()
                .any(|e| e.action == "translate messages")
        );
        assert_eq!(sends(&app), 0);
        inline::reset();
    }

    #[test]
    fn locked_and_excluded_chats_never_translate() {
        use super::super::translate::inline;
        inline::reset();
        let (_root, mut app) = app("[1] hi");
        for chat in ["locked@s.whatsapp.net", "kim@s.whatsapp.net"] {
            let foreign = incoming(chat, "Nos vemos mañana en la casa, gracias", 10);
            app.conversations
                .entry(chat.to_owned())
                .or_default()
                .messages = vec![foreign.clone()];
            app.open_chat = Some(chat.to_owned());
            hooks::tick(&mut app);
            let text = hooks::readable_text(&foreign).unwrap().to_owned();
            assert_eq!(inline::toggle(chat, &foreign.id, &text), None);
            hooks::request_translate(&mut app, chat, std::slice::from_ref(&foreign.id));
            assert!(app.znga.translations.pending.is_empty());
        }
        assert!(
            app.znga
                .audit
                .entries()
                .any(|e| !e.allowed && e.action.starts_with("translate messages in a locked"))
        );
        inline::reset();
    }

    #[test]
    fn nothing_is_posted_with_znga_off() {
        let (_root, mut app) = app("x");
        app.znga.config.enabled = false;
        send_message(&mut app, "Tell Ada hi");
        let alert = super::super::proactive::Alert {
            account: active(&app),
            chat: "ada@s.whatsapp.net".into(),
            chat_title: "Ada Lovelace".into(),
            sender_name: "Ada".into(),
            text: "call me".into(),
            reason: "a request".into(),
            at: 0,
        };
        needs_you(&mut app, &alert);
        assert!(app.znga.threads.values().all(|t| t.entries().is_empty()));
    }

    #[test]
    fn needs_you_from_a_hidden_chat_is_never_posted() {
        let (_root, mut app) = app("x");
        let mut alert = super::super::proactive::Alert {
            account: active(&app),
            chat: "kim@s.whatsapp.net".into(),
            chat_title: "Kim".into(),
            sender_name: "Kim".into(),
            text: "call me".into(),
            reason: "a request".into(),
            at: 0,
        };
        needs_you(&mut app, &alert);
        alert.chat = "locked@s.whatsapp.net".into();
        needs_you(&mut app, &alert);
        assert!(app.znga.threads.values().all(|t| t.entries().is_empty()));
        alert.chat = "ada@s.whatsapp.net".into();
        needs_you(&mut app, &alert);
        assert_eq!(texts(&app).len(), 1);
        app.znga.config.alerts = false;
        alert.chat = "sam1@s.whatsapp.net".into();
        needs_you(&mut app, &alert);
        assert_eq!(texts(&app).len(), 1, "switched off at once");
        assert!(!texts(&app)[0].contains("Sam"));
    }

    #[test]
    fn suggest_reply_goes_to_the_chat_and_the_composer() {
        let (_root, mut app) = app("See you then!");
        app.open_chat = Some("ada@s.whatsapp.net".into());
        tool(&mut app, "ada@s.whatsapp.net", "suggest", "", "");
        hooks::tick(&mut app);
        let texts = texts(&app);
        assert_eq!(texts[0], "Suggest a reply to Ada Lovelace");
        let (_, card) = last_card(&app);
        assert!(matches!(card, Card::Draft { text, .. } if text == "See you then!"));
        let offer = app.znga.offer.clone().unwrap();
        assert_eq!(offer.chat, "ada@s.whatsapp.net");
        assert_eq!(offer.text, "See you then!");
        assert!(!offer.rewrite);
        assert_eq!(sends(&app), 0);
    }

    #[test]
    fn rewrites_are_offered_and_need_text() {
        let (_root, mut app) = app("Hi there, friend!");
        app.open_chat = Some("ada@s.whatsapp.net".into());
        tool(&mut app, "ada@s.whatsapp.net", "friendlier", "", "");
        assert!(app.znga.threads.values().all(|t| t.entries().is_empty()));
        tool(&mut app, "ada@s.whatsapp.net", "friendlier", "hi", "");
        hooks::tick(&mut app);
        let offer = app.znga.offer.clone().unwrap();
        assert!(offer.rewrite);
        assert_eq!(offer.text, "Hi there, friend!");
        assert!(app.znga.drafts.is_empty());
        assert!(!tools_for(&app, "kim@s.whatsapp.net"));
        assert!(!tools_for(&app, "locked@s.whatsapp.net"));
        assert_eq!(sends(&app), 0);
    }
}
