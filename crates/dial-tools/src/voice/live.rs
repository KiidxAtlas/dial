//! Protocol-scoped live voice sessions: spoken replies, mute, and one-shot listening. The
//! continuous session microphone is [`super::listener::Listener`].
pub use super::barge_in::{BargeTrigger, PlaybackEnvelope};
pub use super::listener::{ListenEvent, Listener, Playback};
use super::{VoiceEnv, speakable, tts};
use anyhow::{Result, ensure};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

/// One `live_start` session. The voice is fixed into its environment at start; the mute flag is
/// shared so every clone observes a later `live_mute`.
#[derive(Clone)]
pub struct LiveSession {
    env: VoiceEnv,
    instructions: String,
    voice_override: Option<String>,
    muted: Arc<AtomicBool>,
    piper: Arc<Mutex<Option<tts::Piper>>>,
    standby_backend: Option<super::stt::SttBackend>,
}

/// Validates the requested voice and instructions and creates a session that speaks with them.
pub fn start(
    env: &VoiceEnv,
    voice: Option<&str>,
    instructions: Option<&str>,
) -> Result<LiveSession> {
    let mut env = env.clone();
    let voice_override = voice.map(str::to_owned);
    let voice = voice.unwrap_or(&env.voice.live.voice);
    if !voice.is_empty() {
        ensure!(super::valid_voice(voice), "invalid live voice name");
        env.voice.tts.voice = voice.to_owned();
    }
    let instructions = instructions
        .unwrap_or(&env.voice.live.instructions)
        .trim()
        .to_owned();
    ensure!(
        instructions.len() <= 8192,
        "live voice instructions exceed 8192 bytes"
    );
    Ok(LiveSession {
        env,
        instructions,
        voice_override,
        muted: Arc::new(AtomicBool::new(false)),
        piper: Default::default(),
        standby_backend: None,
    })
}

impl LiveSession {
    /// The voice replies are spoken with (the configured default when none was requested).
    pub fn voice(&self) -> &str {
        &self.env.voice.tts.voice
    }
    pub fn voice_override(&self) -> Option<&str> {
        self.voice_override.as_deref()
    }

    /// Keep explicit session overrides, but refresh configured voices with the backend.
    pub fn update_speaker(&mut self, saved: &VoiceEnv) -> Result<()> {
        let mut tts = saved.voice.tts.clone();
        let voice = self.voice_override().unwrap_or(&saved.voice.live.voice);
        if !voice.is_empty() {
            ensure!(super::valid_voice(voice), "invalid live voice name");
            tts.voice = voice.to_owned();
        }
        if self.env.voice.tts != tts || self.env.voice.openai != saved.voice.openai {
            self.env.voice.tts = tts;
            self.env.voice.openai.clone_from(&saved.voice.openai);
            self.piper = Default::default();
        }
        Ok(())
    }

    /// A new listener uses saved dictation settings; an open listener keeps its own snapshot.
    pub fn update_recognizer(&mut self, saved: &VoiceEnv) -> Result<()> {
        let mut next = self.clone();
        next.env.voice.stt.clone_from(&saved.voice.stt);
        next.env.voice.openai.clone_from(&saved.voice.openai);
        next.env.voice.live.barge_in = saved.voice.live.barge_in;
        if self.standby_backend.is_some() {
            next.require_local_standby()?;
        }
        *self = next;
        Ok(())
    }

    /// Pin the resolved local backend before opening standby. Reopening the microphone
    /// during this session must never fall back to a remote provider.
    pub fn require_local_standby(&mut self) -> Result<()> {
        ensure!(
            self.can_listen(),
            "wake-word standby requires speech recognition to be enabled"
        );
        let backend = super::stt::resolve_local_backend(&self.env)?;
        if matches!(backend, super::stt::SttBackend::MlxWhisper { .. }) {
            ensure!(
                crate::setup::voice::mlx_weights_ready(&self.env.voice.stt.mlx_whisper_model),
                "MLX Whisper model setup is incomplete"
            );
        }
        self.standby_backend = Some(backend);
        Ok(())
    }
    /// Reply guidance belongs in transient context, never in the user's message.
    pub fn instructions(&self) -> &str {
        &self.instructions
    }

    pub fn mute(&self, muted: bool) {
        self.muted.store(muted, Ordering::SeqCst);
    }
    pub fn is_muted(&self) -> bool {
        self.muted.load(Ordering::SeqCst)
    }
    /// Speaks one reply unless muted. Blocks until playback ends or `cancel` is set.
    pub fn speak(&self, text: &str, cancel: &Arc<AtomicBool>) -> Result<()> {
        if self.is_muted() {
            return Ok(());
        }
        let text = speakable::speakable(text, self.speech_limit());
        tts::speak(&self.env, &text, cancel)
    }
    pub fn speech_limit(&self) -> usize {
        self.env.voice.tts.auto_speak_max_chars.max(1)
    }

    pub fn synthesize(&self, text: &str, cancel: &Arc<AtomicBool>) -> Result<tts::Audio> {
        tts::synthesize(&self.env, text, cancel, Some(&self.piper))
    }

    pub fn play(
        &self,
        audio: tts::Audio,
        cancel: &Arc<AtomicBool>,
        envelope: Option<&PlaybackEnvelope>,
    ) -> Result<()> {
        audio.play_with_envelope(&self.env, cancel, envelope)
    }

    /// Speech recognition is configured; the session microphone can open.
    pub fn can_listen(&self) -> bool {
        self.env.voice.stt.enabled
    }

    /// Speech over a reply stops it (`voice.live.barge_in`).
    pub fn talk_over_enabled(&self) -> bool {
        self.env.voice.live.barge_in
    }

    /// Open the one continuous microphone for this session (see [`Listener`]).
    pub fn listen(
        &self,
        playback: Arc<Playback>,
        events: super::listener::EventSink,
    ) -> Result<Listener> {
        if let Some(backend) = &self.standby_backend {
            Listener::start_standby(&self.env, backend.clone(), playback, events)
        } else {
            Listener::start(&self.env, playback, events)
        }
    }

    /// Listen with local drafts for display only when available.
    /// Standby retains its own wake-word admission rules.
    pub fn listen_with_previews(
        &self,
        playback: Arc<Playback>,
        events: super::listener::EventSink,
    ) -> Result<Listener> {
        if self.standby_backend.is_some() {
            self.listen(playback, events)
        } else {
            Listener::start_preview(&self.env, playback, events)
        }
    }

    /// Record through local turn completion and transcription, reporting microphone
    /// level while recording. Protocol abort cancels both and yields no transcript.
    pub fn transcribe(
        &self,
        abort: &Arc<AtomicBool>,
        level: &mut dyn FnMut(super::dictation::Level),
    ) -> Result<String> {
        let finish = Arc::new(AtomicBool::new(false));
        super::dictation::record_with_level(&self.env, &finish, abort, level)
    }
}
