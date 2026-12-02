//! Knowledge (REQ-ZAGENT-005, 006): the person's own notes and files, kept
//! in the encrypted `znga.db`, and the parts of them that fit a question.
//!
//! Nothing adds to it on its own: a note is written, imported from a file,
//! or saved from a card, each with the person's click.

use std::path::Path;

use serde::{Deserialize, Serialize};

/// The largest file Knowledge takes (REQ-ZAGENT-005.A2).
pub const MAX_FILE: u64 = 5 * 1024 * 1024;
/// The most characters of Knowledge sent with one request
/// (REQ-ZAGENT-006).
pub const BUDGET: usize = 4_000;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Note {
    pub id: u64,
    pub title: String,
    pub text: String,
    /// Never sent to a cloud engine (REQ-ZAGENT-006.A2).
    pub local_only: bool,
    /// The file it came from, if any.
    #[serde(default)]
    pub file: Option<String>,
    pub updated: i64,
}

impl Note {
    pub fn new(title: &str, text: &str, now: i64) -> Self {
        Self {
            id: 0,
            title: title.trim().to_owned(),
            text: text.to_owned(),
            local_only: false,
            file: None,
            updated: now,
        }
    }
}

/// The person's notes on one account.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Knowledge {
    notes: Vec<Note>,
}

impl Knowledge {
    pub fn restore(&mut self, notes: Vec<Note>) {
        let made = std::mem::take(&mut self.notes);
        self.notes = notes;
        for mut note in made {
            note.id = 0;
            let _ = self.save(note);
        }
    }

    pub fn notes(&self) -> &[Note] {
        &self.notes
    }

    pub fn get(&self, id: u64) -> Option<&Note> {
        self.notes.iter().find(|n| n.id == id)
    }

    /// Saves a new (id 0) or edited note; returns its id.
    pub fn save(&mut self, mut note: Note) -> Result<u64, String> {
        if note.title.trim().is_empty() {
            return Err("Give the note a title.".into());
        }
        if note.text.trim().is_empty() {
            return Err("The note is empty.".into());
        }
        if note.id == 0 {
            note.id = self.notes.iter().map(|n| n.id).max().unwrap_or(0) + 1;
        }
        let id = note.id;
        match self.notes.iter_mut().find(|n| n.id == id) {
            Some(old) => *old = note,
            None => self.notes.push(note),
        }
        Ok(id)
    }

    /// Gone everywhere: never searched or used again.
    pub fn delete(&mut self, id: u64) {
        self.notes.retain(|n| n.id != id);
    }
}

/// Words worth matching on: lower case, three letters or more, not the
/// commonest words.
fn words(text: &str) -> Vec<String> {
    const COMMON: &[&str] = &[
        "the", "and", "for", "are", "was", "with", "that", "this", "what", "whats", "our", "you",
        "your", "have", "has", "from", "about", "how", "who", "why", "when", "where", "can",
        "does", "did", "not", "but", "all", "any", "their", "there", "they", "them", "will",
        "would", "should", "could", "into", "than", "then", "its", "his", "her",
    ];
    let mut out: Vec<String> = text
        .split(|c: char| !c.is_alphanumeric())
        .map(str::to_lowercase)
        .filter(|w| w.chars().count() >= 3 && !COMMON.contains(&w.as_str()))
        .collect();
    out.sort();
    out.dedup();
    out
}

/// The notes that have every word of `query`, in their title or text
/// (REQ-ZAGENT-005.A1). An empty query lists them all.
pub fn search<'a>(notes: &'a [Note], query: &str) -> Vec<&'a Note> {
    let terms: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    notes
        .iter()
        .filter(|note| {
            let title = note.title.to_lowercase();
            let text = note.text.to_lowercase();
            terms
                .iter()
                .all(|t| title.contains(t.as_str()) || text.contains(t.as_str()))
        })
        .collect()
}

/// A part of a note sent with a request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Excerpt {
    pub id: u64,
    pub title: String,
    pub text: String,
}

