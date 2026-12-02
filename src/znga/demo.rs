//! Synthetic Znga states for demo screenshots (`--demo-page znga`,
//! `znga-drafts`, `znga-ask`, `znga-setup`). Sample content only.

use crate::app::App;

use super::drafts::{Draft, Kind};
use super::proactive::Alert;
use super::provider::Turn;
use super::{Briefing, Tab};

/// Applies a Znga demo flag; `false` when `part` is not one.
pub fn apply(app: &mut App, part: &str) -> bool {
    // Watches, Actions and Knowledge with samples (REQ-ZAGENT-001).
    let page = match part {
        "znga-watches" => Some(super::agent::Page::Watches),
        "znga-actions" => Some(super::agent::Page::Actions),
        "znga-knowledge" => Some(super::agent::Page::Knowledge),
        _ => None,
    };
    if let Some(page) = page {
        chat(app);
        agent(app);
        super::agent_ui::open(app, page);
        return true;
    }
    if part == "znga-chat" {
        chat(app);
        return true;
    }
    if part == "znga-send" {
        // The Znga chat with its "Tell …" draft counting down to its send
        // (REQ-ZCHAT-008).
        use super::thread::{Card, Item};
        chat(app);
        app.znga.config.send_tasks = true;
        let account = app.account().id.as_str().to_owned();
        let (chat, title) = app
            .account()
            .chats
            .iter()
            .find(|c| !c.locked)
            .map(|c| (c.id.clone(), app.chat_title(c)))
            .unwrap_or_default();
        let now = crate::util::now();
        if let Some(thread) = app.znga.threads.get_mut(&account) {
            thread.post_person(format!("ask {title} for the Windows install logs"), now);
            thread.post(
                format!("Sending to {title}:"),
                vec![Item::new(Card::Draft {
                    draft: 77,
                    chat,
                    chat_title: title,
                    text: "Hi! Could you send me the Windows installer log and your Windows \
                           version? I'd like to see why it failed."
                        .into(),
                    label: "Update".into(),
                })],
                now,
                true,
            );
        }
        app.znga.sending.push((
            77,
            std::time::Instant::now() + std::time::Duration::from_secs(4),
        ));
        return true;
    }
    if part == "znga-invite" {
        invite(app);
        return true;
    }
    if part == "znga-voice" {
        voice(app);
        return true;
    }
    if part == "znga-voice-notice" {
        // The Znga chat with a voice note's notice in English
        // (REQ-ZVOICE-003, REQ-ZVOICE-004).
        use super::thread::{Card, Item, Kind};
        chat(app);
        let account = app.account().id.as_str().to_owned();
        let (chat, title) = app
            .account()
            .chats
            .iter()
            .find(|c| !c.locked && !c.is_group())
            .map(|c| (c.id.clone(), app.chat_title(c)))
            .unwrap_or_default();
        let now = crate::util::now();
        if let Some(thread) = app.znga.threads.get_mut(&account) {
            thread.unasked(
                Kind::Reminder,
                format!("{title} sent a voice note."),
                vec![Item::new(Card::Voice {
                    note: 0,
                    chat,
                    chat_title: title.clone(),
                    sender: title,
                    seconds: 42,
                    text: "I reached the station early. Don't rush, take your time, and bring \
                           the documents for Saturday. I'll wait near the ticket counter."
                        .into(),
                    note_line: "Translated from Tamil by Znga".into(),
                })],
                now,
                false,
                false,
            );
            thread.unread = 0;
        }
        return true;
    }
    if part == "znga-translate" {
        translate(app);
        return true;
    }
    if part == "znga-crux" {
        crux(app);
        return true;
    }
    let tab = match part {
        "znga" => Tab::Today,
        "znga-drafts" => Tab::Drafts,
        "znga-ask" => Tab::Ask,
        "znga-setup" => Tab::Setup,
        _ => return false,
    };
    let account = app.account().id.as_str().to_owned();
    let chats: Vec<(String, String)> = app
        .account()
        .chats
        .iter()
        .filter(|chat| !chat.locked)
        .take(4)
        .map(|chat| (chat.id.clone(), app.chat_title(chat)))
        .collect();
    let pick = |i: usize| chats.get(i).or(chats.first()).cloned().unwrap_or_default();
    let now = crate::util::now();
    let znga = &mut app.znga;
    znga.config.enabled = true;
    znga.open = true;
    znga.tab = tab;
    let (chat, title) = pick(0);
    znga.alerts.push(Alert {
        account: account.clone(),
        chat: chat.clone(),
        chat_title: title.clone(),
        sender_name: title.clone(),
        text: "Can you call me before 6? It's about Saturday".into(),
        reason: "asks you something, time-sensitive, writing repeatedly".into(),
        at: now - 240,
    });
    znga.briefings.push(Briefing {
        text: format!(
            "WHAT HAPPENED\n• {title} wants to talk about Saturday's plans before 6pm.\n• {} \
             shared the photos from the trip and asked which to print.\n\nNEEDS YOU\n1. Call \
             {title} before 6pm.\n2. Pick the photos for {}.",
            pick(1).1,
            pick(1).1
        ),
        at: now - 600,
        proactive: true,
    });
    znga.drafts.add(Draft {
        id: 0,
        kind: Kind::AutoReply,
        account: account.clone(),
        chat: chat.clone(),
        chat_title: title.clone(),
        text: "yes! give me 10 min, calling you right after this meeting".into(),
        created: now - 200,
    });
    for i in [1, 2] {
        let (chat, title) = pick(i);
        znga.drafts.add(Draft {
            id: 0,
            kind: Kind::Update,
            account: account.clone(),
            chat,
            chat_title: title,
            text: "running about 20 min late, sorry!! save me a seat 🙏".into(),
            created: now - 60,
        });
    }
    znga.ask.push(Turn::user("Do I owe anyone a reply?"));
    znga.ask.push(Turn::assistant(format!(
        "Two people are waiting on you:\n1. {title} asked you to call before 6pm.\n2. {} \
         asked which photos to print.\nWant me to draft replies?",
        pick(1).1
    )));
    znga.unseen = 0;
    true
}

