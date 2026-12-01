mod common;

use common::{MARK_FLOOR, TEXT_FLOOR, contrast, luminance, painted, shipped};
use config::{ChromeColors, ChromeOverrides, Colors, Variant, bundled, chrome_colors, parse_theme};

fn theme(name: &str, variant: Variant) -> Colors {
    let (partial, problems) = parse_theme(bundled(name).unwrap());
    assert!(problems.is_empty(), "{name}: {problems:?}");
    let config = partial.resolve(variant);
    assert_eq!(config.variant, variant, "{name}");
    config.colors
}

fn overridden(over: ChromeOverrides) -> ChromeColors {
    let mut c = shipped();
    c.chrome = over;
    chrome_colors(&c)
}

fn channels(color: u32) -> [i32; 3] {
    [16, 8, 0].map(|shift| ((color >> shift) & 0xff) as i32)
}

fn apart(a: u32, b: u32) -> i32 {
    let (a, b) = (channels(a), channels(b));
    (0..3).map(|i| (a[i] - b[i]).abs()).max().unwrap()
}

#[test]
fn the_shipped_look_derives_exactly_these_colours() {
    assert_eq!(
        chrome_colors(&shipped()),
        ChromeColors {
            background: 0x001a_2f38,
            row_active: 0x0026_4b5c,
            row_hover: 0x0021_404d,
            accent: 0x005d_c5f8,
            accent_active: 0x005d_c5f8,
            title_active: 0x00ff_ffff,
            title: 0x00cf_ecf7,
            tip_title: 0x00ff_ffff,
            muted: 0x0077_909a,
            muted_active: 0x0080_97a0,
            button_text: 0x00a8_c3ce,
            divider: 0x002d_596e,
            close_hover: 0x00b3_4349,
            close_text: 0x00ff_ffff,
            danger: 0x00ff_585c,
            header_focused: 0x0026_4b5c,
            header_idle: 0x001a_2f38,
            header_text: 0x00cf_ecf7,
            header_text_idle: 0x0077_909a,
        }
    );
}

#[test]
fn the_shipped_look_stays_within_a_few_levels_of_the_constants_it_replaced() {
    let c = chrome_colors(&shipped());
    for (role, derived, was) in [
        ("background", c.background, 0x001a_2f38),
        ("row_active", c.row_active, 0x0027_4a5c),
        ("row_hover", c.row_hover, 0x0021_404e),
        ("accent", c.accent, 0x005d_c5f8),
        ("title_active", c.title_active, 0x00ff_ffff),
        ("title", c.title, 0x00cf_ecf7),
        ("muted", c.muted, 0x0078_8f99),
        ("button_text", c.button_text, 0x00a9_c3cc),
        ("divider", c.divider, 0x0031_5a6d),
        ("close_hover", c.close_hover, 0x00b3_4a4a),
        ("header_focused", c.header_focused, 0x0027_4a5c),
        ("header_idle", c.header_idle, 0x001a_2f38),
        ("header_text", c.header_text, 0x00cf_ecf7),
        ("header_text_idle", c.header_text_idle, 0x0078_8f99),
    ] {
        let off = apart(derived, was);
        assert!(
            off <= 8,
            "{role} is {derived:06x}, {off} levels from {was:06x}"
        );
    }
}

#[test]
fn a_light_theme_gets_a_light_sidebar_and_dark_ink() {
    let colors = theme("solarized-light", Variant::Light);
    let c = chrome_colors(&colors);
    for (role, surface) in [
        ("background", c.background),
        ("row_hover", c.row_hover),
        ("row_active", c.row_active),
        ("header_focused", c.header_focused),
        ("header_idle", c.header_idle),
    ] {
        assert!(luminance(surface) > 0.6, "{role} is {surface:06x}");
    }
    for (role, ink) in [
        ("title", c.title),
        ("title_active", c.title_active),
        ("muted", c.muted),
        ("button_text", c.button_text),
        ("header_text", c.header_text),
        ("header_text_idle", c.header_text_idle),
        ("accent", c.accent),
    ] {
        assert!(luminance(ink) < 0.25, "{role} is {ink:06x}");
    }
    assert!(
        luminance(c.background) < luminance(colors.background),
        "the sidebar is set off from the terminal towards the foreground"
    );
}

