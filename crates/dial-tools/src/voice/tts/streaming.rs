//! Live-only backend adapters. File-based players keep their path argument contract.
use super::*;
use serde_json::json;
use std::{
    io::{self, BufRead, BufReader, Read, Write},
    process::{Child, Stdio},
    sync::{atomic::Ordering, mpsc},
    thread,
    time::Instant,
};

const POLL: Duration = Duration::from_millis(20);
/// Sample rate of OpenAI's streamed PCM.
const STREAM_RATE: u32 = 24_000;

/// Piper's raw stdout is an unframed stream. Its output-directory mode instead produces
/// one PCM WAV per clip without reloading the model between requests.
pub(crate) struct Piper {
    child: Child,
    input: mpsc::Sender<String>,
    output: mpsc::Receiver<PathBuf>,
    directory: tempfile::TempDir,
}

impl Piper {
    pub(super) fn start(program: &Path, env: &VoiceEnv) -> Result<Self> {
        let directory = tempfile::Builder::new().prefix("dial-piper-").tempdir()?;
        let spec = super::piper_command(program, env)?
            .arg("--output_dir")
            .arg(directory.path());
        let mut child = crate::platform::process::spawn_group(
            spec.command()
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped()),
        )
        .context("starting live Piper")?;
        let mut stdin = child.stdin.take().expect("piped stdin");
        let (input, lines) = mpsc::channel::<String>();
        thread::spawn(move || {
            for line in lines {
                if writeln!(stdin, "{line}").is_err() {
                    break;
                }
            }
        });
        let (send, output) = mpsc::channel();
        let stdout = child.stdout.take().expect("piped stdout");
        let stderr = child.stderr.take().expect("piped stderr");
        let paths = send.clone();
        // Legacy C++ Piper prints the output path to stdout; Python Piper logs `Wrote`
        // on stderr after closing the file. Don't forward other (possibly private) logs.
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if line.ends_with(".wav") && paths.send(PathBuf::from(line)).is_err() {
                    break;
                }
            }
        });
        thread::spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                if let Some(path) = line.split_once(":Wrote ").map(|(_, path)| path)
                    && send.send(PathBuf::from(path)).is_err()
                {
                    break;
                }
            }
        });
        Ok(Self {
            child,
            input,
            output,
            directory,
        })
    }

    pub(super) fn synthesize(
        &mut self,
        text: &str,
        destination: &Path,
        cancel: &AtomicBool,
    ) -> Result<()> {
        ensure!(!cancel.load(Ordering::SeqCst), "Piper synthesis cancelled");
        // Embedded newlines are prose, never extra requests. Only one line is outstanding.
        self.input
            .send(text.replace(['\n', '\r'], " "))
            .context("sending live Piper text")?;
        let deadline = Instant::now() + Duration::from_secs(180);
        let path = loop {
            ensure!(!cancel.load(Ordering::SeqCst), "Piper synthesis cancelled");
            ensure!(
                Instant::now() < deadline,
                "timed out synthesizing with Piper"
            );
            match self.output.recv_timeout(POLL) {
                Ok(path)
                    if path.parent() == Some(self.directory.path())
                        && path.extension().is_some_and(|ext| ext == "wav") =>
                {
                    break path;
                }
                Ok(_) | Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    bail!("live Piper exited before producing audio")
                }
            }
        };
        // Legacy Piper prints the path just before its ofstream closes. Wait for the
        // advertised RIFF length rather than racing the last buffered write.
        loop {
            ensure!(!cancel.load(Ordering::SeqCst), "Piper synthesis cancelled");
            ensure!(Instant::now() < deadline, "timed out waiting for Piper PCM");
            let mut file = std::fs::File::open(&path).context("opening live Piper audio")?;
            let mut header = [0; 12];
            match file.read_exact(&mut header) {
                Ok(()) => {
                    ensure!(
                        &header[..4] == b"RIFF" && &header[8..] == b"WAVE",
                        "Piper did not produce a PCM WAV"
                    );
                    let length = u64::from(u32::from_le_bytes(header[4..8].try_into()?)) + 8;
                    if file.metadata()?.len() >= length {
                        break;
                    }
                }
                Err(err) if err.kind() == io::ErrorKind::UnexpectedEof => {}
                Err(err) => return Err(err.into()),
            }
            thread::sleep(POLL);
        }
        std::fs::rename(&path, destination).context("moving live Piper audio")?;
        Ok(())
    }
}

impl Drop for Piper {
    fn drop(&mut self) {
        process::kill(&mut self.child);
    }
}

