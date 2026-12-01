#![allow(dead_code)]

use config::{ChromeColors, Colors, Config};

pub const TEXT_FLOOR: f64 = 4.5;
pub const MARK_FLOOR: f64 = 3.0;

pub fn luminance(color: u32) -> f64 {
    let channel = |shift: u32| {
        let v = ((color >> shift) & 0xff) as f64 / 255.0;
        if v <= 0.03928 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * channel(16) + 0.7152 * channel(8) + 0.0722 * channel(0)
}

pub fn contrast(a: u32, b: u32) -> f64 {
    let (a, b) = (luminance(a), luminance(b));
    let (hi, lo) = if a > b { (a, b) } else { (b, a) };
    (hi + 0.05) / (lo + 0.05)
}

/// platform-win's `FG` and `BG`, which this crate cannot name.
pub fn shipped() -> Colors {
    let mut c = Config::default().colors;
    c.foreground = 0x00cf_ecf7;
    c.background = 0x0016_2a33;
    c
}

pub fn painted(c: &ChromeColors) -> Vec<(&'static str, u32, u32, f64)> {
    let mut out = vec![
        ("the title", c.title, c.background, TEXT_FLOOR),
        ("the title", c.title, c.row_hover, TEXT_FLOOR),
        ("the active title", c.title_active, c.row_active, TEXT_FLOOR),
        ("the tooltip title", c.tip_title, c.background, TEXT_FLOOR),
        ("a button", c.button_text, c.background, TEXT_FLOOR),
        ("a button", c.button_text, c.row_hover, TEXT_FLOOR),
        ("the hovered x", c.close_text, c.close_hover, TEXT_FLOOR),
        ("the danger button", c.danger, c.background, TEXT_FLOOR),
        (
            "the focused header",
            c.header_text,
            c.header_focused,
            TEXT_FLOOR,
        ),
        (
            "an idle header",
            c.header_text_idle,
            c.header_idle,
            MARK_FLOOR,
        ),
    ];
    for surface in [c.background, c.row_hover] {
        out.push(("the path", c.muted, surface, MARK_FLOOR));
        out.push(("the accent", c.accent, surface, MARK_FLOOR));
    }
    out.push(("the active path", c.muted_active, c.row_active, MARK_FLOOR));
    out.push((
        "the active accent",
        c.accent_active,
        c.row_active,
        MARK_FLOOR,
    ));
    out
}