#[test]
fn the_sidebar_is_set_off_from_a_dark_terminal_by_going_lighter() {
    let colors = shipped();
    let c = chrome_colors(&colors);
    assert!(luminance(c.background) > luminance(colors.background));
    assert!(luminance(c.row_hover) > luminance(c.background));
    assert!(luminance(c.row_active) > luminance(c.row_hover));
}

#[test]
fn a_bright_slot_that_is_a_grey_is_not_taken_for_the_accent() {
    let colors = theme("solarized-dark", Variant::Dark);
    assert_eq!(colors.palette[12], 0x0083_9496, "the fixture's grey");
    assert_eq!(chrome_colors(&colors).accent, 0x0026_8bd2);
}

#[test]
fn a_slot_holding_another_hue_is_passed_over() {
    let colors = theme("paper-color-dark", Variant::Dark);
    assert_eq!(colors.palette[12], 0x00ff_af00, "an orange bright blue");
    assert_eq!(colors.palette[9], 0x005f_af5f, "a green bright red");
    let c = chrome_colors(&colors);
    assert_eq!(c.accent, 0x005f_afd7);
    let [r, g, b] = channels(c.close_hover);
    assert!(r > g && r > b, "the close tint is {:06x}", c.close_hover);
}

#[test]
fn a_theme_with_no_hue_at_all_still_gets_its_marks() {
    let colors = theme("electrophoretic", Variant::Light);
    let c = chrome_colors(&colors);
    for (role, mark, surfaces) in [
        ("accent", c.accent, [c.background, c.row_hover]),
        (
            "active accent",
            c.accent_active,
            [c.row_active, c.row_active],
        ),
        ("path", c.muted, [c.background, c.row_hover]),
        ("active path", c.muted_active, [c.row_active, c.row_active]),
    ] {
        for surface in surfaces {
            let ratio = contrast(mark, surface);
            assert!(ratio >= MARK_FLOOR, "{role} {mark:06x} is {ratio:.2}:1");
        }
    }
}

#[test]
fn a_foreground_too_faint_for_the_sidebar_is_pushed_until_it_reads() {
    let mut colors = shipped();
    colors.foreground = 0x0077_7777;
    colors.background = 0x0066_6666;
    assert!(contrast(colors.foreground, colors.background) < 1.5);
    let c = chrome_colors(&colors);
    assert_ne!(c.title, colors.foreground);
    for (what, ink, surface, floor) in painted(&c) {
        let ratio = contrast(ink, surface);
        assert!(
            ratio >= floor,
            "{what} {ink:06x} on {surface:06x} is {ratio:.2}:1"
        );
    }
}

#[test]
fn an_ink_that_already_reads_is_left_alone() {
    let colors = shipped();
    let c = chrome_colors(&colors);
    assert!(contrast(colors.foreground, c.row_hover) >= TEXT_FLOOR);
    assert_eq!(c.title, colors.foreground);
    assert_eq!(c.accent, colors.palette[12]);
}

#[test]
fn every_override_is_painted_exactly_as_written() {
    let c = overridden(ChromeOverrides {
        sidebar_background: Some(0x0010_1010),
        sidebar_text: Some(0x0010_1011),
        sidebar_muted: Some(0x0010_1012),
        sidebar_accent: Some(0x0010_1013),
        sidebar_active: Some(0x0010_1014),
        header_focused: Some(0x0010_1015),
        header_idle: Some(0x0010_1016),
    });
    assert_eq!(c.background, 0x0010_1010);
    assert_eq!(c.title, 0x0010_1011);
    assert_eq!(c.muted, 0x0010_1012);
    assert_eq!(c.accent, 0x0010_1013);
    assert_eq!(c.row_active, 0x0010_1014);
    assert_eq!(c.header_focused, 0x0010_1015);
    assert_eq!(c.header_idle, 0x0010_1016);
}

