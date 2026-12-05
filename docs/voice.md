# Voice

Voice is off by default. In `/settings`, open **Voice**, then enable **Dictation** in the **Dictation** section and choose a **Recognition program**. The corresponding config keys are under `[voice.tts]` and `[voice.stt]`.

Selecting a missing local speech or recognition program in the Voice settings asks whether to
install and configure it. Press Enter again to confirm, or Esc to cancel. Setup runs in the
background and selects the backend only after it succeeds; failures and cancellation preserve
the previous selection. Required local voice/model files are prepared too. Already configured
backends are selected immediately. OpenAI needs an API key through `/providers`, rather than a
package install; macOS `say` is supplied by the operating system. Read-aloud and dictation remain
separate toggles, so installing a backend does not turn on the microphone or automatic speech.

## Read answers aloud

- In `/settings` → **Voice** → **Spoken replies**, turn on `voice.tts.auto_speak` to hear each final agent answer. It is off by default and independent of microphone input. Answers longer than `voice.tts.auto_speak_max_chars` are cut short.
- Press the speech key, Esc, or send a new prompt to stop a read-out in progress. Starting microphone capture stops playback so it is not transcribed as your speech.
- In Desktop, go to **Settings → Health & setup → Local voice** and click **Download and use** to select Kokoro-82M. Dial downloads and verifies about 130 MB, then tests synthesis before switching speech output. No Python, terminal, or API key is needed. This English voice runs offline after setup; microphone recognition is separate. An already-open hands-free session keeps its original voice settings until restarted.
- `voice.tts.backend` picks the program: `auto` (first installed), `say` (built into macOS), `piper`, `kokoro`, `espeak` (espeak-ng), or `openai`. To switch away from Kokoro, choose a different **Speech program** in `/settings` → **Voice**.
- The `tts` tool uses the same backend.
- A missing program is reported as an error; nothing is claimed as spoken when it was not.

