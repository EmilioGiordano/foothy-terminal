use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Agent {
    Claude,
    Codex,
    Agy,
}

/// What `session.json` carries for one pane.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Saved {
    pub agent: Agent,
    pub id: Option<String>,
}

/// `enter` is only ever set for an id we read, never for one we guessed: a
/// wrong guess the user can see and delete costs a glance, a wrong guess that
/// runs itself costs a conversation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub text: String,
    pub enter: bool,
}

impl Agent {
    pub fn of(command: &str) -> Option<Self> {
        let name = layout::icon::command_name(command);
        [Self::Claude, Self::Codex, Self::Agy]
            .into_iter()
            .find(|agent| name.eq_ignore_ascii_case(agent.key()))
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Agy => "agy",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        [Self::Claude, Self::Codex, Self::Agy]
            .into_iter()
            .find(|agent| key == agent.key())
    }

    /// Whether this CLI lets a live session be tied to an exact id.
    pub fn identifiable(self) -> bool {
        matches!(self, Self::Claude)
    }
}

impl Line {
    pub fn bytes(&self) -> Vec<u8> {
        let mut out = self.text.clone().into_bytes();
        if self.enter {
            out.push(b'\r');
        }
        out
    }
}

/// Nothing but 8-4-4-4-12 lowercase hex: this ends up on a command line that
/// runs without anyone reading it, so `;` or a quote must never get through.
pub fn session_id(raw: &str) -> Option<&str> {
    let groups = [8, 4, 4, 4, 12];
    let mut rest = raw;
    for (at, len) in groups.iter().enumerate() {
        if at > 0 {
            rest = rest.strip_prefix('-')?;
        }
        let (group, tail) = rest.split_at_checked(*len)?;
        if !group
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return None;
        }
        rest = tail;
    }
    rest.is_empty().then_some(raw)
}

/// The binary names are literals on purpose: the id is the only part that comes
/// from a file another program wrote.
pub fn resume(saved: &Saved) -> Line {
    let exact = |text: String| Line { text, enter: true };
    let guess = |text: &str| Line {
        text: text.to_string(),
        enter: false,
    };
    match (saved.agent, saved.id.as_deref().and_then(session_id)) {
        (Agent::Claude, Some(id)) => exact(format!("claude --resume {id}")),
        (Agent::Codex, Some(id)) => exact(format!("codex resume {id}")),
        (Agent::Agy, Some(id)) => exact(format!("agy --conversation {id}")),
        (Agent::Claude, None) => guess("claude --continue"),
        (Agent::Codex, None) => guess("codex resume --last"),
        (Agent::Agy, None) => guess("agy --continue"),
    }
}

