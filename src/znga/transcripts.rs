//! Voice notes as English text (specs/znga-voice.md): each voice note is
//! heard once (Whisper) and, when it is not English, translated once by
//! Znga's engine (REQ-ZVOICE-002.A4). The Znga chat's notices and the
//! chats' voice note bubbles share what comes back.

use std::collections::HashMap;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use super::whisper::Heard;

/// (chat, message id).
pub type Key = (String, String);

/// What a hearing thread sends back.
pub type HeardResult = (Key, Result<Heard, String>);

/// A notice ready to post: (key, account, notice, English text,
/// (original words, language) when translated).
pub type Due = (Key, String, Notice, String, Option<(String, String)>);

/// How long a voice note may wait for its audio before Znga gives up.
pub const DOWNLOAD_WAIT: Duration = Duration::from_secs(10 * 60);

#[derive(Clone, Debug, PartialEq)]
pub enum Stage {
    /// Waiting for the audio to be downloaded.
    Waiting,
    /// Whisper is listening.
    Hearing,
    /// Znga's engine is translating what Whisper heard.
    Translating(Heard),
    /// The English text, and what was said when it was another language:
    /// (original words, language name).
    Done {
        english: String,
        original: Option<(String, String)>,
        /// Why the words are not in English, when translating failed
        /// (REQ-ZVOICE-002.A3).
        untranslated: Option<String>,
    },
    Failed(String),
}

/// The Znga chat notice a voice note gets once it is in English
/// (REQ-ZVOICE-003).
#[derive(Clone, Debug, PartialEq)]
pub struct Notice {
    pub chat_title: String,
    pub sender: String,
    pub seconds: Option<u32>,
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub account: String,
    pub sender: String,
    pub stage: Stage,
    pub notice: Option<Notice>,
    /// When it started waiting for its audio.
    pub since: Instant,
    /// Znga asked for the audio's download.
    pub download_asked: bool,
}

pub struct Transcripts {
    pub entries: HashMap<Key, Entry>,
    pub(crate) results: (mpsc::Sender<HeardResult>, mpsc::Receiver<HeardResult>),
}

impl Default for Transcripts {
    fn default() -> Self {
        Self {
            entries: HashMap::new(),
            results: mpsc::channel(),
        }
    }
}

impl Transcripts {
    /// Starts on a voice note unless it is already under way or done; a
    /// failed one starts again. Returns whether it started.
    pub fn want(&mut self, key: Key, account: &str, sender: &str, notice: Option<Notice>) -> bool {
        if let Some(entry) = self.entries.get_mut(&key)
            && !matches!(entry.stage, Stage::Failed(_))
        {
            if notice.is_some() && entry.notice.is_none() {
                entry.notice = notice;
            }
            return false;
        }
        self.entries.insert(
            key,
            Entry {
                account: account.to_owned(),
                sender: sender.to_owned(),
                stage: Stage::Waiting,
                notice,
                since: Instant::now(),
                download_asked: false,
            },
        );
        true
    }

    pub fn stage(&self, chat: &str, message: &str) -> Option<&Stage> {
        self.entries
            .get(&(chat.to_owned(), message.to_owned()))
            .map(|entry| &entry.stage)
    }

    /// The English text of a voice note, once it has one.
    pub fn english(&self, chat: &str, message: &str) -> Option<&str> {
        match self.stage(chat, message)? {
            Stage::Done { english, .. } => Some(english),
            _ => None,
        }
    }

    /// Keys waiting for their audio.
    pub fn waiting(&self) -> Vec<Key> {
        self.keys(|stage| matches!(stage, Stage::Waiting))
    }

    fn keys(&self, wanted: impl Fn(&Stage) -> bool) -> Vec<Key> {
        let mut keys: Vec<Key> = self
            .entries
            .iter()
            .filter(|(_, entry)| wanted(&entry.stage))
            .map(|(key, _)| key.clone())
            .collect();
        keys.sort();
        keys
    }

    pub fn set(&mut self, key: &Key, stage: Stage) {
        if let Some(entry) = self.entries.get_mut(key) {
            entry.stage = stage;
        }
    }

