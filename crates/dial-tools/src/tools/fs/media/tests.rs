use super::*;

fn probe(duration: Option<f64>, fps: Option<f64>) -> Probe {
    Probe {
        duration,
        fps,
        width: 1920,
        height: 1080,
        video_codec: "h264".to_string(),
        audio_codec: None,
    }
}

#[test]
fn split_keeps_clock_colons_in_video_selectors() {
    assert_eq!(split("clip.mp4:01:23"), ("clip.mp4", "01:23"));
    assert_eq!(split("a.pdf:page=2:img"), ("a.pdf", "page=2:img"));
    assert_eq!(split("plain"), ("plain", ""));
    // A fractional time or a range keeps its dots and dashes.
    assert_eq!(split("clip.mp4:12.5s"), ("clip.mp4", "12.5s"));
    assert_eq!(
        split("dir.v2/clip.mp4:9.5s-12s@4fps"),
        ("dir.v2/clip.mp4", "9.5s-12s@4fps")
    );
    assert_eq!(split("C:\\rec\\clip.mp4:3s"), ("C:\\rec\\clip.mp4", "3s"));
}

#[test]
fn ranges_spread_frames_or_follow_a_rate_and_stay_on_one_sheet() {
    let video = probe(Some(23.0), Some(30.0));
    assert_eq!(
        range_times("9s", &video).unwrap(),
        None,
        "one time is not a range"
    );
    // No rate: 12 frames from start to end inclusive.
    let spread = range_times("9s-12s", &video).unwrap().unwrap();
    assert_eq!(spread.len(), 12);
    assert_eq!((spread[0], spread[11]), (9.0, 12.0));
    // A rate: every 1/rate s from the start, the end included when it lands on one.
    assert_eq!(
        range_times("9s-10s@4fps", &video).unwrap().unwrap(),
        vec![9.0, 9.25, 9.5, 9.75, 10.0]
    );
    assert_eq!(
        range_times("0:09-0:10@2", &video).unwrap().unwrap(),
        vec![9.0, 9.5, 10.0]
    );
    // An end past the video means its last frame; a short stretch gets only the frames it has.
    let tail = range_times("22s-99s", &video).unwrap().unwrap();
    assert!((tail[tail.len() - 1] - (23.0 - 1.0 / 30.0)).abs() < 1e-9);
    assert_eq!(range_times("1s-1.1s", &video).unwrap().unwrap().len(), 4);
    // Mistakes are explained.
    let error = |s: &str| range_times(s, &video).unwrap_err().to_string();
    assert!(
        error("0s-10s@30fps").contains("more than the 24"),
        "{}",
        error("0s-10s@30fps")
    );
    assert!(error("12s-9s").contains("ends before it starts"));
    assert!(error("9s@4fps").contains("needs a range"));
    assert!(error("9s-10s@fast").contains("unrecognized rate"));
    assert!(error("30s-40s").contains("beyond the video duration"));
}

#[test]
fn sheets_go_four_across_past_twelve_frames_and_keep_the_video_shape() {
    let wide = probe(Some(1.0), None);
    assert_eq!(sheet_cells(&wide, 12), (3, 480, 270));
    assert_eq!(sheet_cells(&wide, 13), (4, 360, 202));
    let tall = Probe {
        width: 1080,
        height: 1920,
        ..probe(Some(1.0), None)
    };
    assert_eq!(
        sheet_cells(&tall, 6),
        (3, 480, 640),
        "portrait cells are capped at 4:3 tall"
    );
}

