use super::super::{Embedder, LocalEmbedder};
use super::*;

fn home() -> tempfile::TempDir {
    tempfile::tempdir_in("/private/tmp").unwrap()
}

#[test]
fn sharing_is_scoped_to_runtime_artifact_and_home() {
    let home = home();
    let path = |python: &str, model, stamp| {
        socket_path(home.path(), Path::new(python), model, stamp).unwrap()
    };
    let base = path("/python", "model", "1");
    assert_ne!(base, path("/python2", "model", "1"));
    assert_ne!(base, path("/python", "other", "1"));
    assert_ne!(base, path("/python", "model", "2"));
    assert_ne!(
        Some(base),
        socket_path(
            &home.path().join("other"),
            Path::new("/python"),
            "model",
            "1"
        )
    );
    assert!(socket_path(Path::new("relative"), Path::new("/p"), "m", "s").is_none());
    assert!(
        socket_path(
            &home.path().join("x".repeat(110)),
            Path::new("/p"),
            "m",
            "s"
        )
        .is_none()
    );
}

#[test]
fn owner_election_recovers_stale_socket_and_does_not_replace_files() {
    let home = home();
    let path = home.path().join("worker");
    let worker = Arc::new(Mutex::new(Worker::default()));
    let cancel = AtomicBool::new(false);
    let choose = || {
        elect(
            &path,
            &worker,
            Instant::now() + Duration::from_secs(1),
            &cancel,
        )
    };
    drop(UnixListener::bind(&path).unwrap());
    let Role::Owner(owner) = choose().unwrap() else {
        panic!("expected owner")
    };
    assert!(matches!(choose().unwrap(), Role::Client(_)));
    drop(owner);
    assert!(!path.exists());
    assert!(matches!(choose().unwrap(), Role::Owner(_)));
    fs::write(&path, b"keep").unwrap();
    assert!(choose().is_err());
    assert_eq!(fs::read(&path).unwrap(), b"keep");
}

#[test]
fn ipc_rejects_bad_frames_and_cancelled_reads() {
    let (mut client, mut peer) = UnixStream::pair().unwrap();
    configure(&client).unwrap();
    let deadline = Instant::now() + Duration::from_secs(1);
    let cancel = AtomicBool::new(false);
    peer.write_all(&u32::MAX.to_be_bytes()).unwrap();
    assert!(exchange(&mut client, vec![], false, deadline, &cancel).is_err());
    cancel.store(true, Ordering::Relaxed);
    assert!(exchange(&mut client, vec![], false, deadline, &cancel).is_err());
}

#[test]
fn short_recall_cannot_pin_an_unstarted_owner() {
    let home = home();
    let mut local = LocalEmbedder::new(
        "model".into(),
        "/unused/python".into(),
        home.path().into(),
        10,
    );
    assert!(
        local
            .embed_within(&["test".into()], Duration::from_millis(200))
            .is_err()
    );
    assert!(!local.socket.unwrap().exists());
    assert!(local.worker.lock().owner.is_none());
}

#[test]
#[ignore = "requires installed local MLX weights and Python; starts a disposable supervised worker"]
fn live_shared_embedding() {
    let child = std::env::var_os("DIAL_TEST_MLX_CHILD_HOME");
    let home = home();
    let dir = child
        .as_ref()
        .map(PathBuf::from)
        .unwrap_or_else(|| home.path().into());
    let mut local = LocalEmbedder::new(
        std::env::var("DIAL_TEST_MLX_MODEL").unwrap(),
        std::env::var_os("DIAL_TEST_MLX_PYTHON").unwrap().into(),
        dir.clone(),
        60,
    );
    let inputs = [
        "when should a backup be taken?".to_owned(),
        "nightly snapshots".to_owned(),
    ];
    let start = Instant::now();
    let vectors = local.embed(&inputs).unwrap();
    assert_eq!(vectors.len(), 2);
    assert_ne!(vectors[0], vectors[1]);
    eprintln!(
        "owner={} dimension={} elapsed={:?}",
        child.is_none(),
        vectors[0].len(),
        start.elapsed()
    );
    if child.is_some() {
        assert!(local.worker.lock().server.is_none());
        let reference: Vec<Vec<f32>> =
            serde_json::from_slice(&fs::read(dir.join("expected")).unwrap()).unwrap();
        assert_eq!(vectors, reference);
        return;
    }
    assert!(local.worker.lock().owner.is_some());
    fs::write(dir.join("expected"), serde_json::to_vec(&vectors).unwrap()).unwrap();
    let children: Vec<_> = (0..2)
        .map(|_| {
            std::process::Command::new(std::env::current_exe().unwrap())
                .args(["live_shared_embedding", "--ignored", "--nocapture"])
                .env("DIAL_TEST_MLX_CHILD_HOME", &dir)
                .spawn()
                .unwrap()
        })
        .collect();
    for mut child in children {
        assert!(child.wait().unwrap().success());
    }
    let socket = local.socket.clone().unwrap();
    drop(local);
    assert!(!socket.exists());
}
