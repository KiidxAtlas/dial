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
        let stop = AtomicBool::new(false);
        if role == "paused" {
            assert!(capture_paused());
            for source in [Source::Screen, Source::Audio] {
                run(source, &stop, |_, _| panic!("started while paused"));
            }
            assert!(!root.join("replay").exists());
            return;
        }
        let deadline = Instant::now() + Duration::from_secs(10);
        thread::scope(|scope| {
            for source in [Source::Screen, Source::Audio] {
                let stop = &stop;
                let root = &root;
                scope.spawn(move || {
                    run(source, stop, |stop, emit| {
                        assert!(owner || root.join("release").exists(), "second producer");
                        let name = match source {
                            Source::Screen => "frame",
                            Source::Audio => "pcm",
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
                            });
                            thread::sleep(TICK);
                        }
                    })
                });
            }
            while Instant::now() < deadline {
                if owner && root.join("release").exists() {
                    break;
                }
                let status = buffer.status();
                if !owner && status.frames > 0 && status.audio_secs > 0 {
                    File::create(root.join("release")).unwrap();
                    if root.join("next-frame").exists() && root.join("next-pcm").exists() {
                        break;
                    }
                }
                thread::sleep(TICK);
            }
            stop.store(true, Ordering::Release);
        });
        assert!(Instant::now() < deadline, "{:?}", buffer.status());
        buffer.set_recording(false, 30);
        assert_eq!(buffer.status().frames, 0);
        assert_eq!(buffer.status().audio_secs, 0);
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
        if dir.path().join("owner-frame").exists() && dir.path().join("owner-pcm").exists() {
            break;
        }
        thread::sleep(TICK);
    }
    let mut second = spawn("follower");
    let a = first.wait().unwrap();
    let b = second.wait().unwrap();
    assert!(a.success() && b.success());
    assert!(dir.path().join("next-frame").exists() && dir.path().join("next-pcm").exists());
}