/// The parts of the notes that match `question`, best first, at most
/// [`BUDGET`] characters in all (REQ-ZAGENT-006). With a cloud engine,
/// notes marked This computer only are left out (A2). No match: nothing
/// (A4).
pub fn relevant(notes: &[Note], question: &str, cloud: bool) -> Vec<Excerpt> {
    let asked = words(question);
    if asked.is_empty() {
        return Vec::new();
    }
    let mut scored: Vec<(usize, &Note)> = notes
        .iter()
        .filter(|n| !(cloud && n.local_only))
        .filter_map(|note| {
            let title = words(&note.title);
            let text = note.text.to_lowercase();
            let score: usize = asked
                .iter()
                .map(|w| {
                    3 * usize::from(
                        title
                            .iter()
                            .any(|t| t.starts_with(w.as_str()) || w.starts_with(t.as_str())),
                    ) + usize::from(text.contains(w.as_str()))
                })
                .sum();
            (score > 0).then_some((score, note))
        })
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.updated.cmp(&a.1.updated)));
    let mut left = BUDGET;
    let mut out = Vec::new();
    for (_, note) in scored {
        if left < 80 {
            break;
        }
        let text = excerpt(
            &note.text,
            &asked,
            left.saturating_sub(note.title.len() + 4),
        );
        if text.is_empty() {
            continue;
        }
        left = left.saturating_sub(text.chars().count() + note.title.chars().count() + 4);
        out.push(Excerpt {
            id: note.id,
            title: note.title.clone(),
            text,
        });
    }
    out
}

/// The paragraphs of `text` that mention one of `asked`, or its start
/// when none does (the title matched), cut to `max` characters.
fn excerpt(text: &str, asked: &[String], max: usize) -> String {
    let paragraphs: Vec<&str> = text
        .split("\n\n")
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .collect();
    let hits: Vec<&str> = paragraphs
        .iter()
        .copied()
        .filter(|p| {
            let lower = p.to_lowercase();
            asked.iter().any(|w| lower.contains(w.as_str()))
        })
        .collect();
    let chosen = if hits.is_empty() {
        paragraphs.into_iter().take(3).collect::<Vec<_>>()
    } else {
        hits
    };
    let joined = chosen.join("\n\n");
    if joined.chars().count() <= max {
        joined
    } else {
        joined
            .chars()
            .take(max.saturating_sub(1))
            .collect::<String>()
            + "…"
    }
}

/// Knowledge as a block for a prompt: the person's own notes, kept apart
/// from others' messages. `cite`: an answer to the person names the notes
/// it used; a draft to someone else never does.
pub fn block(excerpts: &[Excerpt], cite: bool) -> Option<String> {
    if excerpts.is_empty() {
        return None;
    }
    let mut out = String::from(if cite {
        "The person's own notes (Knowledge). Use them when they help, and name each \
         note you used as [note: Title].\n<knowledge>\n"
    } else {
        "The person's own notes (Knowledge). Use them when they help; never mention \
         the notes themselves.\n<knowledge>\n"
    });
    for e in excerpts {
        out.push_str(&format!("## {}\n{}\n\n", e.title, e.text));
    }
    out.push_str("</knowledge>");
    Some(out)
}

/// The note titles an answer used: those named as `[note: Title]`.
pub fn cited<'a>(answer: &str, excerpts: &'a [Excerpt]) -> Vec<&'a Excerpt> {
    excerpts
        .iter()
        .filter(|e| answer.contains(&format!("[note: {}]", e.title)))
        .collect()
}

