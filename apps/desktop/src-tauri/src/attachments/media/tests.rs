use super::*;

#[test]
fn names_say_video_or_audio() {
    assert_eq!(kind("Kapture.MP4"), Some(Kind::Video));
    assert_eq!(kind("memo.m4a"), Some(Kind::Audio));
    assert_eq!(kind("notes.md"), None);
    assert_eq!(kind("mp4"), None);
}

#[test]
fn frames_sit_in_the_middle_of_even_stretches() {
    assert_eq!(frame_times(60.0, 3), vec![10.0, 30.0, 50.0]);
    assert_eq!(clock(83.4), "1:23");
}

#[test]
fn longer_videos_get_more_frames_until_the_sheets_are_full() {
    assert_eq!(frame_budget(2.0, 3), 4, "a short clip still gets a few");
    assert_eq!(frame_budget(23.0, 3), 31);
    assert_eq!(frame_budget(600.0, 3), 36);
    assert_eq!(
        frame_budget(600.0, 1),
        12,
        "no more than the sheets the prompt has room for"
    );
    assert_eq!(frame_budget(600.0, 0), 0);
}

#[test]
fn changes_take_up_to_half_the_frames_and_displace_close_even_ones() {
    // 10 frames over 10 s: even points at 0.5, 1.5 … 9.5 when nothing changes.
    assert_eq!(
        plan_times(10.0, &[], 10)
            .iter()
            .map(|p| p.0)
            .collect::<Vec<_>>(),
        frame_times(10.0, 10)
    );
    // Strongest changes first, at most 5; one right next to a stronger one is skipped.
    let changes = [
        (4.0, 0.9),
        (4.1, 0.8),
        (7.3, 0.5),
        (0.1, 0.99),
        (2.2, 0.3),
        (8.8, 0.4),
        (6.0, 0.2),
        (1.0, 0.1),
    ];
    let plan = plan_times(10.0, &changes, 10);
    let marked: Vec<f64> = plan.iter().filter(|p| p.1).map(|p| p.0).collect();
    assert_eq!(
        marked,
        vec![2.2, 4.0, 6.0, 7.3, 8.8],
        "0.1 is the very start; 4.1 sits on 4.0"
    );
    // Five even points at 1, 3, 5, 7, 9; 9 is within a quarter-spacing (0.25) of 8.8 and gives way.
    let even: Vec<f64> = plan.iter().filter(|p| !p.1).map(|p| p.0).collect();
    assert_eq!(even, vec![1.0, 3.0, 5.0, 7.0]);
    assert!(plan.windows(2).all(|w| w[0].0 < w[1].0), "in time order");
    // An even point on top of a change gives way to it.
    let plan = plan_times(10.0, &[(5.0, 0.9)], 2);
    assert_eq!(
        plan,
        vec![(5.0, true)],
        "the even point at 5.0 collides with the change"
    );
    assert!(plan_times(10.0, &changes, 0).is_empty());
}

#[test]
fn ffprobe_and_scene_logs_parse() {
    assert_eq!(
        parse_probe("width=1280\nheight=720\nduration=23.47\n"),
        Ok(Probe {
            duration: 23.47,
            width: 1280,
            height: 720
        })
    );
    assert_eq!(
        parse_probe("duration=5.0\n"),
        Ok(Probe {
            duration: 5.0,
            width: 0,
            height: 0
        })
    );
    assert!(parse_probe("width=10\nduration=N/A\n").is_err());
    assert_eq!(
        cell_size(&Probe {
            duration: 1.0,
            width: 1280,
            height: 720
        }),
        (512, 288)
    );
    assert_eq!(
        cell_size(&Probe {
            duration: 1.0,
            width: 720,
            height: 1280
        }),
        (512, 640),
        "tall video is capped"
    );
    assert_eq!(
        cell_size(&Probe {
            duration: 1.0,
            width: 0,
            height: 0
        }),
        (512, 288)
    );
    let log = "[Parsed_metadata_2 @ 0x1] frame:0    pts:6000   pts_time:0.4\n\
               [Parsed_metadata_2 @ 0x1] lavfi.scene_score=0.120\n\
               frame=  10 fps=0.0 q=-0.0 size=N/A\n\
               [Parsed_metadata_2 @ 0x1] frame:1    pts:96000  pts_time:6.4\n\
               [Parsed_metadata_2 @ 0x1] lavfi.scene_score=0.731\n";
    assert_eq!(parse_scenes(log), vec![(0.4, 0.12), (6.4, 0.731)]);
}

#[test]
fn transcripts_drop_blank_lines_and_stay_bounded() {
    assert_eq!(
        clean_transcript("\n [00:00.000 --> 00:02.000]  Hi\n\n"),
        "[00:00.000 --> 00:02.000]  Hi\n"
    );
    let long = "word ".repeat(200) + "\n";
    let cut = clean_transcript(&long.repeat(400));
    assert!(
        cut.len() <= MAX_TRANSCRIPT_BYTES + 64 && cut.ends_with("[… transcript cut short …]\n")
    );
}