/// Real FFmpeg on a generated clip: skipped where FFmpeg isn't installed.
#[test]
fn staged_recording_range_uses_regular_read_with_converter_approval() {
    let (Some(ffmpeg), Some(_)) = (which(Path::new("ffmpeg")), which(Path::new("ffprobe"))) else {
        return;
    };
    let (dir, ws) = crate::tools::testkit::workspace();
    let folder = ".dial-attachments-Test12";
    fs::create_dir(dir.path().join(folder)).unwrap();
    let relative = format!("{folder}/1-clip.mp4");
    let clip = dir.path().join(&relative);
    let made = std::process::Command::new(ffmpeg)
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc=duration=6:size=320x180:rate=10",
            "-pix_fmt",
            "yuv420p",
        ])
        .arg(&clip)
        .status()
        .unwrap();
    assert!(made.success());
    let config = crate::config::types::Config::default();
    assert!(!config.experimental.video_analysis);
    let path = format!("{relative}:2s-3s@4fps");
    assert!(needs_approval(&path));
    let args = json!({"path": path});
    let cancel = AtomicBool::new(false);
    let ctx = ToolContext {
        workspace: &ws,
        config: &config,
        confirm: Some(&|_| false),
        mutation_authorizer: Some(&|_, _, _| Ok(())),
    };
    let denied = crate::tools::read_with_context(&ctx, &args, &cancel, 4096);
    assert!(
        denied.is_error && denied.text.contains("confirmation"),
        "{}",
        denied.text
    );
    let ctx = ToolContext {
        confirm: Some(&|_| true),
        ..ctx
    };
    let out = crate::tools::read_with_context(&ctx, &args, &cancel, 4096);
    assert!(!out.is_error, "{}", out.text);
    assert!(
        out.text.starts_with(&format!(
            "Sheet of {relative} from 0:02.0 to 0:03.0: 5 frames, 0.25 s apart"
        )),
        "{}",
        out.text
    );
    let png = STANDARD
        .decode(
            out.data.as_ref().unwrap()["artifact"]["data"]
                .as_str()
                .unwrap(),
        )
        .unwrap();
    let (width, height) = images::dimensions(&png).unwrap();
    // Five frames, three across: two rows of 480×270 cells under their label strips.
    assert_eq!(width, 6 + 3 * (480 + 6));
    assert_eq!(height as usize, 6 + 2 * (sheet::STRIP + 270 + 6));
    let evidence = out.evidence().unwrap().unwrap();
    assert_eq!(
        evidence.items[0].location,
        Location::Time {
            start_ms: 2000,
            end_ms: 3000
        }
    );
    // The whole-video read is a labelled 12-frame sheet too.
    let whole = video(&clip, "clip.mp4", "", &cancel).unwrap();
    assert!(
        whole.text.contains("12 evenly spaced frames"),
        "{}",
        whole.text
    );
    assert!(whole.text.contains("`clip.mp4:9s-12s`"));
}

#[test]
fn pdf_page_selector_requires_image_suffix_and_positive_page() {
    assert_eq!(pdf_page("page=3:img"), Some(3));
    assert_eq!(pdf_page("page=0:img"), None);
    assert_eq!(pdf_page("page=3"), None);
    assert_eq!(pdf_page("page=10000:img"), Some(10000));
    assert_eq!(pdf_page("page=10001:img"), None);
}

#[test]
fn unit_durations_sum_hours_minutes_and_seconds() {
    assert_eq!(parse_units("1h5m42s"), Some(3942.0));
    assert_eq!(parse_units("90s"), Some(90.0));
    assert_eq!(parse_units("12.5s"), Some(12.5));
    assert_eq!(parse_units("5"), None);
    assert_eq!(parse_units("1h5"), None);
}

#[test]
fn clock_selectors_accept_mm_ss_and_hh_mm_ss_only() {
    assert_eq!(parse_clock("01:23"), Some(83.0));
    assert_eq!(parse_clock("1:02:03"), Some(3723.0));
    assert_eq!(parse_clock("1:2:3:4"), None);
}

#[test]
fn frame_numbers_map_through_frame_rate_and_respect_duration() {
    let video = probe(Some(10.0), Some(30.0));
    assert_eq!(locate("30", &video).unwrap(), 1.0);
    assert!(locate("300", &video).is_err());
}

#[test]
fn positions_beyond_duration_are_rejected() {
    let video = probe(Some(10.0), Some(30.0));
    assert!(locate("11s", &video).is_err());
    assert!(locate("bogus", &video).is_err());
}

