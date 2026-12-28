use super::*;

/// A real RISC-V image built from `fixture/src/main.c` (which says how).
const IMAGE: &[u8] = include_bytes!("fixture/demo.elf");
const SOURCE: &str = include_str!("fixture/src/main.c");

fn project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let build = dir.path().join(".pio/build/demo");
    std::fs::create_dir_all(&build).unwrap();
    std::fs::create_dir_all(dir.path().join("src")).unwrap();
    std::fs::write(build.join("firmware.elf"), IMAGE).unwrap();
    std::fs::write(dir.path().join("src/main.c"), SOURCE).unwrap();
    dir
}

/// An ESP32-C3 panic at the load in `read_sensor`, returning just past the call in `app_main`.
fn panic(hash: &str) -> String {
    format!(
        "ready\nGuru Meditation Error: Core  0 panic'ed (Load access fault). Exception was unhandled.\n\n\
         Core  0 register dump:\n\
         MEPC    : 0x42000010  RA      : 0x42000028  SP      : 0x3fc8f0b0  GP      : 0x3fc8b200\n\
         MCAUSE  : 0x00000005  MTVAL   : 0x00000000\n\n\
         ELF file SHA256: {hash}\n\nRebooting...\nready\n"
    )
}

#[test]
fn a_panic_becomes_lines_of_the_project() {
    let dir = project();
    let report = explain(dir.path(), &find(&panic("86b5e14b4")).unwrap());
    assert_eq!(report.reason, "Load access fault");
    assert!(report.meaning.unwrap().contains("null"));
    let seen: Vec<_> = report
        .places
        .iter()
        .map(|p| {
            (
                p.function.as_deref(),
                p.file.as_deref(),
                p.line,
                p.in_project,
            )
        })
        .collect();
    assert_eq!(
        seen,
        [
            (Some("read_sensor"), Some("src/main.c"), Some(5), true),
            (Some("app_main"), Some("src/main.c"), Some(9), true),
        ]
    );
    assert_eq!(report.note, None);
    assert!(
        report
            .text()
            .contains("read_sensor at src/main.c:5  <- your code")
    );
}

#[test]
fn addresses_are_never_looked_up_in_other_firmware() {
    let dir = project();
    let report = explain(dir.path(), &find(&panic("0123456789")).unwrap());
    assert_eq!(report.note.as_deref(), Some(WRONG_IMAGE));
    assert!(report.places.iter().all(|p| p.function.is_none()));
    let unbuilt = tempfile::tempdir().unwrap();
    let report = explain(unbuilt.path(), &find(&panic("86b5e14b4")).unwrap());
    assert_eq!(report.note.as_deref(), Some(NO_IMAGE));
    assert_eq!(report.places[0].address.as_deref(), Some("0x42000010"));
    // Without a hash the lines are offered, but marked as unproven.
    let report = explain(dir.path(), &find(&panic("")).unwrap());
    assert_eq!(report.note.as_deref(), Some(UNCONFIRMED));
    assert_eq!(report.places[0].line, Some(5));
}

#[test]
fn reads_each_family_of_crash() {
    let shown = |text: &str| -> Vec<u64> {
        find(text)
            .unwrap()
            .addresses
            .iter()
            .map(|a| a.shown)
            .collect()
    };
    assert_eq!(
        shown(
            "Guru Meditation Error: Core  1 panic'ed (StoreProhibited). Exception was unhandled.\n\
             PC      : 0x400d1234  PS      : 0x00060730\n\
             Backtrace: 0x400d1231:0x3ffb2270 0x400d1300:0x3ffb2290 |<-CORRUPTED"
        ),
        [0x400d_1231, 0x400d_1300]
    );
    assert_eq!(
        shown("abort() was called at PC 0x42001234 on core 0"),
        [0x4200_1234]
    );
    assert_eq!(
        shown(
            ">>> ZEPHYR FATAL ERROR 0: CPU exception on CPU 0\n\
             r3/a4:  0x00000000 r12/ip:  0x00000000 r14/lr:  0x00000651\n\
             Faulting instruction address (r15/pc): 0x00000647"
        ),
        [0x650, 0x646]
    );
}

#[test]
fn names_the_source_that_scripts_and_rust_print_themselves() {
    let dir = project();
    std::fs::write(dir.path().join("main.py"), "x\n").unwrap();
    let trace = "Traceback (most recent call last):\n  File \"main.py\", line 9, in <module>\n  File \"main.py\", line 4, in read\nOSError: [Errno 19] ENODEV\n>>> ";
    let report = explain(dir.path(), &find(trace).unwrap());
    assert_eq!(report.reason, "OSError: [Errno 19] ENODEV");
    assert_eq!(
        (report.places[0].line, report.places[0].in_project),
        (Some(4), true)
    );
    let rust = find("panicked at src/main.rs:12:5:\nindex out of bounds").unwrap();
    assert_eq!(rust.named[0].line, Some(12));
}

#[test]
fn counts_restarts_and_ignores_healthy_output() {
    let looped = panic("86b5e14b4").repeat(3);
    let crash = find(&looped).unwrap();
    assert_eq!((crash.count, crash.addresses.len()), (3, 2));
    for healthy in [
        "",
        "temp=21 MEPC : 0x42000010\n",
        "I (30) boot: chip revision: v0.4\n",
    ] {
        assert_eq!(find(healthy), None, "{healthy}");
    }
}
