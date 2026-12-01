mod policy;
mod probe;

pub use policy::{Agent, Line, Saved, resume, session_id};

#[cfg(test)]
pub(crate) use probe::fixture;

use std::path::PathBuf;

use vt_core::{CommandState, Terminal};

/// A claude that registers nothing must not walk the process table for ever.
const LOOKS: u32 = 64;

struct Live {
    agent: Agent,
    id: Option<String>,
    looks: u32,
}

struct Restored {
    saved: Saved,
    line: Option<Line>,
}

pub struct State {
    live: Option<Live>,
    restored: Option<Restored>,
    sessions: Option<PathBuf>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            live: None,
            restored: None,
            sessions: probe::sessions_dir(),
        }
    }
}

impl State {
    pub fn restored(saved: Saved) -> Self {
        Self {
            restored: Some(Restored {
                line: Some(resume(&saved)),
                saved,
            }),
            ..Self::default()
        }
    }

    #[cfg(test)]
    pub(crate) fn sessions_in(&mut self, dir: PathBuf) {
        self.sessions = Some(dir);
    }

    pub fn saved(&self) -> Option<Saved> {
        match self.live.as_ref() {
            Some(live) => Some(Saved {
                agent: live.agent,
                id: live.id.clone(),
            }),
            None => self.restored.as_ref().map(|r| r.saved.clone()),
        }
    }

    /// Called when a pane has read output, so the work is paid for by the
    /// shell's own bytes rather than by a timer.
    pub fn observe(&mut self, term: &Terminal, shell: Option<u32>) {
        if term.command_state() != CommandState::Running {
            self.live = None;
            return;
        }
        // Whatever the shell started, it is now the truth about this pane: the
        // line we meant to type would land in a running command.
        self.restored = None;
        let Some(agent) = term.command_name().and_then(Agent::of) else {
            self.live = None;
            return;
        };
        let dir = self.sessions.as_deref();
        let live = match self.live.as_mut() {
            Some(live) if live.agent == agent => live,
            _ => self.live.insert(Live {
                agent,
                id: None,
                looks: 0,
            }),
        };
        if live.id.is_some() || !agent.identifiable() || live.looks >= LOOKS {
            return;
        }
        if let (Some(shell), Some(dir)) = (shell, dir) {
            // claude creates the directory on its first run, so a stat that spent a
            // look would leave no budget for the moment it appears.
            if !dir.is_dir() {
                return;
            }
            live.looks += 1;
            live.id = probe::claude_id_in(dir, shell);
        }
    }

    pub fn due(&mut self, term: &Terminal) -> Option<Line> {
        if !term.prompt_seen() {
            return None;
        }
        self.restored.as_mut()?.line.take()
    }
}

#[cfg(test)]
mod tests {
    use super::policy::Agent::{Agy, Claude, Codex};
    use super::*;
    use vt_core::{TermSize, Terminal};

    const ID: &str = "91d8dce8-4bf0-4390-b4f1-c6dac4301076";

    fn term() -> Terminal {
        Terminal::new(TermSize::new(40, 6))
    }

    fn saved(agent: Agent, id: Option<&str>) -> Saved {
        Saved {
            agent,
            id: id.map(str::to_string),
        }
    }

    fn prompt(t: &mut Terminal) {
        t.feed(b"PS C:\\> \x1b]133;A\x1b\\\x1b]133;B\x1b\\");
    }

    fn start(t: &mut Terminal, command: &str) {
        t.feed(format!("\x1b]133;C;cmd={command}\x1b\\").as_bytes());
    }

    #[test]
    fn a_pane_with_no_agent_has_nothing_to_save_and_nothing_to_type() {
        let mut t = term();
        let mut state = State::default();
        assert_eq!(state.saved(), None);
        assert_eq!(state.due(&t), None, "no prompt yet");
        prompt(&mut t);
        assert_eq!(state.due(&t), None);
        state.observe(&t, None);
        assert_eq!(state.saved(), None);
    }

    #[test]
    fn the_line_waits_for_the_prompt_and_is_only_ever_typed_once() {
        let mut t = term();
        let mut state = State::restored(saved(Claude, Some(ID)));
        assert_eq!(state.due(&t), None, "the shell is still starting");
        t.feed(b"Windows PowerShell\r\n");
        assert_eq!(state.due(&t), None);
        prompt(&mut t);
        let line = state.due(&t).expect("a line to type");
        assert_eq!(line.bytes(), format!("claude --resume {ID}\r").as_bytes());
        assert_eq!(state.due(&t), None, "a second prompt must type nothing");
    }

    #[test]
    fn a_restored_pane_keeps_asking_for_its_agent_until_its_shell_runs_something() {
        let mut t = term();
        let mut state = State::restored(saved(Codex, None));
        assert_eq!(state.saved(), Some(saved(Codex, None)));
        prompt(&mut t);
        state.observe(&t, None);
        assert_eq!(
            state.saved(),
            Some(saved(Codex, None)),
            "a prompt is not a command"
        );
        assert_eq!(
            state.due(&t).map(|l| l.text).as_deref(),
            Some("codex resume --last")
        );
        assert_eq!(state.saved(), Some(saved(Codex, None)), "nothing ran yet");

        start(&mut t, "dir");
        state.observe(&t, None);
        assert_eq!(
            state.saved(),
            None,
            "the pane is running something else now"
        );
    }

