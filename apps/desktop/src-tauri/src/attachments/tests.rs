use super::*;

#[test]
fn preflight_refuses_directories_and_oversized_regular_files() {
    let dir = tempfile::tempdir().unwrap();
    assert!(validate_path(dir.path()).is_err());
    let path = dir.path().join("data.txt");
    let file = std::fs::File::create(&path).unwrap();
    assert!(validate_path(&path).is_ok());
    file.set_len(MAX_IMAGE_BYTES + 1).unwrap();
    assert!(validate_path(&path).unwrap_err().contains("64 MiB"));
}

#[test]
fn transcript_video_accepts_only_bounded_video_files() {
    let dir = tempfile::tempdir().unwrap();
    let clip = dir.path().join("clip.MP4");
    std::fs::write(&clip, b"test bytes").unwrap();
    assert_eq!(
        read_transcript_video(&clip).unwrap(),
        "data:video/mp4;base64,dGVzdCBieXRlcw=="
    );
    let copy = dir.path().join("copy.mp4");
    save_transcript_video(&clip, &copy).unwrap();
    assert_eq!(std::fs::read(&copy).unwrap(), b"test bytes");
    let text = dir.path().join("page.html");
    std::fs::write(&text, b"test bytes").unwrap();
    assert!(read_transcript_video(&text).is_err());
    assert!(save_transcript_video(&clip, &text).is_err());
    assert!(save_transcript_video(&text, &copy).is_err());
    let folder = dir.path().join("folder.mov");
    std::fs::create_dir(&folder).unwrap();
    assert!(read_transcript_video(&folder).is_err());
    std::fs::File::create(&clip)
        .unwrap()
        .set_len(MAX_TRANSCRIPT_VIDEO_BYTES + 1)
        .unwrap();
    assert!(read_transcript_video(&clip).unwrap_err().contains("32 MiB"));
    assert!(save_transcript_video(&clip, &copy).is_err());
    assert_eq!(std::fs::read(&copy).unwrap(), b"test bytes");
}

#[test]
fn only_supported_image_types_are_accepted() {
    assert_eq!(image_mime(Path::new("a/shot.PNG")), Some("image/png"));
    assert_eq!(image_mime(Path::new("b.jpeg")), Some("image/jpeg"));
    assert_eq!(image_mime(Path::new("c.webp")), Some("image/webp"));
    assert_eq!(image_mime(Path::new("notes.txt")), None);
    assert_eq!(image_mime(Path::new("png")), None);
}

