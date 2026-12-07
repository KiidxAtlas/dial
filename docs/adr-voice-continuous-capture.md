# ADR: One continuous microphone per live voice session

- Status: accepted
- Date: 2026-12-05
- Scope: `crates/dial-tools/src/voice/listener.rs`, `crates/dial-app/src/rpc/actor/voice_stream.rs`,
  `crates/dial-app/src/rpc.rs` (`live_*` methods), `apps/desktop/src-tauri/src/voice.rs`,
  `docs/rpc-schema.json`

## Context

Hands-free voice used to be a series of separately owned recordings. Desktop sent `live_listen`
for each turn and reopened the microphone after each reply. A barge-in monitor owned the
microphone while a reply played, a turn monitor owned it while a turn ran (`live_listen`
returning `{"monitoring": true}`), and Desktop closed and reopened it for worker announcements.
Each handoff between owners was a gap or a conflict:

- speech between two owners was lost (for example, just after a reply ended and before Desktop's
  next `live_listen` arrived);
- a second owner could be refused as busy ("the microphone is already listening");
- only one utterance could be queued during a turn, and the microphone closed after it;
- a delegation report had to abort the idle recording to play, then reopen it;
- muting replies also closed the microphone during turns.

The user asked for truly hands-free use: talk at any time, never lose what was said, and never
have Dial hear its own voice as the user.

No separate hands-free research report was found in the repository or the vault when this was
written; [voice.md](voice.md) was the reference.

## Decision

The engine owns exactly one capture per live session.

1. **Lifetime.** `live_start {listen: true}` opens the capture. It closes only on
   `live_mute {microphone: false}`, `live_stop`, another `live_start`, or engine shutdown.
   Turns, replies, reports, `abort` and reply muting never close or reopen it.
   `live_mute {microphone: true}` reopens it.
2. **Pipeline.** In `Listener`: capture, then an echo gate against our own playback, then voice
   activity and endpointing, then speech-to-text on a separate serial worker. Every utterance
   gets an id and produces `Hearing`, `Heard`, then exactly one `Transcript`, in order.
   Long speech without a pause is split at the recording cap and continues as the next
   utterance instead of being cut.
3. **Echo.** `Playback` is shared by every read-out (replies, progress, `live_speak`, worker
   updates) and makes its PCM available during playback and the 250 ms echo tail. The listener
   aligns and subtracts the reference at the microphone rate before onset detection, keeping
   unconfirmed audio out of transcription. Talk-over requires 300 ms of voiced residual audio.
   When PCM is unavailable, the gate does not admit new speech until the echo tail ends.
4. **Admission.** The RPC controller (`voice_stream`) puts every non-empty transcript in a FIFO
   queue. It is never refused or dropped while the session lives. The next utterance becomes an
   engine-created turn (`request_id: "utterance:<id>"`) once the agent is idle and nothing is
   playing. Its outcome is a `live_turn_done` event, not an unsolicited RPC response.
5. **Talk-over.** Speech that confirms over playback stops that playback and nothing else: the
   turn, delegated work, the queue and the capture continue. With talk-over off, the audio plays
   on and the speech waits behind it.
6. **Events, not commands.** The engine reports `live_listening`, `live_level`, `live_hearing`,
   `live_utterance`, `live_queue`, `live_transcript`, `live_turn_done` and `live_speech`.
   Desktop's `Voice` is a projection of those events. It sends only `live_start`, `live_mute`,
   `live_stop`, `live_speak`, `live_images` and `abort`, never `live_listen`.
7. **Bluetooth (macOS).** Opening a Bluetooth headset's microphone forces the hands-free
   profile. When the default input is such a headset, the listener uses another built-in, wired
   or USB input. If none exists, it pauses headset capture while our audio plays, so talk-over is
   unavailable on that route. An explicit `voice.stt.input_device` is always respected.
8. **Stop and sessions.** `live_stop` closes the capture and clears unsent speech. Events from an
   ended live session are ignored (session generation). A chat switch clears queued speech and
   stops audio but keeps the capture, since it belongs to the live session, not the chat. Closing
   the microphone (as opposed to stopping) still transcribes and queues speech already heard.

`live_listen` remains for clients that do not opt in and records one utterance as before. It is
refused while a session microphone is open, so there is never a second capture.

## Consequences

- No gaps between owners: speech while idle, during a turn, during a reply or report, and back to
  back is heard and sent in order. Covered by `dial-tools` listener tests,
  `voice_stream` unit tests, `cli_print::rpc_lifecycle` integration tests and Desktop
  `voice` tests.
- The engine keeps the microphone on for the whole session, so the macOS microphone indicator stays
  on during voice mode. The orb offers an explicit microphone off/on toggle.
- `live_queued`, `live_monitor`, `live_barge_in_done`, `barge_in_id` and turn-time `live_listen`
  monitoring are gone. Clients must use the new events. `barge_in_events` is accepted and ignored.
- The STT queue is unbounded in principle. In practice it is bounded by how fast a person talks.
- Reference matching has a bounded delay search and is not a guarantee against distorted or
  heavily reverberant speakers. Real-device echo rejection, Bluetooth routing and live provider
  behavior still need hardware checks.

## Alternatives considered

- **Keep per-turn `live_listen` and patch each handoff** (the earlier approach). Rejected: every
  new owner added another gap or busy refusal.
- **Desktop owns the microphone.** Rejected: echo cancellation needs the playback reference in
  the engine, and other RPC clients would have to reimplement admission.
- **Interrupt the running turn on new speech.** Rejected: the user wants their words added, not
  their running request cancelled; talk-over stops audio only and `abort` stays explicit.
