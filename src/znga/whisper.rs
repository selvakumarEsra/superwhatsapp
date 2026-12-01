//! Voice notes heard on this computer (REQ-ZVOICE-001): whisper.cpp's
//! command-line program with a multilingual model in the app's data folder.
//! Znga's engine cannot hear audio, so this is the part that does.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// The model: multilingual, quantised large-v3-turbo (about 550 MB).
pub const MODEL_FILE: &str = "ggml-large-v3-turbo-q5_0.bin";
pub const MODEL_URL: &str =
    "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-large-v3-turbo-q5_0.bin";
const PROGRAM: &str = if cfg!(windows) {
    "whisper-cli.exe"
} else {
    "whisper-cli"
};

/// What a voice note said, and the language Whisper heard
/// (REQ-ZVOICE-001.A3).
#[derive(Clone, Debug, PartialEq)]
pub struct Heard {
    pub text: String,
    /// An ISO 639-1 code, such as "en" or "ta".
    pub language: Option<String>,
}

/// Whether local transcription can run.
#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    Ready,
    /// whisper.cpp is not installed.
    NoProgram,
    /// The model is not downloaded.
    NoModel,
}

pub fn model_path(dir: &Path) -> PathBuf {
    dir.join(MODEL_FILE)
}

/// whisper.cpp's program: on PATH, or where Homebrew puts it (an app
/// started from the Dock does not get the shell's PATH).
pub fn program() -> Option<PathBuf> {
    let mut places: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|path| std::env::split_paths(&path).collect())
        .unwrap_or_default();
    places.extend(["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from));
    places
        .into_iter()
        .map(|dir| dir.join(PROGRAM))
        .find(|path| path.is_file())
}

pub fn status(dir: &Path) -> Status {
    if program().is_none() {
        Status::NoProgram
    } else if !model_path(dir).is_file() {
        Status::NoModel
    } else {
        Status::Ready
    }
}

/// What a voice note waiting for an unready Whisper says
/// (REQ-ZVOICE-001.A4).
pub fn not_ready(status: &Status) -> Option<&'static str> {
    match status {
        Status::Ready => None,
        Status::NoProgram | Status::NoModel => Some(
            "Voice transcription is not set up yet. Open Settings › Znga › Voice notes and \
             click Set up voice transcription.",
        ),
    }
}

/// 16 kHz mono 16-bit WAV from mono samples at 48 kHz (REQ-ZVOICE-001.A2).
/// Each output sample averages three input ones, which also filters what
/// the lower rate cannot carry.
pub fn wav_16k(samples: &[f32]) -> Vec<u8> {
    let pcm: Vec<i16> = samples
        .chunks(3)
        .map(|chunk| {
            let mean = chunk.iter().sum::<f32>() / chunk.len() as f32;
            (mean.clamp(-1.0, 1.0) * i16::MAX as f32) as i16
        })
        .collect();
    let data = (pcm.len() * 2) as u32;
    let mut out = Vec::with_capacity(44 + data as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&16_000u32.to_le_bytes());
    out.extend_from_slice(&32_000u32.to_le_bytes()); // bytes per second
    out.extend_from_slice(&2u16.to_le_bytes()); // block align
    out.extend_from_slice(&16u16.to_le_bytes()); // bits
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data.to_le_bytes());
    for sample in pcm {
        out.extend_from_slice(&sample.to_le_bytes());
    }
    out
}

/// The text and language in whisper.cpp's `--output-json` file.
pub fn parse_json(json: &str) -> Result<Heard, String> {
    let value: serde_json::Value =
        serde_json::from_str(json).map_err(|_| "Whisper's answer could not be read.".to_owned())?;
    let text = value["transcription"]
        .as_array()
        .map(|parts| {
            parts
                .iter()
                .filter_map(|part| part["text"].as_str())
                .collect::<String>()
        })
        .unwrap_or_default();
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.is_empty() || is_silence(&text) {
        return Err("The voice note had no words Whisper could hear.".into());
    }
    let language = value["result"]["language"]
        .as_str()
        .filter(|code| !code.is_empty())
        .map(str::to_owned);
    Ok(Heard { text, language })
}

/// Whisper's markers for a clip without speech, such as "[BLANK_AUDIO]".
fn is_silence(text: &str) -> bool {
    let bare = text.trim_matches(|c: char| c == '[' || c == ']' || c == '(' || c == ')');
    matches!(
        bare.to_ascii_uppercase().as_str(),
        "BLANK_AUDIO" | "MUSIC" | "SILENCE" | "NO SPEECH"
    )
}