/// Real FFmpeg on a generated clip with one hard cut: skipped where FFmpeg isn't installed.
#[test]
fn a_video_yields_labelled_sheets_full_frames_and_notes() {
    let (Some(ffmpeg), Some(_)) = (
        find_program("ffmpeg", Path::new("")),
        find_program("ffprobe", Path::new("")),
    ) else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let clip = dir.path().join("1-clip.mp4");
    // 6 s: grey for 3.4 s, then a test pattern; the cut should be found and marked.
    let made = std::process::Command::new(&ffmpeg)
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "color=c=gray:s=320x180:r=10:d=3.4",
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=320x180:rate=10:duration=2.6",
        ])
        .args([
            "-filter_complex",
            "[0:v][1:v]concat=n=2:v=1[v]",
            "-map",
            "[v]",
            "-pix_fmt",
            "yuv420p",
        ])
        .arg(&clip)
        .status()
        .unwrap();
    assert!(made.success());
    let relative = ".dial-attachments-test";
    let shown = |p: &Path| format!("{relative}/{}", p.file_name().unwrap().to_string_lossy());
    // No Dial home: sheets only, and the note says why there is no transcript.
    let prepared = prepare(&clip, Kind::Video, 3, &shown, None);
    // 6 s / 0.75 = 8 frames: one sheet.
    assert_eq!(
        prepared.frames,
        vec![dir.path().join("1-clip.mp4.sheet-1.jpg")],
        "{:?}",
        prepared.notes
    );
    assert!(prepared.frames[0].is_file());
    let notes = &prepared.notes;
    assert!(
        notes[0].starts_with("8 frames from this ~0:06 video are attached on 1 contact sheet,"),
        "{notes:?}"
    );
    assert!(
        notes[0].contains("with an orange label were picked where the picture changed"),
        "{notes:?}"
    );
    assert!(notes[0].contains("not verified frame timestamps"));
    assert!(
        notes[1].starts_with("Sheet 1, frames #1–#8 (0:00."),
        "{notes:?}"
    );
    assert!(notes[1].ends_with(&format!("`{relative}/1-clip.mp4.sheet-1.jpg`")));
    assert_eq!(
        notes[2],
        format!(
            "Each frame full size: `{relative}/1-clip.mp4.frame-NN.jpg` (NN is the frame number)."
        )
    );
    assert!(notes[3].contains(&format!("`{relative}/1-clip.mp4:9s-12s`")));
    for n in 1..=8 {
        assert!(
            dir.path()
                .join(format!("1-clip.mp4.frame-{n:02}.jpg"))
                .is_file(),
            "frame {n}"
        );
    }
    assert!(
        !dir.path().join("1-clip.mp4.sheet-1.rgb").exists(),
        "the raw sheet is removed"
    );
    assert!(notes[4].starts_with("no transcript"), "{notes:?}");
    // Transcript-only (a model without vision) takes no frames.
    let audio_only = prepare(&clip, Kind::Video, 0, &shown, None);
    assert!(audio_only.frames.is_empty());
}

#[test]
fn the_cut_is_among_the_changes_found() {
    let Some(ffmpeg) = find_program("ffmpeg", Path::new("")) else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let clip = dir.path().join("cut.mp4");
    let made = std::process::Command::new(&ffmpeg)
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "color=c=gray:s=320x180:r=10:d=3.4",
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=320x180:rate=10:duration=2.6",
        ])
        .args([
            "-filter_complex",
            "[0:v][1:v]concat=n=2:v=1[v]",
            "-map",
            "[v]",
            "-pix_fmt",
            "yuv420p",
        ])
        .arg(&clip)
        .status()
        .unwrap();
    assert!(made.success());
    let changes = scene_changes(&ffmpeg, &clip);
    assert!(
        changes
            .iter()
            .any(|(t, s)| (*t - 3.4).abs() < 0.15 && *s > 0.3),
        "{changes:?}"
    );
}

#[test]
fn media_programs_fall_back_to_the_copy_setup_downloaded() {
    let home = tempfile::tempdir().unwrap();
    let dir = home.path().join("tools").join("ffmpeg");
    std::fs::create_dir_all(&dir).unwrap();
    assert_eq!(managed_program("ffprobe", home.path()), None);
    let program = dir.join(format!("ffprobe{}", std::env::consts::EXE_SUFFIX));
    std::fs::write(&program, "").unwrap();
    assert_eq!(managed_program("ffprobe", home.path()), Some(program));
    assert_eq!(managed_program("sox", home.path()), None);
}
