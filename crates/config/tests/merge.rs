use config::{Blink, Variant, bundled, merge, parse};

fn p(text: &str) -> config::Partial {
    parse(text).0
}

#[test]
fn a_field_set_in_the_overlay_wins() {
    let base = p("font-size=14\npad=2\n");
    let over = p("font-size=20\n");
    let m = merge(base, over);
    assert_eq!(m.settings.font_size, Some(20.0));
}

#[test]
fn a_field_absent_from_the_overlay_keeps_the_base() {
    let base = p("font-size=14\npad=2\nblink=off\n");
    let over = p("font-size=20\n");
    let m = merge(base, over);
    assert_eq!(m.settings.pad, Some(2));
    assert_eq!(m.settings.blink, Some(Blink::Off));
}

#[test]
fn colour_slots_merge_one_by_one() {
    let base = p("[colors-dark]\nbackground=111111\nregular0=222222\nregular1=333333\n");
    let over = p("[colors-dark]\nregular1=444444\n");
    let m = merge(base, over);
    assert_eq!(m.dark.background, Some(0x11_1111));
    assert_eq!(m.dark.palette[0], Some(0x22_2222));
    assert_eq!(m.dark.palette[1], Some(0x44_4444));
}

#[test]
fn the_two_variants_do_not_bleed_into_each_other() {
    let base = p("[colors-light]\nbackground=eeeeee\n");
    let over = p("[colors-dark]\nbackground=111111\n");
    let m = merge(base, over);
    assert_eq!(m.light.background, Some(0xee_eeee));
    assert_eq!(m.dark.background, Some(0x11_1111));
}

#[test]
fn merging_is_associative_over_three_layers() {
    let a = p("font-size=14\npad=2\n[colors-dark]\nbackground=111111\nregular0=aaaaaa\n");
    let b = p("font-size=16\n[colors-dark]\nregular0=bbbbbb\nforeground=cccccc\n");
    let c = p("pad=8\n[colors-dark]\nregular0=dddddd\n");

    let left = merge(merge(a.clone(), b.clone()), c.clone());
    let right = merge(a, merge(b, c));
    assert_eq!(left, right);
    assert_eq!(left.settings.font_size, Some(16.0));
    assert_eq!(left.settings.pad, Some(8));
    assert_eq!(left.dark.palette[0], Some(0xdd_dddd));
}

#[test]
fn the_defaults_state_user_env_order_lets_the_user_win() {
    let defaults = config::Partial::default();
    let state = p("theme=nord\nfont-size=14\n");
    let user = p("font-size=18\npaste-warning=no\n");
    let env = p("font-size=22\n");

    let resolved = merge(merge(merge(defaults, state), user), env).resolve(Variant::Dark);
    assert_eq!(resolved.font_size, 22.0);
    assert!(!resolved.paste_warning);
}

#[test]
fn a_user_colour_overrides_the_theme_it_names() {
    let theme = parse(bundled("catppuccin-mocha").unwrap()).0;
    let user = p("[colors-dark]\nbackground=000000\n");
    // The theme sits under the user layers, never over them.
    let c = merge(theme, user).resolve(Variant::Dark);
    assert_eq!(c.colors.background, 0x00_0000);
    assert_eq!(c.colors.foreground, 0xcd_d6f4);
}

#[test]
fn a_user_initial_color_theme_beats_the_themes_own() {
    let theme = parse(bundled("ferra").unwrap()).0;
    assert_eq!(theme.settings.initial_variant, Some(Variant::Dark));
    let user = p("initial-color-theme=light\n[colors-light]\nbackground=eeeeee\n");
    let m = merge(theme, user);
    assert_eq!(m.settings.initial_variant, Some(Variant::Light));
    assert_eq!(m.resolve(Variant::Dark).colors.background, 0xee_eeee);
}

#[test]
fn the_working_directory_merges_and_resolves_like_any_other_setting() {
    let base = p("working-directory=C:\\base\n");
    let kept = merge(base.clone(), p("font-size=20\n"));
    assert_eq!(
        kept.resolve(Variant::Dark).working_directory.as_deref(),
        Some("C:\\base")
    );
    let won = merge(base, p("working-directory=D:\\over\n"));
    assert_eq!(
        won.resolve(Variant::Dark).working_directory.as_deref(),
        Some("D:\\over")
    );
    assert_eq!(p("pad=1\n").resolve(Variant::Dark).working_directory, None);
}