/// The Znga chat with a sample of each kind of message
/// (`--demo-page znga-chat`, specs/znga-chat.md).
fn chat(app: &mut App) {
    use super::thread::{Card, Item, Kind, Thread};
    let account = app.account().id.as_str().to_owned();
    let chats: Vec<(String, String)> = app
        .account()
        .chats
        .iter()
        .filter(|chat| !chat.locked)
        .take(4)
        .map(|chat| (chat.id.clone(), app.chat_title(chat)))
        .collect();
    let pick = |i: usize| chats.get(i).or(chats.first()).cloned().unwrap_or_default();
    let now = crate::util::now();
    app.znga.config.enabled = true;
    app.znga.chat_mode = true;
    app.znga.chat_open = true;
    app.open_chat = None;
    let mut thread = Thread::default();
    let (a, a_title) = pick(0);
    let (b, b_title) = pick(1);
    thread.post_person("Do I owe anyone a reply?", now - 3600);
    thread.post(
        format!("Yes: {a_title} asked about Saturday yesterday and you have not answered yet."),
        Vec::new(),
        now - 3590,
        true,
    );
    thread.post_person(format!("Tell {a_title} I'll call at 5"), now - 3500);
    thread.post(
        format!("A draft for {a_title}:"),
        vec![Item::new(Card::Draft {
            draft: 0,
            chat: a.clone(),
            chat_title: a_title.clone(),
            text: "Hey! I'll call you at 5, promise 😊".into(),
            label: "Update".into(),
        })],
        now - 3490,
        true,
    );
    thread.unasked(
        Kind::NeedsYou,
        format!("{a_title} needs you: asks you something, time-sensitive"),
        vec![Item::new(Card::NeedsYou {
            chat: a.clone(),
            chat_title: a_title.clone(),
            sender: a_title.clone(),
            text: "Can you call me before 6? It's about Saturday".into(),
            reason: "asks you something, time-sensitive".into(),
        })],
        now - 900,
        false,
        false,
    );
    thread.unasked(
        Kind::Reminder,
        format!("You promised {b_title}: send the trip photos"),
        vec![Item::new(Card::Promise {
            chat: b.clone(),
            chat_title: b_title.clone(),
            text: "send the trip photos".into(),
            owes_me: true,
        })],
        now - 600,
        false,
        false,
    );
    thread.unasked(
        Kind::WelcomeBack,
        "Welcome back. Here is what happened while you were away.",
        vec![Item::new(Card::Briefing {
            text: format!(
                "WHAT HAPPENED\n• {a_title} wants to talk about Saturday before 6pm.\n• \
                 {b_title} shared the trip photos.\n\nNEEDS YOU\n1. Call {a_title} before 6pm."
            ),
        })],
        now - 60,
        false,
        false,
    );
    // An answer that cites messages and is laid out (specs/znga-answers.md).
    let message_of = |chat: &str, fallback: &str| {
        app.conversations
            .get(chat)
            .and_then(|c| c.messages.iter().rev().find(|m| !m.from_me))
            .map(|m| m.id.clone())
            .unwrap_or_else(|| fallback.to_owned())
    };
    let refs = vec![
        super::answer::Ref::new(
            1,
            &a,
            &a_title,
            &message_of(&a, "demo-a"),
            &a_title,
            now - 86_400 * 3,
            "my email is ada.l@example.com, send the invite there",
        ),
        super::answer::Ref::new(
            2,
            &b,
            &b_title,
            &message_of(&b, "demo-b"),
            &b_title,
            now - 86_400 * 9,
            "bookings go to hello@harbourhouse.example",
        ),
    ];
    thread.post_person("Show my messages that have an email address", now - 40);
    thread.post_cited(
        format!(
            "## Emails people gave you\n\n- **{a_title}** asked you to send the invite to \
             `ada.l@example.com` [1]\n- **{b_title}** shared the venue's booking address, \
             `hello@harbourhouse.example` [2]\n\nWant me to draft the invite to {a_title}?"
        ),
        Vec::new(),
        refs,
        now - 30,
        true,
    );
    thread.unread = 0;
    app.znga.threads.insert(account.clone(), thread);
    app.znga.restored.insert(account);
}

