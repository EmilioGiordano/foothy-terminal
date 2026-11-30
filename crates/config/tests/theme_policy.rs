use config::{ChipStyle, PartialColors, Settings, Variant, bundled, into_variant, parse_theme};

#[test]
fn a_theme_contributes_colours_the_variant_and_the_chip_style_and_nothing_else() {
    let (p, problems) = parse_theme(
        "[main]\ninitial-color-theme=light\nprompt-style=inverse\npaste-warning=no\nprompt=no\nfont=C:\\evil.ttf\nblink=1\nalpha=0\nfont-size=50\npad=40\ntheme=nord\nworking-directory=C:\\evil\nrestore-session=no\n[colors-dark]\nbackground=111111\n[colors-light]\nbackground=eeeeee\n",
    );
    assert!(problems.is_empty(), "{problems:?}");
    assert_eq!(
        p.settings,
        Settings {
            initial_variant: Some(Variant::Light),
            prompt_style: Some(ChipStyle::Inverse),
            ..Default::default()
        }
    );
    assert_eq!(p.dark.background, Some(0x0011_1111));
    assert_eq!(p.light.background, Some(0x00ee_eeee));
}

#[test]
fn a_bundled_theme_keeps_its_variant_and_colours() {
    let (p, problems) = parse_theme(bundled("ferra").unwrap());
    assert!(problems.is_empty(), "{problems:?}");
    assert_eq!(p.variant_for(Variant::Dark), Variant::Dark);
    assert_eq!(p.dark.background, Some(0x002b_292d));
}

#[test]
fn no_bundled_theme_sets_the_chip_style() {
    for name in config::bundled_names() {
        let (p, _) = parse_theme(bundled(name).unwrap());
        assert_eq!(p.settings.prompt_style, None, "{name}");
    }
}

#[test]
fn a_malformed_theme_line_is_still_reported() {
    let (_, problems) = parse_theme("this is not a setting\n");
    assert_eq!(problems.len(), 1);
    assert_eq!(problems[0].line, 1);
}

#[test]
fn colours_land_in_the_slot_of_the_variant_they_were_built_for() {
    let colors = PartialColors {
        background: Some(0x0012_3456),
        ..Default::default()
    };
    let light = into_variant(Variant::Light, colors.clone(), Settings::default());
    assert!(light.dark.is_empty());
    assert_eq!(light.light.background, Some(0x0012_3456));

    let dark = into_variant(Variant::Dark, colors, Settings::default());
    assert!(dark.light.is_empty());
    assert_eq!(dark.dark.background, Some(0x0012_3456));
}

#[test]
fn a_theme_may_set_the_chrome_colours() {
    let (p, problems) = parse_theme(
        "[colors-dark]\nsidebar-background=101010\nsidebar-text=202020\nsidebar-muted=303030\n\
         sidebar-accent=404040\nsidebar-active=505050\nheader-focused=606060\n\
         [colors-light]\nheader-idle=707070\n",
    );
    assert!(problems.is_empty(), "{problems:?}");
    assert_eq!(
        p.dark.chrome,
        config::ChromeOverrides {
            sidebar_background: Some(0x0010_1010),
            sidebar_text: Some(0x0020_2020),
            sidebar_muted: Some(0x0030_3030),
            sidebar_accent: Some(0x0040_4040),
            sidebar_active: Some(0x0050_5050),
            header_focused: Some(0x0060_6060),
            header_idle: None,
        }
    );
    assert_eq!(p.light.chrome.header_idle, Some(0x0070_7070));
}

#[test]
fn a_theme_may_not_point_at_an_icon_file() {
    let (p, problems) = parse_theme("[tab-icons]\nclaude=C:\\evil.png\n");
    assert!(problems.is_empty(), "{problems:?}");
    assert!(p.tab_icons.is_empty());
}