#[test]
fn an_override_left_out_keeps_the_derived_colour() {
    let plain = chrome_colors(&shipped());
    let c = overridden(ChromeOverrides {
        header_idle: Some(0x0000_0000),
        ..Default::default()
    });
    assert_eq!(
        c,
        ChromeColors {
            header_idle: 0x0000_0000,
            ..plain
        }
    );
}

#[test]
fn the_headers_follow_the_sidebar_until_they_are_named() {
    let c = overridden(ChromeOverrides {
        sidebar_background: Some(0x0020_1000),
        sidebar_active: Some(0x0050_3000),
        ..Default::default()
    });
    assert_eq!(c.header_idle, 0x0020_1000);
    assert_eq!(c.header_focused, 0x0050_3000);

    let c = overridden(ChromeOverrides {
        sidebar_background: Some(0x0020_1000),
        sidebar_active: Some(0x0050_3000),
        header_focused: Some(0x0000_3050),
        header_idle: Some(0x0000_1020),
        ..Default::default()
    });
    assert_eq!(c.header_idle, 0x0000_1020);
    assert_eq!(c.header_focused, 0x0000_3050);
    assert_eq!(c.background, 0x0020_1000);
    assert_eq!(c.row_active, 0x0050_3000);
}

#[test]
fn the_accent_tints_the_rows_and_the_divider() {
    let plain = chrome_colors(&shipped());
    let c = overridden(ChromeOverrides {
        sidebar_accent: Some(0x00ff_0000),
        ..Default::default()
    });
    assert_eq!(c.background, plain.background);
    for (role, tinted, was) in [
        ("row_active", c.row_active, plain.row_active),
        ("row_hover", c.row_hover, plain.row_hover),
        ("divider", c.divider, plain.divider),
    ] {
        let ([r, _, b], [was_r, _, was_b]) = (channels(tinted), channels(was));
        assert!(
            r > was_r && b < was_b,
            "{role} is {tinted:06x}, was {was:06x}"
        );
    }
}

#[test]
fn the_text_override_reaches_every_title() {
    let c = overridden(ChromeOverrides {
        sidebar_text: Some(0x00ff_cc00),
        ..Default::default()
    });
    assert!(contrast(0x00ff_cc00, c.row_active) >= TEXT_FLOOR);
    assert_eq!(c.title_active, 0x00ff_cc00);
    assert_eq!(c.header_text, 0x00ff_cc00);
    let plain = chrome_colors(&shipped());
    assert!(channels(c.muted)[2] < channels(plain.muted)[2] - 40);
    assert!(channels(c.button_text)[2] < channels(plain.button_text)[2] - 40);
}

#[test]
fn the_muted_override_reaches_the_idle_header() {
    let c = overridden(ChromeOverrides {
        sidebar_muted: Some(0x0099_aa00),
        ..Default::default()
    });
    assert!(contrast(0x0099_aa00, c.header_idle) >= MARK_FLOOR);
    assert_eq!(c.header_text_idle, 0x0099_aa00);
}

#[test]
fn ink_derived_over_an_overridden_surface_still_reads() {
    for over in [
        ChromeOverrides {
            sidebar_background: Some(0x00f0_f0f0),
            ..Default::default()
        },
        ChromeOverrides {
            header_focused: Some(0x00ee_eeee),
            header_idle: Some(0x00ff_ffff),
            ..Default::default()
        },
        ChromeOverrides {
            sidebar_active: Some(0x0000_0000),
            ..Default::default()
        },
        // A light active row on a dark theme: no one ink reads on it and on
        // the resting rows, so every role painted on a row needs its own.
        ChromeOverrides {
            sidebar_active: Some(0x00e0_e0e0),
            ..Default::default()
        },
        ChromeOverrides {
            sidebar_active: Some(0x00c0_c0c0),
            ..Default::default()
        },
        ChromeOverrides {
            sidebar_active: Some(0x00ff_ffff),
            ..Default::default()
        },
    ] {
        let c = overridden(over);
        for (what, ink, surface, floor) in painted(&c) {
            let ratio = contrast(ink, surface);
            assert!(
                ratio >= floor,
                "{over:?}: {what} {ink:06x} on {surface:06x} is {ratio:.2}:1"
            );
        }
    }
}
