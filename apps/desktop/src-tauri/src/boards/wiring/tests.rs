use super::*;

fn wire(part: &str, pin: &str) -> Wire {
    Wire {
        part: part.into(),
        pin: pin.into(),
        via: None,
    }
}

fn check(board: &str, wires: &[(&str, &str)]) -> Result<Plan, String> {
    let wires = wires.iter().map(|(part, pin)| wire(part, pin)).collect();
    plan(guide(board).unwrap(), "Test", wires, Vec::new())
}

#[test]
fn good_wiring_uses_the_ids_the_panel_draws() {
    let good = check(
        "ESP32-C6",
        &[
            ("VCC", "3v3"),
            ("GND", "gnd"),
            ("SDA", "23"),
            ("SCL", "GPIO22"),
        ],
    )
    .unwrap();
    let pins: Vec<_> = good.wires.iter().map(|w| w.pin.as_str()).collect();
    assert_eq!(pins, ["3V3", "GND", "GPIO23", "GPIO22"]);
    assert_eq!((good.board.as_str(), good.warnings.len()), ("esp32c6", 0));
}

#[test]
fn wiring_that_cannot_work_is_refused() {
    assert!(
        check("esp32", &[("LED", "GPIO6")])
            .unwrap_err()
            .contains("flash")
    );
    assert!(
        check("esp32c6", &[("LED", "GPIO12")])
            .unwrap_err()
            .contains("USB")
    );
    assert!(
        check("pico", &[("LED", "GP23")])
            .unwrap_err()
            .contains("no pin")
    );
    assert!(check("pico", &[]).is_err());
    assert!(check("pico", &[(" ", "GP1")]).is_err());
    assert!(guide("toaster").err().unwrap().contains("esp32c6"));
}

#[test]
fn risky_wiring_is_drawn_with_warnings() {
    let warnings = |board: &str, wires: &[(&str, &str)]| check(board, wires).unwrap().warnings;
    let strap = warnings("esp32c6", &[("Button", "GPIO9"), ("Button", "GND")]);
    assert!(
        strap.len() == 1 && strap[0].contains("boot mode"),
        "{strap:?}"
    );
    let five = warnings("pico", &[("HC-SR04 VCC", "VBUS"), ("GND", "GND")]);
    assert!(
        five.len() == 1 && five[0].contains("level shifter"),
        "{five:?}"
    );
    // The second 5 V pin of a header is the same supply.
    let second = warnings(
        "esp32c3-devkitm",
        &[("HC-SR04 VCC", "5V_2"), ("GND", "GND")],
    );
    assert!(
        second.len() == 1 && second[0].contains("level shifter"),
        "{second:?}"
    );
    let floating = warnings("uno", &[("LED", "D9"), ("Buzzer", "D9")]);
    assert!(floating[0].contains("2 connections") && floating[1].contains("ground"));
    // A short guide cannot say that a pin does not exist.
    let short = warnings("feather-rp2040", &[("LED", "D13"), ("LED", "GND")]);
    assert!(short.len() == 1 && short[0].contains("pinout"));
}
