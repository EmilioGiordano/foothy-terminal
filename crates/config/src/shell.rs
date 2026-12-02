use crate::Colors;
use crate::chrome::{TEXT_FLOOR, readable, strong};

/// Read off `Get-PSReadLineOption` on 2.0: a key `Set-PSReadLineOption` does
/// not know throws, and a wrong slot raises an ink the shell never paints.
pub const SHELL_TOKENS: [(&str, usize); 14] = [
    ("Command", 11),
    ("Comment", 2),
    ("ContinuationPrompt", 7),
    ("Default", 7),
    ("Emphasis", 14),
    ("Error", 9),
    ("Keyword", 10),
    ("Member", 15),
    ("Number", 15),
    ("Operator", 8),
    ("Parameter", 8),
    ("String", 6),
    ("Type", 7),
    ("Variable", 10),
];

pub const SHELL_FLOOR: f64 = TEXT_FLOOR;

/// Below the chip's block so all 14 stay in one vivid-blue byte: carried
/// past it they reach rgb(1,3,x), which image renderers print as shadow.
const FIRST: u32 = 0x0001_02e2;

pub const SHELL_SENTINELS: [(&str, u32); SHELL_TOKENS.len()] = sentinels();

const fn sentinels() -> [(&'static str, u32); SHELL_TOKENS.len()] {
    let mut out = [("", 0); SHELL_TOKENS.len()];
    let mut i = 0;
    while i < out.len() {
        out[i] = (SHELL_TOKENS[i].0, FIRST + i as u32);
        i += 1;
    }
    out
}

pub fn shell_aliases(colors: &Colors) -> [(u32, u32); SHELL_TOKENS.len()] {
    let on = [colors.background];
    let toward = strong(colors, &on);
    let mut out = [(0, 0); SHELL_TOKENS.len()];
    for (i, alias) in out.iter_mut().enumerate() {
        let own = colors.palette[SHELL_TOKENS[i].1];
        *alias = (
            SHELL_SENTINELS[i].1,
            readable(own, &on, SHELL_FLOOR, toward),
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chrome::contrast;
    use crate::{Config, SENTINELS};

    fn colors(bg: u32, slot8: u32) -> Colors {
        let mut c = Config::default().colors;
        c.foreground = 0x00cf_ecf7;
        c.background = bg;
        c.palette[8] = slot8;
        c
    }

    fn solarized_light() -> Colors {
        let mut c = Config::default().colors;
        c.foreground = 0x0065_7b83;
        c.background = 0x00fd_f6e3;
        c.palette[..16].copy_from_slice(&[
            0x00ee_e8d5,
            0x00dc_322f,
            0x0085_9900,
            0x00b5_8900,
            0x0026_8bd2,
            0x00d3_3682,
            0x002a_a198,
            0x0007_3642,
            0x00cb_4b16,
            0x00fd_f6e3,
            0x0093_a1a1,
            0x0083_9496,
            0x0065_7b83,
            0x006c_71c4,
            0x0058_6e75,
            0x0000_2b36,
        ]);
        c
    }

    fn sentinel(key: &str) -> u32 {
        SHELL_SENTINELS
            .iter()
            .find(|(k, _)| *k == key)
            .expect("no such token")
            .1
    }

    fn ink(colors: &Colors, key: &str) -> u32 {
        let want = sentinel(key);
        shell_aliases(colors)
            .iter()
            .find(|(from, _)| *from == want)
            .expect("the token has no alias")
            .1
    }

    #[test]
    fn a_slot_under_the_floor_is_raised_until_it_clears_it() {
        let c = colors(0x0016_2a33, 0x0061_6161);
        assert!(contrast(0x0061_6161, c.background) < SHELL_FLOOR);
        let raised = ink(&c, "Parameter");
        assert!(
            contrast(raised, c.background) >= SHELL_FLOOR,
            "{raised:06x} is {:.2}:1",
            contrast(raised, c.background)
        );
    }

    #[test]
    fn a_slot_that_already_clears_the_floor_is_left_alone() {
        let c = colors(0x0000_0000, 0x00bb_bbbb);
        assert_eq!(ink(&c, "Parameter"), 0x00bb_bbbb);
        assert_eq!(ink(&c, "Operator"), 0x00bb_bbbb);
    }

    #[test]
    fn every_row_resolves_the_slot_its_own_table_names() {
        let mut c = Config::default().colors;
        c.background = 0x0000_0000;
        for (i, slot) in c.palette.iter_mut().take(16).enumerate() {
            *slot = 0x0080_8080 + i as u32 * 0x0008_0808;
        }
        let table = shell_aliases(&c);
        for (i, (key, slot)) in SHELL_TOKENS.iter().enumerate() {
            assert_eq!(table[i].0, sentinel(key), "{key}");
            assert_eq!(table[i].1, c.palette[*slot], "{key}");
        }
    }

    #[test]
    fn the_operator_and_the_parameter_share_a_slot_but_not_a_sentinel() {
        let c = colors(0x0016_2a33, 0x0061_6161);
        assert_eq!(ink(&c, "Operator"), ink(&c, "Parameter"));
        assert_ne!(sentinel("Operator"), sentinel("Parameter"));
    }

    #[test]
    fn a_raised_ink_keeps_the_hue_of_the_slot_it_came_from() {
        let mut c = colors(0x0000_0000, 0x0061_6161);
        c.palette[2] = 0x0000_2000;
        let green = ink(&c, "Comment");
        let (r, g, b) = ((green >> 16) & 0xff, (green >> 8) & 0xff, green & 0xff);
        assert!(g > r && g > b, "{green:06x} is no longer green");
    }

    #[test]
    fn no_two_sentinels_in_the_window_are_the_same_value() {
        let mut all: Vec<u32> = SENTINELS.to_vec();
        all.extend(SHELL_SENTINELS.iter().map(|(_, c)| *c));
        let mut sorted = all.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), all.len(), "a sentinel is claimed twice");
    }

    #[test]
    fn no_shell_sentinel_is_a_colour_the_palette_can_reach() {
        let cube = [0u32, 95, 135, 175, 215, 255];
        for (key, s) in SHELL_SENTINELS {
            let channels = [(s >> 16) & 0xff, (s >> 8) & 0xff, s & 0xff];
            assert!(
                !channels.iter().all(|c| cube.contains(c)),
                "{key} {s:#08x} is in the 6x6x6 cube"
            );
            assert!(
                !(channels[0] == channels[1] && channels[1] == channels[2]),
                "{key} {s:#08x} is on the grey ramp"
            );
            assert!(
                !crate::default_palette().contains(&s),
                "{key} {s:#08x} is a default palette entry"
            );
            assert!(
                !channels.iter().all(|c| *c < 16),
                "{key} {s:#08x} is a shadow an image renderer prints"
            );
        }
    }

    #[test]
    fn every_key_names_a_slot_in_the_sixteen_and_names_it_once() {
        let mut keys: Vec<&str> = SHELL_TOKENS.iter().map(|(k, _)| *k).collect();
        let n = keys.len();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), n, "a token key is listed twice");
        for (key, slot) in SHELL_TOKENS {
            assert!(slot < 16, "{key} reads slot {slot}");
        }
    }

    #[test]
    fn an_ink_resolved_under_one_theme_never_has_to_read_under_another() {
        let dark = Config::default().colors;
        let light = solarized_light();
        assert!(
            shell_aliases(&dark)
                .iter()
                .any(|(_, c)| contrast(*c, light.background) < SHELL_FLOOR),
            "the dark inks already read on the light background: this proves nothing"
        );
        for colors in [&dark, &light] {
            for (sentinel, ink) in shell_aliases(colors) {
                let ratio = contrast(ink, colors.background);
                assert!(
                    ratio >= SHELL_FLOOR,
                    "{sentinel:#08x} resolved to {ink:06x}, {ratio:.2}:1 on {:06x}",
                    colors.background
                );
            }
        }
    }
}