    #[test]
    fn the_line_is_dropped_when_a_command_beat_it_to_the_shell() {
        let mut t = term();
        let mut state = State::restored(saved(Claude, Some(ID)));
        prompt(&mut t);
        start(&mut t, "cargo build");
        state.observe(&t, None);
        assert_eq!(state.due(&t), None, "never type into a running command");
    }

    #[test]
    fn an_agent_the_shell_reports_is_what_the_pane_saves() {
        let mut t = term();
        let mut state = State::default();
        for (command, agent) in [
            ("claude", Claude),
            ("codex resume --last", Codex),
            (r"C:\bin\agy.exe --continue", Agy),
        ] {
            let mut t = term();
            start(&mut t, command);
            state.observe(&t, None);
            assert_eq!(state.saved(), Some(saved(agent, None)), "{command}");
        }

        start(&mut t, "cargo test");
        state.observe(&t, None);
        assert_eq!(state.saved(), None, "cargo is not an agent");
    }

    #[test]
    fn an_agent_that_ended_is_no_longer_saved() {
        let mut t = term();
        let mut state = State::default();
        start(&mut t, "claude");
        state.observe(&t, None);
        assert_eq!(state.saved(), Some(saved(Claude, None)));
        t.feed(b"\x1b]133;D;0\x1b\\");
        state.observe(&t, None);
        assert_eq!(state.saved(), None, "claude exited");
    }

    #[test]
    fn a_pane_looks_for_a_session_where_claude_writes_one() {
        let dir = State::default().sessions.expect("a sessions directory");
        assert!(
            dir.ends_with(std::path::Path::new(".claude").join("sessions")),
            "{dir:?} is not where claude registers a run"
        );
        assert!(
            State::restored(saved(Claude, None)).sessions.is_some(),
            "a restored pane looks there too"
        );
    }

    #[test]
    fn the_session_of_a_running_claude_is_read_under_its_own_shell_and_then_kept() {
        let dir = fixture::scratch("state");
        let mut child = fixture::sleeper();
        let pid = child.id();
        fixture::registered(&dir, pid, ID);

        let mut t = term();
        start(&mut t, "claude");
        let mut state = State::default();
        state.sessions_in(dir.clone());
        state.observe(&t, Some(std::process::id()));
        let found = state.saved();
        let first = state.live.as_ref().expect("a live agent").looks;

        let _ = child.kill();
        let _ = child.wait();
        std::fs::remove_file(dir.join(format!("{pid}.json"))).unwrap();
        state.observe(&t, Some(std::process::id()));

        assert_eq!(
            found,
            Some(saved(Claude, Some(ID))),
            "the id the registry names"
        );
        assert_eq!(first, 1, "the first look found it");
        assert_eq!(
            state.saved(),
            Some(saved(Claude, Some(ID))),
            "a later look must not take the id away"
        );
        assert_eq!(
            state.live.as_ref().expect("a live agent").looks,
            1,
            "nothing is walked once the id is known"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn looking_for_the_session_gives_up_rather_than_walking_for_ever() {
        let dir = fixture::scratch("budget");
        let mut t = term();
        let mut state = State::default();
        state.sessions_in(dir.clone());
        start(&mut t, "claude");
        // A pid no process can have: every look fails and none of them finds an
        // id, which is the only case that runs the budget down.
        for _ in 0..LOOKS + 10 {
            state.observe(&t, Some(0xffff_fffe));
        }
        let looks = state.live.as_ref().expect("a live agent").looks;
        assert_eq!(looks, LOOKS);
        assert_eq!(state.saved(), Some(saved(Claude, None)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_sessions_directory_that_is_not_there_costs_no_walk_and_no_budget() {
        let root = fixture::scratch("late");
        let dir = root.join("sessions");
        let mut t = term();
        let mut state = State::default();
        state.sessions_in(dir.clone());
        start(&mut t, "claude");
        for _ in 0..LOOKS + 10 {
            state.observe(&t, Some(std::process::id()));
        }
        let kept = state.live.as_ref().expect("a live agent").looks;

        std::fs::create_dir_all(&dir).unwrap();
        let mut child = fixture::sleeper();
        fixture::registered(&dir, child.id(), ID);
        state.observe(&t, Some(std::process::id()));
        let found = state.saved();
        let _ = child.kill();
        let _ = child.wait();
        let _ = std::fs::remove_dir_all(&root);

        assert_eq!(kept, 0, "a directory that is not there is never walked");
        assert_eq!(
            found,
            Some(saved(Claude, Some(ID))),
            "the budget must still be whole when claude creates the directory"
        );
    }

    #[test]
    fn a_cli_whose_session_cannot_be_known_is_never_looked_up() {
        let mut t = term();
        let mut state = State::default();
        start(&mut t, "codex");
        for _ in 0..3 {
            state.observe(&t, Some(0xffff_fffe));
        }
        assert_eq!(state.live.as_ref().expect("a live agent").looks, 0);
    }
}