/// Transcribes the audio file at `path`. Blocking: run on its own thread.
/// Opus voice notes are decoded here; other files go to Whisper as they
/// are.
pub fn transcribe(dir: &Path, path: &Path, mime: &str) -> Result<Heard, String> {
    let status = status(dir);
    if let Some(reason) = not_ready(&status) {
        return Err(reason.into());
    }
    let program = program().ok_or("whisper.cpp is not installed.")?;
    let bytes =
        std::fs::read(path).map_err(|_| "The voice note's file could not be read.".to_owned())?;
    let work = tempfile::tempdir().map_err(|e| format!("No room for the transcription: {e}"))?;
    let input = if mime.contains("ogg") || mime.contains("opus") || bytes.starts_with(b"OggS") {
        let samples = crate::voice::decode(&bytes)
            .map_err(|_| "The voice note's audio could not be decoded.".to_owned())?;
        let wav = work.path().join("note.wav");
        std::fs::write(&wav, wav_16k(&samples))
            .map_err(|e| format!("No room for the transcription: {e}"))?;
        wav
    } else {
        path.to_owned()
    };
    let base = work.path().join("heard");
    let threads = std::thread::available_parallelism()
        .map(|n| n.get().clamp(2, 8))
        .unwrap_or(4);
    let output = std::process::Command::new(&program)
        .arg("-m")
        .arg(model_path(dir))
        .arg("-f")
        .arg(&input)
        .args(["-l", "auto", "-nt", "-np", "-oj", "-t"])
        .arg(threads.to_string())
        .arg("-of")
        .arg(&base)
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| format!("Whisper could not start: {e}"))?;
    let json = std::fs::read_to_string(base.with_extension("json")).map_err(|_| {
        let detail = String::from_utf8_lossy(&output.stderr);
        let last = detail.lines().rev().find(|line| !line.trim().is_empty());
        match last {
            Some(line) => format!(
                "Whisper could not transcribe the voice note: {}",
                line.trim()
            ),
            None => "Whisper could not transcribe the voice note.".to_owned(),
        }
    })?;
    parse_json(&json)
}

/// Where setting up stands, as Settings shows it.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Setup {
    #[default]
    Idle,
    /// What is happening, with the fraction done when known.
    Working(String, Option<f32>),
    Failed(String),
    Done,
}

static SETUP: Mutex<Setup> = Mutex::new(Setup::Idle);

pub fn setup_state() -> Setup {
    SETUP.lock().unwrap_or_else(|p| p.into_inner()).clone()
}

fn set(state: Setup) {
    *SETUP.lock().unwrap_or_else(|p| p.into_inner()) = state;
}

/// Installs whisper.cpp with Homebrew where it is missing (macOS) and
/// downloads the model into `dir`, on a thread of its own. `wake` redraws
/// the window as it goes.
pub fn set_up(dir: PathBuf, wake: impl Fn() + Send + 'static) {
    if matches!(setup_state(), Setup::Working(..)) {
        return;
    }
    set(Setup::Working("Starting…".into(), None));
    std::thread::Builder::new()
        .name("znga-whisper-setup".into())
        .spawn(move || {
            let result = install(&wake).and_then(|()| download_model(&dir, &wake));
            set(match result {
                Ok(()) => Setup::Done,
                Err(error) => Setup::Failed(error),
            });
            wake();
        })
        .ok();
}

fn install(wake: &impl Fn()) -> Result<(), String> {
    if program().is_some() {
        return Ok(());
    }
    if !cfg!(target_os = "macos") {
        return Err(
            "Install whisper.cpp (its whisper-cli program) and put it on PATH, then click \
             again."
                .into(),
        );
    }
    let brew = ["/opt/homebrew/bin/brew", "/usr/local/bin/brew"]
        .into_iter()
        .find(|path| Path::new(path).is_file())
        .ok_or(
            "Homebrew is needed to install whisper.cpp. Install it from brew.sh, then click \
             again.",
        )?;
    set(Setup::Working(
        "Installing whisper.cpp with Homebrew…".into(),
        None,
    ));
    wake();
    let output = std::process::Command::new(brew)
        .args(["install", "whisper-cpp"])
        .env("HOMEBREW_NO_AUTO_UPDATE", "1")
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| format!("Homebrew could not start: {e}"))?;
    if !output.status.success() || program().is_none() {
        let detail = String::from_utf8_lossy(&output.stderr);
        let last = detail.lines().rev().find(|line| !line.trim().is_empty());
        return Err(format!(
            "Homebrew could not install whisper.cpp{}",
            last.map(|line| format!(": {}", line.trim()))
                .unwrap_or_default()
        ));
    }
    Ok(())
}