/// A chat with messages in Spanish, one shown translated in place
/// (`--demo-page znga-translate`, specs/znga-answers.md REQ-ZANS-004).
fn translate(app: &mut App) {
    let Some(chat) = app
        .account()
        .chats
        .iter()
        .find(|chat| !chat.locked && !chat.is_group())
        .map(|chat| chat.id.clone())
    else {
        return;
    };
    app.znga.config.enabled = true;
    app.znga.chat_mode = true;
    app.znga.chat_open = false;
    let now = crate::util::now();
    // Shaped like a message the demo already has in that chat.
    let Some(template) = app
        .conversations
        .get(&chat)
        .and_then(|c| c.messages.iter().rev().find(|m| !m.from_me).cloned())
    else {
        return;
    };
    let incoming = |id: &str, text: &str, at: i64| {
        let mut message = template.clone();
        message.content = crate::model::Content::text(text);
        message.reactions = Default::default();
        message.id = id.to_owned();
        message.chat = chat.clone();
        message.sender = chat.clone();
        message.from_me = false;
        message.timestamp = at;
        message
    };
    let first = incoming(
        "demo-es-1",
        "¡Hola! ¿Nos vemos mañana en la casa de mi madre a las ocho?",
        now - 120,
    );
    let second = incoming(
        "demo-es-2",
        "Y no te olvides de traer el pastel, por favor 🎂",
        now - 90,
    );
    // A wide one, whose hover buttons reach the edge of the chat.
    let third = incoming(
        "demo-hi-1",
        "उत्तर प्रदेश में योगी जी को मुख्यमंत्री लम्बे समय तक रहना बहुत जरूरी है और भारत में प्रधानमंत्री जी की बहुत आवश्यकता है। कम से कम पांच ग्रुप में जरूर भेजे, कुछ लोग नही भेजेंगे लेकिन मुझे यकीन है आप जरूर भेजेंगे",
        now - 60,
    );
    let conversation = app.conversations.entry(chat.clone()).or_default();
    conversation.messages.push(first.clone());
    conversation.messages.push(second);
    conversation.messages.push(third);
    // One of the person's own, Tamil mixed with English words.
    let mut mine = incoming(
        "demo-ta-1",
        "வெறும் 1 கோடி தான் பட்ஜெட். ஆனால், வசூல் 450 கோடி Hindi Movies in Mr Tamilan Voice Over Dubs Tamizh",
        now - 30,
    );
    mine.from_me = true;
    conversation.messages.push(mine);
    app.open_chat = Some(chat.clone());
    app.znga.translations.done.insert(
        (chat.clone(), first.id.clone()),
        "Hi! Shall we meet tomorrow at my mother's house at eight?".into(),
    );
    // The first is shown translated; hovering the second offers it.
    super::translate::inline::show(
        &chat,
        &first.id,
        Some(super::translate::decorated(
            "Hi! Shall we meet tomorrow at my mother's house at eight?",
            Some("Spanish"),
        )),
    );
}