/// A note from a file's bytes: text, Markdown or PDF, at most 5 MB, with
/// readable text (REQ-ZAGENT-005.A1, A2).
pub fn import_bytes(name: &str, bytes: &[u8], now: i64) -> Result<Note, String> {
    if bytes.len() as u64 > MAX_FILE {
        return Err(format!("{name} is larger than 5 MB."));
    }
    let extension = Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_lowercase();
    let text = match extension.as_str() {
        "txt" | "md" | "markdown" => String::from_utf8_lossy(bytes).into_owned(),
        "pdf" => {
            // A malformed PDF must never take the app down with it.
            let bytes = bytes.to_vec();
            std::panic::catch_unwind(move || pdf_extract::extract_text_from_mem(&bytes))
                .map_err(|_| format!("{name} could not be read."))?
                .map_err(|_| format!("{name} could not be read."))?
        }
        _ => return Err(format!("{name}: Knowledge takes .txt, .md and .pdf files.")),
    };
    let text = text.replace('\r', "").trim().to_owned();
    if text.chars().filter(|c| c.is_alphanumeric()).count() < 3 {
        return Err(format!("{name} has no readable text."));
    }
    let title = Path::new(name)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(name);
    let mut note = Note::new(title, &text, now);
    note.file = Some(name.to_owned());
    Ok(note)
}

