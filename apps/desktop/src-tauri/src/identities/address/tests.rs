use super::*;

#[test]
fn addresses_choose_the_longest_unique_name_or_exact_braced_name() {
    let names = [
        ("short", "Atlas"),
        ("long", "Atlas Smith"),
        ("accent", "Émile"),
    ];
    let find = |text, braces| resolve(text, braces, names.into_iter());
    assert_eq!(find("ATLAS, review this", true), Some("short"));
    assert_eq!(find("atlas   smith: review this", false), Some("long"));
    assert_eq!(find("{Atlas} Smith asked for review", true), Some("short"));
    assert_eq!(find("{atlas smith} review", true), Some("long"));
    assert_eq!(find("émile, review", false), Some("accent"));
    for text in [
        "AtlasBot check",
        "Atlas@example.org",
        "Atlas.example.org",
        "Unknown check",
        "{Atlas",
        "{Atlas}Bot",
    ] {
        assert_eq!(find(text, true), None, "{text}");
    }
    let duplicates = [
        ("short", "Atlas"),
        ("first", "Atlas Smith"),
        ("second", "ATLAS SMITH"),
    ];
    assert_eq!(
        resolve("Atlas Smith please", false, duplicates.into_iter()),
        None
    );
    assert_eq!(
        resolve("{Atlas Smith} please", true, duplicates.into_iter()),
        None
    );
}