fn download_model(dir: &Path, wake: &impl Fn()) -> Result<(), String> {
    use std::io::{Read, Write};
    let target = model_path(dir);
    if target.is_file() {
        return Ok(());
    }
    std::fs::create_dir_all(dir).map_err(|e| format!("Could not make {}: {e}", dir.display()))?;
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .proxy(crate::proxy::ureq_proxy())
        .build()
        .into();
    let mut response = agent
        .get(MODEL_URL)
        .call()
        .map_err(|e| format!("Could not download the speech model: {e}"))?;
    let total = response
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok());
    let part = target.with_extension("bin.part");
    let mut file = std::fs::File::create(&part)
        .map_err(|e| format!("Could not save the speech model: {e}"))?;
    let mut reader = response
        .body_mut()
        .with_config()
        .limit(4 * 1024 * 1024 * 1024)
        .reader();
    let mut buffer = vec![0u8; 1 << 16];
    let mut done: u64 = 0;
    let mut shown = 0u64;
    loop {
        let read = reader
            .read(&mut buffer)
            .map_err(|e| format!("The speech model's download stopped: {e}"))?;
        if read == 0 {
            break;
        }
        file.write_all(&buffer[..read])
            .map_err(|e| format!("Could not save the speech model: {e}"))?;
        done += read as u64;
        if done - shown > 4 * 1024 * 1024 {
            shown = done;
            set(Setup::Working(
                format!("Downloading the speech model… {} MB", done / 1_000_000),
                total.map(|total| done as f32 / total as f32),
            ));
            wake();
        }
    }
    if total.is_some_and(|total| total != done) {
        let _ = std::fs::remove_file(&part);
        return Err("The speech model's download was cut short. Click again.".into());
    }
    std::fs::rename(&part, &target).map_err(|e| format!("Could not save the speech model: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opus_audio_becomes_16k_mono_wav() {
        let samples = vec![0.5f32; 48_000];
        let wav = wav_16k(&samples);
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(&wav[8..16], b"WAVEfmt ");
        assert_eq!(u16::from_le_bytes([wav[22], wav[23]]), 1, "mono");
        assert_eq!(
            u32::from_le_bytes([wav[24], wav[25], wav[26], wav[27]]),
            16_000
        );
        // One second at 16 kHz, two bytes a sample.
        assert_eq!(
            u32::from_le_bytes([wav[40], wav[41], wav[42], wav[43]]),
            32_000
        );
        assert_eq!(wav.len(), 44 + 32_000);
        let first = i16::from_le_bytes([wav[44], wav[45]]);
        assert_eq!(first, (0.5 * i16::MAX as f32) as i16);
    }

    #[test]
    fn whispers_answer_gives_the_text_and_the_language() {
        let heard = parse_json(
            r#"{"result":{"language":"ta"},"transcription":[{"text":" வணக்கம்,"},{"text":" எப்படி இருக்கீங்க?"}]}"#,
        )
        .unwrap();
        assert_eq!(heard.text, "வணக்கம், எப்படி இருக்கீங்க?");
        assert_eq!(heard.language.as_deref(), Some("ta"));
        assert!(
            parse_json(
                r#"{"result":{"language":"en"},"transcription":[{"text":" [BLANK_AUDIO]"}]}"#
            )
            .is_err()
        );
        assert!(parse_json("not json").is_err());
    }

    #[test]
    fn an_unready_whisper_says_how_to_set_it_up() {
        let missing = tempfile::tempdir().unwrap();
        let status = status(missing.path());
        assert_ne!(status, Status::Ready, "no model in an empty folder");
        assert!(
            not_ready(&status)
                .unwrap()
                .contains("Set up voice transcription")
        );
        assert!(not_ready(&Status::Ready).is_none());
    }
}

/// Runs the real Whisper on a clip: `ZNGA_WHISPER_CLIP=<ogg> cargo test
/// --lib whisper::live -- --ignored --nocapture`.
#[cfg(test)]
mod live {
    #[test]
    #[ignore]
    fn hears_a_real_clip() {
        let clip = std::env::var("ZNGA_WHISPER_CLIP").expect("set ZNGA_WHISPER_CLIP");
        let dir = std::path::PathBuf::from(std::env::var("HOME").unwrap())
            .join("Library/Application Support/cc.superwhatsapp/whisper");
        let started = std::time::Instant::now();
        let heard =
            super::transcribe(&dir, std::path::Path::new(&clip), "audio/ogg; codecs=opus").unwrap();
        eprintln!("{:?} in {:?}", heard, started.elapsed());
        assert!(!heard.text.is_empty());
    }
}