Kokoro uses the Apache-2.0 [hexgrad Kokoro-82M](https://huggingface.co/hexgrad/Kokoro-82M) model in [sherpa-onnx’s English int8 package](https://github.com/k2-fsa/sherpa-onnx/releases/tag/tts-models), with its bundled voices and eSpeak NG data. The separate [sherpa-onnx v1.12.39 runtime](https://github.com/k2-fsa/sherpa-onnx/releases/tag/v1.12.39) includes [ONNX Runtime (MIT)](https://pypi.org/project/onnxruntime/1.24.4/) and [eSpeak NG (GPL-3.0-or-later)](https://github.com/csukuangfj/espeak-ng/tree/f6fed6c58b5e0998b8e68c6610125e2d07d595a7). Dial downloads the upstream archives directly. They are available for Apple Silicon and Intel macOS, glibc Linux on arm64 and x64, and Windows on arm64 and x64. On Linux, playback uses an existing system audio player or `voice.tts.player`.

## Speak a turn

- Enable **Dictation** in `/settings` → **Voice** and choose a **Recognition program**. The microphone only listens after you press the speech key; it is not an always-on listener.
- The default speech keys are `Option+V` on macOS (`Alt+V` elsewhere) and `F9`. `/hotkeys` shows the active bindings and lets you remap them.
- Press once, speak, then pause: recording ends after trailing silence and the transcript is sent as a normal user turn. You can also press again to finish sooner. A short key tap no longer selects hold-to-talk just because the terminal supports key releases.
- On macOS, terminals that send `√` instead of an Alt key event are supported too: Dial treats that key as Option+V while `Alt+V` is bound to speech input. This reserves typed `√` for the shortcut (even when speech recognition is off); bracketed paste still inserts it literally. Remapping away from `Alt+V` disables this fallback. Other layouts can use `F9` or remap in `/hotkeys`.
- `voice.stt.backend` picks the recognition program: `auto`, `openai`, `whisper-cpp` (whisper-cli), or `mlx-whisper`.
- `voice.stt.input_device` (**Microphone**) records from a named microphone, matched exactly or by a unique part of the name System Settings → Sound → Input shows; empty uses the system default. An unknown name fails with the list of available microphones.
- Each recording first measures the room for 300 ms and treats sound at that level as silence, so steady noise such as a fan is not recorded as speech. Speech must also stay clearly above that level for `voice.stt.min_speech_ms` to be kept; short bursts of noise are dropped before recognition.
- For better recognition on Apple Silicon, choose **MLX Whisper** as the recognition program: it uses `whisper-large-v3-turbo` (`voice.stt.mlx_whisper_model`). whisper.cpp uses the model file in `voice.stt.whisper_cpp_model` (setup downloads `ggml-base.en.bin`; point it at a larger ggml model to trade speed for accuracy).

### Speech key behavior

In Settings, **Speech key behavior** (`voice.stt.input_mode`) offers:

- **Press to talk** (`toggle`, default): press once to listen; pause or press again to finish.
- **Hold to talk** (`hold`): hold the key while speaking and release it to finish. This requires terminal key-release reporting; otherwise Dial falls back to press-to-talk. Silence does not end a held recording.

The composer shows the active shortcut and how to stop. Both modes stop at `voice.stt.max_recording_secs`.

### Sending or reviewing speech

**Send speech** (`voice.stt.submit_trigger`) controls what happens after recognition:

- **When recording finishes** (`release`, default): send the transcript, including single-word replies, without Enter.
- **Never (review first)** (`never`): insert the transcript into the composer; review and press Enter yourself. Set this to restore dictation-only behavior.
- **After a complete sentence** (`release-complete`): send only if the transcript ends in `.`, `?`, or `!`.
- **When I say submit** (`say-submit`): send only if the final word is “submit”; that word is removed.

Existing drafts are never sent automatically: speech is inserted for review instead. Transcripts starting with `/` or `!` also stay in the composer so recognition cannot automatically run commands. Empty or failed recordings do not send turns. While an agent is working, automatically submitted speech goes into the existing after-turn queue rather than interrupting its work. A full queue keeps the transcript in the draft.

### Recording problems

Stopping a recording preserves audio already queued by the microphone. Recognition starts only
after capture stops, so a slow backend cannot delay release/deadline handling. Queued audio and
buffered speech are bounded by the maximum recording duration.
Failures distinguish no microphone audio, a recording shorter than the minimum speech duration,
audio without detected speech, and a recognition backend returning no text. For missing or quiet
audio, check the default input device and microphone level; on macOS, also check the terminal's
microphone permission in System Settings → Privacy & Security → Microphone. If you select hold
mode, keep the key held while speaking. In the default press-to-talk mode, release it and speak.

## Live voice

On macOS, the Companion panel stays above your work across Spaces and full-screen apps. Click
the composer to type without raising the main Dial window, or use **Open Companion chat in Dial**
to switch to the full chat. Drag the handle to move the panel; its native background follows macOS
Reduce Transparency.

In Desktop, Companion shows **Microphone listening** while it records. When you pause and the
recognizer finishes, **You said** shows the transcript while Companion works on its reply. The
current recognizers return complete phrases, not words as you speak them.

If Companion misheard you, select **Edit in composer** to stop voice and add the phrase to
your draft. Review it before sending; the edit does not send anything or abort a turn already
in progress. **Stop voice** ends the voice interaction without clearing your draft.

The three settings are separate: **Settings → Voice → Speech program** reads replies aloud
(macOS `say` needs no API key); **Recognition program** transcribes your microphone (choose
whisper.cpp or MLX Whisper to work without an audio API key); and the Companion model picker
chooses what answers. A hosted conversation model may still need its own sign-in or key. After
changing a voice backend during a call, turn the mic off and back on so it uses the saved settings.

In **Settings → Companion**, use **Live voice instructions** (`voice.live.instructions`) to guide
spoken replies, or leave it blank for the built-in spoken style. This page also has **Talk over
replies** and a shortcut to the project's **Companion Memory** tab. Restart voice mode after
changing the voice settings.

If Companion voice shows `identity_context.description exceeds 1024 bytes`, update Dial
Desktop. This is a request-format error, not a microphone or speech backend problem.

With **Talk over replies** (`voice.live.barge_in`) on, speak over a reply, progress update, or
worker announcement in live voice. Dial stops the current audio and drops the speech queued behind
it. You'll see **Microphone listening** without having to tap. Dial keeps roughly 420 ms of audio
before the 300 ms confirmation window so it can recognize the first words. This does not stop the
previous model turn or any delegated work. Muting or stopping live voice stops the monitor;
tap-to-interrupt remains available with this setting off.

On macOS, when the default microphone is a Bluetooth headset, Dial listens for talk-over through
the built-in (or another wired or USB) microphone instead. Opening a headset's own microphone
switches it to its hands-free profile, which makes the reply sound low quality and clips its start.
If no other microphone exists, talk-over is skipped for that reply; tap-to-interrupt still works.
Setting `voice.stt.input_device` explicitly keeps your choice.

The microphone also stays open while Dial works on a spoken request, not only while it reads the
reply. Speak at any time: Dial stops anything being read aloud but keeps working on the current
request. What you said shows as **Queued** in the voice panel and is sent as the next spoken
request once the current one finishes, in order. One utterance can wait at a time; the microphone
closes after it until the queued request is sent. **Cancel** (or Stop) still stops the request and
drops the queued speech, muting replies keeps the microphone closed while Dial works, and typing
works as usual. This listening uses the same talk-over setting and microphone choice as above, so it
is skipped when **Talk over replies** is off or only a Bluetooth headset microphone is available.

On macOS this is on by default. With native default-input capture, Dial uses Core Audio's
echo-aware voice activity detector when available (it references the system output). Other routes
and platforms can turn it on and use a conservative detector: sustained input must clear a raised
threshold based on the available playback level. This fallback does not cancel echo; loud speakers
can still trigger it and quiet speech can be missed. Headphones work best on fallback routes.

On every route, only speech-like sound counts toward the 300 ms confirmation: frames must be loud
enough and voiced (a low zero-crossing rate), and voiced frames must make up at least two thirds of
the onset. A door slam, keyboard clatter, rustle, taps, or a noisy video reaching the microphone no
longer stops a reply partway; a noise frame inside your speech does not restart the count.

While the Companion widget is open, it can send a short message on its own if background research
or a promised check-in turns up a useful result. It waits until the conversation is idle, doesn't
interrupt live voice, and stays quiet while research is paused. If several results come in at once,
only the latest message is queued; all recent reports are still in **Research results**. With
spoken replies enabled, these messages can also be read aloud. Companion keeps the message in its
project context so you can reply to it naturally, and uses the same project memory for lasting
preferences and decisions you share.

Attached recordings use local whisper.cpp for transcripts, even if the live mic uses a different
recognizer. **Settings → Health & setup → whisper.cpp** prepares the model and reuses an existing
`whisper-cli` when available.

Protocol clients (not the TUI) run hands-free sessions over the RPC control channel:

- `live_start` (optional `voice` and `instructions`) starts a session, replacing any previous one; `[voice.live]` supplies the defaults.
- `live_mute` (`muted`) silences spoken replies. Muting also stops a reply that is being read.
- `live_stop` ends the audio session, cancelling microphone capture and queued or playing audio. It does not abort a turn that has already accepted a transcript or stop any delegated sessions.
- `live_speak` (`text`) reads `text` aloud, with the session's voice when one is active or the configured `voice.tts` voice otherwise, replacing any reply being read; it works outside a live session and while replies are muted, because the user asked for it. Without `text` it stops reading. Playback is bracketed by `live_speech` events like a spoken reply.
- `live_listen` records one utterance (ends on silence; needs `voice.stt.enabled`), returns the `transcript`, and runs it as a turn. `abort` cancels the recording.
- `live_listen` sent while a turn is running (with `barge_in_events` on, replies unmuted and `voice.live.barge_in` enabled) does not record a turn of its own and is not refused as busy. It replies `{"monitoring": true}` at once and keeps the microphone open until that turn ends. Speech is handled like barge-in: playback stops (the turn keeps running), the recording is identified by `barge_in_id`, `live_queued` (`barge_in_id`, `text`) reports its transcript while the turn still runs, and the engine sends it as the next turn after the current one. `live_monitor` (`listening: false`, `reason`: `turn_ended`, `stopped` or `unavailable`) reports that the microphone closed without hearing speech. `abort`, `live_mute` and `live_stop` close it and cancel a queued recording. Muted sessions are refused with `refused`; an already open microphone or turned-off talk-over gets `busy`.
- When `ready.features.live_listen_images` is true, `live_listen` accepts `images`, `inline_images`, and `media` using the same validation as `send`. These are for that request only. Desktop also uses `live_images` to replace the pending list of `{id, path}` pairs before or during live voice, so automatic barge-in can use the same attachments. Staged images are used by the next accepted utterance unless it supplies explicit `images`. The `live_transcript.image_ids` acknowledgement lists only the staged images used; cancelled or empty recordings do not consume them.

`live_start` and explicit `live_speak` load the currently saved voice settings, including changes made in another client. A running live session keeps the settings it started with; stop and restart it to pick up changes. Explicit read-aloud events include `speech_request_id`, so clients can distinguish their completion or failure from automatic live replies.

While a session is active, every `send` text is prefixed with the session `instructions`, and answers are read aloud. A new `send` or `live_listen` stops the reply being read. Speech failures arrive as `live_error` events. Live sessions are not available over ACP.

Desktop Companion stays available for conversation while its workers run. Ask for status to hear what is running or needs approval or input. **Stop voice** stops audio only. Set `[model_roles.companion]` for the conversation and `[model_roles.task]` for delegated work; see [model routing](model-routing.md#companion-conversation-and-workers).

While Companion hands-free voice is on and replies are unmuted, the microphone reopens after an empty transcript or a temporary recognition failure. Setup problems still pause listening so you can fix them.

Paste or capture an image in Companion, or attach one in the main composer, then speak instead of pressing Send. The image stays visible while listening and leaves the tray only when Dial accepts it with a spoken prompt. Stopping before acceptance or getting no transcript leaves it attached. If the engine is too old, Dial keeps the images and asks you to update the engine.

An active, unmuted live turn can use the `speech` tool with `action: "speak"` (internally `tts`) for short progress updates. It queues speech without waiting for synthesis or playback. Each update is limited to 200 characters and each live session accepts at most one update per five seconds. Progress plays in order; once the final reply is ready, it waits up to three seconds for progress, then cancels any remaining updates and plays the reply.

When that tool is available, Companion is prompted to make a separate speech call before starting
a longer tool step or handing off a job, then proceed without waiting for playback. It is also
prompted to speak a newly reported completion or failure unless it was already announced. Quick
steps and rate-limited updates are skipped, and the final reply does not repeat the progress line.
Automatic delegation notices still use the existing read-aloud path when the microphone is free.

Live voice speaks the first complete sentence, then prepares the rest as one clip while the first
plays. For a tool-free Companion reply, the first sentence can play while the model is still
writing; the rest is prepared once the reply settles. Replies that cannot start early, progress
updates, and worker announcements use the same two-clip playback once their text is available.
Single-sentence messages need only one clip. The existing `voice.tts.auto_speak_max_chars` limit
applies to the whole read-out. Piper reuses its process across clips; OpenAI streams PCM when
`ffplay` is available and no custom player is configured. Barge-in, muting, stopping voice, and
aborting stop current playback and discard pending clips.
For file playback, Dial enables `ffplay`'s `-autoexit` by default, whether it finds `ffplay`
automatically or you name it in `voice.tts.player`. This lets the next clip play or the microphone
reopen once audio ends. Other custom players and wrappers must exit when the file finishes.

These events let a client run a hands-free conversation without polling:

- `live_transcript` (`text`) arrives as soon as `live_listen` has recognized the speech, before the turn it starts runs, so the client can show what was heard while Dial works.
- `live_speech` (`speaking`) brackets each read-out: `true` when it starts, then `false` when it finishes, is stopped (`cancelled: true`), or fails. Tool-queued speech and its errors carry `phase: "progress"`; its ending event never reopens the mic. For final playback (no `phase`), wait for both the turn response and the ending event before listening again; if the turn reports no playback, wait only for the turn response.
- `live_level` (`level`, `speech`) reports the microphone about ten times a second while `live_listen` records: `level` is the loudest RMS since the last report (0 is silence; speech is roughly 0.02 to 0.3), and `speech` is true while an utterance is being recorded.
- Clients that support barge-in pass `barge_in_events: true` to `live_start`. A `live_speech`
  ending with `cancelled: true` and `barge_in_id` means the mic is already recording; do not send
  `live_listen`. Match subsequent levels, transcript and `live_barge_in_done` by that id. The
  engine-owned turn uses `request_id: "barge-in:<id>"` and ends with the event's `result` or
  `error`, not a separate RPC response. Clients that do not opt in retain turn-by-turn listening.
- `live_playback` is a diagnostic record for each spoken clip: `reason` (`clip_end`, `barge_in`,
  `stopped`, `superseded`, `error`, or `skipped`), `clip` (0 for the first sentence, 1 for the
  remainder), `samples_played` of `samples_total` at `sample_rate`, and `underruns` for streamed
  audio. A `barge_in` record also has the microphone `rms`, the `threshold` it cleared, and
  `voiced_ms`. Played samples are estimated from the wall clock; lengths are known only for linear
  PCM (WAV, AIFF, streamed PCM), otherwise they are null. Use it to tell talk-over from a
  stop, a failure, or a clip that ended normally when a reply sounds cut off.