pub(super) fn openai_request(
    env: &VoiceEnv,
    text: &str,
    cancel: &Arc<AtomicBool>,
    format: &str,
) -> Result<ureq::http::Response<ureq::Body>> {
    let cfg = &env.voice.tts;
    let key = env.openai_key()?;
    let voice = if cfg.voice.is_empty() {
        &cfg.openai_voice
    } else {
        &cfg.voice
    };
    let agent = crate::llm::agent_with(
        env.voice.openai.timeout_secs,
        true,
        Some(cancel.clone()),
        None,
    );
    let response = agent.post(&env.openai_url("audio/speech"))
        .header("authorization", format!("Bearer {key}"))
        .send_json(json!({"model":cfg.openai_model,"voice":voice,"input":text,"speed":super::super::clamp_speed(cfg.speed),"response_format":format}))
        .context("requesting OpenAI TTS audio")?;
    let status = response.status();
    ensure!(status.is_success(), "OpenAI TTS failed (HTTP {status})");
    Ok(response)
}

pub(super) struct OpenAiStream {
    player: CommandSpec,
    body: ureq::Body,
    transport_cancel: Arc<AtomicBool>,
}

impl OpenAiStream {
    pub(super) fn start(
        env: &VoiceEnv,
        text: &str,
        cancel: &Arc<AtomicBool>,
    ) -> Result<Option<Self>> {
        if !env.voice.tts.player.is_empty() {
            return Ok(None);
        }
        // OpenAI's streamed PCM is signed 16-bit little-endian, 24 kHz, mono.
        let Some(program) = process::which(Path::new("ffplay")) else {
            return Ok(None);
        };
        let mut player = CommandSpec::new(program)
            .arg("-nodisp")
            .arg("-autoexit")
            .arg("-loglevel")
            .arg("error");
        for arg in super::volume_args("ffplay", env.voice.tts.volume) {
            player = player.arg(arg);
        }
        let player = player
            .arg("-f")
            .arg("s16le")
            .arg("-sample_rate")
            .arg(STREAM_RATE.to_string())
            .arg("-i")
            .arg("pipe:0");
        Self::request(env, text, cancel, player).map(Some)
    }

    fn request(
        env: &VoiceEnv,
        text: &str,
        cancel: &Arc<AtomicBool>,
        player: CommandSpec,
    ) -> Result<Self> {
        let transport_cancel = Arc::new(AtomicBool::new(false));
        let response = thread::scope(|scope| {
            let (done, waiting) = mpsc::channel::<()>();
            let transport = &transport_cancel;
            scope.spawn(move || {
                while let Err(mpsc::RecvTimeoutError::Timeout) = waiting.recv_timeout(POLL) {
                    if cancel.load(Ordering::SeqCst) {
                        transport.store(true, Ordering::SeqCst);
                        break;
                    }
                }
            });
            let response = openai_request(env, text, &transport_cancel, "pcm");
            drop(done);
            response
        })?;
        Ok(Self {
            player,
            body: response.into_body(),
            transport_cancel,
        })
    }

    pub(super) fn play(
        self,
        cancel: &Arc<AtomicBool>,
        envelope: Option<&PlaybackEnvelope>,
        lead_in: Duration,
    ) -> Result<()> {
        let mut child = crate::platform::process::spawn_group(
            self.player
                .command()
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null()),
        )
        .context("starting streaming TTS player")?;
        let mut input = child.stdin.take().expect("piped player stdin");
        let mut body = self.body;
        let deadline = Instant::now() + Duration::from_secs(300);
        thread::scope(|scope| {
            let (send, receive) = mpsc::sync_channel(1);
            scope.spawn(move || {
                let mut reader = body.as_reader();
                let result = super::lead_in::write_silence(&mut input, STREAM_RATE, lead_in)
                    .and_then(|()| match envelope {
                        Some(envelope) => {
                            super::super::barge_in::copy_pcm(&mut reader, &mut input, envelope)
                        }
                        None => io::copy(&mut reader, &mut input),
                    });
                drop(input);
                let _ = send.send(result);
            });
            let mut copied = false;
            let result = (|| loop {
                ensure!(!cancel.load(Ordering::SeqCst), "streaming speech cancelled");
                ensure!(Instant::now() < deadline, "streaming speech timed out");
                if !copied {
                    match receive.try_recv() {
                        Ok(result) => {
                            ensure!(
                                result.context("streaming TTS audio to player")? > 0,
                                "empty streamed TTS audio"
                            );
                            copied = true;
                        }
                        Err(mpsc::TryRecvError::Empty) => {}
                        Err(mpsc::TryRecvError::Disconnected) => {
                            bail!("TTS audio stream closed unexpectedly")
                        }
                    }
                }
                if let Some(status) = child.try_wait()? {
                    ensure!(status.success(), "streaming TTS player exited ({status})");
                    if copied {
                        return Ok(());
                    }
                }
                thread::sleep(POLL);
            })();
            if result.is_err() {
                self.transport_cancel.store(true, Ordering::SeqCst);
                process::kill(&mut child);
            }
            result
        })
    }
}

#[cfg(all(test, unix))]
#[path = "streaming_tests.rs"]
mod tests;
