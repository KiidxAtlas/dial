use super::*;

#[test]
fn sherpa_uses_normal_windows_drive_and_unc_paths() {
    for (input, expected) in [
        (
            r"\\?\C:\Dial data\espeak-ng-data",
            r"C:\Dial data\espeak-ng-data",
        ),
        (r"\\?\UNC\server\share\model", r"\\server\share\model"),
        (r"D:\model", r"D:\model"),
        (r"\\?\Volume{guid}\model", r"\\?\Volume{guid}\model"),
    ] {
        assert_eq!(windows_sherpa_path(input), expected);
    }
}

#[test]
fn installation_requires_all_espeak_data_files() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let data = ["phontab", "phonindex", "phondata", "intonations", "en_dict"]
        .map(|name| root.join(ESPEAK).join(name));
    for path in [MODEL, VOICES, TOKENS, LIBRARY]
        .map(|part| root.join(part))
        .iter()
        .chain(&data)
    {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, b"present").unwrap();
    }
    assert!(complete(root));
    for path in data {
        std::fs::write(&path, []).unwrap();
        assert!(!complete(root), "{} must not be empty", path.display());
        std::fs::write(path, b"present").unwrap();
    }
}
