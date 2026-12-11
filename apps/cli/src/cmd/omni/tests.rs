use super::*;

#[test]
fn omni_start_is_offline_and_binds_only_the_selected_loopback_socket() {
    let server = Path::new("llama-server");
    assert!(server_command(server, "http://0.0.0.0:8000").is_err());
    for (url, host) in [
        ("http://127.0.0.1:8090", "127.0.0.1"),
        ("http://[::1]:8090", "::1"),
    ] {
        let cmd = server_command(server, url).unwrap();
        let args: Vec<_> = cmd.get_args().map(|s| s.to_str().unwrap()).collect();
        assert!(args.contains(&"--offline"));
        assert!(args.windows(2).any(|p| p == ["--host", host]));
        assert!(args.windows(2).any(|p| p == ["--port", "8090"]));
    }
}