#[test]
fn reading_an_image_gives_a_data_url_preview() {
    let dir = std::env::temp_dir().join(format!("dial-desktop-img-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let png = dir.join("dot.png");
    std::fs::write(&png, b"\x89PNG").unwrap();
    let image = read_image(&png).unwrap();
    assert_eq!(image.name, "dot.png");
    assert_eq!(image.path, png.to_string_lossy());
    assert_eq!(image.url, "data:image/png;base64,iVBORw==");

    let text = dir.join("notes.txt");
    std::fs::write(&text, b"hi").unwrap();
    assert!(read_image(&text).unwrap_err().contains("not a PNG"));
    assert!(
        read_image(&dir.join("gone.png"))
            .unwrap_err()
            .starts_with("Could not read gone.png")
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn saving_an_image_writes_its_bytes_under_a_matching_name() {
    let dir = std::env::temp_dir().join(format!("dial-desktop-save-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let png = b"\x89PNG\r\n\x1a\nrest";
    let data = STANDARD.encode(png);

    let target = dir.join("copy.png");
    save_image(&target, &data).unwrap();
    assert_eq!(std::fs::read(&target).unwrap(), png);
    // Saving again replaces the file (the dialog already asked).
    save_image(&target, &data).unwrap();

    let jpeg = STANDARD.encode(b"\xff\xd8\xffjpeg");
    save_image(&dir.join("photo.JPEG"), &jpeg).unwrap();

    assert!(
        save_image(&dir.join("wrong.jpg"), &data)
            .unwrap_err()
            .contains(".png")
    );
    assert!(
        save_image(&dir.join("notes.txt"), &data)
            .unwrap_err()
            .contains("needs a")
    );
    assert!(save_image(&dir.join("bad.png"), "not base64!").is_err());
    assert!(save_image(&dir.join("text.png"), &STANDARD.encode(b"hello")).is_err());
    assert!(!dir.join("wrong.jpg").exists() && !dir.join("bad.png").exists());
    // No temporary files are left behind.
    let leftovers = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with(".dial-save-"))
        .count();
    assert_eq!(leftovers, 0);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn image_paths_and_combined_count_are_checked_before_sending() {
    assert!(check_paths(&[], 0).is_ok());
    let dir = tempfile::tempdir().unwrap();
    let image = dir.path().join("b.png");
    std::fs::write(&image, b"\x89PNG").unwrap();
    let images = [image.to_string_lossy().into_owned()];
    assert!(check_paths(&images, MAX_IMAGES - 1).is_ok());
    assert!(
        check_paths(&images, MAX_IMAGES)
            .unwrap_err()
            .contains("at most")
    );
    std::fs::remove_file(&image).unwrap();
    assert!(check_paths(&images, 0).is_err());
    assert!(check_paths(&["/a/b.pdf".into()], 0).is_err());
}

#[test]
fn desktop_accepts_the_engine_source_size_boundary() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("screenshot.png");
    let file = std::fs::File::create(&path).unwrap();
    let engine_limit = 64 * 1024 * 1024;
    file.set_len(engine_limit + 1).unwrap();
    assert!(read_image(&path).is_err());
    file.set_len(engine_limit).unwrap();
    assert!(read_image(&path).is_ok());
}

#[test]
fn inline_image_staging_enforces_the_engine_source_size_boundary() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("pasted-images");
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    png.resize(MAX_IMAGE_BYTES as usize + 1, 0);
    let result = save_pasted(&target, &[STANDARD.encode(&png)]);
    assert!(matches!(result, Err(ref error) if error.contains("at most 64 MiB")));
    assert!(!target.exists() || std::fs::read_dir(&target).unwrap().next().is_none());

    png.pop();
    let paths = save_pasted(&target, &[STANDARD.encode(&png)]).unwrap();
    assert_eq!(std::fs::metadata(&paths[0]).unwrap().len(), MAX_IMAGE_BYTES);
}

#[test]
fn image_types_are_sniffed_from_their_bytes() {
    assert_eq!(sniff_extension(b"\x89PNG\r\n\x1a\nrest"), Some("png"));
    assert_eq!(sniff_extension(&[0xff, 0xd8, 0xff, 0xe0]), Some("jpg"));
    assert_eq!(sniff_extension(b"GIF89a.."), Some("gif"));
    assert_eq!(sniff_extension(b"RIFF\0\0\0\0WEBPVP8 "), Some("webp"));
    assert_eq!(sniff_extension(b"%PDF-1.7"), None);
    assert_eq!(sniff_extension(b""), None);
}

#[test]
fn a_large_pasted_image_becomes_a_private_file_with_the_same_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("pasted-images");
    // Larger than the engine's 1 MiB RPC limit once base64-encoded.
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    png.extend(std::iter::repeat_n(7u8, 2 * 1024 * 1024));
    let paths = save_pasted(&target, &[STANDARD.encode(&png)]).unwrap();
    assert_eq!(paths.len(), 1);
    let path = Path::new(&paths[0]);
    assert_eq!(path.parent(), Some(target.as_path()));
    assert_eq!(path.extension().and_then(|e| e.to_str()), Some("png"));
    assert_eq!(std::fs::read(path).unwrap(), png);
    assert!(
        image_mime(path).is_some(),
        "the engine accepts it as an image path"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(path), 0o600);
        assert_eq!(mode(&target), 0o700);
    }
}

#[test]
fn invalid_pasted_batches_leave_no_partial_attachments() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("pasted-images");
    assert!(save_pasted(&target, &[]).unwrap().is_empty());
    assert!(!target.exists());
    let png = STANDARD.encode(b"\x89PNG\r\n\x1a\nrest");
    let error = save_pasted(&target, &[png, STANDARD.encode(b"%PDF-1.7")]).unwrap_err();
    assert!(error.contains("not a PNG"));
    assert!(save_pasted(&target, &["not base64!".into()]).is_err());
    assert!(save_pasted(&target, &[String::new()]).is_err());
    assert!(std::fs::read_dir(&target).unwrap().next().is_none());
}

#[test]
fn only_old_pasted_files_are_pruned() {
    let dir = tempfile::tempdir().unwrap();
    let old = dir.path().join("pasted-old.png");
    let fresh = dir.path().join("pasted-new.png");
    let other = dir.path().join("keep.png");
    for p in [&old, &fresh, &other] {
        std::fs::write(p, b"x").unwrap();
    }
    let long_ago = std::time::SystemTime::now() - std::time::Duration::from_secs(30 * 24 * 3600);
    for p in [&old, &other] {
        std::fs::File::options()
            .write(true)
            .open(p)
            .unwrap()
            .set_modified(long_ago)
            .unwrap();
    }
    prune(dir.path(), PASTED_KEEP);
    assert!(!old.exists());
    assert!(fresh.exists());
    assert!(other.exists(), "only Dial's own pasted-* files are removed");
}
