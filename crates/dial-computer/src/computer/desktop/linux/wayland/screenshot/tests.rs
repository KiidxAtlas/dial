use super::*;

#[test]
fn portal_png_supplies_pixels_but_non_images_and_large_files_are_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("portal.png");
    let image = RgbaImage::from_pixel(2, 3, image::Rgba([1, 2, 3, 255]));
    image.save(&path).unwrap();
    assert_eq!(load_image(&path).unwrap(), image);
    std::fs::write(&path, b"not a PNG").unwrap();
    assert!(load_image(&path).is_err());
    OpenOptions::new()
        .write(true)
        .open(&path)
        .unwrap()
        .set_len(64 * 1024 * 1024 + 1)
        .unwrap();
    assert!(load_image(&path).unwrap_err().message.contains("64 MiB"));
}

#[test]
fn portal_uris_are_decoded_and_must_name_a_local_file() {
    assert_eq!(
        local_path("file:///home/me/Screenshot%20from%201.png").unwrap(),
        Path::new("/home/me/Screenshot from 1.png")
    );
    for uri in [
        "https://example.com/a.png",
        "file://other-host/a.png",
        "a.png",
    ] {
        assert!(local_path(uri).is_err(), "{uri}");
    }
}