/// A chat with voice notes: one shown in English under its player, one
/// offering Transcribe (`--demo-page znga-voice`, REQ-ZVOICE-005).
fn voice(app: &mut App) {
    use super::transcripts::{Entry, Stage};
    let Some(chat) = app
        .conversations
        .iter()
        .find(|(_, c)| c.messages.iter().any(|m| m.id == "ada-voice"))
        .map(|(id, _)| id.clone())
    else {
        return;
    };
    app.znga.config.enabled = true;
    app.znga.chat_mode = true;
    app.znga.chat_open = false;
    app.open_chat = Some(chat.clone());
    let account = app.account().id.as_str().to_owned();
    app.znga.transcripts.entries.insert(
        (chat, "ada-voice".into()),
        Entry {
            account,
            sender: "Ada".into(),
            stage: Stage::Done {
                english: "I reached the station early. Don't rush, take your time, and bring the \
                          documents for Saturday. I'll wait near the ticket counter."
                    .into(),
                original: Some((
                    "நான் சீக்கிரமே ஸ்டேஷனுக்கு வந்துட்டேன். அவசரப்படாதே, நிதானமா வா, சனிக்கிழமைக்கான \
                     டாக்குமெண்ட்ஸ் எடுத்துட்டு வா. டிக்கெட் கவுண்டர் பக்கத்துல காத்திருக்கேன்."
                        .into(),
                    "Tamil".into(),
                )),
                untranslated: None,
            },
            notice: None,
            since: std::time::Instant::now(),
            download_asked: false,
        },
    );
}

/// The Znga chat with a calendar invite from a group plan: one guest's
/// email found in the chat, one still needed (`--demo-page znga-invite`,
/// REQ-ZCAL-003).
fn invite(app: &mut App) {
    use super::invite::{Guest, Invite};
    use super::thread::{Card, Item, Kind};
    chat(app);
    app.znga.config.google_email = "you@example.com".into();
    let account = app.account().id.as_str().to_owned();
    let (chat, title) = app
        .account()
        .chats
        .iter()
        .find(|c| !c.locked && c.is_group())
        .or_else(|| app.account().chats.iter().find(|c| !c.locked))
        .map(|c| (c.id.clone(), app.chat_title(c)))
        .unwrap_or_default();
    let zone = jiff::tz::TimeZone::system();
    let start = jiff::Zoned::now()
        .date()
        .tomorrow()
        .ok()
        .and_then(|d| d.at(17, 0, 0, 0).to_zoned(zone.clone()).ok())
        .map(|z| z.timestamp().as_second())
        .unwrap_or_default();
    let event = super::calendar::Event {
        title: "Rust meetup planning".into(),
        start,
        end: start + 5400,
        place: "Harbour House, Kreuzberg".into(),
        notes: String::new(),
    };
    let mut made = Invite::new(&event, &zone);
    made.id = 1;
    made.account = account.clone();
    made.chat = chat.clone();
    made.chat_title = title.clone();
    made.guests = vec![
        Guest {
            name: "Ada Lovelace".into(),
            jid: Some("ada@s.whatsapp.net".into()),
            email: "ada.l@example.com".into(),
            found_in_chat: true,
            invited: true,
        },
        Guest {
            name: "Mira".into(),
            jid: Some("mira@s.whatsapp.net".into()),
            email: String::new(),
            found_in_chat: false,
            invited: true,
        },
    ];
    made.members = vec![("tom@s.whatsapp.net".into(), "Tom".into())];
    app.znga.invites.insert(1, made);
    app.znga.next_invite = 1;
    let now = crate::util::now();
    if let Some(thread) = app.znga.threads.get_mut(&account) {
        thread.unasked(
            Kind::Reminder,
            format!(
                "A plan in {title}. Want to put it in Google Calendar? I don't have an email \
                 for Mira. Type it on the card."
            ),
            vec![Item::new(Card::Invite {
                invite: 1,
                chat,
                chat_title: title,
                title: event.title.clone(),
                start: event.start,
                end: event.end,
                place: event.place.clone(),
                notes: String::new(),
                guests: vec!["ada@s.whatsapp.net".into(), "mira@s.whatsapp.net".into()],
            })],
            now,
            false,
            false,
        );
        thread.unread = 0;
    }
}

