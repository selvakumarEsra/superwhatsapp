---
id: ZVOICE-DOC
title: Voice notes in English
owner: selvakumarEsra
priority: high
---

<!-- id: ZVOICE-DOC -->
# Voice notes in English

Voice notes can be read as English text, both in Znga's notices and in the chats themselves:

- **Hearing.** Whisper (whisper.cpp) turns a voice note into text on this computer. It detects the spoken language by itself (Tamil, Hindi, English and more). Znga's own engine (for example Claude Code) cannot hear audio, so it does not do this part.
- **English.** When the text is not English, Znga translates it with its engine, the same way it translates messages (specs/znga-answers.md, REQ-ZANS-004). The original words are kept.
- **Notices.** A voice note that Znga notices shows its English text in the Znga chat without anyone asking.
- **Layout.** Znga's notices are laid out for reading, with space between their parts and between cards.
- **In the chat.** Every voice note bubble offers Transcribe, which shows the English text under the player.

The house rules of specs/znga.md and specs/znga-chat.md still apply:
- Znga is opt-in.
- Znga never reads locked or excluded chats.
- Every request passes the Sentinel and is logged without message text.
- Fork code stays in `src/znga/`, and upstream files get only one-line `// znga hook` lines. The new hook draws the transcript under a voice note's player.

This replaces the transcription part of REQ-ZNGA-023 (specs/znga-advanced.md). A transcription endpoint the person set up stays supported.

<!-- id: REQ-ZVOICE-001 -->
## Voice notes MUST be transcribed on this computer by Whisper, set up from Settings

When no transcription endpoint is set, SuperWhatsapp runs whisper.cpp's command-line program on this computer, with a multilingual model kept in the app's data folder. Settings › Znga shows whether it is ready and offers **Set up voice transcription**. On macOS that button installs whisper-cpp with Homebrew when it is missing, downloads the model, and shows progress and any error. On other systems it downloads the model and tells the person how to install whisper.cpp.

implementations:
  - src/znga/whisper.rs:status
  - src/znga/whisper.rs:transcribe
  - src/znga/whisper.rs:wav_16k
  - src/znga/whisper.rs:parse_json
  - src/znga/whisper.rs:set_up
  - src/znga/voice.rs:hear
  - src/znga/config.rs:Config.voice_is_local
  - src/znga/ui.rs:voice_setup

verifies:
  - src/znga/whisper.rs:opus_audio_becomes_16k_mono_wav
  - src/znga/whisper.rs:whispers_answer_gives_the_text_and_the_language
  - src/znga/whisper.rs:an_unready_whisper_says_how_to_set_it_up
  - src/znga/chat.rs:transcribe_is_refused_where_znga_may_not_hear

## Acceptance
<!-- id: REQ-ZVOICE-001.A1 -->
- With no endpoint set, a voice note is transcribed by the local Whisper program, and no audio leaves the computer.
<!-- id: REQ-ZVOICE-001.A2 -->
- WhatsApp's Opus voice notes are converted to 16 kHz mono WAV before Whisper reads them, so Whisper needs no other audio tools.
<!-- id: REQ-ZVOICE-001.A3 -->
- The transcript comes back with the language Whisper detected.
<!-- id: REQ-ZVOICE-001.A4 -->
- Before setup, a transcription attempt says that voice transcription is not set up and points to Settings. It does not report a connection error.
<!-- id: REQ-ZVOICE-001.A5 -->
- A transcription endpoint the person set still works as before, with the same cloud consent rule (REQ-ZNGA-023.A4).

<!-- id: REQ-ZVOICE-002 -->
## A transcript that is not English MUST be translated to English by Znga

The language comes from Whisper's detection. When that is missing, it comes from the text itself, as for messages. English transcripts are shown as they are. Other languages go through Znga's translation and are shown in English, labelled with the original language. The original transcript stays one click away.

implementations:
  - src/znga/transcripts.rs:Transcripts
  - src/znga/transcripts.rs:needs_english
  - src/znga/hooks.rs:drive_transcripts
  - src/znga/mod.rs:Znga.transcript_translated

verifies:
  - src/znga/transcripts.rs:english_is_kept_and_other_languages_are_translated
  - src/znga/transcripts.rs:each_voice_note_is_worked_on_once
  - src/znga/chat.rs:a_heard_voice_note_is_put_into_english_and_noticed

