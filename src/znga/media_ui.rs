//! **Read with Znga ›** on a photo, video or document (specs/znga-media.md):
//! the menu, the download a read may wait for, the read on a worker
//! thread, and the answer in the Znga chat. Also the attachment an action
//! run by hand reads first (REQ-ZMEDIA-005), and the one attached to the
//! person's next question (REQ-ZMEDIA-001.A4).

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::mpsc::{Receiver, Sender, channel};

use egui::Ui;

use crate::app::App;

use super::actions::Action;
use super::agent_ui::Source;
use super::media::{self, Attachment, Kind, Read, Request};
use super::provider::{self, Prompt};
use super::sentinel::{Action as Act, Origin};

thread_local! {
    /// Menu clicks since the last tick: (chat, message, request).
    static CLICKS: RefCell<Vec<(String, String, Request)>> = const { RefCell::new(Vec::new()) };
}

/// **Read with Znga ›** in a message's menu, on a photo, video or document
/// in a chat Znga may read (REQ-ZMEDIA-001.A1).
pub fn read_menu(ui: &mut Ui, chat: &str, message: &crate::model::Message, offered: bool) {
    if !offered {
        return;
    }
    let Some(attachment) = media::readable(&message.content) else {
        return;
    };
    ui.menu_button("📎 Read with Znga ›", |ui| {
        for request in media::requests(attachment.kind) {
            if ui.button(request.label()).clicked() {
                click(chat, &message.id, *request);
                ui.ctx().request_repaint();
                ui.close();
            }
        }
    });
}

pub fn click(chat: &str, message: &str, request: Request) {
    CLICKS.with(|c| {
        c.borrow_mut()
            .push((chat.to_owned(), message.to_owned(), request))
    });
}

/// What a read is for.
#[derive(Clone)]
enum Use {
    /// Describe or Summarise, answered in the Znga chat.
    Answer(Request),
    /// Attached to the person's next question.
    Ask,
    /// An action run by hand on the message (REQ-ZMEDIA-005).
    Action {
        action: Box<Action>,
        input: String,
        source: Source,
    },
}

/// One attachment being read.
#[derive(Clone)]
struct Job {
    account: String,
    chat: String,
    chat_title: String,
    message: String,
    sender: String,
    at: i64,
    attachment: Attachment,
    use_: Use,
}

impl Job {
    /// "the PDF ‘plan.pdf’ Asha sent in Family".
    fn about(&self) -> String {
        format!(
            "{} {} sent in {}",
            self.attachment.named(),
            self.sender,
            self.chat_title
        )
    }

    fn source(&self) -> super::answer::Ref {
        super::answer::Ref::new(
            1,
            &self.chat,
            &self.chat_title,
            &self.message,
            &self.sender,
            self.at,
            self.attachment
                .caption
                .as_deref()
                .unwrap_or(&self.attachment.named()),
        )
    }
}

enum Outcome {
    /// The engine's answer, and how the attachment was read.
    Answer(String, Vec<String>),
    /// Read for the next question.
    Read(Read),
    /// What an action runs on.
    Text(String),
}

struct Done {
    job: Job,
    result: Result<Outcome, String>,
}

/// An attachment waiting for the person's next question in the Znga chat.
#[derive(Clone, Debug)]
pub struct Attached {
    pub about: String,
    pub caption: Option<String>,
    pub read: Read,
}

/// The reads in progress, per app.
pub struct Reader {
    /// Waiting for their attachment to download.
    waiting: Vec<Job>,
    done: (Sender<Done>, Receiver<Done>),
    /// Per account: the attachment for the next question.
    attached: HashMap<String, Attached>,
}

impl Default for Reader {
    fn default() -> Self {
        Self {
            waiting: Vec::new(),
            done: channel(),
            attached: HashMap::new(),
        }
    }
}

impl Reader {
    /// Whether an account's next question has an attachment.
    pub fn attached(&self, account: &str) -> Option<&Attached> {
        self.attached.get(account)
    }
}

/// The message `message` of `chat` in the active account.
fn find<'a>(app: &'a App, chat: &str, message: &str) -> Option<&'a crate::model::Message> {
    app.conversations
        .get(chat)?
        .messages
        .iter()
        .find(|m| m.id == message)
}

