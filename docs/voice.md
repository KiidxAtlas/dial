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

In Desktop, spoken updates appear as searchable messages alongside written replies. An exact
matching speech receipt and message in the same turn share the first position. A longer answer
doesn't replace an earlier spoken update. If playback fails, the requested text stays visible.
Use **Read aloud** on a message to synthesize it again, or **Stop reading** during manual playback.

- In `/settings` → **Voice** → **Spoken replies**, turn on `voice.tts.auto_speak` to hear each final agent answer. It is off by default and independent of microphone input. Answers longer than `voice.tts.auto_speak_max_chars` are cut short.
- Press the speech key, Esc, or send a new prompt to stop a read-out in progress. Starting microphone capture stops playback so it is not transcribed as your speech.
- In Desktop chat, the TTS speaker icon appears to the left of an agent message when it is queued to be read aloud. Silent replies do not get the icon.
- **Read aloud** on a Desktop reply and automatic playback skip the controller’s failed-check diagnostic when it accompanies a copy of the reply. The diagnostic stays visible in chat.
- In Desktop, go to **Settings → Health & setup → Local voice** and click **Download and use** to select Kokoro-82M. Dial downloads and verifies about 130 MB, then tests synthesis before switching speech output. No Python, terminal, or API key is needed. This English voice runs offline after setup; microphone recognition is separate. An already-open hands-free session keeps its original voice settings until restarted.
- In the Desktop composer, open the **model picker → Voice** to change the speech program for the project or choose a Piper voice. This does not change the model that answers or the microphone settings.
- In Desktop, select **Piper** under **Settings → Voice → Speech program**, then choose **Jarvis**, **Hfc Male**, **Ryan**, **Cori**, or **Mei**. Dial installs Piper if needed, verifies the selected ONNX model and its matching JSON, and tests speech before switching. Piper runs offline afterward. Lessac is no longer offered; existing models stay on disk, and your current voice keeps working until you switch. Failed downloads leave your settings unchanged.
  - **Selected** marks the saved voice. Choose **Use voice** for an installed model or **Download and use** for a new one. The progress bar shows reported transfer progress and stays indeterminate during setup and verification. If setup fails, correct the reported problem and choose **Retry**.
  - Sources: [Jarvis Medium](https://huggingface.co/jgkawell/jarvis), [Hfc Male, Ryan, and Cori Medium](https://huggingface.co/rhasspy/piper-voices), and [Mei High](https://huggingface.co/VINUK/piper-gpl-revamped-voices/tree/main/en/en_US/mei/high_extened). Dial downloads each voice directly from its upstream repository.
  - In the terminal UI, supply a local `.onnx` and matching `.onnx.json` through `voice.tts.piper_model` before installing or selecting Piper in `/settings`.
- Automatic Piper installation supports macOS on Apple Silicon and Intel, glibc Linux on arm64 and x64, and Windows on x64. Where Dial cannot install Piper automatically, you can use an existing compatible Piper program or choose another speech program.
  Windows uses its built-in WAV player. On Linux, playback needs an existing system audio player such as `paplay`, `aplay`, `pw-play`, or `ffplay`.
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
- The detector measures background sound during the first 300 ms and uses it to set a speech threshold. Both dictation and live voice ignore broadband noise such as hiss when deciding whether speech has started or ended. Short sounds below `voice.stt.min_speech_ms` are not sent for recognition.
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

If other people are talking nearby, use a close-fitting headset mic and select it under **Settings → Voice → Microphone**. The detector can't reliably tell your voice from someone else's, and it doesn't remove background audio from the recording. To catch stray words before they send, use dictation with **Send speech → Never (review first)** instead of hands-free voice.

## Live voice

On macOS, the Companion panel stays above your work across Spaces and full-screen apps. Click
the composer to type without raising the main Dial window, or use **Open Companion chat in Dial**
to switch to the full chat. Drag the handle to move the panel; its native background follows macOS
Reduce Transparency.

The Companion widget’s **Microphone** button controls listening. The **Spoken replies** button
immediately to its right controls audio for typed replies, spoken replies, and delegation
announcements. Turn spoken replies off for text only, even while the microphone is listening.
The widget and the main-window Companion chat share this switch. It is off by default and is
saved in Companion’s `prefs.json` across restarts.

In Desktop and Companion, microphone and speaker setup follow the selected backend. Only
**Auto** offers alternatives. If a selected backend is unavailable, repair it or change it in
**Settings → Voice**. Downloads require confirmation. Speaker setup does not enable dictation.
New replies use the saved speaker settings. After changing recognition or input settings,
close and reopen the microphone to apply them, including in wake-word standby.

In Desktop, Companion shows **Microphone listening** while voice mode is on and **Hearing you…**
while you talk. When you pause and the recognizer finishes, **You said** shows the transcript while
Companion works on its reply. The current recognizers return complete phrases, not words as you
speak them.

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

Use **+** next to the sidebar’s Companion row or the Companion header picker to start a separate chat in this project. Open the header picker to switch chats. Right-click the sidebar row, current chat title, or any chat in the picker to rename or delete it. Deletion asks for confirmation and removes that chat’s history and memory; deleting the last chat opens a fresh one.

### Desktop capture privacy

Open the lock in the composer to check this project’s screen replay, system audio,
replay and voice microphones, wake standby, recognition settings, Hearing destination
and computer use. Automatic recognition can use a remote service; wake standby requires
local recognition. A setting is not proof that a device is recording.

**Pause all capture** stops Desktop voice (including dictation), wake standby and replay
in open and parked projects and clears their replay buffers. Each Desktop window
checks for changes separately; confirmation covers only this window. The pause persists across
Desktop restarts. **Resume capture** reapplies saved replay and wake preferences; start
ordinary voice again manually. An older or disconnected engine may not confirm the pause;
quit Desktop if a stop cannot be verified. This switch doesn't cancel running tasks,
disable computer tools (including screenshots), remove attachments, retract sent data,
or control standalone terminal or other independent Dial processes.

### Wake-word standby across Desktop chats

**Settings → Companion → Wake word** is off by default and applies to Companion on this
computer. Turning it on enables an installed local recognizer and opens the microphone in
the current project, even when another chat is open. If a recognizer is missing, choose
one in the setup prompt. Allow microphone access if your operating system asks. Wait for
**Microphone on · Listening for “Hey Dial”** before speaking. Opening a project with the
setting on also starts standby. Every chat shows the shared listener above the composer.
**Not listening** means the setting is enabled but the microphone has not confirmed capture.
Use the Companion microphone to stop standby without changing the saved
preference, or turn the setting off to stop all Companion wake-word capture immediately.

Say **“Hey Dial”** and pause. The panel shows **Wake word heard** and the microphone pulses.
As you speak, a local draft updates in place in the open chat and floating indicator. Recognition speed depends on your machine;
short requests may finish before a draft appears. Stop speaking to send the final transcript
automatically. Drafts are not sent to the chat. The floating indicator also works while
Desktop is in the background and shows the receiving chat or Identity and **Thinking**,
**Working** or **Speaking**. Click to open
the conversation. It disappears when finished; click **×** or press **Escape** in the main
Dial window to hide it without stopping the task or microphone. Dial does not register a
global Escape shortcut.

When you see **Wake word standby**, choose where your request goes:

- **“Hey Dial”** sends it to the chat selected when Dial receives the request. No Identity is required.
- **“Hey” + an Identity’s name** uses that Identity for one reply in the selected chat without
  changing its saved selection. Use the Identity’s address name if one is set.
- **“Hey Companion”** goes to the current Companion chat, even from a regular session.
- **“Hey” + a Companion chat’s title** goes to that Companion chat. Include your request in the
  same breath when switching chats. A different title alone switches chats; wait for standby
  and use another wake phrase before speaking your request.

Otherwise, speak in the same breath or start within five seconds after **Listening for
your request…** appears. You can pause briefly after the first words of your request.
The indicator stays on while Dial finishes recognizing a request that started in time.
The longest matching name wins. For equal names, built-in phrases
take priority, then Identities, then Companion titles. Duplicate names within a category are
ambiguous. Standby ignores other speech and does not accept triggers during Dial’s spoken
playback or its echo tail. Update older engines to use wake routing.

Enabling wake-word standby automatically prepares the fast **“Hey Dial”** detector on
supported platforms. The first use downloads a checksum-verified CPU model and runtime
(about 40–47 MB) in the background. No setup command or restart is needed. Until it is
ready, or if the download fails, standby still works with the local speech recognizer.
The detector runs locally. It shows **Listening for your request…** as soon as it hears
“Hey Dial”, even when you keep talking, and the floating indicator appears. The local
transcript still decides where the request goes and clears the cue if it was not addressed.
Longer requests, named addresses and uncertain matches still use local transcription.

Wake-word standby requires a working **whisper.cpp** or **MLX Whisper** recognizer and
**Dictation** enabled in **Settings → Voice**. If standby doesn't start, click the Companion
microphone to finish setup or enable dictation. On Apple Silicon, selecting **MLX Whisper**
keeps microphone setup on MLX Whisper rather than switching to whisper.cpp.
You can select the recognizer explicitly or leave
the recognition program on **Auto** if a supported local recognizer is installed. Dial keeps the
microphone open and transcribes speech locally to detect the phrase; it never streams ambient
audio to a remote speech provider and does not fall back to remote recognition. Only accepted
requests go to the chat model, which can still be hosted. Piper and Kokoro are for spoken output,
not wake-word detection. Starting another chat’s microphone stops Companion standby rather than
opening two microphones. Terminal push-to-talk is unchanged.

If Companion voice shows `identity_context.description exceeds 1024 bytes`, update Dial
Desktop. This is a request-format error, not a microphone or speech backend problem.

Voice mode keeps one microphone open for the whole session, like a phone call. It opens when you
start voice mode and closes only when you turn the microphone off, end voice mode, or the session
ends. Nothing reopens it between turns, so you can talk at any time: while Dial is idle, while it
works, while it reads a reply or a worker update, or several times in a row. Once an utterance is
transcribed, Dial sends it when idle or steers the running turn when possible. If it has to wait,
it appears as **Queued** and keeps its place in the order it was spoken. See the
[decision record](adr-voice-continuous-capture.md) for the design.

### Interrupting a spoken reply

With continuous listening, say a control on its own. It doesn't go to the chat model, answer an
approval, cancel a task, or delete queued requests. Recognition and playback still use your
configured voice providers. Wake standby still requires a wake phrase and ignores speech during
playback; use ordinary continuous listening to talk over a reply.

- **Stop** silences the current read-out. A running task can still speak its final answer.
- **Wait, actually, use the other file** interrupts playback and sends your full correction
  through normal steering or the turn queue. **Wait, actually** alone just pauses the read-out.
- **Continue** resumes the last read-out near the interrupted sentence, or from the beginning
  if playback finished or timing isn't available. The position is approximate.
- **Short version** reads a brief extract from the opening and conclusion, without a model call.
- **Never mind** dismisses this read-out, including pending speech in its lane, and forgets its
  place. The microphone stays in its existing mode.

Continue and Short version use the latest read-out when available and respect speaker mute.
Without a previous read-out they are ordinary requests. The bookmark holds only the latest
spoken clip in memory and is cleared when listening ends or you switch chats.

### Speech timing

Hands-free voice waits for about **1.8 seconds of silence** by default before submitting. A
continuation during that pause stays in the same recording and goes to the agent as one request.
The continuous microphone adds 600 ms to `voice.stt.end_silence_ms` (default 1200, total capped
at 5000 ms); press-to-talk timing is unchanged. A continuation after the endpoint is a new
utterance, not a rewrite of a request Dial has already started.

**Hearing you…** means Dial has confirmed speech and still detects recent voiced audio. The
level meter can move for background noise without showing that label, and the label can clear
during a pause while Dial continues to capture the same request.

With **Talk over replies** (`voice.live.barge_in`) on, speaking over a reply, progress update, or
worker update stops that audio and nothing else: the current turn, delegated work, and the
microphone keep going, and what you said is queued like any other utterance. With it off, the audio
plays on and your words wait for it to finish. Dial keeps roughly 420 ms of audio before the 300 ms
confirmation window so it can recognize the first words.

Tap the orb while Dial is listening to turn the microphone off, and tap again to turn it back on.
Anything you said before turning it off is still transcribed and sent. **Mute replies** only shows
replies as text; the microphone keeps listening. **Cancel** stops a misheard request without
closing the microphone. **End voice mode** closes the microphone and discards speech that was not
sent yet. Typing works as usual.

During playback and for 250 ms afterward, Dial uses the actual reply audio to separate your voice
from speaker leakage before it detects speech or sends audio for transcription. It converts the
playback reference to the microphone's 16 kHz mono format and matches it against nearby capture
audio to account for player buffering and room delay. This works with `say` (including PCM AIFF-C),
eSpeak NG, Kokoro, Piper, and OpenAI (streamed PCM with ffplay or a WAV file otherwise), including
Windows WAV playback. If Dial cannot read a playback reference, talk-over is unavailable for that
clip; listening resumes after its echo tail. Extreme buffering, clipping, or room reverberation
can still affect separation, especially at high speaker volume.

On every route, only speech-like sound counts toward the 300 ms confirmation: frames must be loud
enough and voiced (a low zero-crossing rate), and voiced frames must make up at least two thirds of
the onset. A door slam, keyboard clatter, rustle, taps, or a noisy video reaching the microphone
does not stop a reply partway; a noise frame inside your speech does not restart the count.

On macOS, when the default microphone is a Bluetooth headset, Dial listens through the built-in
(or another wired or USB) microphone instead. Opening a headset's own microphone switches it to its
hands-free profile, which makes replies sound low quality and clips their start. If no other
microphone exists, Dial listens through the headset between replies and closes it while a reply
plays, so you can't talk over replies on that route. Setting `voice.stt.input_device` explicitly
keeps your choice.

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

- `live_start` (optional `voice` and `instructions`) starts a session, replacing any previous one; `[voice.live]` supplies the defaults. With `listen: true` (needs `voice.stt.enabled`) the engine opens one session microphone and keeps it open until `live_mute` with `microphone: false`, `live_stop`, another `live_start`, or shutdown. It hears, endpoints and transcribes every utterance and runs each as a turn, in order: at once when the engine is idle and nothing is being read aloud, otherwise after the running turn and playback end. `client_context` and `identity_context` passed to `live_start` are used for those turns unless updated. The response's `listening` says whether the microphone opened. Clients must not send `live_listen` in this mode; it is refused while the microphone is open. `barge_in_events` is accepted and ignored.
  Set `muted: true` on `live_start` to keep replies silent from the start without closing the microphone.
  With `wake_word: true`, `live_wake_preview` replaces the draft for the active follow-up
  (`utterance_id`, `text`). Clear on empty text, wake close or session change. Never turn
  a preview into a prompt: only the final transcript goes through wake routing.
- `live_identity` replaces `identity_context` for subsequent turns from the session microphone, including queued utterances that have not started a turn. Pass `{"identity_context":null}` to clear it. It does not restart capture or change a turn already admitted. Clients can check `ready.methods` for support.
- `live_mute` takes `muted`, `microphone`, or both. `muted` silences spoken replies and stops one being read; the microphone keeps listening. In a Desktop chat or Companion conversation, `muted` changes the session's speaker switch even without an active microphone session. `microphone: false` closes the session microphone (speech already heard is still transcribed and stays queued); `microphone: true` reopens it. The response reports `muted` and `listening`.
- `live_stop` ends the session: it closes the microphone, discards speech not yet sent, and stops queued or playing audio. It does not abort a turn that has already started or stop any delegated sessions. `abort` stops the running turn and its audio but leaves the session microphone open.
- `live_speak` (`text`) reads `text` aloud, with the session's voice when one is active or the configured `voice.tts` voice otherwise, replacing any reply being read; it works outside a live session and while replies are muted, because the user asked for it. Without `text` it stops reading. Playback is bracketed by `live_speech` events like a spoken reply, and the session microphone stays open while it plays.
- `live_listen` records one utterance (ends on silence; needs `voice.stt.enabled`), returns the `transcript`, and runs it as a turn. `abort` cancels the recording. It is for clients that start sessions without `listen`.
- When `ready.features.live_listen_images` is true, `live_listen` accepts `images`, `inline_images`, and `media` using the same validation as `send`. These are for that request only. Desktop also uses `live_images` to replace the pending list of `{id, path}` pairs before or during live voice, so turns started from the session microphone can use the same attachments. Staged images are used by the next accepted utterance unless it supplies explicit `images`. The `live_transcript.image_ids` acknowledgement lists only the staged images used; cancelled or empty recordings do not consume them.

`live_start` and explicit `live_speak` load the currently saved voice settings, including changes made in another client. A running live session keeps the settings it started with; stop and restart it to pick up changes. Explicit read-aloud events include `speech_request_id`, so clients can distinguish their completion or failure from automatic live replies.

While a live session is active, `send` text is prefixed with the session `instructions`, and answers are read aloud unless replies are muted. A new `send` or `live_listen` stops the reply being read; a turn started from the session microphone waits for it instead. Speech failures arrive as `live_error` events. Live sessions are not available over ACP.

Desktop Companion stays available for conversation while its workers run. Ask for status to hear what is running or needs approval or input. **Stop voice** stops audio only. Set `[model_roles.companion]` for the conversation and `[model_roles.task]` for delegated work; see [model routing](model-routing.md#companion-conversation-and-workers).
An opening acknowledgment queued for speech appears once in the Companion timeline; distinct spoken progress updates appear separately.
Each delegated job runs in a separate Dial session. After ten seconds without evidence of a first
turn, **Working on** shows that the start is unconfirmed, not failed. Dial keeps the same request
and never resends it. If a submitted request remains unconfirmed after 90 seconds, its
status is unknown. A failure to launch or an explicit refusal is reported as a failure. If a submitted turn later shows
activity, it is marked working and Companion reports the recovery.

After a turn starts, **Stalled** means three minutes of observed inactivity, not a lost
connection. Approval and answer requests pause the check. Running tools, child agents,
background commands and writes to the journal or its stream file count as work. Desktop
checks the original session after a disconnect. Recent writes show work; missing or
incomplete evidence shows **Status unknown**. An old journal alone cannot trigger a
warning: Desktop must observe it staying quiet, with no outstanding tool or child.
Desktop keeps watching without restarting the job and drops pending stall alerts if
work resumes before delivery. The status update time is separate from last activity.

Companion automatically reports approval and answer requests, completion, failure, stops, stalls,
and recoveries with the details available from the job. Nearby updates can appear together, and
the report stays in the originating project's Companion history even if the widget is closed or
Desktop restarts. A parked project records updates silently; it never speaks through another
project's Companion chat. On restart, Desktop checks the original job journal for activity and a
final report rather than submitting the job again.

An empty transcript or a recognition failure for one utterance starts nothing and leaves the microphone open. If the microphone itself fails (for example, no audio or a missing recognizer), voice mode pauses with the reason; tap to reopen it after fixing the problem.

Paste or capture an image in Companion, or attach one in the main composer, then speak instead of pressing Send. The image stays visible while listening and leaves the tray only when Dial accepts it with a spoken prompt. Stopping before acceptance or getting no transcript leaves it attached. If the engine is too old, Dial keeps the images and asks you to update the engine.

The model can use `speech` with `action: "speak"` (internally `tts`) only in a user-facing
Desktop chat or the Companion conversation with the speaker icon to the right of the mic on.
This applies to typed and spoken turns, whether the mic is open or closed. With the speaker off,
the tool is not offered. Delegated Companion jobs, subagents and background sessions never get it.
Each update queues without waiting for playback, is limited to 200 characters, and is accepted at
most once every five seconds. The final reply waits for queued updates to finish. Identical
consecutive lines in the queue are played only once.

For both typed and spoken Companion turns, the engine can show a short acknowledgment before
the first tool batch or a delegation handoff. With **Speak replies** on, it also reads the line
aloud. An opening `speech` call can supply the line; otherwise the engine uses the reply's lead
text. If neither is present, it skips the acknowledgment rather than reading the request back.
Work doesn't wait for synthesis or playback. With the speaker off, the acknowledgment stays
text-only. A simple answer without tools or a handoff has no separate acknowledgment.
**Stop** cancels the turn and pending playback; talking over playback
stops the audio, not the work. With spoken replies enabled, automatic delegation notices can be
read once nothing is being heard, queued or read; the microphone stays open while they play.
Companion reads one short first-person sentence and leaves detailed job status and diagnostics in the widget. If the model can't supply a suitable sentence, Companion announces only the job and its known state.
For status questions and automatic notices, Companion uses the delegated session's report and any available evidence about what changed, what checks ran, and whether the job is still running or waiting. If an important detail is unclear, it checks the session or checkout with available read-only tools before calling it unknown. It does not interrupt the job or rerun its work.
Only the short reply appears in the chat transcript; the automatic prompt is not shown as a message from you.

Selecting another chat in the same project lets Companion finish speaking on its original chat
without replaying the reply when you return. Companion's speaker and Stop controls still silence it.

Live voice synthesizes each read-out whole and plays it as one continuous clip, so replies are
never broken up at sentence boundaries. This applies to every TTS backend (`say`, eSpeak NG,
Kokoro, Piper, OpenAI, and Windows playback), to final replies (including tool-free Companion
replies), progress updates, side replies, and worker announcements. A reply starts playing as soon
as its full clip is ready after the reply settles; nothing is spoken while the model is still
writing. The existing `voice.tts.auto_speak_max_chars` limit applies to the whole read-out. Piper
reuses its process across read-outs; OpenAI streams PCM when `ffplay` is available and no custom
player is configured, so playback still starts before the whole clip has downloaded. Barge-in,
muting, stopping voice, and aborting stop current playback and discard queued read-outs.
For file playback, Dial enables `ffplay`'s `-autoexit` by default, whether it finds `ffplay`
automatically or you name it in `voice.tts.player`. This lets the next queued read-out play, and
queued speech be sent, once audio ends. Other custom players and wrappers must exit when the file
finishes.

These events let a client run a hands-free conversation without polling:

- `live_listening` (`listening`) reports the session microphone opening (`listening: true`, with the capture `source` and whether `talk_over` is possible) or closing (`listening: false` with `reason`: `muted`, `stopped`, `restarted`, or `error` with a `message`).
- `live_level` (`level`, `speech`) reports the microphone about ten times a second while it is open (or while `live_listen` records). `level` is the loudest RMS since the last report (0 is silence). For the continuous microphone, `speech` indicates recent voiced audio in a confirmed utterance, not the full endpoint wait. For one-shot `live_listen`, it reports whether the endpointer is inside an utterance.
- `live_hearing` (`utterance_id`, `hearing`) brackets each utterance the session microphone hears. `over_playback: true` marks speech that began over a read-out; with talk-over on, that read-out ends with `live_speech` `cancelled: true, talk_over: true`.
- `live_utterance` (`utterance_id`, `text`, `queued`) reports what an utterance said. Non-empty text becomes a turn; `queued: true` means it waits for earlier speech or playback. Speech heard while a turn runs steers that turn instead and is marked `steered: true` (see "Speaking while Companion works" below). Empty text was noise. A failed transcription arrives as `live_error` with the `utterance_id` instead.
- `live_side_reply` (`utterance_id`, `text`, `spoken`) is Companion's short answer to steering speech. `spoken: false` means it is shown as text only (muted or stopped). A failed side reply arrives as `live_error` with `phase: "side_reply"` and does not affect the turn.
- `live_queue` (`queued`: `[{utterance_id, text}]`) lists heard speech not yet sent, oldest first, whenever it changes.
- `live_transcript` (`text`) arrives as a turn starts from heard speech (with `utterance_id`) or as soon as `live_listen` has recognized the speech, before the turn runs, so the client can show what was heard while Dial works.
- `live_turn_done` (`utterance_id`, `request_id: "utterance:<id>"`, then `result` or `error`) settles a turn started from the session microphone, in place of an RPC response. Its `result` has the same shape as a `live_listen` response.
- `live_speech` (`speaking`) brackets each read-out: `true` when it starts, then `false` when it finishes, is stopped (`cancelled: true`, plus `talk_over: true` when the user's speech stopped it), or fails. Tool-queued speech and its errors carry `phase: "progress"`; side replies carry `phase: "side_reply"`.
- `live_speech_queue` (`delta`) adds `1` when a model playback lane first queues speech and subtracts `1` when the lane drains, even if playback was stopped. The lane remains occupied between clips and while they synthesize. Clients should wait for the turn response and for this count to return to zero before announcing a delegation update or starting another `live_listen` automatically.
- `live_playback` is a diagnostic record for each spoken clip: `reason` (`clip_end`, `barge_in`,
  `stopped`, `superseded`, `error`, or `skipped`), `clip` (always 0: each read-out is one clip),
  `samples_played` of `samples_total` at `sample_rate`, and `underruns` for streamed
  audio. A `barge_in` record also has the microphone `rms`, the `threshold` it cleared, and
  `voiced_ms`. Played samples are estimated from the wall clock; lengths are known only for linear
  PCM (WAV, AIFF, streamed PCM), otherwise they are null. Use it to tell talk-over from a
  stop, a failure, or a clip that ended normally when a reply sounds cut off.

### Speaking while Companion works

When the session microphone hears speech while Companion is busy (thinking, running tools, or
speaking) and no earlier speech is waiting:

1. Playback stops at once. Talk-over stops the clip as soon as speech starts; otherwise it stops
   when the words are recognized. The running turn's playback lane stays open.
2. The words arrive as `live_utterance` with `steered: true`. Desktop shows them right away as your
   note in the running turn.
3. The conversation model writes a short reply (at most two sentences) from your words and a
   compact summary of the turn: its request, its current tool step, and side replies it already
   gave. The reply arrives as `live_side_reply` and is read aloud in the turn's lane, usually within
   a second or two depending on the model. It is not a canned acknowledgment. It is dropped if the
   turn answers first or after 10 seconds. Configurations that must run every model request alone
   (local models that hold the exclusive compute lock) skip side replies, so speech only steers.
4. The turn keeps running. Tools and waits are not interrupted, and no generation is discarded.
   At its next model-request boundary the turn reads your words as a user message, so a change of
   plan changes what it does next. When a side reply was given, the message tells the model what was
   already said so it does not repeat it.
5. The turn's final reply still plays afterwards, read whole as one clip.

Spoken **Stop** is a playback control, not a task cancellation. When muted, the side reply is shown as
text only. If the turn ends before reading the words, they become the next turn, ahead of anything
heard later. Speech heard while a final reply is already playing, or while no turn runs, is queued
as before.