    /// Done voice notes whose notice is still to be posted; each is
    /// handed out once.
    pub fn due(&mut self) -> Vec<Due> {
        let mut due = Vec::new();
        for (key, entry) in &mut self.entries {
            if let Stage::Done {
                english, original, ..
            } = &entry.stage
                && let Some(notice) = entry.notice.take()
            {
                due.push((
                    key.clone(),
                    entry.account.clone(),
                    notice,
                    english.clone(),
                    original.clone(),
                ));
            }
        }
        due.sort_by(|a, b| a.0.cmp(&b.0));
        due
    }

    /// Drops what failed with a notice waiting, so the notice says why
    /// instead (handed out once).
    pub fn failed_notices(&mut self) -> Vec<(Key, String, Notice, String)> {
        let mut failed = Vec::new();
        for (key, entry) in &mut self.entries {
            if let Stage::Failed(reason) = &entry.stage
                && let Some(notice) = entry.notice.take()
            {
                failed.push((key.clone(), entry.account.clone(), notice, reason.clone()));
            }
        }
        failed.sort_by(|a, b| a.0.cmp(&b.0));
        failed
    }
}

/// Whether what Whisper heard needs translating to English
/// (REQ-ZVOICE-002.A1): by Whisper's language, else by the text itself.
pub fn needs_english(heard: &Heard) -> bool {
    match heard.language.as_deref() {
        Some(code) => !code.eq_ignore_ascii_case("en"),
        None => super::translate::foreign(&heard.text, "English").is_some(),
    }
}

/// The English name of a language Whisper names by its code.
pub fn language_name(code: &str) -> String {
    let name = match code.to_ascii_lowercase().as_str() {
        "en" => "English",
        "ta" => "Tamil",
        "hi" => "Hindi",
        "te" => "Telugu",
        "kn" => "Kannada",
        "ml" => "Malayalam",
        "mr" => "Marathi",
        "bn" => "Bengali",
        "gu" => "Gujarati",
        "pa" => "Punjabi",
        "ur" => "Urdu",
        "ar" => "Arabic",
        "es" => "Spanish",
        "fr" => "French",
        "de" => "German",
        "it" => "Italian",
        "pt" => "Portuguese",
        "nl" => "Dutch",
        "ru" => "Russian",
        "uk" => "Ukrainian",
        "pl" => "Polish",
        "tr" => "Turkish",
        "zh" => "Chinese",
        "ja" => "Japanese",
        "ko" => "Korean",
        "id" => "Indonesian",
        "ms" => "Malay",
        "th" => "Thai",
        "vi" => "Vietnamese",
        "fa" => "Persian",
        "he" => "Hebrew",
        "sw" => "Swahili",
        "si" => "Sinhala",
        "ne" => "Nepali",
        _ => return code.to_owned(),
    };
    name.to_owned()
}

/// What a voice note's bubble shows under its player (REQ-ZVOICE-005),
/// read while the chat is drawn, where the app is out of reach. Znga's
/// tick fills it and turns the clicks into requests.
pub mod view {
    use std::cell::RefCell;
    use std::collections::{HashMap, HashSet};

    use super::Key;

    #[derive(Clone, Debug, PartialEq)]
    pub enum Shown {
        /// "Transcribing…" or "Translating…".
        Working(&'static str),
        Text {
            english: String,
            /// (original words, language name) when translated.
            original: Option<(String, String)>,
            /// Why it is not in English, when translating failed.
            untranslated: Option<String>,
        },
        Failed(String),
    }

    #[derive(Default)]
    struct State {
        /// The open chat, when Znga may read it.
        readable: Option<String>,
        shown: HashMap<Key, Shown>,
        /// Translated notes showing their original words.
        originals: HashSet<Key>,
        clicks: Vec<Key>,
    }

    thread_local! {
        static STATE: RefCell<State> = RefCell::default();
    }

    fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
        STATE.with(|state| f(&mut state.borrow_mut()))
    }

    fn key(chat: &str, message: &str) -> Key {
        (chat.to_owned(), message.to_owned())
    }

    /// Whether a bubble in `chat` offers Transcribe at all
    /// (REQ-ZVOICE-005.A1).
    pub fn offered(chat: &str) -> bool {
        with(|state| state.readable.as_deref() == Some(chat))
    }

