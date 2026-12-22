use super::Fingerprint;

fn fingerprint(text: &str, revision: [u64; 3], inputs: Vec<Option<u8>>) -> Fingerprint<u8> {
    Fingerprint::new(&[text.to_owned()], revision, inputs)
}

#[test]
fn a_repair_stalls_only_when_nothing_a_rerun_reads_moved() {
    let declared = || vec![Some(7)];
    // Every case starts at effect epoch 1 with the diagnosis "a".
    for (label, before, diagnosis, epoch, after, stalled) in [
        ("nothing moved", declared(), "a", 1, declared(), true),
        // The effect epoch moved, but the declared inputs read the same bytes afterwards.
        (
            "no-op or reverted edit",
            declared(),
            "a",
            2,
            declared(),
            true,
        ),
        (
            "changed declared input",
            declared(),
            "a",
            2,
            vec![Some(8)],
            false,
        ),
        (
            "undeclared input, same epoch",
            vec![None],
            "a",
            1,
            vec![None],
            true,
        ),
        (
            "undeclared input, later epoch",
            vec![None],
            "a",
            2,
            vec![None],
            false,
        ),
        ("no checks, later epoch", vec![], "a", 2, vec![], false),
        ("different diagnosis", declared(), "b", 1, declared(), false),
        (
            "different check set",
            declared(),
            "a",
            1,
            vec![Some(7), Some(7)],
            false,
        ),
    ] {
        let before = fingerprint("test failed: a", [1, 0, 0], before);
        let after = fingerprint(&format!("test failed: {diagnosis}"), [epoch, 0, 0], after);
        assert_eq!(before.repeats(&after), stalled, "{label}");
    }
}

#[test]
fn diagnosis_key_is_stable_and_distinguishes_diagnoses() {
    let a = fingerprint("x", [0, 0, 0], vec![Some(1)]);
    let same = fingerprint("x", [5, 5, 5], vec![Some(2)]);
    let b = fingerprint("y", [0, 0, 0], vec![Some(1)]);
    assert_eq!(a.key(), same.key());
    assert_ne!(a.key(), b.key());
    assert_eq!(a.key().len(), 16);
}