fn job_for(app: &App, chat: &str, message: &str, use_: Use) -> Option<Job> {
    let found = find(app, chat, message)?;
    let attachment = media::readable(&found.content)?;
    let account = app.account().id.as_str().to_owned();
    let sender = if found.from_me {
        "you".to_owned()
    } else {
        app.display_name_or(&found.sender, found.sender_name.as_deref())
    };
    Some(Job {
        chat_title: super::hooks::chat_title_of(app, &account, chat),
        account,
        chat: chat.to_owned(),
        message: message.to_owned(),
        sender,
        at: found.timestamp,
        attachment,
        use_,
    })
}

/// The Sentinel's word on reading a `kind` in `chat`, logged
/// (REQ-ZMEDIA-006.A1).
pub(super) fn allowed(app: &mut App, kind: Kind, chat: &str) -> bool {
    let hidden = !super::chat::tools_for(app, chat);
    app.znga.audit.check(
        &Act::ReadAttachment {
            kind: kind.label(),
            hidden,
        },
        Origin::Person,
        crate::util::now(),
    )
}

/// Why `kind` cannot be read now, if it cannot: the Sentinel, the
/// engine's consent (REQ-ZMEDIA-006.A3), or an engine that cannot see
/// pictures (REQ-ZMEDIA-002.A2). Nothing is sent then.
fn refusal(app: &mut App, kind: Kind, chat: &str) -> Option<String> {
    if !allowed(app, kind, chat) {
        return Some("Znga may not read that chat.".into());
    }
    if let Some(reason) = app.znga.blocked() {
        return Some(reason.into());
    }
    if kind.seen() {
        let target = app.znga.target();
        if !provider::sees_images(target.engine, &target.model) {
            return Some(
                "This engine can't see pictures. In Setup, choose Claude, OpenAI, Gemini or \
                 a vision model in Ollama."
                    .into(),
            );
        }
    }
    None
}

/// A menu click: says what was asked in the Znga chat and starts the read.
fn on_click(app: &mut App, chat: &str, message: &str, request: Request) {
    let use_ = match request {
        Request::Ask => Use::Ask,
        other => Use::Answer(other),
    };
    let Some(job) = job_for(app, chat, message, use_) else {
        return;
    };
    super::chat::open_thread(app);
    let asked = match request {
        Request::Ask => format!("Ask about {}", job.about()),
        other => format!("{} {}", other.label(), job.about()),
    };
    super::chat::asked_note(app, asked);
    start(app, job);
}

/// An action run by hand on a message with an attachment: the attachment
/// is read first, and the action runs on what was read. `false` when the
/// message has none, so the action runs as it is.
pub(super) fn read_for_action(
    app: &mut App,
    source: &Source,
    action: &Action,
    input: &str,
) -> bool {
    let use_ = Use::Action {
        action: Box::new(action.clone()),
        input: input.to_owned(),
        source: source.clone(),
    };
    let Some(job) = job_for(app, &source.chat, &source.message, use_) else {
        return false;
    };
    start(app, job);
    true
}

fn fail(app: &mut App, job: &Job, why: &str) {
    let text = match &job.use_ {
        Use::Action { action, .. } => format!(
            "Didn't run ‘{}’: couldn't read {}: {why}",
            action.name.trim(),
            job.attachment.named()
        ),
        _ => format!("Couldn't read {}: {why}", job.attachment.named()),
    };
    super::chat::answer(app, &job.account, text, Vec::new());
}

fn start(app: &mut App, mut job: Job) {
    if let Some(why) = refusal(app, job.attachment.kind, &job.chat) {
        fail(app, &job, &why);
        return;
    }
    if job.attachment.path.is_some() {
        begin(app, job);
        return;
    }
    // Fetched first (REQ-ZMEDIA-001.A3). An earlier failure is cleared so
    // only this download's outcome counts.
    if let Some(media) = app
        .conversations
        .get_mut(&job.chat)
        .and_then(|c| c.message_mut(&job.message))
        .and_then(|m| m.content.media_at_mut(None))
        && matches!(media.state, crate::model::MediaState::Failed(_))
    {
        media.state = crate::model::MediaState::Idle;
    }
    job.attachment.failed = None;
    app.actions.push(crate::model::Action::Download {
        manual: true,
        card: None,
        chat: job.chat.clone(),
        message: job.message.clone(),
    });
    super::chat::answer(
        app,
        &job.account,
        format!("Fetching {} first…", job.attachment.named()),
        Vec::new(),
    );
    app.znga.media.waiting.push(job);
}

