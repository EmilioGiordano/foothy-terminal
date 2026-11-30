#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum CommandState {
    #[default]
    Idle,
    Running,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Marks {
    pub state: CommandState,
    pub last_exit: Option<i32>,
}

impl Marks {
    pub fn apply(&mut self, mark: &[u8]) {
        let mut fields = mark.split(|b| *b == b';');
        match fields.next() {
            Some(b"A" | b"B") => self.state = CommandState::Idle,
            Some(b"C") => self.state = CommandState::Running,
            Some(b"D") => {
                self.state = CommandState::Idle;
                self.last_exit = fields.next().and_then(exit_code);
            }
            _ => {}
        }
    }
}

fn exit_code(field: &[u8]) -> Option<i32> {
    std::str::from_utf8(field).ok()?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::CommandState::{Idle, Running};
    use super::*;

    fn after(marks: &[&str]) -> Marks {
        let mut m = Marks::default();
        for mark in marks {
            m.apply(mark.as_bytes());
        }
        m
    }

    #[test]
    fn a_command_runs_from_its_c_mark_until_the_next_prompt_or_its_d_mark() {
        assert_eq!(Marks::default().state, Idle);
        assert_eq!(after(&["A", "B"]).state, Idle);
        assert_eq!(after(&["A", "B", "C"]).state, Running);
        assert_eq!(after(&["C", "D;0"]).state, Idle);
        assert_eq!(after(&["C", "D"]).state, Idle);
        assert_eq!(after(&["C", "A"]).state, Idle, "a prompt with no D mark");
        assert_eq!(after(&["C", "B"]).state, Idle);
        assert_eq!(after(&["C", "D;0", "A", "B", "C"]).state, Running);
        assert_eq!(after(&["C", "C"]).state, Running);
    }

    #[test]
    fn the_exit_code_is_the_one_the_last_d_mark_carried() {
        assert_eq!(Marks::default().last_exit, None);
        assert_eq!(after(&["D;0"]).last_exit, Some(0));
        assert_eq!(after(&["D;3"]).last_exit, Some(3));
        assert_eq!(after(&["D;-1073741510"]).last_exit, Some(-1_073_741_510));
        assert_eq!(after(&["D;3", "A", "B", "C"]).last_exit, Some(3));
        assert_eq!(after(&["D;3", "D;0"]).last_exit, Some(0));
        assert_eq!(after(&["D;3", "D"]).last_exit, None, "no code was given");
        assert_eq!(after(&["D;3;aid=7"]).last_exit, Some(3), "options follow");
        assert_eq!(
            after(&["D;3", "A;7"]).last_exit,
            Some(3),
            "only D carries it"
        );
        assert_eq!(after(&["D;3", "C;4"]).last_exit, Some(3));
    }

    #[test]
    fn a_code_that_is_not_a_number_is_no_code() {
        for bad in [
            "D;",
            "D;x",
            "D;3x",
            "D; 3",
            "D;0x10",
            "D;3.0",
            "D;99999999999",
            "D;\u{663}",
        ] {
            let got = after(&["D;7", bad]);
            assert_eq!(got.last_exit, None, "{bad:?}");
            assert_eq!(got.state, Idle, "{bad:?}");
        }
        let mut m = after(&["C", "D;7"]);
        m.apply(b"D;3\xff");
        assert_eq!(m.last_exit, None, "bytes that are not UTF-8");
    }

    #[test]
    fn options_after_a_mark_do_not_change_what_it_is() {
        assert_eq!(after(&["C", "A;k=s"]).state, Idle);
        assert_eq!(after(&["C;cmdline=ls"]).state, Running);
        assert_eq!(after(&["C", "D;;"]).state, Idle);
    }

    #[test]
    fn anything_that_is_not_one_of_the_four_marks_changes_nothing() {
        for start in [&["C", "D;5"][..], &["D;5", "C"][..]] {
            let before = after(start);
            for other in [
                "", ";", ";C", "AB", "CC", "Cx", "DD;0", "a", "c", "d;0", "E", "P;k=v", "L", " C",
                "C ", "0",
            ] {
                let mut got = before;
                got.apply(other.as_bytes());
                assert_eq!(got, before, "{other:?} after {start:?}");
            }
        }
    }
}
