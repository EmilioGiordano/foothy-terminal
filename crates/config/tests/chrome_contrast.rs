//! WCAG contrast of the window chrome over every bundled theme.
//!
//! Run it for the numbers:
//!
//! ```sh
//! cargo test -p config --test chrome_contrast -- --nocapture
//! ```

mod common;

use common::{contrast, painted, shipped};
use config::{
    ChromeColors, Colors, Partial, PartialColors, SHELL_FLOOR, SHELL_TOKENS, Settings, Variant,
    bundled, bundled_names, chrome_colors, parse_theme, shell_inks,
};

/// One entry per non-empty colour section, with `initial-color-theme` cleared:
/// `variant_for` honours it over its argument.
fn pairs() -> Vec<(String, Colors)> {
    let mut out = vec![("shipped".to_string(), shipped())];
    for name in bundled_names() {
        let (theme, problems) = parse_theme(bundled(name).unwrap());
        assert!(problems.is_empty(), "{name}: {problems:?}");
        for (variant, colors) in [(Variant::Dark, &theme.dark), (Variant::Light, &theme.light)] {
            if colors.is_empty() {
                continue;
            }
            let (dark, light) = match variant {
                Variant::Dark => (colors.clone(), PartialColors::default()),
                Variant::Light => (PartialColors::default(), colors.clone()),
            };
            let one = Partial {
                settings: Settings::default(),
                dark,
                light,
                tab_icons: Default::default(),
            };
            let config = one.resolve(variant);
            assert_eq!(config.variant, variant, "{name}");
            out.push((format!("{name} {variant:?}").to_lowercase(), config.colors));
        }
    }
    out
}

fn line(name: &str, c: &ChromeColors) -> String {
    format!(
        "  {name:<34} bg {:06x} active {:06x} hover {:06x} accent {:06x} title {:06x}/{:06x} muted {:06x} button {:06x} divider {:06x} close {:06x}/{:06x} header {:06x}/{:06x} idle {:06x}/{:06x} tip {:06x} active-ink {:06x}/{:06x}",
        c.background,
        c.row_active,
        c.row_hover,
        c.accent,
        c.title_active,
        c.title,
        c.muted,
        c.button_text,
        c.divider,
        c.close_text,
        c.close_hover,
        c.header_text,
        c.header_focused,
        c.header_text_idle,
        c.header_idle,
        c.tip_title,
        c.accent_active,
        c.muted_active,
    )
}

#[test]
fn every_ink_clears_its_floor_over_every_bundled_theme() {
    let pairs = pairs();
    assert!(
        pairs.len() >= 90,
        "only {} theme variants swept: the sweep proves little if the catalogue shrank",
        pairs.len()
    );
    println!();
    for (name, colors) in &pairs {
        let chrome = chrome_colors(colors);
        println!("{}", line(name, &chrome));
        for (what, ink, surface, floor) in painted(&chrome) {
            let ratio = contrast(ink, surface);
            assert!(
                ratio >= floor,
                "{name}: {what} {ink:06x} on {surface:06x} is {ratio:.2}:1, under {floor}:1"
            );
        }
    }
    println!();
}

#[test]
fn every_shell_token_clears_its_floor_over_every_bundled_theme() {
    // Everything below measures against SHELL_FLOOR, so lowering it would
    // lower the bar and the evidence together.
    assert_eq!(SHELL_FLOOR, 4.5, "the shell floor is the text floor");
    let pairs = pairs();
    assert!(
        pairs.len() >= 90,
        "only {} theme variants swept: the sweep proves little if the catalogue shrank",
        pairs.len()
    );
    println!();
    let mut raised = 0usize;
    let mut untouched = 0usize;
    let mut worst = (f64::INFINITY, String::new());
    for (name, colors) in &pairs {
        let inks = shell_inks(colors);
        let mut shown = String::new();
        for (key, ink) in &inks {
            let ratio = contrast(*ink, colors.background);
            assert!(
                ratio >= SHELL_FLOOR,
                "{name}: {key} raised to {ink:06x} is {ratio:.2}:1, under {SHELL_FLOOR}:1"
            );
            let slot = SHELL_TOKENS
                .iter()
                .find(|(k, _)| k == key)
                .expect("a key")
                .1;
            let was = contrast(colors.palette[slot], colors.background);
            shown += &format!(" {key} {was:.2}->{ratio:.2}");
        }
        if !shown.is_empty() {
            println!("  {name:<34}{shown}");
        }
        for (key, slot) in SHELL_TOKENS {
            let default = colors.palette[slot];
            let ratio = contrast(default, colors.background);
            if inks.iter().any(|(k, _)| *k == key) {
                raised += 1;
                if ratio < worst.0 {
                    worst = (ratio, format!("{name} {key} {default:06x}"));
                }
            } else {
                untouched += 1;
                assert!(
                    ratio >= SHELL_FLOOR,
                    "{name}: {key} left at {default:06x}, {ratio:.2}:1, under {SHELL_FLOOR}:1"
                );
            }
        }
    }
    println!(
        "  {raised} of {} token inks raised, {untouched} already readable; worst was {} at {:.2}:1\n",
        raised + untouched,
        worst.1,
        worst.0
    );
}

#[test]
fn contrast_matches_the_wcag_extremes() {
    assert!((contrast(0x00ff_ffff, 0x0000_0000) - 21.0).abs() < 0.01);
    assert!((contrast(0x0012_3456, 0x0012_3456) - 1.0).abs() < 1e-9);
}