/// Reads the downloaded attachment on a worker thread, then asks the
/// engine when the read is for an answer.
fn begin(app: &mut App, job: Job) {
    let model = super::agent_ui::model(app);
    let whisper = (super::whisper::status(&app.znga.whisper_dir) == super::whisper::Status::Ready)
        .then(|| app.znga.whisper_dir.clone());
    let sender = app.znga.media.done.0.clone();
    let waker = app.waker.clone();
    let spawned = std::thread::Builder::new()
        .name("znga-media".into())
        .spawn(move || {
            let result = read(&job.attachment, whisper.as_deref())
                .and_then(|read| outcome(&job, read, &model));
            let _ = sender.send(Done { job, result });
            waker.wake();
        });
    if spawned.is_err() {
        app.znga
            .set_status("Could not start reading the attachment.", true);
    }
}

fn read(attachment: &Attachment, whisper: Option<&std::path::Path>) -> Result<Read, String> {
    let path = attachment
        .path
        .as_deref()
        .ok_or("it is not on this computer")?;
    match attachment.kind {
        Kind::Photo => media::read_photo(path),
        Kind::Video => media::read_video(path, whisper),
        Kind::Document => media::read_document(
            path,
            attachment.name.as_deref().unwrap_or("The document"),
            attachment.pages,
        ),
    }
}

fn outcome(job: &Job, read: Read, model: &super::agent_ui::Model) -> Result<Outcome, String> {
    let caption = job.attachment.caption.as_deref();
    let ask = |request: Request, read: &Read| -> Result<String, String> {
        let prompt: Prompt = media::prompt(request, &job.about(), caption, read);
        model(&prompt)
    };
    match &job.use_ {
        Use::Answer(request) => {
            ask(*request, &read).map(|text| Outcome::Answer(text, read.notes.clone()))
        }
        Use::Ask => Ok(Outcome::Read(read)),
        // A document's own text; what the engine saw in a photo or video.
        Use::Action { .. } => match (read.kind, &read.text) {
            (Kind::Document, Some(text)) => Ok(Outcome::Text(text.clone())),
            _ => ask(Request::Summarise, &read).map(Outcome::Text),
        },
    }
}

/// Each tick: menu clicks, finished downloads, and finished reads.
pub fn drive(app: &mut App) {
    for (chat, message, request) in CLICKS.with(|c| std::mem::take(&mut *c.borrow_mut())) {
        on_click(app, &chat, &message, request);
    }
    for mut job in std::mem::take(&mut app.znga.media.waiting) {
        let now = find(app, &job.chat, &job.message).and_then(|m| media::readable(&m.content));
        match now {
            Some(attachment) if attachment.path.is_some() => {
                job.attachment = attachment;
                begin(app, job);
            }
            Some(Attachment {
                failed: Some(why), ..
            }) => {
                let text = format!(
                    "Couldn't download {}: {why}. Nothing was sent to Znga's engine.",
                    job.attachment.named()
                );
                super::chat::answer(app, &job.account, text, Vec::new());
            }
            Some(_) => app.znga.media.waiting.push(job),
            // The message is gone from the loaded chat.
            None => {}
        }
    }
    while let Ok(done) = app.znga.media.done.1.try_recv() {
        finish(app, done);
    }
}

fn finish(app: &mut App, Done { job, result }: Done) {
    let outcome = match result {
        Ok(outcome) => outcome,
        Err(why) => {
            fail(app, &job, &why);
            return;
        }
    };
    match outcome {
        Outcome::Answer(text, notes) => {
            let request = match job.use_ {
                Use::Answer(Request::Describe) => "What’s in",
                _ => "Summary of",
            };
            let mut answer = format!("{request} {} [1]:\n\n{text}", job.about());
            for note in notes {
                answer.push_str(&format!("\n\n_{note}_"));
            }
            super::chat::answer_cited(app, &job.account, answer, vec![job.source()]);
        }
        Outcome::Read(read) => {
            let about = job.about();
            app.znga.media.attached.insert(
                job.account.clone(),
                Attached {
                    about: about.clone(),
                    caption: job.attachment.caption.clone(),
                    read,
                },
            );
            super::chat::answer(
                app,
                &job.account,
                format!("Got {about}. Ask your question: it goes with your next question only."),
                Vec::new(),
            );
        }
        Outcome::Text(text) => {
            let Use::Action {
                action,
                input,
                source,
            } = job.use_.clone()
            else {
                return;
            };
            let input = format!(
                "{input}\n\nThe message's attachment, {}, reads:\n<messages>\n{}\n</messages>",
                job.attachment.named(),
                super::sentinel::fence(&text)
            );
            super::agent_ui::start_run(app, *action, input, source);
        }
    }
}