    pub fn shown(chat: &str, message: &str) -> Option<Shown> {
        with(|state| state.shown.get(&key(chat, message)).cloned())
    }

    /// Transcribe, or Try again.
    pub fn click(chat: &str, message: &str) {
        with(|state| state.clicks.push(key(chat, message)));
    }

    pub fn showing_original(chat: &str, message: &str) -> bool {
        with(|state| state.originals.contains(&key(chat, message)))
    }

    /// Show original / Show English (REQ-ZVOICE-005.A3).
    pub fn flip_original(chat: &str, message: &str) {
        with(|state| {
            let key = key(chat, message);
            if !state.originals.remove(&key) {
                state.originals.insert(key);
            }
        });
    }

    // What Znga's tick uses.

    pub(crate) fn set(readable: Option<String>, shown: HashMap<Key, Shown>) {
        with(|state| {
            if state.readable != readable {
                state.clicks.clear();
            }
            state.readable = readable;
            state.shown = shown;
        });
    }

    pub(crate) fn take_clicks() -> Vec<Key> {
        with(|state| std::mem::take(&mut state.clicks))
    }
}

/// What a bubble shows for a stage.
pub fn shown(stage: &Stage) -> view::Shown {
    match stage {
        Stage::Waiting | Stage::Hearing => view::Shown::Working("Transcribing…"),
        Stage::Translating(_) => view::Shown::Working("Translating to English…"),
        Stage::Done {
            english,
            original,
            untranslated,
        } => view::Shown::Text {
            english: english.clone(),
            original: original.clone(),
            untranslated: untranslated.clone(),
        },
        Stage::Failed(reason) => view::Shown::Failed(reason.clone()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(n: &str) -> Key {
        ("chat".into(), n.into())
    }

    fn heard(text: &str, language: Option<&str>) -> Heard {
        Heard {
            text: text.into(),
            language: language.map(str::to_owned),
        }
    }

    #[test]
    fn english_is_kept_and_other_languages_are_translated() {
        assert!(!needs_english(&heard("see you at five", Some("en"))));
        assert!(needs_english(&heard("நாளை வருகிறேன்", Some("ta"))));
        // Without Whisper's word, the text decides.
        assert!(!needs_english(&heard(
            "I will be there tomorrow morning with the documents",
            None
        )));
        assert!(needs_english(&heard("मैं कल सुबह आऊँगा", None)));
        assert_eq!(language_name("ta"), "Tamil");
        assert_eq!(language_name("xx"), "xx");
    }

    #[test]
    fn each_voice_note_is_worked_on_once() {
        let mut transcripts = Transcripts::default();
        assert!(transcripts.want(key("a"), "acc", "Ada", None));
        assert!(!transcripts.want(key("a"), "acc", "Ada", None));
        transcripts.set(
            &key("a"),
            Stage::Done {
                english: "hi".into(),
                original: None,
                untranslated: None,
            },
        );
        assert!(!transcripts.want(key("a"), "acc", "Ada", None));
        assert_eq!(transcripts.english("chat", "a"), Some("hi"));
        // A failure may be tried again.
        transcripts.set(&key("a"), Stage::Failed("no".into()));
        assert!(transcripts.want(key("a"), "acc", "Ada", None));
        assert_eq!(transcripts.waiting(), vec![key("a")]);
    }

    #[test]
    fn a_notice_is_handed_out_once_when_the_text_is_ready() {
        let mut transcripts = Transcripts::default();
        let notice = Notice {
            chat_title: "Ada".into(),
            sender: "Ada".into(),
            seconds: Some(12),
        };
        transcripts.want(key("a"), "acc", "Ada", Some(notice));
        assert!(transcripts.due().is_empty(), "not ready yet");
        transcripts.set(
            &key("a"),
            Stage::Done {
                english: "call me".into(),
                original: Some(("என்னை அழைக்கவும்".into(), "Tamil".into())),
                untranslated: None,
            },
        );
        let due = transcripts.due();
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].3, "call me");
        assert!(transcripts.due().is_empty(), "posted once");
    }
}
