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
- In a connected Desktop chat, use the microphone beside Send to start or end voice mode. The adjacent speaker turns spoken replies on or off for this chat without starting the microphone. Both controls stay visible when off.
- In Desktop chat, the TTS speaker icon appears to the left of an agent message when it is queued to be read aloud. Silent replies do not get the icon.
- **Read aloud** on a Desktop reply and automatic playback skip the controller’s failed-check diagnostic when it accompanies a copy of the reply. The diagnostic stays visible in chat.
- In Desktop, go to **Settings → Updates → Health & setup → Local voice** and click **Download and use** to select Kokoro-82M. Dial downloads and verifies about 130 MB, then tests synthesis before switching speech output. No Python, terminal, or API key is needed. This English voice runs offline after setup; microphone recognition is separate. An already-open hands-free session keeps its original voice settings until restarted.
- If Kokoro is unavailable, choose a **Piper voice** in the same section when supported. Checking setup leaves your current voice alone. Only choosing and successfully testing a replacement switches voices.
- In the Desktop composer, open the **model picker → Voice** to change the speech program for the project or choose a Piper voice. This does not change the model that answers or the microphone settings.
- In Desktop, select **Piper** under **Settings → Voice → Speech program**, then choose **Jarvis**, **Hfc Male**, **Ryan**, **Cori**, or **Mei**. Dial installs Piper if needed, verifies the selected ONNX model and its matching JSON, and tests speech before switching. Piper runs offline afterward. Lessac is no longer offered; existing models stay on disk, and your current voice keeps working until you switch. Failed downloads leave your settings unchanged.
  - **Selected** marks the saved voice. Choose **Use voice** for an installed model or **Download and use** for a new one. The progress bar shows reported transfer progress and stays indeterminate during setup and verification. If setup fails, correct the reported problem and choose **Retry**.
  - Sources: [Jarvis Medium](https://huggingface.co/jgkawell/jarvis), [Hfc Male, Ryan, and Cori Medium](https://huggingface.co/rhasspy/piper-voices), and [Mei High](https://huggingface.co/VINUK/piper-gpl-revamped-voices/tree/main/en/en_US/mei/high_extened). Dial downloads each voice directly from its upstream repository.
  - In the terminal UI, supply a local `.onnx` and matching `.onnx.json` through `voice.tts.piper_model` before installing or selecting Piper in `/settings`.
- Automatic Piper installation supports macOS on Apple Silicon and Intel, glibc Linux on arm64 and x64, and Windows on x64. Where Dial cannot install Piper automatically, you can use an existing compatible Piper program or choose another speech program.
  Windows uses its built-in WAV player. On Linux, playback needs an existing system audio player such as `paplay`, `aplay`, `pw-play`, or `ffplay`.
- `voice.tts.backend` picks the program: `auto` (first installed), `say` (built into macOS), `piper`, `kokoro`, `espeak` (espeak-ng), or `openai`. To switch away from Kokoro, choose a different **Speech program** in `/settings` → **Voice**.
- While Desktop reads a reply, use **Stop reading** or open **Voice settings** beside it. **Speech speed** (`voice.tts.speed`, 0.5–2.5, default 1) applies to new readings with Kokoro, macOS `say`, espeak-ng and OpenAI. Piper keeps its own pace. Restart live voice to use the new speed.
- If Kokoro is unavailable, open a connected project and choose a Piper voice directly in **Health & setup → Local voice**. This does not turn on the microphone.
- Dial plays 250 ms of silence before the first clip after playback has been idle for a second, so Bluetooth outputs don't cut off the first words. Set `voice.tts.lead_in_ms` to change it (up to 1000), or to `0` to turn it off. Custom players receive the silence as a separate WAV file first.
- The `tts` tool uses the same backend.
- A missing program is reported as an error; nothing is claimed as spoken when it was not.

Kokoro uses the Apache-2.0 [hexgrad Kokoro-82M](https://huggingface.co/hexgrad/Kokoro-82M) model in [sherpa-onnx’s English int8 package](https://github.com/k2-fsa/sherpa-onnx/releases/tag/tts-models), with its bundled voices and eSpeak NG data. The separate [sherpa-onnx v1.12.39 runtime](https://github.com/k2-fsa/sherpa-onnx/releases/tag/v1.12.39) includes [ONNX Runtime (MIT)](https://pypi.org/project/onnxruntime/1.24.4/) and [eSpeak NG (GPL-3.0-or-later)](https://github.com/csukuangfj/espeak-ng/tree/f6fed6c58b5e0998b8e68c6610125e2d07d595a7). Dial downloads the upstream archives directly. They are available for Apple Silicon and Intel macOS, glibc Linux on arm64 and x64, and Windows on arm64 and x64. On Linux, playback uses an existing system audio player or `voice.tts.player`.

## Speak a turn

- Enable **Dictation** in `/settings` → **Voice** and choose a **Recognition program**. The microphone only listens after you press the speech key; it is not an always-on listener.
- The default speech keys are `Option+V` on macOS (`Alt+V` elsewhere) and `F9`. `/hotkeys` shows the active bindings and lets you remap them.
- Press once and speak. After a pause, [local turn detection](#speech-timing) checks whether you finished your thought before sending. Press again to finish manually. A short tap doesn't select hold-to-talk even if the terminal supports key releases.
- On macOS, terminals that send `√` instead of an Alt key event are supported too: Dial treats that key as Option+V while `Alt+V` is bound to speech input. This reserves typed `√` for the shortcut (even when speech recognition is off); bracketed paste still inserts it literally. Remapping away from `Alt+V` disables this fallback. Other layouts can use `F9` or remap in `/hotkeys`.
- `voice.stt.backend` picks the recognition program: `auto`, `openai`, `whisper-cpp` (whisper-cli), or `mlx-whisper`.
- `voice.stt.input_device` (**Microphone**) records from a named microphone, matched exactly or by a unique part of the name System Settings → Sound → Input shows; empty uses the system default. An unknown name fails with the list of available microphones.
- `voice.stt.input_volume` (**Input volume**, 10–200%, default 100) scales what the microphone delivers before anything else hears it. It does not change the system input level.
- `voice.stt.input_sensitivity` (**Input sensitivity**, 0–100%, default 50) sets how loud sound must be to count as speech. 0 needs four times the usual level and 100 a quarter of it. It never makes Dial more likely to mistake its own playback for you.
- `voice.stt.noise_suppression` (**Noise suppression**, off by default) removes steady background noise on this computer (RNNoise) before speech detection and transcription, adding about 11 ms. It runs after playback echo is removed, and does not apply to wake-phrase standby.
- These three also apply to dictation. An open voice session uses changes the next time its microphone opens. Screen replay's own microphone recording uses only the input volume.
- Desktop **Settings → Voice → Test microphone** shows the level, the current speech threshold as a line, and whether speech is detected, using the settings above. It records and sends nothing, and closes when you stop it, leave the page or after two minutes. **Speaker → Play sample** beside it reads a short sentence in the voice Dial replies with.
- The detector measures background sound during the first 300 ms and uses it to set a speech threshold. Both dictation and live voice ignore broadband noise such as hiss when deciding whether speech has started or ended. Short sounds below `voice.stt.min_speech_ms` are not sent for recognition.
- Live microphone capture accepts quieter speech when the neural detector confirms it. This does not lower the threshold for talking over playback.
- For live microphone previews and recognition, Dial boosts speech that passes the neural check by up to 4× toward a 10% peak. This does not change system gain or the input meter.
- Listening is confirmed by the first nonempty audio packet. Silence counts; no samples for five seconds means the recorder stalled. Keep custom PCM commands streaming during silence. Foreground native capture checks for a changed default microphone name every three seconds when following the system default. A pinned input stays pinned.
- On stream failure, foreground system capture retries after 0.3, 0.9 and 2.7 seconds, refreshing the route. A minute of stable capture restores the retry budget. Repeat interrupted speech after reconnection; Dial does not stitch audio across devices. Stop or mute cancels recovery. Initial open failures and exhausted retries report an error. Custom commands and wake standby don't auto-retry.
- Desktop shows the current input label when available. Select it to open Voice settings. Low input is a level hint, not proof of a permission problem. Check the selected device and OS microphone permission if you see the hint while speaking.
- Settings → Voice shows the active session’s input meter, waiting or reconnecting state, and errors. It does not start another microphone. Long final replies can prepare the next phrase during playback. Adjust `voice.tts.auto_speak_max_chars` for spoken length. Dial can restart a failed warm Piper synthesis worker or try another automatic player if spawning failed; it never retries a clip after playback started.
- For an explicitly English local recognizer, launch with `DIAL_VOICE_DEVELOPER_HINTS=1` to give managed MLX and the standard `whisper-cli` and `mlx_whisper` commands a small fixed programming vocabulary. This sends no project files or conversation history. Automatic language detection, custom executable paths and remote recognition do not get this prompt.
- For managed offline MLX, `DIAL_VOICE_GLOSSARY=example` selects `voice/vocabulary/example.txt` under your Dial user directory. Use a profile name of 1–32 ASCII letters, digits, `_` or `-`. Supply up to 32 non-secret terms, one per line (1 KiB total, 48 characters per term, start with an ASCII letter, then letters, digits or `_.+-#`). Invalid profiles are ignored. This is a recognition hint, not automatic command correction. Nothing scans the project. The glossary goes to the local worker over stdin; recognized text still follows your normal chat route.
- Managed MLX sends only the new samples of a growing draft when its prefix matches, but still decodes the full audio. A failed final decode can restart once within the original time budget. Remote recognizers do not receive speculative audio.
- For better recognition on Apple Silicon, choose **MLX Whisper** as the recognition program: it uses `whisper-large-v3-turbo` (`voice.stt.mlx_whisper_model`). whisper.cpp uses the model file in `voice.stt.whisper_cpp_model` (setup downloads `ggml-base.en.bin`; point it at a larger ggml model to trade speed for accuracy).

### Speech key behavior

In Settings, **Speech key behavior** (`voice.stt.input_mode`) offers:

- **Press to talk** (`toggle`, default): press once to listen; finish your thought or press again to finish manually.
- **Hold to talk** (`hold`): hold the key while speaking and release it to finish. This requires terminal key-release reporting; otherwise Dial falls back to press-to-talk. Silence does not end a held recording.

The composer shows the active shortcut and how to stop. Both modes stop at `voice.stt.max_recording_secs`.

### Sending or reviewing speech

**Send speech** (`voice.stt.submit_trigger`) controls terminal dictation, not Desktop’s live microphone. Desktop and Companion send speech automatically. To correct a request in progress, use **Edit** or **Edit in composer**, review the text and send it again. Stopping does not undo work already done.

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

Companion is meant to feel like a cofounder. It draws out rough ideas, says when something is overbuilt, and brings back why you started when a new choice drifts from it. Those reminders come from the conversation, its notes and project memory, so they depend on what was saved. After it has pushed back once, the decision is yours. To give it a different voice, choose or write an [Identity](../apps/desktop/docs/identities.md); its role and voice replace this one.

The floating widget and its Companion chat in the main window show the same conversation, separate from ordinary chats. **Memory** keeps project notes, leads and recent history across restarts. Find completed reports under **Research → Finished**.

Use **Collapse** to shrink Companion to a 124 × 40 pill. Drag the dotted handle to move it.
Click the label or press Enter on **Expand** to return to your draft. **New reply** means
there’s an unread answer; **Review** means Companion needs your input. Folding doesn’t mute
the microphone or end sharing. The orange microphone turns listening off and the red Stop
button ends Live directly from the pill. Companion remembers the folded state when reopened.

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

In Desktop, Companion shows **Listening** while voice mode is on and **Hearing you…**
while you talk. When you pause and the recognizer finishes, **You said** shows the transcript while
Companion works on its reply. With Dial's managed MLX Whisper installation and cached weights,
one offline recognizer decodes successive audio snapshots for up to 12 seconds of live drafts.
Longer requests still use the full recording for the final transcript. Drafts can change; they never submit a turn. Dial can reuse a decode
only for identical audio in the same utterance after the speech checks, and still checks the
transcript for completion. Custom commands keep their normal launch behavior. Remote recognition
does not receive speculative audio.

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

### Dial Live in main chat

In an idle Desktop chat with a vision model, an empty queue and the mic off, open
the composer's **+** menu and choose **Share a screen…**. Select a mode, then **Choose source** (where supported)
or **Share main display** (macOS snapshots). Click the compact Live status bar or its thumbnail to expand or shrink the preview. **Stop Live** stays beside the sharing status. A typed
send attaches a fresh screenshot alongside your draft attachments. Suggested targets
appear inside the preview, not on the desktop. The picker’s optional local Omni
comparison and screenshot retention limits below apply here too.

In both chat and Companion, a typed Live reply can show a **Draft target** in the
preview while the explanation is still streaming. Wait for the final reply: it can
correct or remove that target. Drafts never move the pointer, draw on the desktop,
or trigger another screenshot or tool call.

In main chat, **Guide → Use App guest** shares only the running guest for this project.
Enable Agent access in App first. Live takes a preview and a fresh frame per typed send;
picker options, voice, automatic checks and model tools are off for this path. **Review click**
opens the captured image. **Click once in guest** explicitly sends one left click, even
while the answer is streaming. A changed target or final answer closes a draft review.
New input, changed pixels, expired approval or revoked access can invalidate a click.
Check the result in App; sending input does not verify its effect. This never drives the
host pointer, but guest actions can affect shared files and accounts. VMware is unavailable
because its cached screen cannot establish a fresh match.

- **Guide** (default) disables model tools for that typed send. An older engine without
  `send_no_tools` refuses Guide. This does not disable hooks, automatic checks, or
  tools on separate retries or later ordinary sends.
- **Dry run** also disables model tools. It asks for a plan, first target, likely
  outcomes, risks and confirmation points. It does not enable automatic checks.
- **Act** asks Dial to check the target, act under the chat’s existing permissions,
  and report fresh evidence. This is a model instruction, not a guarantee of verification.
- **Collaborate** asks for step-by-step help and also allows speech snapshots when
  you start the microphone. These require utterance image support. Voice uses ordinary
  chat permissions, not a tool restriction. Starting voice outside Collaborate ends
  main-chat sharing. No mode streams live video to the model.

While sharing in Companion **Collaborate**, enable **global hold to talk** to use
Ctrl (⌘ on Mac) + Alt/Option + Shift + V outside Dial. Wait for listening before
speaking. Release closes the mic and lets captured speech finish; releasing before
startup cancels the pending start. Wake word must be off. Stop sharing, collapse
Companion or disable the shortcut to disarm it. A 60-second hold also disarms it.
Local recognition can show a temporary draft. Only final speech can start work.

In both chat and Companion, **Check progress** sends a fresh screenshot after a typed
reply and asks what happened and what to do next. **Auto-check progress** is off by
default. Enable it for one check per typed request after a large change to a marked
picker preview in Guide or Collaborate, or after the Act reply (either source).
**Follow marked steps** raises the limit to five checks total on a picker share.
Each further check requires another marked reply and a large scene change.
Alternatively **Stream changes** watches even unmarked replies for large changes
on the picker source. It sends at most 30 checks over five minutes per typed
request, at least ten seconds apart, waiting for each reply before comparing again.
Act still checks immediately after the first reply. Hiding the page pauses checks. A change
is a trigger, not evidence of success. Each check saves another screenshot and may
incur another provider request. Checks use Guide without model tools even in Act,
exclude draft attachments and are separate from local Omni. They are skipped while
a draft, voice or another turn is active. **Pause checks** ends the current sequence;
the next typed request starts a new one. Stop sharing to reset these options.

Stop sharing to use slash commands, queue or steer. **Stop Live** from either window
ends main-chat screen capture. **Take over** or **Esc** in the sharing chat also requests
cancellation of the running turn. This cannot undo inputs already sent, cancel all external
work or stop a separate microphone session. Changing chat, project, model or worker or
pausing capture ends the share. Already submitted data cannot be recalled.
The two windows exchange only sharing status and stop requests, never screenshots.
Live requires Web Locks and BroadcastChannel for exclusive sharing across windows.

### Dial Live in Companion

With Companion idle and its microphone off, click **Live** or press **Ctrl/⌘+Shift+L**
in the widget. Choose a window or display in the system picker where the webview supports
screen sharing. **Share main display** on macOS uses native screenshots instead. Neither
option enables computer control or changes approval settings. Use a vision-capable model.
The same four modes and progress options apply here, with **Collaborate** selected
by default. Only Collaborate allows starting the microphone during a share. Guide,
Dry run and progress checks cannot dispatch Companion actions from a reply.

While Companion is open, hover over **Live** to check whether the global shortcut
registered. Use **⌘+Option+Shift+L** on macOS or **Ctrl+Alt+Shift+L** on Windows
and X11 to open the sharing choices from another app or stop an active share.
It never picks a source or turns on the microphone. On Wayland, or if the shortcut
is unavailable, use the widget controls. Closing Companion releases the shortcut.

- A picker-selected source plays locally without taking a startup screenshot. The native
  main-display option previews snapshots instead. Each typed request takes a fresh screenshot. Ask “Where is
  Export?” and a model that returns a target can freeze that screenshot and
  mark it with a pointer and ring in the preview. Neither moves your mouse. A new typed
  request or eligible speech onset clears the old target before waiting for a snapshot.
  In both chat and Companion the picker requests 2 fps locally and briefly requests 8 fps
  while waiting for a snapshot. Actual rates depend on the webview. With a target visible,
  Dial checks new frames up to twice a second, then once a second after a stable spell.
  A large visual change clears the marker and restores live video. Small
  changes can go unnoticed. This pixel check runs locally without saving or sending images.
  Native main-display capture can also show a brief click-through
  ring on macOS. A marker is a suggestion, not a click. It may be wrong if the UI moved.
- For optional hints, check **Use local Omni for this share** before **Choose source**.
  It starts unchecked each time. When a large change clears a target, Dial sends one pair
  of JPEG previews (the sent screenshot and the changed view, up to 640 pixels per edge)
  to the already-running [local Decision model](model-routing.md). Dial does not save the
  pair as attachments or forward it to chat. Use only a trusted local service. Stopping
  discards late hints but cannot recall previews already sent. Possible errors, completion
  messages and page changes are guesses, never proof of success or permission to act.
  If Omni is unavailable or unsure, the marker still clears. Normal chat snapshots follow
  the separate retention rules below.
- Turn on **Microphone** for **Snapshot on speech**. When Dial detects speech it samples
  the screen for that utterance, not on a timer or when you open the microphone. A late
  image cannot attach to a different utterance. Quick follow-ups, steering during a turn
  or slow capture can mean a request goes through without an image. **Voice without screen**
  means scoped capture is unavailable; update the engine or type instead. Wake standby
  does not trigger snapshots. This uses normal speech recognition and chat steering,
  not a continuous audio/video connection to the model.
  With barge-in enabled and the mic listening, speaking over Dial interrupts playback.
  Saying “stop talking” stops readout, not the running task or screen sharing.
- Screenshots staged for voice (even unused ones) and sent attachments are saved locally
  like pasted images. Messages can enter chat history and go to a remote provider. Avoid
  sharing sensitive windows. No screen replay setting is needed.
- If computer use is already enabled and you grant task control, the agent can run
  up to four approved accessibility actions in the same focused window using
  `win.act.sequence` (fill a field or press a control). Each step checks the window,
  process, focus and control grant again. Only a verified result advances the sequence.
  If a result is uncertain, inspect the app before retrying: input may already have landed.
  The shared preview does not grant control or identify the action target by itself.
  For approved background steps, `win.act.background` performs the same bounded
  accessibility actions without requesting foreground control. It checks that the
  original focus state stays unchanged, even for an unfocused window.
- **Stop Live** or **Esc** in the widget ends sharing and requests cancellation of active
  Companion work. If the system picker is still open, Dial releases any late selection
  without playing it. Folding or switching chats ends sharing too. Stopping does not remove
  saved images, recall sent data, or undo actions.

### Desktop capture privacy

Open **Capture privacy** from the composer’s **+** menu to check Live screen sharing, this
project’s screen replay, system audio, replay and voice microphones, wake standby, recognition
settings, Hearing destination and computer use. While any of these is in use, the lock also
appears in the composer, and its tooltip names each one. Automatic recognition can use a remote
service; wake standby requires local recognition. A setting is not proof that a device is recording.
**Settings → Privacy** shows the screen replay history length and retention limit. Turning off **Screen replay** clears its in-memory history, not existing attachments in drafts or chats.

**Pause all capture** stops Live screen sharing, Desktop voice (including dictation), wake standby and replay
in open and parked projects and clears their replay buffers. Each Desktop window
checks for changes separately; confirmation covers only this window. The pause persists across
Desktop restarts. **Resume capture** reapplies saved replay and wake preferences; start
ordinary voice again manually. An older or disconnected engine may not confirm the pause;
quit Desktop if a stop cannot be verified. This switch doesn't cancel running tasks,
disable computer tools (including screenshots), remove attachments, retract sent data,
or control standalone terminal or other independent Dial processes.

### Wake-word standby across Desktop chats

**Settings → Voice → Wake word** is off by default and applies to Companion on this
computer. Turning it on enables an installed local recognizer and opens the microphone in
the current project, even when another chat is open. If a recognizer is missing, choose
one in the setup prompt. Allow microphone access if your operating system asks. Wait for
**Microphone on · Listening for “Hey Dial”** before speaking. Opening a project with the
setting on also starts standby. Every chat shows the shared listener above the composer. **Companion mic** names the chat holding the microphone, not necessarily the destination of your next request.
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

- **Stop**, **please stop speaking**, or **stop reading please** silences the current read-out and cancels pending side replies. A running task can still speak its final answer. Spoken output adapts pronunciation of common developer terms without changing chat text.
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

Automatic submission needs a separate local model installation. With Python 3 and `uv` installed,
run `python3 scripts/setup-turn.py` from the Dial source tree (`py -3 scripts/setup-turn.py` on
Windows) as the same user, with the same `DIAL_HOME` as Dial. This downloads digest-checked
[Silero VAD v6.2](https://github.com/snakers4/silero-vad), [Smart Turn v3.2 CPU](https://huggingface.co/pipecat-ai/smart-turn-v3)
and [Namo multilingual v1](https://huggingface.co/videosdk-live/Namo-Turn-Detector-v1-Multilingual)
weights and tokenizer (about 355 MB total) and creates a Python 3.12 environment with NumPy,
Tokenizers and ONNX Runtime under
`$DIAL_HOME/voice/turn-v3.2` (default `~/.dial/voice/turn-v3.2`). Requires compatible wheels.
Capture never installs anything. Missing or failed inference cannot authorize a send. Explicit
key release and press-again dictation do not require the models. Without installation, press
the toggle key again to finish before the recording cap; the cap discards the recording.

In Desktop chat, Companion, wake requests, terminal toggle and RPC, a pause proposes a check,
not a send. `voice.stt.end_silence_ms` defaults to 540 ms (100–5000 ms). Continuous
listening allows at least 900 ms after four seconds of speech and internal pauses, to avoid
splitting longer requests between sentences. These are check times, not response times.
Set `DIAL_VOICE_STYLE` before launching the engine. `natural` (default) adds 180 ms to the longest resumed pause of at least 300 ms, capped at 1.2 seconds. `fast` uses 90 ms (cap 900 ms) and a 600 ms long-request minimum. `patient` uses 360 ms (cap 1.8 seconds), at least 900 ms for short requests and 1.35 seconds for long ones. No style shortens your configured minimum.

A hold delays a turn but does not block it. If you stay silent, Dial sends a held turn after 5 seconds, or after 2 when it already has the words and they read as a complete sentence (`fast`: 3.5 and 1.5; `patient`: 7 and 3.5). Speaking again restarts the count.

Native live microphones in voice-enabled builds also check speech onset with streaming
Earshot votes (four of eight 16 ms frames), retaining audio from before confirmation.
Custom capture, wake standby and talk-over have separate onset rules.
Local previews can be reused only for the same utterance and identical audio. A changed ending requires a fresh decode. Previews alone never submit a request.
Live recognition preloads local workers alongside capture. Wake standby waits until recognition
is needed. After two minutes without a turn check, Dial releases idle models and loads them again
on demand. Automatic dictation reuses them within a recording. Cancelled or failed inference never authorizes a send. The next check
can start a fresh worker. The detector checks the last eight seconds of audio locally for
speech and semantic completion, then reads the transcript. Words that end like a finished
sentence or question send the turn unless the audio clearly says you are still going. Words that
trail off (“…”, a dash, or an English cue like “the”, “and” or “um”) hold it. Otherwise both the
audio model and a local text classifier, using up to 512 tokens of the last sentence, must agree.

In live voice, once Dial has heard you, loud sound that the speech detector keeps rejecting, such
as music or clatter, stops counting as speech after about half a second, so it does not hold the
turn open. Talk from other people still counts.

In Desktop chat and Companion with local recognition,
Dial keeps the full decode of a held utterance and sends it when the silence above runs out. In the Desktop voice
panel, **Send Now** works during “Hearing you…” and “Listening for more…” without closing
the microphone. Focus it with Tab (Option-Tab in some macOS settings), then press Enter or
Space. Dial checks an active draft against the full local recording. If the words change,
review the updated draft and choose **Send Now** again. Speech resuming during the check
cancels the send. The microphone meter shows sound, not just speech: a steady low hum
can remain visible during a pause. Remote recognition, wake standby and dictation have no **Send Now**,
but the same silence limits apply. The recording limit can still discard an unfinished turn.
Bare wake addresses open the follow-up window without submitting a request.

<details>
<summary>Replaying the local detector without a microphone</summary>

Run `cargo test --locked -p dial-tools --lib continuous_noisy_session -- --nocapture` for 200 synthetic turns without a microphone. The percentiles measure simulated audio time to acoustic detection, preview eligibility and acoustic endpoint, **not** recognition or reply latency.

`python3 scripts/voice_endurance.py 8h` accelerates the same replay and samples the test process's CPU time, resident memory, threads and open descriptors or handles. `30m` and `2h` are also available. This does not exercise an audio device or model. See [Voice benchmark](voice-benchmark.md) for offline WAV generation, recognition and scoring.

Use `python3 scripts/voice-budget.py --budget synthesis_ms=500 < timings.log` to check a p95 limit. Missing requested samples fail the check. RPC includes hearing-to-preview and hearing-to-final durations, synthesis, time to the first player call and interruption-to-player-return. Player timings are software proxies, not measured speaker latency. Only capture timing lines; other stderr can contain private diagnostics.

For live diagnostics, start the engine with `DIAL_VOICE_TIMINGS=1`. Standard error shows session-relative microphone open, hearing and admitted final event times, retry status and per-candidate admission/decode duration in milliseconds. These timing lines contain no samples, device names or transcript text. A check can hold or be superseded; its duration is not time to first audible reply.

Set `DIAL_HOME` to the provisioned absolute directory and `DIAL_TURN_FIXTURES` to a test
directory. Run `cargo test --locked -p dial-tools --lib --features voice local_turn_ -- --ignored --nocapture --test-threads=1`.
The replay compares acoustic endpoints with model admission using reference transcripts.
The Unix delayed-transcription test uses a simulated microphone and recognizer.

Use 16 kHz mono little-endian float32 files named `0.pcm` through `7.pcm`, in this order:

```text
There's obviously
I would like you to
The reason I called is because
Please open the window.
What time is it?
Run the tests.
Before we finish today I need a report describing the changes we made and all the results we got from the last review. Please send it to me tomorrow.
open the window.
```

The original synthetic run used macOS `say`, converted with `afconvert -f WAVE -d LEI16@16000 -c 1`,
divided signed samples by 32768 and trimmed after the last absolute amplitude above 0.005.
The test builds the paused variants itself (no `8.pcm`). For `9.pcm`, `10.pcm`, `11.pcm` use
NumPy `0.1 * np.sin(np.arange(16000) * 0.25)`, `np.random.default_rng(1).normal(0, 0.05, 16000)`
and `np.zeros(16000)` respectively, each converted to `<f4`. Voice and prosody can change verdicts.

</details>

The checks work offline. Transcription still uses your selected provider, including OpenAI
if configured; choose local transcription for offline use. Standby stays local.

**Hearing you…** means Dial has confirmed speech and still detects recent voiced audio. The
level meter can move for background noise without showing that label, and the label can clear
during a pause while Dial continues to capture the same request.

With **Talk over replies** (`voice.live.barge_in`) on, speaking over a reply, progress update, or
worker update stops that audio and nothing else: the current turn, delegated work, and the
microphone keep going, and what you said is queued like any other utterance. With it off, the audio
plays on and your words wait for it to finish. Dial keeps roughly 420 ms of audio before the 300 ms
confirmation window so it can recognize the first words.

In Desktop chat, **Mute** and **Unmute** in the voice panel pause or resume capture even while Dial
works or speaks. The meter shows input level. **Draft** shows tentative words when available;
only the final transcript starts a request. **Stop reading aloud** interrupts playback without
changing the microphone. Cmd/Ctrl+Shift+V starts voice, stops playback if speaking, or toggles
the microphone. Push-to-talk still requires the physical shortcut. **Edit** stops the spoken
request and adds its text after any existing draft.
Only complete thoughts captured before mute can still be sent. **Mute replies** only shows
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

While the Companion widget is open, useful findings from research or a promised check-in can
appear as a short follow-up in the selected chat. With **Spoken replies** on, Companion reads
the summary once, not the full report. An open microphone can keep listening. If you're speaking,
words are still being transcribed, or another reply is playing, the summary waits for a quiet
moment. Pausing research also pauses follow-ups. If several results arrive together, only the
latest message is queued; all recent reports remain in **Research results**. Companion keeps
the message in project context so you can reply to it naturally.

Attached recordings use local whisper.cpp for transcripts, even if the live mic uses a different
recognizer. **Settings → Updates → Health & setup → whisper.cpp** prepares the model and reuses an existing
`whisper-cli` when available.

Protocol clients (not the TUI) run hands-free sessions over the RPC control channel:

- `live_start` (optional `voice` and `instructions`) starts a session, replacing any previous one; `[voice.live]` supplies the defaults. With `listen: true` (needs `voice.stt.enabled`) the engine opens one session microphone and keeps it open until `live_mute` with `microphone: false`, `live_stop`, another `live_start`, or shutdown. It hears, endpoints and transcribes every utterance and runs each as a turn, in order: at once when the engine is idle and nothing is being read aloud, otherwise after the running turn and playback end. `client_context` and `identity_context` passed to `live_start` are used for those turns unless updated. The response's `listening` says whether the microphone opened. Clients must not send `live_listen` in this mode; it is refused while the microphone is open. `barge_in_events` is accepted and ignored.
  Set `muted: true` on `live_start` to keep replies silent from the start without closing the microphone.
  For Desktop chat and Companion outside wake mode, `live_voice_preview` carries a replaceable local
  draft (`utterance_id`, `text`). Display only for the current session and hearing ID;
  clear when hearing ends. Never submit it.
  With `wake_word: true`, `live_wake_preview` replaces the draft for the active follow-up
  (`utterance_id`, `text`). Clear on empty text, wake close or session change. Never turn
  a preview into a prompt: only the final transcript goes through wake routing.
- `live_identity` replaces `identity_context` for subsequent turns from the session microphone, including queued utterances that have not started a turn. Pass `{"identity_context":null}` to clear it. It does not restart capture or change a turn already admitted. Clients can check `ready.methods` for support.
- `live_mute` takes `muted`, `microphone`, or both. `muted` silences spoken replies and stops one being read; the microphone keeps listening. In a Desktop chat or Companion conversation, `muted` changes the session's speaker switch even without an active microphone session. `microphone: false` closes the session microphone (already queued turns remain; trailing speech still needs completion); `microphone: true` reopens it. The response reports `muted` and `listening`.
- `mic_test` (`action`: `start`, `read` or `stop`) checks the configured microphone without a session. Each reply has `listening`, `source`, `level` and `threshold` (RMS, 0 to 1), `speech` and `problem`. Poll `read` a few times a second: the microphone closes 3 seconds after the last read, after 2 minutes, or when voice input takes it. Refused while voice mode holds the microphone or capture is paused; not available over ACP.
- `live_stop` ends the session: it closes the microphone, discards speech not yet sent, and stops queued or playing audio. It does not abort a turn that has already started or stop any delegated sessions. `abort` stops the running turn and its audio but leaves the session microphone open.
- `live_speak` (`text`) reads `text` aloud, with the session's voice when one is active or the configured `voice.tts` voice otherwise, replacing any reply being read; it works outside a live session and while replies are muted, because the user asked for it. Without `text` it stops reading. Playback is bracketed by `live_speech` events like a spoken reply, and the session microphone stays open while it plays.
- `live_listen` records one complete thought (needs `voice.stt.enabled` and local turn detection), returns the `transcript`, and runs it as a turn. `abort` cancels the recording. It is for clients that start sessions without `listen`.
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

Companion wakes by itself when work changes state:

- **Jobs it delegated:** finished, failed or incomplete, stopped, waiting for approval, waiting for
  an answer, stalled, recovered, or moving again after being blocked.
- **Other open chats in the same project:** only when they fail, lose their connection while working,
  or wait for your approval or answer. This applies while Companion is in use: its widget is open,
  its chat is on screen, or its voice is on.
- **A check-in it promised** that comes due.

Tool calls, step changes and streamed text never wake it. Each change is reported once, including
after a reconnect or restart. After a restart, old changes in other chats are not replayed, but an
approval or question that still waits is reported once when its chat is open.

Changes that arrive together share one update, with failures, approvals and questions first. An
update waits for a running Companion turn, for speech, and for an unsent draft to Companion; a draft
left untouched for a minute stops holding it back, and the update is then shown as text only. Dial
checks the current state again before reporting, so news that no longer applies is dropped.

An update can use one model turn, charged like any other Companion turn. Updates are at least 5
seconds apart. Automatic turns are at least 30 seconds apart unless something failed or needs you,
and at most eight run before you next speak to Companion; later updates show the saved status
without a model call. With spoken replies off and Companion not in use, updates are text only.
Companion may say nothing about routine news, but always reports failures, approvals and questions.
A wake approves and answers nothing, and is never treated as a message from you. **Pause background
research** also pauses these updates.

The report stays in the originating project's Companion history even if the widget is closed or
Desktop restarts. A parked project records updates silently; it never speaks through another
project's Companion chat. On restart, Desktop checks the original job journal for activity and a
final report rather than submitting the job again.

An empty transcript or a recognition failure for one utterance starts nothing and leaves the microphone open. If the microphone itself fails (for example, no audio or a missing recognizer), voice mode pauses with the reason; tap to reopen it after fixing the problem.

Paste or capture an image in Companion, or attach one in the main composer, then speak instead of pressing Send. The image stays visible while listening and leaves the tray only when Dial accepts it with a spoken prompt. Stopping before acceptance or getting no transcript leaves it attached. If the engine is too old, Dial keeps the images and asks you to update the engine.

The model can use `speech` with `action: "speak"` (internally `tts`) only in a user-facing
Desktop chat or the Companion conversation with spoken replies on (**Read replies aloud** in the chat composer’s **+** menu,
or the speaker icon in Companion).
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

- `live_listening` confirms samples (`listening: true`, with capture `source` and `talk_over`). `listening: false` with `reason: recovering` and `attempt` (1–3) is temporary; the listener is still owned and stoppable. Other reasons: `muted`, `stopped`, `restarted`, or `error` with a `message`. A start acknowledgement alone does not confirm working audio.
- `live_level` (`level`, `speech`) reports the microphone about ten times a second while it is open (or while `live_listen` records). `level` is the loudest RMS since the last report (0 is silence). For the continuous microphone, `speech` indicates recent voiced audio in a confirmed utterance, not the full endpoint wait. For one-shot `live_listen`, it reports whether the endpointer is inside an utterance.
- `live_hearing` (`utterance_id`, `hearing`) brackets each utterance the session microphone hears. `over_playback: true` marks speech that began over a read-out; with talk-over on, that read-out ends with `live_speech` `cancelled: true, talk_over: true`.
- `live_voice_preview` text is display-only. An optional `held_token` identifies the current local draft (active or held). Only on explicit user action, request `live_send_held` with that `token`, never with preview text. Acknowledgement means requested, not submitted; wait for `live_utterance`. Discard the token on replacement, revocation or capture end.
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