/// The attachment for the person's question in the Znga chat, added to
/// its prompt; used for that question only (REQ-ZMEDIA-001.A4).
pub fn attach(app: &mut App, account: &str, prompt: &mut Prompt) {
    let Some(attached) = app.znga.media.attached.remove(account) else {
        return;
    };
    let Some(turn) = prompt.turns.iter_mut().rev().find(|t| t.from_user) else {
        return;
    };
    turn.text = format!(
        "{}\n\nThe question is about this attachment.\n{}",
        turn.text,
        media::context(&attached.about, attached.caption.as_deref(), &attached.read)
    );
    turn.images = attached.read.pictures;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Content;
    use crate::paths::AppDirs;
    use crate::settings::Settings;
    use std::path::PathBuf;
    use std::sync::Mutex;

    const GROUP: &str = "120363000000000001@g.us";

    fn app(fake: super::super::agent_ui::Fake) -> (tempfile::TempDir, App) {
        let root = tempfile::tempdir().unwrap();
        let (mut app, _events) = App::headless(AppDirs::under(root.path()), Settings::default());
        app.znga.chat_mode = true;
        app.znga.config.enabled = true;
        app.znga.agent.fake = Some(fake);
        // A local model that sees pictures.
        app.znga.config.engine = super::super::config::Engine::Local;
        app.znga.config.model = "llava".into();
        app.account_mut().me = Some("447700900000@s.whatsapp.net".into());
        app.account_mut().chats = vec![crate::model::Chat::new(GROUP.into(), "Family".into())];
        (root, app)
    }

    fn put(app: &mut App, id: &str, content: Content) {
        let mut message = super::super::archive_ask::tests_message(GROUP, "", crate::util::now());
        message.id = id.into();
        message.sender = "4471234@s.whatsapp.net".into();
        message.sender_name = Some("Asha".into());
        message.content = content;
        app.conversations
            .entry(GROUP.into())
            .or_default()
            .messages
            .push(message);
    }

    fn file(root: &tempfile::TempDir, name: &str, bytes: &[u8]) -> PathBuf {
        let path = root.path().join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    }

    fn pdf_message(path: Option<PathBuf>) -> Content {
        Content::Document {
            media: media::tests::media(path, "application/pdf"),
            file_name: "plan.pdf".into(),
            caption: None,
            pages: Some(1),
        }
    }

    fn photo(path: Option<PathBuf>) -> Content {
        Content::Image {
            caption: Some("the view".into()),
            media: media::tests::media(path, "image/png"),
            motion: None,
        }
    }

    fn texts(app: &App) -> Vec<String> {
        let account = app.account().id.as_str().to_owned();
        app.znga
            .threads
            .get(&account)
            .map(|t| t.entries().iter().map(|e| e.text.clone()).collect())
            .unwrap_or_default()
    }

    fn refs(app: &App) -> Vec<super::super::answer::Ref> {
        let account = app.account().id.as_str().to_owned();
        app.znga
            .threads
            .get(&account)
            .map(|t| t.entries().iter().flat_map(|e| e.refs.clone()).collect())
            .unwrap_or_default()
    }

    fn settle(app: &mut App, done: impl Fn(&App) -> bool) {
        for _ in 0..300 {
            super::super::agent_ui::drive(app);
            if done(app) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("the read never finished: {:?}", texts(app));
    }

    fn answered(app: &App, start: &str) -> bool {
        texts(app).iter().any(|t| t.starts_with(start))
    }

    /// REQ-ZMEDIA-001.A1
    #[test]
    fn req_zmedia_001_a1() {
        let ctx = egui::Context::default();
        let offered = |content: Content, offered: bool| {
            let mut message = super::super::archive_ask::tests_message(GROUP, "", 1);
            message.content = content;
            let mut shown = false;
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                let before = ui.min_rect();
                read_menu(ui, GROUP, &message, offered);
                shown = ui.min_rect() != before;
            });
            output.textures_delta.clear();
            shown
        };
        assert!(offered(photo(None), true));
        assert!(offered(pdf_message(None), true));
        assert!(!offered(photo(None), false), "locked or excluded chat");
        let gif = Content::Video {
            caption: None,
            media: media::tests::media(None, "video/mp4"),
            seconds: None,
            gif: true,
            note: false,
        };
        assert!(!offered(gif, true));
        let sticker = Content::Sticker {
            media: media::tests::media(None, "image/webp"),
            animated: false,
        };
        assert!(!offered(sticker, true));
        let once = Content::PhoneOnly {
            view_once: true,
            live_location: false,
            once: None,
        };
        assert!(!offered(once, true));
    }

    static SEEN_002: Mutex<Vec<Prompt>> = Mutex::new(Vec::new());

    /// REQ-ZMEDIA-001.A2: Summarise on a PDF posts a summary naming the
    /// chat and the sender; its source opens the message.
    #[test]
    fn req_zmedia_001_a2() {
        let (root, mut app) = app(|_| Ok("A plan for the trip.".into()));
        let pdf = file(
            &root,
            "plan.pdf",
            &super::super::knowledge::tests::pdf("Trip to the coast in May"),
        );
        put(&mut app, "m1", pdf_message(Some(pdf)));
        click(GROUP, "m1", Request::Summarise);
        settle(&mut app, |app| answered(app, "Summary of"));
        let summary = texts(&app)
            .into_iter()
            .find(|t| t.starts_with("Summary of"))
            .unwrap();
        assert!(
            summary.contains("Asha") && summary.contains("Family"),
            "{summary}"
        );
        assert!(summary.contains("A plan for the trip."));
        let source = refs(&app).pop().unwrap();
        assert_eq!(
            (source.chat.as_str(), source.message.as_str()),
            (GROUP, "m1")
        );
    }

    static CALLED_003: Mutex<u32> = Mutex::new(0);

    /// REQ-ZMEDIA-001.A3: a missing attachment is fetched first; a failed
    /// download is said, and nothing is sent.
    #[test]
    fn req_zmedia_001_a3() {
        let (root, mut app) = app(|_| {
            *CALLED_003.lock().unwrap() += 1;
            Ok("A sunny beach.".into())
        });
        put(&mut app, "m1", photo(None));
        click(GROUP, "m1", Request::Describe);
        super::super::agent_ui::drive(&mut app);
        assert!(app.actions.iter().any(|a| matches!(
            a,
            crate::model::Action::Download { message, manual: true, .. } if message == "m1"
        )));
        assert!(answered(&app, "Fetching the photo first"));
        // The download lands: the photo is read.
        let path = file(&root, "view.png", &media::tests::png(40, 30));
        if let Some(Content::Image { media, .. }) = app
            .conversations
            .get_mut(GROUP)
            .and_then(|c| c.message_mut("m1"))
            .map(|m| &mut m.content)
        {
            media.path = Some(path);
        }
        settle(&mut app, |app| answered(app, "What’s in"));
        assert_eq!(*CALLED_003.lock().unwrap(), 1);

        // Another that fails to download: said, and no request.
        put(&mut app, "m2", photo(None));
        click(GROUP, "m2", Request::Describe);
        super::super::agent_ui::drive(&mut app);
        if let Some(Content::Image { media, .. }) = app
            .conversations
            .get_mut(GROUP)
            .and_then(|c| c.message_mut("m2"))
            .map(|m| &mut m.content)
        {
            media.state = crate::model::MediaState::Failed("the link expired".into());
        }
        super::super::agent_ui::drive(&mut app);
        assert!(answered(
            &app,
            "Couldn't download the photo: the link expired"
        ));
        std::thread::sleep(std::time::Duration::from_millis(50));
        super::super::agent_ui::drive(&mut app);
        assert_eq!(*CALLED_003.lock().unwrap(), 1, "nothing was sent");
    }

    /// REQ-ZMEDIA-001.A4: Ask about it… goes with the next question only.
    #[test]
    fn req_zmedia_001_a4() {
        let (root, mut app) = app(|_| Ok("unused".into()));
        let path = file(&root, "view.png", &media::tests::png(40, 30));
        put(&mut app, "m1", photo(Some(path)));
        click(GROUP, "m1", Request::Ask);
        settle(&mut app, |app| answered(app, "Got the photo"));
        let account = app.account().id.as_str().to_owned();
        let mut prompt = Prompt {
            system: String::new(),
            turns: vec![provider::Turn::user("Where is this?")],
            max_tokens: 100,
            effort: provider::Effort::Low,
        };
        attach(&mut app, &account, &mut prompt);
        assert_eq!(prompt.turns[0].images.len(), 1);
        assert!(prompt.turns[0].text.contains("Asha sent in Family"));
        let mut next = Prompt {
            turns: vec![provider::Turn::user("And the weather?")],
            ..prompt.clone()
        };
        attach(&mut app, &account, &mut next);
        assert!(next.turns[0].images.is_empty(), "the next question only");
    }

    /// REQ-ZMEDIA-002.A1: Describe sends one shrunk picture with its
    /// caption and posts the description.
    #[test]
    fn req_zmedia_002_a1() {
        let (root, mut app) = app(|prompt| {
            SEEN_002.lock().unwrap().push(prompt.clone());
            Ok("Waves on a beach.".into())
        });
        let path = file(&root, "big.png", &media::tests::png(3200, 2000));
        put(&mut app, "m1", photo(Some(path)));
        click(GROUP, "m1", Request::Describe);
        settle(&mut app, |app| answered(app, "What’s in"));
        let seen = SEEN_002.lock().unwrap();
        let turn = &seen[0].turns[0];
        assert_eq!(turn.images.len(), 1);
        let image = image::load_from_memory(&turn.images[0].data).unwrap();
        assert!(image.width().max(image.height()) <= media::MAX_SIDE);
        assert!(turn.text.contains("the view"), "the caption goes with it");
        assert!(texts(&app).iter().any(|t| t.contains("Waves on a beach.")));
    }

    static CALLED_002_A2: Mutex<u32> = Mutex::new(0);

    /// REQ-ZMEDIA-002.A2: an engine that cannot see makes no request.
    #[test]
    fn req_zmedia_002_a2() {
        let (root, mut app) = app(|_| {
            *CALLED_002_A2.lock().unwrap() += 1;
            Ok("x".into())
        });
        app.znga.config.engine = super::super::config::Engine::Local;
        app.znga.config.model = "llama3.1".into();
        let path = file(&root, "a.png", &media::tests::png(10, 10));
        put(&mut app, "m1", photo(Some(path)));
        click(GROUP, "m1", Request::Describe);
        super::super::agent_ui::drive(&mut app);
        assert!(
            texts(&app)
                .iter()
                .any(|t| t.contains("This engine can't see pictures"))
        );
        assert_eq!(*CALLED_002_A2.lock().unwrap(), 0);
        assert!(provider::sees_images(
            super::super::config::Engine::Local,
            "llava:13b"
        ));
    }

    static CALLED_002_A3: Mutex<u32> = Mutex::new(0);

    /// REQ-ZMEDIA-002.A3: a file that is not a picture is refused with the
    /// reason, and no request is made.
    #[test]
    fn req_zmedia_002_a3() {
        let (root, mut app) = app(|_| {
            *CALLED_002_A3.lock().unwrap() += 1;
            Ok("x".into())
        });
        let path = file(&root, "a.png", b"definitely not a png");
        put(&mut app, "m1", photo(Some(path)));
        click(GROUP, "m1", Request::Describe);
        settle(&mut app, |app| answered(app, "Couldn't read the photo"));
        assert!(texts(&app).iter().any(|t| t.contains("not a picture")));
        assert_eq!(*CALLED_002_A3.lock().unwrap(), 0);
    }

    static SEEN_003: Mutex<Vec<Prompt>> = Mutex::new(Vec::new());

    /// REQ-ZMEDIA-003.A1, A2: at most six frames; without Whisper only the
    /// frames go, and the answer says the sound was not heard.
    #[test]
    fn req_zmedia_003_a1() {
        let (_root, mut app) = app(|prompt| {
            SEEN_003.lock().unwrap().push(prompt.clone());
            Ok("Someone waves.".into())
        });
        let video = Content::Video {
            caption: None,
            media: media::tests::media(Some(media::tests::sample_video()), "video/mp4"),
            seconds: Some(5),
            gif: false,
            note: false,
        };
        put(&mut app, "m1", video);
        click(GROUP, "m1", Request::Summarise);
        settle(&mut app, |app| answered(app, "Summary of"));
        let seen = SEEN_003.lock().unwrap();
        let turn = &seen[0].turns[0];
        assert!(!turn.images.is_empty() && turn.images.len() <= media::FRAMES);
        let summary = texts(&app)
            .into_iter()
            .find(|t| t.starts_with("Summary of"))
            .unwrap();
        assert!(summary.contains("sound was not heard"), "{summary}");
    }

    /// REQ-ZMEDIA-003.A3: a video Znga cannot decode is refused.
    #[test]
    fn req_zmedia_003_a3() {
        let (root, mut app) = app(|_| panic!("no request"));
        let path = file(&root, "broken.mp4", b"not an mp4");
        let video = Content::Video {
            caption: None,
            media: media::tests::media(Some(path), "video/mp4"),
            seconds: Some(5),
            gif: false,
            note: false,
        };
        put(&mut app, "m1", video);
        click(GROUP, "m1", Request::Describe);
        settle(&mut app, |app| answered(app, "Couldn't read the video"));
    }

    static SEEN_004: Mutex<Vec<Prompt>> = Mutex::new(Vec::new());

    /// REQ-ZMEDIA-004.A1, A2: a document's text is sent, cut to 12,000
    /// characters, and the answer says how much was read.
    #[test]
    fn req_zmedia_004_a1() {
        let (root, mut app) = app(|prompt| {
            SEEN_004.lock().unwrap().push(prompt.clone());
            Ok("Notes about apples.".into())
        });
        let long = "apples ".repeat(3000); // 21,000 characters
        let path = file(&root, "notes.txt", long.as_bytes());
        let doc = Content::Document {
            media: media::tests::media(Some(path), "text/plain"),
            file_name: "notes.txt".into(),
            caption: None,
            pages: None,
        };
        put(&mut app, "m1", doc);
        click(GROUP, "m1", Request::Summarise);
        settle(&mut app, |app| answered(app, "Summary of"));
        let seen = SEEN_004.lock().unwrap();
        assert!(seen[0].turns[0].text.contains("apples apples"));
        assert!(seen[0].turns[0].text.len() < 14_000);
        let summary = texts(&app)
            .into_iter()
            .find(|t| t.starts_with("Summary of"))
            .unwrap();
        assert!(
            summary.contains("Read the first part: 12,000 of"),
            "{summary}"
        );
    }

    /// REQ-ZMEDIA-004.A3: another type is refused with the reason.
    #[test]
    fn req_zmedia_004_a3() {
        let (root, mut app) = app(|_| panic!("no request"));
        let path = file(&root, "sheet.xlsx", b"PK...");
        let doc = Content::Document {
            media: media::tests::media(Some(path), "application/vnd.ms-excel"),
            file_name: "sheet.xlsx".into(),
            caption: None,
            pages: None,
        };
        put(&mut app, "m1", doc);
        click(GROUP, "m1", Request::Summarise);
        settle(&mut app, |app| answered(app, "Couldn't read the document"));
        assert!(texts(&app).iter().any(|t| t.contains(".pdf, .docx")));
    }

    /// REQ-ZMEDIA-006.A3: without cloud consent nothing is sent, and Znga
    /// points to Setup.
    #[test]
    fn req_zmedia_006_a3() {
        let (root, mut app) = app(|_| panic!("no request"));
        app.znga.config.engine = super::super::config::Engine::Claude;
        app.znga.config.cloud_consent = false;
        let path = file(&root, "a.png", &media::tests::png(10, 10));
        put(&mut app, "m1", photo(Some(path)));
        click(GROUP, "m1", Request::Describe);
        super::super::agent_ui::drive(&mut app);
        assert!(texts(&app).iter().any(|t| t.contains("Setup")));
    }
}
