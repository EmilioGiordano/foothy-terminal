use crate::Colors;
use crate::chrome::{TEXT_FLOOR, contrast, readable, strong};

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

/// A token left out of the result keeps whatever colour PSReadLine gives it.
pub fn shell_inks(colors: &Colors) -> Vec<(&'static str, u32)> {
    let on = [colors.background];
    let toward = strong(colors, &on);
    SHELL_TOKENS
        .iter()
        .filter(|(_, slot)| contrast(colors.palette[*slot], colors.background) < SHELL_FLOOR)
        .map(|(key, slot)| {
            (
                *key,
                readable(colors.palette[*slot], &on, SHELL_FLOOR, toward),
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Config;

    fn colors(bg: u32, slot8: u32) -> Colors {
        let mut c = Config::default().colors;
        c.foreground = 0x00cf_ecf7;
        c.background = bg;
        c.palette[8] = slot8;
        c
    }

    fn ink(inks: &[(&str, u32)], key: &str) -> Option<u32> {
        inks.iter().find(|(k, _)| *k == key).map(|(_, c)| *c)
    }

    #[test]
    fn a_slot_under_the_floor_is_raised_until_it_clears_it() {
        let c = colors(0x0016_2a33, 0x0061_6161);
        let inks = shell_inks(&c);
        let raised = ink(&inks, "Parameter").expect("bright black is unreadable here");
        assert!(contrast(0x0061_6161, c.background) < SHELL_FLOOR);
        assert!(
            contrast(raised, c.background) >= SHELL_FLOOR,
            "{raised:06x} is {:.2}:1",
            contrast(raised, c.background)
        );
    }

    #[test]
    fn a_slot_that_already_clears_the_floor_is_left_alone() {
        let c = colors(0x0000_0000, 0x00bb_bbbb);
        let inks = shell_inks(&c);
        assert_eq!(ink(&inks, "Parameter"), None);
        assert_eq!(ink(&inks, "Operator"), None);
    }

    #[test]
    fn the_operator_and_the_parameter_share_one_slot() {
        let c = colors(0x0016_2a33, 0x0061_6161);
        let inks = shell_inks(&c);
        assert_eq!(ink(&inks, "Operator"), ink(&inks, "Parameter"));
        assert!(ink(&inks, "Operator").is_some());
    }

    #[test]
    fn a_raised_ink_keeps_the_hue_of_the_slot_it_came_from() {
        let mut c = colors(0x0000_0000, 0x0061_6161);
        c.palette[2] = 0x0000_2000;
        let green = ink(&shell_inks(&c), "Comment").expect("a near-black green");
        let (r, g, b) = ((green >> 16) & 0xff, (green >> 8) & 0xff, green & 0xff);
        assert!(g > r && g > b, "{green:06x} is no longer green");
    }

    #[test]
    fn every_key_names_a_slot_in_the_sixteen() {
        for (key, slot) in SHELL_TOKENS {
            assert!(slot < 16, "{key} reads slot {slot}");
        }
    }
}