/// The id in one of claude's `~/.claude/sessions/<pid>.json` records, if that
/// record belongs to this very process. A dead pid's file is left behind and the
/// pid gets reused, so the creation time has to match as well.
pub fn registry_id(text: &str, pid: u32, created: u64) -> Option<String> {
    let record: Value = serde_json::from_str(text).ok()?;
    if record.get("kind")?.as_str()? != "interactive" {
        return None;
    }
    if record.get("pid")?.as_u64()? != u64::from(pid) {
        return None;
    }
    if record.get("procStart")?.as_str()?.parse::<u64>().ok()? != created {
        return None;
    }
    session_id(record.get("sessionId")?.as_str()?).map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::Agent::{Agy, Claude, Codex};
    use super::*;

    const ID: &str = "91d8dce8-4bf0-4390-b4f1-c6dac4301076";

    fn saved(agent: Agent, id: Option<&str>) -> Saved {
        Saved {
            agent,
            id: id.map(str::to_string),
        }
    }

    #[test]
    fn an_id_is_kept_only_when_it_is_nothing_but_a_uuid() {
        assert_eq!(session_id(ID), Some(ID));
        assert_eq!(
            session_id("00000000-0000-0000-0000-000000000000"),
            Some("00000000-0000-0000-0000-000000000000")
        );
        assert_eq!(
            session_id("abcdef12-3456-7890-abcd-ef1234567890"),
            Some("abcdef12-3456-7890-abcd-ef1234567890")
        );
        for bad in [
            "",
            " ",
            ID.strip_suffix('6').unwrap(),
            &format!("{ID}7"),
            &format!("{ID}\n"),
            &format!("{ID}\r"),
            &format!(" {ID}"),
            &format!("{ID} "),
            &format!("{ID}; shutdown /s"),
            &format!("{ID}`whoami`"),
            &format!("{ID}&calc"),
            &format!("{ID} | del *"),
            &format!("{ID}\"$(ls)"),
            &format!("--resume {ID}"),
            "91d8dce8-4bf0-4390-b4f1-c6dac4301076-91d8dce8",
            "91D8DCE8-4BF0-4390-B4F1-C6DAC4301076",
            "91d8dce8-4bf0-4390-b4f1c6dac4301076",
            "91d8dce8-4bf0-4390-b4f1-c6dac430107g",
            "91d8dce8_4bf0_4390_b4f1_c6dac4301076",
            "91d8dce8-4bf0-4390-b4f1--6dac4301076",
            "91d8dce-84bf0-4390-b4f1-c6dac4301076",
            "0x1d8dce8-4bf0-4390-b4f1-c6dac4301076",
            "91d8dce8-4bf0-4390-b4f1-c6dac430107ñ",
            "91d8dce8-4bf0-4390-b4f1-c6dac4301\u{660}76",
            "../../etc/passwd",
        ] {
            assert_eq!(session_id(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn a_command_is_an_agent_only_when_the_program_it_names_is_one() {
        assert_eq!(Agent::of("claude"), Some(Claude));
        assert_eq!(Agent::of("codex"), Some(Codex));
        assert_eq!(Agent::of("agy"), Some(Agy));
        assert_eq!(Agent::of("CLAUDE.EXE"), Some(Claude));
        assert_eq!(
            Agent::of(r"C:\Users\ana\.local\bin\claude.exe"),
            Some(Claude)
        );
        assert_eq!(Agent::of(&format!("claude --resume {ID}")), Some(Claude));
        assert_eq!(Agent::of("codex resume --last"), Some(Codex));
        assert_eq!(Agent::of(r#""C:\my tools\agy.exe" --continue"#), Some(Agy));
        for other in [
            "",
            "   ",
            "claudette",
            "my-claude",
            "clau",
            "gemini",
            "cargo test -j 4",
            "npx claude",
            "agyx",
            "codexx",
            "echo claude",
        ] {
            assert_eq!(Agent::of(other), None, "{other:?}");
        }
    }

    #[test]
    fn an_agents_key_survives_a_round_trip_and_nothing_else_is_one() {
        for agent in [Claude, Codex, Agy] {
            assert_eq!(Agent::from_key(agent.key()), Some(agent));
        }
        for bad in [
            "",
            "Claude",
            "CODEX",
            " agy",
            "agy ",
            "gemini",
            "claude.exe",
        ] {
            assert_eq!(Agent::from_key(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn only_claude_can_be_tied_to_an_exact_session() {
        assert!(Claude.identifiable());
        assert!(!Codex.identifiable());
        assert!(!Agy.identifiable());
    }

    #[test]
    fn an_id_we_read_is_run_and_a_guess_is_only_typed() {
        let exact = resume(&saved(Claude, Some(ID)));
        assert_eq!(exact.text, format!("claude --resume {ID}"));
        assert!(exact.enter);
        assert_eq!(exact.bytes(), format!("claude --resume {ID}\r").as_bytes());

        for (agent, text) in [
            (Claude, "claude --continue"),
            (Codex, "codex resume --last"),
            (Agy, "agy --continue"),
        ] {
            let line = resume(&saved(agent, None));
            assert_eq!(line.text, text);
            assert!(!line.enter, "{text} is a guess");
            assert_eq!(line.bytes(), text.as_bytes(), "no newline for {text}");
        }
    }

    #[test]
    fn an_id_that_is_not_a_uuid_falls_back_to_the_line_a_human_must_confirm() {
        for bad in ["", "--last", "x; calc", ID.strip_suffix('6').unwrap()] {
            for (agent, text) in [
                (Claude, "claude --continue"),
                (Codex, "codex resume --last"),
                (Agy, "agy --continue"),
            ] {
                let line = resume(&saved(agent, Some(bad)));
                assert_eq!(
                    line,
                    Line {
                        text: text.to_string(),
                        enter: false
                    },
                    "{bad:?}"
                );
            }
        }
    }

    #[test]
    fn a_cli_that_grows_an_id_is_run_the_same_way_claude_is() {
        assert_eq!(
            resume(&saved(Codex, Some(ID))),
            Line {
                text: format!("codex resume {ID}"),
                enter: true
            }
        );
        assert_eq!(
            resume(&saved(Agy, Some(ID))),
            Line {
                text: format!("agy --conversation {ID}"),
                enter: true
            }
        );
    }

    /// Verbatim from `~/.claude/sessions/17672.json` on the machine this was
    /// written on, with the one field that is not ours to care about cut.
    fn record() -> String {
        format!(
            r#"{{"pid":17672,"sessionId":"{ID}","cwd":"C:\\Users\\giord\\x",
             "startedAt":1796131022700,"procStart":"134406046201823230",
             "version":"2.1.333","kind":"interactive","entrypoint":"cli",
             "name":"foot-terminal-aa","nameSource":"derived","status":"busy"}}"#
        )
    }

    const PID: u32 = 17672;
    const START: u64 = 134_406_046_201_823_230;

    #[test]
    fn a_live_interactive_record_gives_up_its_id() {
        assert_eq!(registry_id(&record(), PID, START), Some(ID.to_string()));
    }

    #[test]
    fn a_record_that_is_not_this_very_process_is_refused() {
        let text = record();
        assert_eq!(registry_id(&text, PID + 1, START), None, "another pid");
        assert_eq!(registry_id(&text, PID, START + 1), None, "a reused pid");
        assert_eq!(registry_id(&text, PID, 0), None);
        assert_eq!(
            registry_id(
                &text.replace("134406046201823230", "134406046201823231"),
                PID,
                START
            ),
            None,
            "the record and the process disagree"
        );
        assert_eq!(
            registry_id(
                &text.replace(
                    r#""procStart":"134406046201823230""#,
                    r#""procStart":134406046201823230"#
                ),
                PID,
                START
            ),
            None,
            "claude writes the creation time as a string"
        );
    }

    #[test]
    fn only_an_interactive_session_counts() {
        let text = record();
        for kind in ["\"print\"", "\"\"", "null", "7", "[\"interactive\"]"] {
            let other = text.replace("\"interactive\"", kind);
            assert_eq!(registry_id(&other, PID, START), None, "{kind}");
        }
        assert_eq!(
            registry_id(&text.replace("\"kind\":\"interactive\",", ""), PID, START),
            None,
            "a record with no kind at all"
        );
    }

    #[test]
    fn a_registry_file_that_is_damaged_or_hostile_yields_nothing() {
        let whole = record();
        for bad in [
            "",
            "   ",
            "{",
            "null",
            "[]",
            "nonsense",
            r#"{"kind":"interactive"}"#,
        ] {
            assert_eq!(registry_id(bad, PID, START), None, "{bad:?}");
        }
        for end in (0..whole.len() - 1).filter(|end| whole.is_char_boundary(*end)) {
            assert_eq!(
                registry_id(&whole[..end], PID, START),
                None,
                "the first {end} bytes were read as a session"
            );
        }
        for id in [
            "\"\"",
            "null",
            "7",
            "\"--last\"",
            "\"x; shutdown /s\"",
            "\"91D8DCE8-4BF0-4390-B4F1-C6DAC4301076\"",
            "[\"91d8dce8-4bf0-4390-b4f1-c6dac4301076\"]",
        ] {
            let other = whole.replace(&format!("\"{ID}\""), id);
            assert_eq!(registry_id(&other, PID, START), None, "{id}");
        }
    }
}
