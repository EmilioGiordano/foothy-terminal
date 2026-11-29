use crate::Key;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Field {
    text: String,
    // A byte offset that must stay on a character boundary: `String::insert`
    // and `remove` panic anywhere else.
    cursor: usize,
}

impl Field {
    pub fn new(text: &str) -> Self {
        Self {
            text: text.to_string(),
            cursor: text.len(),
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn cursor(&self) -> usize {
        self.text[..self.cursor].chars().count()
    }

    fn before(&self) -> Option<char> {
        self.text[..self.cursor].chars().next_back()
    }

    fn after(&self) -> Option<char> {
        self.text[self.cursor..].chars().next()
    }

    /// Returns false for a key that is not an edit, which is the caller's.
    pub fn key(&mut self, key: &Key) -> bool {
        match key {
            Key::Char(c) if !c.is_control() => {
                self.text.insert(self.cursor, *c);
                self.cursor += c.len_utf8();
            }
            Key::Backspace => {
                if let Some(c) = self.before() {
                    self.cursor -= c.len_utf8();
                    self.text.remove(self.cursor);
                }
            }
            Key::Delete => {
                if self.after().is_some() {
                    self.text.remove(self.cursor);
                }
            }
            Key::Left => self.cursor -= self.before().map_or(0, char::len_utf8),
            Key::Right => self.cursor += self.after().map_or(0, char::len_utf8),
            Key::Home => self.cursor = 0,
            Key::End => self.cursor = self.text.len(),
            _ => return false,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn after(start: &str, keys: &[Key]) -> (String, usize) {
        let mut field = Field::new(start);
        for key in keys {
            assert!(field.key(key), "{key:?} is an edit");
        }
        (field.text().to_string(), field.cursor())
    }

    #[test]
    fn a_field_starts_with_the_cursor_after_its_text() {
        assert_eq!(after("", &[]), (String::new(), 0));
        assert_eq!(after("code", &[]), ("code".into(), 4));
        assert_eq!(
            after("a\u{f1}o \u{4e2d}", &[]),
            ("a\u{f1}o \u{4e2d}".into(), 5),
            "the cursor counts characters, not bytes"
        );
    }

    #[test]
    fn typing_goes_in_where_the_cursor_is() {
        assert_eq!(after("", &[Key::Char('a')]), ("a".into(), 1));
        assert_eq!(
            after("ab", &[Key::Left, Key::Char('\u{f1}')]),
            ("a\u{f1}b".into(), 2)
        );
        assert_eq!(
            after(
                "ab",
                &[Key::Left, Key::Char('\u{f1}'), Key::Char('\u{4e2d}')]
            ),
            ("a\u{f1}\u{4e2d}b".into(), 3)
        );
        assert_eq!(
            after("ab", &[Key::Home, Key::Char(' '), Key::Char('x')]),
            (" xab".into(), 2)
        );
    }

    #[test]
    fn backspace_takes_the_character_before_and_delete_the_one_after() {
        let text = "a\u{4e2d}\u{f1}b";
        assert_eq!(
            after(text, &[Key::Backspace]),
            ("a\u{4e2d}\u{f1}".into(), 3)
        );
        assert_eq!(
            after(text, &[Key::Left, Key::Backspace]),
            ("a\u{4e2d}b".into(), 2)
        );
        assert_eq!(
            after(text, &[Key::Left, Key::Left, Key::Backspace]),
            ("a\u{f1}b".into(), 1)
        );
        assert_eq!(
            after(text, &[Key::Home, Key::Right, Key::Delete]),
            ("a\u{f1}b".into(), 1)
        );
        assert_eq!(
            after(text, &[Key::Home, Key::Delete, Key::Delete]),
            ("\u{f1}b".into(), 0)
        );
        assert_eq!(after(text, &[Key::Delete]), (text.into(), 4), "at the end");
        assert_eq!(
            after(text, &[Key::Home, Key::Backspace]),
            (text.into(), 0),
            "at the start"
        );
        assert_eq!(
            after("", &[Key::Backspace, Key::Delete]),
            (String::new(), 0)
        );
    }

    #[test]
    fn the_cursor_walks_by_character_and_stops_at_both_ends() {
        let text = "\u{4e2d}a\u{f1}";
        assert_eq!(after(text, &[Key::Left]).1, 2);
        assert_eq!(after(text, &[Key::Left, Key::Left, Key::Left]).1, 0);
        assert_eq!(after(text, &vec![Key::Left; 5]).1, 0);
        assert_eq!(after(text, &[Key::Home, Key::Right]).1, 1);
        assert_eq!(after(text, &[Key::Home, Key::Right, Key::Right]).1, 2);
        assert_eq!(after(text, &[Key::Right, Key::Right]).1, 3);
        assert_eq!(after(text, &[Key::Home]).1, 0);
        assert_eq!(after(text, &[Key::Home, Key::End]).1, 3);
        assert_eq!(after(text, &[Key::Left, Key::Home, Key::End]).0, text);
    }

    #[test]
    fn a_key_that_is_not_an_edit_changes_nothing_and_says_so() {
        let mut field = Field::new("ab");
        field.key(&Key::Left);
        let before = field.clone();
        for key in [
            Key::Enter,
            Key::Escape,
            Key::Tab,
            Key::Up,
            Key::Down,
            Key::PageUp,
            Key::PageDown,
            Key::Insert,
            Key::F(2),
            Key::Char('\x08'),
            Key::Char('\r'),
            Key::Char('\x1b'),
            Key::Char('\x7f'),
            Key::Char('\u{9b}'),
        ] {
            assert!(!field.key(&key), "{key:?} was taken as an edit");
            assert_eq!(field, before, "{key:?}");
        }
    }

    #[test]
    fn any_run_of_keys_matches_a_list_of_characters_edited_the_same_way() {
        const KEYS: [Key; 10] = [
            Key::Char('a'),
            Key::Char('\u{f1}'),
            Key::Char('\u{4e2d}'),
            Key::Char('\u{1f600}'),
            Key::Backspace,
            Key::Delete,
            Key::Left,
            Key::Right,
            Key::Home,
            Key::End,
        ];
        let mut seed = 0x2545_f491_4f6c_dd1d_u64;
        let mut next = |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n as u64) as usize
        };

        let mut field = Field::new("");
        let (mut model, mut at) = (Vec::<char>::new(), 0usize);
        let (mut longest, mut inside) = (0, 0);
        for step in 0..3_000 {
            let key = &KEYS[next(KEYS.len())];
            match key {
                Key::Char(c) => {
                    model.insert(at, *c);
                    at += 1;
                }
                Key::Backspace if at > 0 => {
                    at -= 1;
                    model.remove(at);
                }
                Key::Delete if at < model.len() => {
                    model.remove(at);
                }
                Key::Left => at = at.saturating_sub(1),
                Key::Right => at = (at + 1).min(model.len()),
                Key::Home => at = 0,
                Key::End => at = model.len(),
                _ => {}
            }
            assert!(field.key(key));
            assert_eq!(
                (field.text().chars().collect::<Vec<_>>(), field.cursor()),
                (model.clone(), at),
                "step {step}, after {key:?}"
            );
            longest = longest.max(model.len());
            inside += usize::from(at > 0 && at < model.len());
        }
        assert!(longest >= 6, "the text never grew: {longest}");
        assert!(inside >= 300, "the cursor was rarely inside: {inside}");
    }
}