## Acceptance
<!-- id: REQ-ZVOICE-002.A1 -->
- A transcript detected as English is shown without a translation request.
<!-- id: REQ-ZVOICE-002.A2 -->
- A transcript in another language is translated to English, and both texts are kept.
<!-- id: REQ-ZVOICE-002.A3 -->
- If translation fails, the original transcript is shown with the reason.
<!-- id: REQ-ZVOICE-002.A4 -->
- Each voice note is transcribed and translated at most once per run. Its Notice and its chat bubble share the result.

<!-- id: REQ-ZVOICE-003 -->
## Voice notes Znga notices MUST show their English text in the notice

A voice note that arrives in a chat Znga may read is transcribed by itself only when Whisper runs on this computer. This applies to chats that are not muted. Znga asks for the audio download when it is not downloaded yet. When the English text is ready, the Znga chat shows a notice for that voice note: who sent it, in which chat, how long it is, and its English text. Voice notes of 30 seconds or more also offer Summarise.

implementations:
  - src/znga/hooks.rs:observe_incoming
  - src/znga/hooks.rs:start_hearing
  - src/znga/chat.rs:voice_heard
  - src/znga/transcripts.rs:Transcripts.due
  - src/znga/sentinel.rs:Action.Hear

verifies:
  - src/znga/transcripts.rs:a_notice_is_handed_out_once_when_the_text_is_ready
  - src/znga/sentinel.rs:voice_notes_are_heard_by_themselves_only_on_this_computer
  - src/znga/chat.rs:a_heard_voice_note_is_put_into_english_and_noticed

## Acceptance
<!-- id: REQ-ZVOICE-003.A1 -->
- An incoming voice note in a visible, unmuted chat gets a notice with its English text once it is transcribed.
<!-- id: REQ-ZVOICE-003.A2 -->
- A voice note from a muted, locked or excluded chat is never transcribed by itself.
<!-- id: REQ-ZVOICE-003.A3 -->
- With a cloud transcription endpoint set, nothing is transcribed by itself. The person must click.
<!-- id: REQ-ZVOICE-003.A4 -->
- The notice keeps its English text after a restart.

<!-- id: REQ-ZVOICE-004 -->
## Znga's notices MUST be laid out for reading

A notice ("Znga noticed") separates its parts with space:
- the kind label;
- the title;
- the quoted message or body;
- the reason or details;
- the buttons.

Cards in one notice are spaced apart. A briefing's sections ("WHAT HAPPENED", "NEEDS YOU") read as headings, and their items read as list items with space between them. A quoted message is set apart from Znga's own words.

implementations:
  - src/znga/chat_ui.rs:card
  - src/znga/chat_ui.rs:card_body
  - src/znga/chat_ui.rs:body_lines

verifies:
  - src/znga/chat_ui.rs:a_briefing_reads_as_headings_and_list_items

## Acceptance
<!-- id: REQ-ZVOICE-004.A1 -->
- A briefing's uppercase section lines are drawn as headings, and its "•" and "1." lines as list items.
<!-- id: REQ-ZVOICE-004.A2 -->
- Every card has a gap between its text and its buttons, and between consecutive cards.
<!-- id: REQ-ZVOICE-004.A3 -->
- A needs-you card shows the sender's message as a quote, apart from the reason.

<!-- id: REQ-ZVOICE-005 -->
## A voice note in a chat MUST offer Transcribe, showing the English text under the player

When Znga is on, every voice note bubble in a chat Znga may read has a small **Transcribe** button under the player. This covers the person's own voice notes and others'. Clicking it shows "Transcribing…", downloads the audio first when needed, and then shows the English text in the bubble under the player. When the text was translated, a **Show original** toggle sits beside it. A failure shows its reason in the same place, with Try again.

implementations:
  - src/znga/chat_ui.rs:voice_transcript
  - src/znga/hooks.rs:request_transcript
  - src/znga/transcripts.rs:offered
  - src/znga/transcripts.rs:flip_original

verifies:
  - src/znga/chat.rs:transcribe_is_refused_where_znga_may_not_hear

## Acceptance
<!-- id: REQ-ZVOICE-005.A1 -->
- A voice note in a visible chat shows Transcribe when Znga is on, and nothing when Znga is off or the chat is locked or excluded.
<!-- id: REQ-ZVOICE-005.A2 -->
- After Transcribe, the bubble shows the English text under the player.
<!-- id: REQ-ZVOICE-005.A3 -->
- A translated transcript offers Show original and Show English.
<!-- id: REQ-ZVOICE-005.A4 -->
- A voice note already transcribed for a notice shows its text without another request.