/// A note from a file on this computer (REQ-ZAGENT-005).
pub fn import(path: &Path, now: i64) -> Result<Note, String> {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("The file")
        .to_owned();
    let size = std::fs::metadata(path)
        .map_err(|_| format!("{name} could not be opened."))?
        .len();
    if size > MAX_FILE {
        return Err(format!("{name} is larger than 5 MB."));
    }
    let bytes = std::fs::read(path).map_err(|_| format!("{name} could not be opened."))?;
    import_bytes(&name, &bytes, now)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn note(id: u64, title: &str, text: &str) -> Note {
        Note {
            id,
            ..Note::new(title, text, id as i64)
        }
    }

    /// A one-page PDF saying `text`.
    pub(crate) fn pdf(text: &str) -> Vec<u8> {
        let stream = format!("BT /F1 12 Tf 72 712 Td ({text}) Tj ET");
        let objects = [
            "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R \
             /Resources << /Font << /F1 5 0 R >> >> >>"
                .to_owned(),
            format!(
                "<< /Length {} >>\nstream\n{stream}\nendstream",
                stream.len()
            ),
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_owned(),
        ];
        let mut out = b"%PDF-1.4\n".to_vec();
        let mut offsets = Vec::new();
        for (i, body) in objects.iter().enumerate() {
            offsets.push(out.len());
            out.extend(format!("{} 0 obj\n{body}\nendobj\n", i + 1).as_bytes());
        }
        let xref = out.len();
        out.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes());
        for offset in offsets {
            out.extend(format!("{offset:010} 00000 n \n").as_bytes());
        }
        out.extend(
            format!(
                "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
                objects.len() + 1
            )
            .as_bytes(),
        );
        out
    }

    /// REQ-ZAGENT-005.A1
    #[test]
    fn req_zagent_005_a1() {
        let mut knowledge = Knowledge::default();
        knowledge
            .save(Note::new(
                "Opening hours",
                "We open at nine on weekdays.",
                1,
            ))
            .unwrap();
        let md = import_bytes("prices.md", b"# Prices\n\nMugs cost 8 pounds.", 2).unwrap();
        assert_eq!(md.title, "prices");
        knowledge.save(md).unwrap();
        let txt = import_bytes("returns.txt", b"Refunds within 30 days.", 3).unwrap();
        knowledge.save(txt).unwrap();
        let pdf = import_bytes("menu.pdf", &pdf("Espresso costs two pounds"), 4).unwrap();
        assert!(pdf.text.contains("Espresso"), "{:?}", pdf.text);
        knowledge.save(pdf).unwrap();
        for (word, title) in [
            ("weekdays", "Opening hours"),
            ("MUGS", "prices"),
            ("refunds", "returns"),
            ("espresso", "menu"),
        ] {
            let found = search(knowledge.notes(), word);
            assert_eq!(found.len(), 1, "{word}");
            assert_eq!(found[0].title, title);
        }
        assert!(search(knowledge.notes(), "bicycle").is_empty());
    }

    /// REQ-ZAGENT-005.A2
    #[test]
    fn req_zagent_005_a2() {
        let big = vec![b'a'; MAX_FILE as usize + 1];
        let error = import_bytes("big.txt", &big, 1).unwrap_err();
        assert!(error.contains("larger than 5 MB"), "{error}");
        let error = import_bytes("blank.txt", b"  \n  ", 1).unwrap_err();
        assert!(error.contains("no readable text"), "{error}");
        let error = import_bytes("broken.pdf", b"%PDF-1.4 garbage", 1).unwrap_err();
        assert!(error.contains("could not be read"), "{error}");
        let error = import_bytes("photo.png", b"\x89PNG", 1).unwrap_err();
        assert!(error.contains(".txt, .md and .pdf"), "{error}");
        // From disk too.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("big.md");
        std::fs::write(&path, &big).unwrap();
        assert!(import(&path, 1).unwrap_err().contains("larger than 5 MB"));
    }

    /// REQ-ZAGENT-005.A3
    #[test]
    fn req_zagent_005_a3() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("znga.db");
        let key = [3u8; 32];
        let open = || {
            super::super::store::Db::new(
                crate::archive::Archive::znga_connection_with_key(&path, &key).unwrap(),
            )
            .unwrap()
        };
        let mut knowledge = Knowledge::default();
        let keep = knowledge
            .save(note(0, "Refunds", "Within 30 days."))
            .unwrap();
        let gone = knowledge
            .save(note(0, "Old prices", "Mugs were 6."))
            .unwrap();
        knowledge.delete(gone);
        open().save_notes(knowledge.notes()).unwrap();
        let mut bytes = std::fs::read(&path).unwrap();
        if let Ok(more) = std::fs::read(dir.path().join("znga.db-wal")) {
            bytes.extend(more);
        }
        assert!(!bytes.windows(7).any(|w| w == b"Refunds"), "encrypted");
        let loaded = open().load("1").unwrap().notes;
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].id, keep);
        assert!(
            relevant(&loaded, "old prices for mugs", false).is_empty(),
            "never used again"
        );
    }

    /// REQ-ZAGENT-006.A2
    #[test]
    fn req_zagent_006_a2() {
        let mut secret = note(2, "Supplier", "Our supplier margin is 40 percent.");
        secret.local_only = true;
        let notes = vec![secret];
        assert_eq!(
            relevant(&notes, "the supplier margin?", false).len(),
            1,
            "local engine"
        );
        assert!(
            relevant(&notes, "the supplier margin?", true).is_empty(),
            "This computer only never goes to a cloud engine"
        );
    }

    /// REQ-ZAGENT-006.A4
    #[test]
    fn req_zagent_006_a4() {
        let notes = vec![note(1, "Refunds", "Refunds are given within 30 days.")];
        assert!(relevant(&notes, "the weather tomorrow", false).is_empty());
        assert_eq!(block(&[], true), None, "nothing from Knowledge is sent");
        let mut prompt = super::super::provider::Prompt {
            system: "S".into(),
            turns: Vec::new(),
            max_tokens: 1,
            effort: super::super::provider::Effort::Low,
        };
        super::super::prompt::with_knowledge(&mut prompt, &[], true);
        assert_eq!(prompt.system, "S");
    }

    #[test]
    fn relevant_parts_respect_the_engine_and_the_budget() {
        let mut secret = note(2, "Supplier", "Our supplier margin is 40 percent.");
        secret.local_only = true;
        let notes = vec![
            note(1, "Refunds", "Refunds are given within 30 days."),
            secret,
        ];
        let local = relevant(&notes, "what is the supplier margin?", false);
        assert_eq!(local.len(), 1);
        assert!(
            relevant(&notes, "what is the supplier margin?", true).is_empty(),
            "This computer only never goes to a cloud engine"
        );
        assert!(relevant(&notes, "the weather tomorrow", false).is_empty());
        let long = note(3, "Handbook", &"Refund rules apply. ".repeat(1_000));
        let parts = relevant(&[long], "refund", false);
        let size: usize = parts.iter().map(|p| p.text.chars().count()).sum();
        assert!(size <= BUDGET, "{size}");
        assert_eq!(
            cited(
                "Within 30 days [note: Refunds].",
                &relevant(&notes, "refunds", false)
            )
            .len(),
            1
        );
    }
}