#[test]
fn the_session_is_restored_unless_the_topmost_layer_that_says_so_says_no() {
    let off = p("restore-session=no\n");
    let on = p("restore-session=yes\n");
    let silent = p("font-size=20\n");
    let resolved = |base: &config::Partial, over: &config::Partial| {
        merge(base.clone(), over.clone())
            .resolve(Variant::Dark)
            .restore_session
    };

    assert!(silent.resolve(Variant::Dark).restore_session, "the default");
    assert!(config::Config::default().restore_session);
    assert!(!off.resolve(Variant::Dark).restore_session);
    assert!(!resolved(&off, &silent), "a layer that says nothing");
    assert!(!resolved(&silent, &off));
    assert!(!resolved(&on, &off), "the layer on top wins");
    assert!(resolved(&off, &on));
}

fn chrome_fields(c: config::ChromeOverrides) -> [Option<u32>; 7] {
    [
        c.sidebar_background,
        c.sidebar_text,
        c.sidebar_muted,
        c.sidebar_accent,
        c.sidebar_active,
        c.header_focused,
        c.header_idle,
    ]
}

#[test]
fn chrome_overrides_merge_one_by_one() {
    const KEYS: [&str; 7] = [
        "sidebar-background",
        "sidebar-text",
        "sidebar-muted",
        "sidebar-accent",
        "sidebar-active",
        "header-focused",
        "header-idle",
    ];
    let lines: String = KEYS.iter().map(|k| format!("{k}=111111\n")).collect();
    let base = p(&format!("[colors-dark]\n{lines}"));
    assert_eq!(chrome_fields(base.dark.chrome), [Some(0x11_1111); 7]);

    for (i, key) in KEYS.iter().enumerate() {
        let over = p(&format!("[colors-dark]\n{key}=222222\n"));
        let mut expected = [Some(0x11_1111); 7];
        expected[i] = Some(0x22_2222);
        let merged = merge(base.clone(), over.clone());
        assert_eq!(chrome_fields(merged.dark.chrome), expected, "{key}");
        assert_eq!(chrome_fields(merged.light.chrome), [None; 7], "{key}");

        let mut alone = [None; 7];
        alone[i] = Some(0x22_2222);
        let kept = merge(over, p("[colors-dark]\nbackground=000000\n"));
        assert_eq!(chrome_fields(kept.dark.chrome), alone, "{key}");
    }
}

#[test]
fn a_users_chrome_colour_wins_over_the_themes() {
    let (theme, _) = config::parse_theme(
        "[colors-dark]\nbackground=111111\nsidebar-accent=aaaaaa\nsidebar-text=bbbbbb\n",
    );
    let state = p("[colors-dark]\nsidebar-accent=cccccc\nheader-idle=dddddd\n");
    let user = p("[colors-dark]\nsidebar-accent=eeeeee\n");
    let chrome = merge(merge(theme, state), user)
        .resolve(Variant::Dark)
        .colors
        .chrome;
    assert_eq!(chrome.sidebar_accent, Some(0xee_eeee));
    assert_eq!(chrome.header_idle, Some(0xdd_dddd));
    assert_eq!(chrome.sidebar_text, Some(0xbb_bbbb));
}

#[test]
fn a_lone_chrome_override_does_not_hide_a_theme_that_is_only_light() {
    let (theme, _) = config::parse_theme("[colors-light]\nbackground=eeeeee\n");
    assert_eq!(theme.settings.initial_variant, None);
    let user = p("[colors-dark]\nsidebar-accent=ff8800\n");
    let merged = merge(theme, user);
    assert_eq!(merged.variant_for(Variant::Dark), Variant::Light);
    let resolved = merged.resolve(Variant::Dark);
    assert_eq!(resolved.colors.background, 0xee_eeee);
    assert_eq!(resolved.colors.chrome.sidebar_accent, None);
}

#[test]
fn tab_icons_merge_one_command_at_a_time() {
    let base = p("[tab-icons]\ncodex=a.png\ncargo=b.png\n");
    let over = p("[tab-icons]\ncargo=c.png\nclaude=d.png\n");
    let m = merge(base, over);
    assert_eq!(m.tab_icons.get("codex").map(String::as_str), Some("a.png"));
    assert_eq!(m.tab_icons.get("cargo").map(String::as_str), Some("c.png"));
    assert_eq!(m.tab_icons.get("claude").map(String::as_str), Some("d.png"));
}
