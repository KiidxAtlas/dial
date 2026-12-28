use super::*;
use std::{
    process::Command,
    time::{Duration, Instant, SystemTime},
};

#[test]
fn sibling_engines_share_live_sources_and_take_over() {
    const CHILD: &str = "DIAL_TEST_REPLAY_CHILD";
    if let Some(role) = std::env::var_os(CHILD) {
        let root = PathBuf::from(std::env::var_os("DIAL_DESKTOP_CAPTURE_PAUSE").unwrap())
            .parent()
            .unwrap()
            .to_owned();
        let owner = role == "owner";
        let buffer = screen::buffer();
        buffer.set_recording(true, 30);
        buffer.set_audio(true);
        buffer.set_microphone(true);
        let stt = SttConfig::default();
        let sources = [Source::Screen, Source::Audio, Source::Microphone(&stt)];
        let stop = AtomicBool::new(false);
        if role == "paused" {
            assert!(capture_paused());
            for source in sources {
                run(source, &stop, |_, _| panic!("started while paused"));
            }
            assert!(!root.join("replay").exists());
            return;
        }
        let deadline = Instant::now() + Duration::from_secs(10);
        thread::scope(|scope| {
            for source in sources {
                let stop = &stop;
                let root = &root;
                scope.spawn(move || {
                    run(source, stop, |stop, emit| {
                        assert!(owner || root.join("release").exists(), "second producer");
                        let name = match source {
                            Source::Screen => "frame",
                            Source::Audio => "pcm",
                            Source::Microphone(_) => "mic",
                        };
                        File::create(
                            root.join(format!("{}-{name}", if owner { "owner" } else { "next" })),
                        )
                        .unwrap();
                        while !stop.load(Ordering::Acquire) && Instant::now() < deadline {
                            emit(match source {
                                Source::Screen => Event::Frame(
                                    Frame::encode(SystemTime::now(), &image::RgbaImage::new(8, 8))
                                        .unwrap(),
                                ),
                                Source::Audio => Event::Audio(vec![500; 1600]),
                                Source::Microphone(_) => Event::Audio(vec![700; 1600]),
                            });
                            thread::sleep(TICK);
                        }
                    })
                });
            }
            while Instant::now() < deadline {
                let released = root.join("release").exists();
                if released && (owner || ready(&root, "next")) {
                    break;
                }
                let status = buffer.status();
                // After the release this engine takes over and stores frames itself.
                if !owner
                    && !released
                    && status.frames > 0
                    && status.audio_secs > 0
                    && status.microphone_secs > 0
                {
                    // Frames are read from the recording engine, never copied here.
                    let own = || buffer.answer(FrameQuery::Status).held;
                    assert_eq!(own(), 0, "follower stored frames");
                    assert!(screen::sheet(30).unwrap().retained > 0);
                    assert_eq!(own(), 0, "reading stored frames");
                    File::create(root.join("release")).unwrap();
                }
                thread::sleep(TICK);
            }
            stop.store(true, Ordering::Release);
        });
        assert!(Instant::now() < deadline, "{:?}", buffer.status());
        buffer.set_recording(false, 30);
        assert_eq!(buffer.status().frames, 0);
        assert_eq!(buffer.status().audio_secs, 0);
        assert_eq!(buffer.status().microphone_secs, 0);
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let spawn = |role| {
        Command::new(std::env::current_exe().unwrap())
            .arg("sibling_engines_share_live_sources_and_take_over")
            .env(CHILD, role)
            .env("DIAL_DESKTOP_CAPTURE_PAUSE", dir.path().join("paused"))
            .spawn()
            .unwrap()
    };
    File::create(dir.path().join("paused")).unwrap();
    assert!(spawn("paused").wait().unwrap().success());
    std::fs::remove_file(dir.path().join("paused")).unwrap();
    let mut first = spawn("owner");
    for _ in 0..40 {
        if ready(dir.path(), "owner") {
            break;
        }
        thread::sleep(TICK);
    }
    let mut second = spawn("follower");
    let a = first.wait().unwrap();
    let b = second.wait().unwrap();
    assert!(a.success() && b.success());
    assert!(ready(dir.path(), "next"));
}

fn ready(root: &Path, role: &str) -> bool {
    ["frame", "pcm", "mic"]
        .iter()
        .all(|name| root.join(format!("{role}-{name}")).exists())
}

#[test]
fn microphone_sharing_requires_compatible_capture() {
    let mut stt = SttConfig::default();
    let endpoint = Source::Microphone(&stt).endpoint();
    stt.language = "fr".into();
    assert_eq!(Source::Microphone(&stt).endpoint(), endpoint);
    stt.capture = crate::config::voice::CaptureChoice::Native;
    assert_ne!(Source::Microphone(&stt).endpoint(), endpoint);
    stt.input_device = "private device".into();
    let device = Source::Microphone(&stt).endpoint().unwrap();
    assert!(!device.contains(&stt.input_device));
    stt.input_device.clear();
    assert_ne!(Source::Microphone(&stt).endpoint().unwrap(), device);
    stt.capture_command.push("./local".into());
    assert!(Source::Microphone(&stt).endpoint().is_none());
}
