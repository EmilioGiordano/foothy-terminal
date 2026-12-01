#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum CommandState {
    #[default]
    Idle,
    Running,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct Marks {
    pub state: CommandState,
    pub last_exit: Option<i32>,
    /// Only ever set while [`CommandState::Running`].
    pub command: Option<String>,
    pub prompted: bool,
}

const CMD: &[u8] = b"cmd=";

/// A program can print this sequence too, so the cap is what keeps one from
/// filling a tab row with its own text.
const MAX_COMMAND: usize = 128;

impl Marks {
    pub fn apply(&mut self, mark: &[u8]) {
        let mut fields = mark.split(|b| *b == b';');
        match fields.next() {
            Some(b"A" | b"B") => {
                self.state = CommandState::Idle;
                self.command = None;
                self.prompted = true;
            }
            Some(b"C") => {
                self.state = CommandState::Running;
                self.command = command(mark);
            }
            Some(b"D") => {
                self.state = CommandState::Idle;
                self.last_exit = fields.next().and_then(exit_code);
                self.command = None;
            }
            _ => {}
        }
    }
}

/// `cmd=` takes everything after it: a program name may hold a semicolon, and
/// a value that stopped at one would name a different file.
fn command(mark: &[u8]) -> Option<String> {
    let at = mark.windows(CMD.len()).position(|w| w == CMD)?;
    let raw = &mark[at + CMD.len()..];
    if raw.is_empty() || raw.len() > MAX_COMMAND {
        return None;
    }
    let text = std::str::from_utf8(raw).ok()?;
    // Checked before trimming: NEL and friends are whitespace to `trim`, and
    // trimming first would let a C1 byte through as a leading one.
    if text
        .chars()
        .any(|c| c.is_control() || crate::osc::is_format(c))
    {
        return None;
    }
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_string())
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
    fn only_a_prompt_mark_says_a_prompt_has_been_printed() {
        assert!(!Marks::default().prompted);
        assert!(after(&["A"]).prompted);
        assert!(after(&["B"]).prompted);
        assert!(!after(&["C"]).prompted, "a command is not a prompt");
        assert!(!after(&["C;cmd=claude"]).prompted);
        assert!(!after(&["D;0"]).prompted, "an exit code is not a prompt");
        assert!(!after(&["E", "P;k=v", ""]).prompted);
        assert!(after(&["A", "B", "C"]).prompted, "it never goes back");
        assert!(after(&["C", "D;0", "A"]).prompted);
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

    fn name(marks: &[&str]) -> Option<String> {
        after(marks).command
    }

    #[test]
    fn a_start_mark_carries_the_command_it_is_starting() {
        assert_eq!(name(&["C;cmd=claude"]).as_deref(), Some("claude"));
        assert_eq!(
            name(&["C;cmd=cargo test -j 4"]).as_deref(),
            Some("cargo test -j 4")
        );
        assert_eq!(name(&["C;aid=7;cmd=npm"]).as_deref(), Some("npm"));
        assert_eq!(
            name(&["C;cmd=a;b"]).as_deref(),
            Some("a;b"),
            "the value runs to the end of the mark"
        );
        assert_eq!(name(&["C;cmd=  ls  "]).as_deref(), Some("ls"));
        assert_eq!(after(&["C;cmd=claude"]).state, Running);
    }

    #[test]
    fn a_command_is_forgotten_the_moment_it_is_not_running() {
        for ended in ["D;0", "D", "A", "B"] {
            let got = after(&["C;cmd=claude", ended]);
            assert_eq!(got.command, None, "{ended}");
            assert_eq!(got.state, Idle, "{ended}");
        }
        assert_eq!(
            name(&["C;cmd=claude", "A", "B", "C"]),
            None,
            "a new command"
        );
        assert_eq!(name(&["C;cmd=claude", "C;cmd=npm"]).as_deref(), Some("npm"));
    }

    #[test]
    fn a_hostile_or_missing_name_leaves_the_command_running_without_one() {
        let long = "a".repeat(MAX_COMMAND + 1);
        let mut cases: Vec<String> = [
            "C",
            "C;",
            "C;cmd=",
            "C;cmd=   ",
            "C;cmd=\u{7f}rm",
            "C;cmd=\u{9b}2J",
            "C;cmd=\u{85}x",
            "C;cmd=a\u{202e}b.exe",
            "C;cmd=a\u{feff}b",
            "C;CMD=ls",
            "C;cmdline=ls",
        ]
        .map(String::from)
        .to_vec();
        cases.push(format!("C;cmd={long}"));
        for case in cases {
            let got = after(&["C;cmd=before", &case]);
            assert_eq!(got.command, None, "{case:?}");
            assert_eq!(got.state, Running, "{case:?}");
        }

        let fits = "a".repeat(MAX_COMMAND);
        assert_eq!(
            name(&[&format!("C;cmd={fits}")]).as_deref(),
            Some(&fits[..])
        );

        let mut m = Marks::default();
        m.apply(b"C;cmd=\xff\xfe");
        assert_eq!(m.command, None, "bytes that are not UTF-8");
        assert_eq!(m.state, Running);
    }

    #[test]
    fn anything_that_is_not_one_of_the_four_marks_changes_nothing() {
        for start in [&["C", "D;5"][..], &["D;5", "C"][..]] {
            let before = after(start);
            for other in [
                "", ";", ";C", "AB", "CC", "Cx", "DD;0", "a", "c", "d;0", "E", "P;k=v", "L", " C",
                "C ", "0", "cmd=ls", ";cmd=ls",
            ] {
                let mut got = before.clone();
                got.apply(other.as_bytes());
                assert_eq!(got, before, "{other:?} after {start:?}");
            }
        }
    }
}