#[test]
fn frame_rate_rationals_parse_and_reject_zero_denominators() {
    assert!((parse_rate("30000/1001").unwrap() - 29.97).abs() < 0.01);
    assert_eq!(parse_rate("0/0"), None);
}

#[test]
fn svg_rasterizes_to_a_png_at_the_minimum_legible_edge() {
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="20"><rect width="10" height="20" fill="red"/></svg>"#;
    let png = rasterize_svg(svg).unwrap();
    assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
    assert_eq!(images::dimensions(&png).unwrap(), (512, 1024));
}

#[test]
fn invalid_svg_is_rejected() {
    assert!(rasterize_svg(b"not an svg").is_err());
}

#[test]
fn svg_read_emits_evidence_for_the_exact_returned_png() {
    let (dir, ws) = crate::tools::testkit::workspace();
    let path = dir.path().join("drawing.svg");
    fs::write(&path, br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="20"><rect width="10" height="20" fill="red"/></svg>"#).unwrap();
    let output = read(
        &ws,
        &json!({"path":"drawing.svg:img"}),
        &AtomicBool::new(false),
        None,
    )
    .unwrap()
    .unwrap();
    let bundle = output.evidence().unwrap().unwrap();
    let item = &bundle.items[0];
    assert_eq!(item.source, "drawing.svg");
    assert_eq!(item.location, Location::Whole);
    assert_eq!(item.method, Method::Render);
    assert_eq!(item.kind, EvidenceKind::Observation);
    let artifact = &output.data.as_ref().unwrap()["artifact"];
    let png = STANDARD.decode(artifact["data"].as_str().unwrap()).unwrap();
    assert_eq!(
        item.representation,
        Representation::of_bytes("image/png", &png)
    );
    assert!(!item.limitations.is_empty());
    assert!(!output.is_error);
}

#[test]
fn derived_page_and_video_evidence_keep_location_without_claiming_verification() {
    let png = rasterize_svg(br#"<svg xmlns="http://www.w3.org/2000/svg" width="1" height="1"/>"#)
        .unwrap();
    for location in [
        Location::Page { number: 2 },
        Location::Time {
            start_ms: 12345,
            end_ms: 12345,
        },
    ] {
        let output = derived(
            "Extracted representation".into(),
            &png,
            Origin {
                source: "source",
                location: location.clone(),
                method: Method::Sample,
                producer: "test-extractor",
                limitations: &["Test fixture; no external converter was run"],
            },
        )
        .unwrap();
        let bundle = output.evidence().unwrap().unwrap();
        assert_eq!(bundle.items[0].location, location);
        assert_eq!(output.execution, Default::default());
    }
    assert!(
        derived(
            "invalid".into(),
            b"not an image",
            Origin {
                source: "source",
                location: Location::Whole,
                method: Method::Render,
                producer: "test-extractor",
                limitations: &[],
            }
        )
        .is_err()
    );
}

#[test]
fn svg_read_retains_reopenable_citation_for_returned_png_not_original_source() {
    let (dir, ws) = crate::tools::testkit::workspace();
    let state = tempfile::tempdir().unwrap();
    let ws = ws.with_artifacts(crate::storage::artifact::ArtifactStore::new(state.path()).unwrap());
    let path = dir.path().join("drawing.svg");
    fs::write(&path, br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="20"><rect width="10" height="20" fill="red"/></svg>"#).unwrap();
    let output = read(
        &ws,
        &json!({"path":"drawing.svg:img"}),
        &AtomicBool::new(false),
        None,
    )
    .unwrap()
    .unwrap();
    let data = output.data.as_ref().unwrap();
    let png = STANDARD
        .decode(data["artifact"]["data"].as_str().unwrap())
        .unwrap();
    let citation = data["evidence_references"][0].as_str().unwrap();
    assert!(output.text.contains(citation));
    fs::remove_file(&path).unwrap();
    let reopened = crate::storage::artifact::ArtifactStore::new(state.path()).unwrap();
    let record = reopened.evidence_record(citation).unwrap();
    assert_eq!(
        record.evidence,
        output.evidence().unwrap().unwrap().items[0]
    );
    assert_eq!(
        record.evidence.representation,
        Representation::of_bytes("image/png", &png)
    );
    assert_eq!(reopened.evidence_bytes(&record, png.len()).unwrap(), png);
    assert!(record.evidence.context.snapshot.is_none());
    assert_eq!(
        record.evidence.context.coverage.unwrap().extent,
        CoverageExtent::Partial
    );
}

#[test]
fn external_reads_reject_before_open_or_converter_lookup_without_both_grants() {
    let (_dir, ws) = crate::tools::testkit::workspace();
    let config = crate::config::types::Config::default();
    let cancel = AtomicBool::new(false);
    for path in [
        "missing.mp4",
        "missing.heic",
        "missing.pdf:page=1:img",
        "missing.html:img",
        "missing.md:img",
    ] {
        let args = json!({"path": path});
        let output = crate::tools::read_tool_streaming(&ws, &args, &cancel, 4096);
        assert!(
            output.is_error && output.text.contains("authorization"),
            "{}",
            output.text
        );
        let ctx = ToolContext {
            workspace: &ws,
            config: &config,
            confirm: None,
            mutation_authorizer: None,
        };
        let output = crate::tools::read_with_context(&ctx, &args, &cancel, 4096);
        assert!(
            output.is_error && output.text.contains("confirmation"),
            "{}",
            output.text
        );
        let ctx = ToolContext {
            confirm: Some(&|_| true),
            ..ctx
        };
        let output = crate::tools::read_with_context(&ctx, &args, &cancel, 4096);
        assert!(
            output.is_error && output.text.contains("execution-controller"),
            "{}",
            output.text
        );
    }
}

#[test]
fn handles_route_before_media_detection_and_plain_reads_stay_available() {
    let (dir, ws) = crate::tools::testkit::workspace();
    fs::write(dir.path().join("a.mp4"), b"not a video").unwrap();
    let handle = ws.file_handle("a.mp4").unwrap();
    let cancel = AtomicBool::new(false);
    let output = crate::tools::read_tool_streaming(&ws, &json!({"path":handle}), &cancel, 4096);
    assert!(
        output.is_error && output.text.contains("authorization"),
        "{}",
        output.text
    );
    fs::write(dir.path().join("a.txt"), b"ordinary text\n").unwrap();
    let output = crate::tools::read_tool_streaming(&ws, &json!({"path":"a.txt"}), &cancel, 4096);
    assert!(
        !output.is_error && output.text.contains("ordinary text"),
        "{}",
        output.text
    );
    let output = crate::tools::read_tool_streaming(&ws, &json!({"paths":[handle]}), &cancel, 4096);
    assert!(output.text.contains("single path"), "{}", output.text);
}

#[test]
fn page_targets_render_only_with_the_img_selector() {
    assert!(needs_approval("site/index.html:img"));
    assert!(needs_approval("README.md:img"));
    assert!(!needs_approval("README.md"));
    assert!(!needs_approval("index.html:3"));
    let (dir, ws) = crate::tools::testkit::workspace();
    fs::write(dir.path().join("notes.md"), b"# plain text read\n").unwrap();
    let cancel = AtomicBool::new(false);
    let output = crate::tools::read_tool_streaming(&ws, &json!({"path":"notes.md"}), &cancel, 4096);
    assert!(
        !output.is_error && output.text.contains("# plain text read"),
        "{}",
        output.text
    );
}

/// Runs only where a Chromium is installed; elsewhere it reports the skip and returns.
#[test]
fn rendered_pages_show_inline_content_and_block_local_files() {
    let browser = crate::config::tools::browser::BrowserConfig::default();
    let (dir, ws) = crate::tools::testkit::workspace();
    if crate::tools::net::browser::installed_chromium(&browser, ws.root()).is_none() {
        eprintln!("skipped: no installed Chromium");
        return;
    }
    let red = image::RgbImage::from_pixel(4, 4, image::Rgb([255, 0, 0]));
    red.save(dir.path().join("red.png")).unwrap();
    let local = url::Url::from_file_path(dir.path().join("red.png")).unwrap();
    fs::write(
        dir.path().join("page.html"),
        format!(
            "<body style=\"margin:0;background:#00ff00\"><img src=\"{local}\" style=\"position:fixed;inset:0;width:100%;height:100%\"></body>"
        ),
    )
    .unwrap();
    fs::write(
        dir.path().join("note.md"),
        b"<div style=\"position:fixed;inset:0;background:#0000ff\"></div>\n\n# Title\n",
    )
    .unwrap();
    let cancel = AtomicBool::new(false);
    for (file, ext, expected) in [
        ("page.html", "html", [0u8, 255, 0]),
        ("note.md", "md", [0, 0, 255]),
    ] {
        let output = render_page(&ws, file, ext, &browser, &cancel).unwrap();
        assert!(output.text.contains("rendered from"), "{}", output.text);
        let encoded = output.data.as_ref().unwrap()["artifact"]["data"]
            .as_str()
            .unwrap();
        let png = image::load_from_memory(&STANDARD.decode(encoded).unwrap())
            .unwrap()
            .to_rgb8();
        let centre = png.get_pixel(png.width() / 2, png.height() / 2).0;
        assert_eq!(
            centre, expected,
            "{file}: local file loads must stay blocked"
        );
    }
}

#[test]
fn converter_output_read_is_bounded_even_for_sparse_files() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("output.png");
    fs::write(&path, b"small output").unwrap();
    assert_eq!(bounded_output(&path).unwrap(), b"small output");
    fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_len(images::MAX_IMAGE_SOURCE_BYTES + 1)
        .unwrap();
    assert!(
        bounded_output(&path)
            .unwrap_err()
            .to_string()
            .contains("64 MiB")
    );
}

#[test]
fn authorized_sources_still_enforce_confinement_and_size_before_conversion() {
    let (dir, ws) = crate::tools::testkit::workspace();
    let config = crate::config::types::Config::default();
    let ctx = ToolContext {
        workspace: &ws,
        config: &config,
        confirm: Some(&|_| true),
        mutation_authorizer: Some(&|tool, paths, outside| {
            assert_eq!(tool, "read");
            assert!(paths.is_empty() && outside);
            Ok(())
        }),
    };
    let path = dir.path().join("oversized.mp4");
    fs::File::create(path)
        .unwrap()
        .set_len(source::MAX_SOURCE + 1)
        .unwrap();
    let output = crate::tools::read_with_context(
        &ctx,
        &json!({"path":"oversized.mp4"}),
        &AtomicBool::new(false),
        4096,
    );
    assert!(
        output.is_error && output.text.contains("64 MiB"),
        "{}",
        output.text
    );
    let outside = tempfile::tempdir().unwrap();
    let output = crate::tools::read_with_context(
        &ctx,
        &json!({"path":outside.path().join("a.mp4")}),
        &AtomicBool::new(false),
        4096,
    );
    assert!(
        output.is_error && !output.text.contains("ffprobe"),
        "{}",
        output.text
    );
}

#[test]
fn captured_source_revision_is_attached_without_replacing_pixels() {
    let png = rasterize_svg(br#"<svg xmlns="http://www.w3.org/2000/svg" width="1" height="1"/>"#)
        .unwrap();
    let output = derived(
        "Rendered page".into(),
        &png,
        Origin {
            source: "source.pdf",
            location: Location::Page { number: 1 },
            method: Method::Render,
            producer: "test",
            limitations: &[],
        },
    )
    .unwrap();
    let artifact = output.data.as_ref().unwrap()["artifact"].clone();
    let captured = source::snapshot(b"exact captured source bytes").unwrap();
    let output = with_snapshot(output, captured.clone()).unwrap();
    assert_eq!(output.data.as_ref().unwrap()["artifact"], artifact);
    let evidence = output.evidence().unwrap().unwrap();
    assert_eq!(evidence.items[0].context.snapshot, Some(captured));
    assert_eq!(evidence.items[0].location, Location::Page { number: 1 });
}