/// A sample action, watch and note for the agent pages.
fn agent(app: &mut App) {
    use super::actions::{Action, Step};
    use super::watch::{Watch, WatchedChat};
    let account = app.account().id.as_str().to_owned();
    let now = crate::util::now();
    let mut action = Action::new(0);
    action.name = "Answer a price question".into();
    action.instruction = "Reply with the price from my price list".into();
    action.steps = vec![Step::PullOut, Step::DraftReply, Step::NotifyMe];
    action.use_knowledge = true;
    let _ = app.znga.agent.save(&account, action);
    let group = app
        .account()
        .chats
        .iter()
        .find(|c| c.is_group() && !c.locked)
        .map(|c| WatchedChat {
            id: c.id.clone(),
            title: app.chat_title(c),
        });
    if let Some(group) = group {
        let mut watch = Watch::new(0, now);
        watch.name = "Price questions".into();
        watch.chats = vec![group.clone()];
        watch.keywords = vec!["price".into(), "how much".into()];
        watch.action = 1;
        let watches = app.znga.agent.watches_mut(&account);
        if watches.save(watch).is_ok() {
            watches.start(1, &group.id, &group.title, "demo-1", now - 600, 0);
            watches.finish(
                1,
                &group.id,
                "demo-1",
                "Put a draft for the group in Drafts. Notified you.".into(),
            );
        }
    }
    super::agent_ui::save_note(
        app,
        &account,
        "Price list",
        "Mugs: 8 pounds each. Plates: 12 pounds. Free delivery over 40 pounds.",
    );
    super::agent_ui::save_note(
        app,
        &account,
        "Refunds",
        "Refunds are given within 30 days with the receipt.",
    );
}

/// A chat with a shared link whose crux shows under it, and another
/// offering one (`--demo-page znga-crux`, REQ-ZMEDIA-007).
fn crux(app: &mut App) {
    let Some(chat) = app
        .account()
        .chats
        .iter()
        .find(|chat| !chat.locked && !chat.is_group())
        .map(|chat| chat.id.clone())
    else {
        return;
    };
    app.znga.config.enabled = true;
    app.znga.chat_mode = true;
    app.znga.chat_open = false;
    let now = crate::util::now();
    let Some(template) = app
        .conversations
        .get(&chat)
        .and_then(|c| c.messages.iter().rev().find(|m| !m.from_me).cloned())
    else {
        return;
    };
    let incoming = |id: &str, text: &str, at: i64| {
        let mut message = template.clone();
        message.content = crate::model::Content::text(text);
        message.reactions = Default::default();
        message.id = id.to_owned();
        message.chat = chat.clone();
        message.sender = chat.clone();
        message.from_me = false;
        message.timestamp = at;
        message
    };
    let url = "https://blog.example.org/2027/05/rust-2027-edition";
    let first = incoming(
        "demo-link-1",
        &format!("Worth a read before Monday's meeting 👀 {url}"),
        now - 90,
    );
    let second = incoming(
        "demo-link-2",
        "And the venue page: https://events.example.com/rustconf/venue",
        now - 40,
    );
    let conversation = app.conversations.entry(chat.clone()).or_default();
    conversation.messages.push(first);
    conversation.messages.push(second);
    app.open_chat = Some(chat.clone());
    let account = app.account().id.as_str().to_owned();
    app.znga.links.keep(
        &account,
        super::links::Crux {
            chat,
            message: "demo-link-1".into(),
            url: url.into(),
            title: Some("Announcing the Rust 2027 edition".into()),
            summary: Some(
                "The Rust 2027 edition ships on 15 May with Rust 1.104.\n\
                 Async closures and generators become stable.\n\
                 The old `try!` macro and two lints are removed.\n\
                 `cargo fix --edition` moves most code over by itself."
                    .into(),
            ),
            error: None,
            hidden: false,
            at: now,
        },
    );
}
