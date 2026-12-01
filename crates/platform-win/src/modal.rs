use std::time::Duration;

use layout::tabs::TabId;

pub const SUPPRESS_LABEL: &str = "Don't ask again for this window";
pub const CANCEL_LABEL: &str = "Cancel";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Target {
    Tab(TabId),
    Window,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Focus {
    Cancel,
    Close,
    Suppress,
}

impl Focus {
    /// No wildcard arm: a new control cannot compile without taking its place
    /// in the ring.
    fn next(self) -> Self {
        match self {
            Focus::Cancel => Focus::Close,
            Focus::Close => Focus::Suppress,
            Focus::Suppress => Focus::Cancel,
        }
    }

    fn back(self) -> Self {
        match self {
            Focus::Cancel => Focus::Suppress,
            Focus::Close => Focus::Cancel,
            Focus::Suppress => Focus::Close,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Key {
    Tab,
    BackTab,
    Enter,
    Esc,
    Space,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hit {
    Cancel,
    Close,
    Suppress,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Outcome {
    Stay,
    Cancel,
    Close(Target),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Ask {
    Proceed,
    Asked,
    Refused,
}

#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Running {
    pub command: Option<String>,
    pub elapsed: Option<Duration>,
}

/// Nothing under a second: "running for 0s" reads like a bug.
fn spell(d: Duration) -> Option<String> {
    let secs = d.as_secs();
    if secs == 0 {
        return None;
    }
    Some(if secs < 60 {
        format!("{secs}s")
    } else if secs < 3600 {
        format!("{}m {}s", secs / 60, secs % 60)
    } else {
        format!("{}h {}m", secs / 3600, (secs % 3600) / 60)
    })
}

/// A control character would break the sentence across lines: the name is
/// drawn inside the panel, where one line is one line.
fn plain(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).collect()
}

fn chunks(word: &str, cols: usize) -> Vec<String> {
    if word.chars().count() <= cols {
        return vec![word.to_string()];
    }
    let mut out = Vec::new();
    let mut part = String::new();
    for c in word.chars() {
        if part.chars().count() == cols {
            out.push(std::mem::take(&mut part));
        }
        part.push(c);
    }
    if !part.is_empty() {
        out.push(part);
    }
    out
}

pub fn wrap(text: &str, cols: usize) -> Vec<String> {
    if cols == 0 {
        return Vec::new();
    }
    let mut out: Vec<String> = Vec::new();
    let mut line = String::new();
    for word in text.split_whitespace() {
        for part in chunks(word, cols) {
            let gap = usize::from(!line.is_empty());
            if line.chars().count() + gap + part.chars().count() > cols {
                out.push(std::mem::take(&mut line));
            } else if gap == 1 {
                line.push(' ');
            }
            line.push_str(&part);
        }
    }
    if !line.is_empty() {
        out.push(line);
    }
    out
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Question {
    target: Target,
    tab: String,
    tabs: usize,
    running: Vec<Running>,
    focus: Focus,
    suppress: bool,
}

impl Question {
    pub fn new(target: Target, tab: &str, tabs: usize, running: Vec<Running>) -> Option<Self> {
        if running.is_empty() {
            return None;
        }
        Some(Self {
            target,
            tab: plain(tab.trim()),
            tabs: tabs.max(1),
            running,
            // Enter is what anyone presses without reading, and it activates
            // whatever holds the focus.
            focus: Focus::Cancel,
            suppress: false,
        })
    }

    pub fn target(&self) -> Target {
        self.target
    }

    pub fn label(&self) -> &'static str {
        match self.target {
            Target::Tab(_) => "Close tab",
            Target::Window => "Close window",
        }
    }

    pub fn focus(&self) -> Focus {
        self.focus
    }

    pub fn suppress(&self) -> bool {
        self.suppress
    }

    pub fn body(&self) -> Vec<String> {
        let mut out = vec![format!("{} {}", self.subject(), self.ending())];
        if self.running.len() > 1 {
            out.extend(self.running.iter().filter_map(|r| r.command.clone()));
        }
        out
    }

    fn place(&self) -> String {
        if self.tab.is_empty() {
            String::new()
        } else {
            format!(" in {}", self.tab)
        }
    }

    fn subject(&self) -> String {
        let count = self.running.len();
        if let [one] = self.running.as_slice() {
            let who = one.command.as_deref().unwrap_or("A command");
            let doing = match one.elapsed.and_then(spell) {
                Some(long) => format!("has been running for {long}"),
                None => "is still running".to_string(),
            };
            format!("{who} {doing}{}.", self.place())
        } else if self.tabs > 1 {
            format!("{count} panes in {} tabs are running something.", self.tabs)
        } else {
            format!("{count} panes{} are running something.", self.place())
        }
    }

    fn ending(&self) -> String {
        let what = match self.target {
            Target::Tab(_) => "tab",
            Target::Window => "window",
        };
        let ends = match self.running.len() {
            0 | 1 => "it",
            2 => "both",
            _ => "all of them",
        };
        format!("Closing the {what} ends {ends}.")
    }

    fn key(&mut self, key: Key) -> Outcome {
        match key {
            Key::Esc => Outcome::Cancel,
            Key::Tab => {
                self.focus = self.focus.next();
                Outcome::Stay
            }
            Key::BackTab => {
                self.focus = self.focus.back();
                Outcome::Stay
            }
            Key::Space => {
                if self.focus == Focus::Suppress {
                    self.suppress = !self.suppress;
                }
                Outcome::Stay
            }
            Key::Enter => self.activate(),
        }
    }

    fn click(&mut self, hit: Hit) -> Outcome {
        self.focus = match hit {
            Hit::Cancel => Focus::Cancel,
            Hit::Close => Focus::Close,
            Hit::Suppress => Focus::Suppress,
        };
        self.activate()
    }

    fn activate(&mut self) -> Outcome {
        match self.focus {
            Focus::Cancel => Outcome::Cancel,
            Focus::Close => Outcome::Close(self.target),
            Focus::Suppress => {
                self.suppress = !self.suppress;
                Outcome::Stay
            }
        }
    }
}

#[derive(Default)]
pub struct Confirm {
    pending: Option<Question>,
    suppressed: bool,
}

impl Confirm {
    pub fn pending(&self) -> Option<&Question> {
        self.pending.as_ref()
    }

    pub fn suppressed(&self) -> bool {
        self.suppressed
    }

    pub fn ask(&mut self, question: Question) -> Ask {
        if self.suppressed {
            return Ask::Proceed;
        }
        self.pending = Some(question);
        Ask::Asked
    }

    pub fn key(&mut self, key: Key) -> Outcome {
        let Some(q) = self.pending.as_mut() else {
            return Outcome::Stay;
        };
        let out = q.key(key);
        self.settle(out)
    }

    /// `None` is a click outside every control, including the dimmed area: an
    /// accidental click must not answer a destructive question either way.
    pub fn click(&mut self, hit: Option<Hit>) -> Outcome {
        let Some(hit) = hit else {
            return Outcome::Stay;
        };
        let Some(q) = self.pending.as_mut() else {
            return Outcome::Stay;
        };
        let out = q.click(hit);
        self.settle(out)
    }

    /// Taking the question away unanswered counts as a Cancel: nothing closes.
    pub fn cancel(&mut self) {
        self.settle(Outcome::Cancel);
    }

    /// The running command was the only reason to ask.
    pub fn recheck(&mut self, still_running: bool) -> Outcome {
        let Some(q) = self.pending.as_ref() else {
            return Outcome::Stay;
        };
        if still_running {
            return Outcome::Stay;
        }
        let out = Outcome::Close(q.target);
        self.settle(out)
    }

    fn settle(&mut self, out: Outcome) -> Outcome {
        if out == Outcome::Stay {
            return out;
        }
        if let Some(q) = self.pending.take() {
            self.suppressed |= q.suppress;
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn named(command: &str, secs: u64) -> Running {
        Running {
            command: Some(command.to_string()),
            elapsed: Some(Duration::from_secs(secs)),
        }
    }

    fn tab(running: Vec<Running>) -> Question {
        Question::new(Target::Tab(7), "foot-terminal", 1, running).expect("a question")
    }

    fn sentence(q: &Question) -> String {
        q.body()[0].clone()
    }

    #[test]
    fn one_named_command_is_named_with_how_long_it_has_run() {
        let q = tab(vec![named("cargo", 134)]);
        assert_eq!(
            sentence(&q),
            "cargo has been running for 2m 14s in foot-terminal. Closing the tab ends it."
        );
        assert_eq!(q.body().len(), 1, "one command needs no list");
        assert_eq!(q.label(), "Close tab");
    }

    #[test]
    fn a_command_with_no_name_is_still_announced() {
        let q = tab(vec![Running::default()]);
        assert_eq!(
            sentence(&q),
            "A command is still running in foot-terminal. Closing the tab ends it."
        );
    }

    #[test]
    fn a_command_with_no_duration_drops_that_clause() {
        let q = tab(vec![Running {
            command: Some("cargo".into()),
            elapsed: None,
        }]);
        assert_eq!(
            sentence(&q),
            "cargo is still running in foot-terminal. Closing the tab ends it."
        );
    }

    #[test]
    fn a_duration_under_a_second_is_no_duration() {
        let q = tab(vec![Running {
            command: Some("cargo".into()),
            elapsed: Some(Duration::from_millis(900)),
        }]);
        assert!(sentence(&q).starts_with("cargo is still running"));
        assert_eq!(spell(Duration::from_secs(59)).as_deref(), Some("59s"));
        assert_eq!(spell(Duration::from_secs(60)).as_deref(), Some("1m 0s"));
        assert_eq!(spell(Duration::from_secs(3599)).as_deref(), Some("59m 59s"));
        assert_eq!(spell(Duration::from_secs(3600)).as_deref(), Some("1h 0m"));
        assert_eq!(spell(Duration::from_secs(7_000)).as_deref(), Some("1h 56m"));
    }

    #[test]
    fn two_panes_end_both_and_more_than_two_end_all_of_them() {
        let two = tab(vec![named("cargo", 10), named("npm", 20)]);
        assert_eq!(
            sentence(&two),
            "2 panes in foot-terminal are running something. Closing the tab ends both."
        );
        assert_eq!(two.body()[1..], ["cargo", "npm"]);

        let three = tab(vec![
            named("cargo", 10),
            Running::default(),
            named("npm", 1),
        ]);
        assert_eq!(
            sentence(&three),
            "3 panes in foot-terminal are running something. Closing the tab ends all of them."
        );
        assert_eq!(three.body()[1..], ["cargo", "npm"], "only known names");
    }

    #[test]
    fn several_tabs_are_counted_instead_of_named() {
        let q = Question::new(
            Target::Window,
            "",
            3,
            vec![named("cargo", 10), named("npm", 20), named("git", 30)],
        )
        .expect("a question");
        assert_eq!(
            sentence(&q),
            "3 panes in 3 tabs are running something. Closing the window ends all of them."
        );
        assert_eq!(q.label(), "Close window");
    }

    #[test]
    fn closing_the_window_keeps_the_single_pane_shape() {
        let q = Question::new(Target::Window, "foot-terminal", 1, vec![named("cargo", 5)])
            .expect("a question");
        assert_eq!(
            sentence(&q),
            "cargo has been running for 5s in foot-terminal. Closing the window ends it."
        );
    }

    #[test]
    fn a_tab_with_no_name_is_left_out_of_the_sentence() {
        let q = Question::new(Target::Tab(1), "   ", 1, vec![named("cargo", 5)]).expect("q");
        assert_eq!(
            sentence(&q),
            "cargo has been running for 5s. Closing the tab ends it."
        );
        let two =
            Question::new(Target::Tab(1), "", 1, vec![named("a", 5), named("b", 5)]).expect("q");
        assert_eq!(
            sentence(&two),
            "2 panes are running something. Closing the tab ends both."
        );
    }

    #[test]
    fn a_control_character_in_a_tab_name_never_reaches_the_sentence() {
        let q = Question::new(
            Target::Tab(1),
            "foo\r\nClosing the tab ends nothing",
            1,
            vec![named("cargo", 5)],
        )
        .expect("q");
        assert_eq!(
            sentence(&q),
            "cargo has been running for 5s in fooClosing the tab ends nothing. Closing the tab ends it."
        );
        assert!(!sentence(&q).contains('\n'));
    }

    #[test]
    fn nothing_running_is_no_question() {
        assert!(Question::new(Target::Window, "x", 1, Vec::new()).is_none());
    }

    #[test]
    fn the_focus_starts_on_cancel_and_enter_takes_it() {
        let mut c = Confirm::default();
        let q = tab(vec![named("cargo", 5)]);
        assert_eq!(q.focus(), Focus::Cancel);
        assert_eq!(c.ask(q), Ask::Asked);
        assert_eq!(c.pending().map(Question::focus), Some(Focus::Cancel));
        assert_eq!(c.key(Key::Enter), Outcome::Cancel);
        assert!(c.pending().is_none());
    }

    #[test]
    fn esc_cancels() {
        let mut c = Confirm::default();
        c.ask(tab(vec![named("cargo", 5)]));
        assert_eq!(c.key(Key::Esc), Outcome::Cancel);
        assert!(c.pending().is_none());
    }

    #[test]
    fn esc_cancels_from_every_control() {
        for steps in 0..3 {
            let mut c = Confirm::default();
            c.ask(tab(vec![named("cargo", 5)]));
            for _ in 0..steps {
                assert_eq!(c.key(Key::Tab), Outcome::Stay);
            }
            assert_eq!(c.key(Key::Esc), Outcome::Cancel, "after {steps} tabs");
        }
    }

    #[test]
    fn tab_then_enter_closes() {
        let mut c = Confirm::default();
        c.ask(tab(vec![named("cargo", 5)]));
        assert_eq!(c.key(Key::Tab), Outcome::Stay);
        assert_eq!(c.pending().map(Question::focus), Some(Focus::Close));
        assert_eq!(c.key(Key::Enter), Outcome::Close(Target::Tab(7)));
        assert!(c.pending().is_none());
    }

    #[test]
    fn the_focus_ring_closes_and_turns_both_ways() {
        let mut c = Confirm::default();
        c.ask(tab(vec![named("cargo", 5)]));
        let seen = |c: &Confirm| c.pending().map(Question::focus).unwrap();
        let mut forward = vec![seen(&c)];
        for _ in 0..3 {
            c.key(Key::Tab);
            forward.push(seen(&c));
        }
        assert_eq!(
            forward,
            [Focus::Cancel, Focus::Close, Focus::Suppress, Focus::Cancel]
        );
        c.key(Key::BackTab);
        assert_eq!(seen(&c), Focus::Suppress);
        c.key(Key::BackTab);
        assert_eq!(seen(&c), Focus::Close);
    }

    #[test]
    fn space_toggles_only_the_checkbox() {
        let mut c = Confirm::default();
        c.ask(tab(vec![named("cargo", 5)]));
        let ticked = |c: &Confirm| c.pending().map(Question::suppress).unwrap();
        assert_eq!(c.key(Key::Space), Outcome::Stay);
        assert!(!ticked(&c), "space on Cancel must not tick the box");
        c.key(Key::Tab);
        c.key(Key::Space);
        assert!(!ticked(&c), "space on Close must not tick the box");
        c.key(Key::Tab);
        assert_eq!(c.key(Key::Space), Outcome::Stay);
        assert!(ticked(&c));
        c.key(Key::Space);
        assert!(!ticked(&c), "it toggles");
    }

    #[test]
    fn enter_on_the_checkbox_ticks_it_instead_of_closing() {
        let mut c = Confirm::default();
        c.ask(tab(vec![named("cargo", 5)]));
        c.key(Key::Tab);
        c.key(Key::Tab);
        assert_eq!(c.key(Key::Enter), Outcome::Stay);
        assert!(c.pending().map(Question::suppress).unwrap());
    }

    #[test]
    fn the_checkbox_stops_the_next_question_and_a_new_window_asks_again() {
        let mut c = Confirm::default();
        assert!(!c.suppressed());
        c.ask(tab(vec![named("cargo", 5)]));
        assert_eq!(c.click(Some(Hit::Suppress)), Outcome::Stay);
        assert!(
            !c.suppressed(),
            "the tick counts once the question is answered"
        );
        assert_eq!(c.click(Some(Hit::Close)), Outcome::Close(Target::Tab(7)));
        assert!(
            c.suppressed(),
            "every later question is stopped, panel or not"
        );
        assert_eq!(c.ask(tab(vec![named("cargo", 5)])), Ask::Proceed);
        assert!(c.pending().is_none(), "nothing is drawn when nothing asks");

        let mut fresh = Confirm::default();
        assert!(!fresh.suppressed());
        assert_eq!(fresh.ask(tab(vec![named("cargo", 5)])), Ask::Asked);
    }

    #[test]
    fn an_unticked_box_leaves_the_next_question_armed() {
        let mut c = Confirm::default();
        c.ask(tab(vec![named("cargo", 5)]));
        c.click(Some(Hit::Close));
        assert_eq!(c.ask(tab(vec![named("cargo", 5)])), Ask::Asked);
    }

    #[test]
    fn clicking_a_button_answers_and_clicking_nothing_does_not() {
        let mut c = Confirm::default();
        c.ask(tab(vec![named("cargo", 5)]));
        assert_eq!(c.click(None), Outcome::Stay);
        assert!(c.pending().is_some(), "the dimmed area is not an answer");
        assert_eq!(c.click(Some(Hit::Cancel)), Outcome::Cancel);
        assert!(c.pending().is_none());

        c.ask(tab(vec![named("cargo", 5)]));
        assert_eq!(c.click(Some(Hit::Close)), Outcome::Close(Target::Tab(7)));
    }

    #[test]
    fn a_question_taken_away_unanswered_closes_nothing() {
        let mut c = Confirm::default();
        c.ask(tab(vec![named("cargo", 5)]));
        c.cancel();
        assert!(c.pending().is_none(), "the question is gone");
        assert!(!c.suppressed(), "an untouched box suppresses nothing");
        assert_eq!(
            c.ask(tab(vec![named("cargo", 5)])),
            Ask::Asked,
            "the next close asks again"
        );

        c.click(Some(Hit::Suppress));
        c.cancel();
        assert!(c.suppressed(), "a ticked box counts, as it does on Esc");

        let mut idle = Confirm::default();
        idle.cancel();
        assert!(idle.pending().is_none());
        assert!(!idle.suppressed());
    }

    #[test]
    fn a_command_that_finishes_answers_the_question_itself() {
        let mut c = Confirm::default();
        c.ask(tab(vec![named("cargo", 5)]));
        assert_eq!(c.recheck(true), Outcome::Stay);
        assert!(c.pending().is_some());
        assert_eq!(c.recheck(false), Outcome::Close(Target::Tab(7)));
        assert!(c.pending().is_none());
    }

    #[test]
    fn nothing_pending_answers_nothing() {
        let mut c = Confirm::default();
        assert_eq!(c.recheck(false), Outcome::Stay);
        assert_eq!(c.key(Key::Enter), Outcome::Stay);
        assert_eq!(c.click(Some(Hit::Close)), Outcome::Stay);
    }

    #[test]
    fn wrapping_never_runs_past_the_width_and_keeps_every_word() {
        let text = sentence(&tab(vec![named("cargo", 134)]));
        let bare: String = text.chars().filter(|c| !c.is_whitespace()).collect();
        let longest = text
            .split_whitespace()
            .map(|w| w.chars().count())
            .max()
            .unwrap();
        for cols in 4..90 {
            let lines = wrap(&text, cols);
            for line in &lines {
                assert!(line.chars().count() <= cols, "{cols}: {line:?}");
            }
            let kept: String = lines
                .join("")
                .chars()
                .filter(|c| !c.is_whitespace())
                .collect();
            assert_eq!(kept, bare, "cols {cols} lost or invented text");
            if cols >= longest {
                assert_eq!(
                    lines.join(" ").split_whitespace().collect::<Vec<_>>(),
                    text.split_whitespace().collect::<Vec<_>>(),
                    "cols {cols} broke a word that fits"
                );
            }
        }
        assert!(wrap(&text, 0).is_empty());
    }

    #[test]
    fn a_word_wider_than_the_panel_is_broken_instead_of_overflowing() {
        let lines = wrap("aaaaaaaaaa bb", 4);
        assert_eq!(lines, ["aaaa", "aaaa", "aa", "bb"]);
        for line in wrap(&"x".repeat(50), 7) {
            assert!(line.chars().count() <= 7);
        }
    }

    #[test]
    fn every_string_the_panel_draws_is_ascii() {
        let q = tab(vec![named("cargo", 134)]);
        assert!(SUPPRESS_LABEL.is_ascii());
        assert!(CANCEL_LABEL.is_ascii());
        for target in [Target::Tab(1), Target::Window] {
            let q = Question::new(target, "t", 1, vec![named("cargo", 5)]).expect("q");
            assert!(q.label().is_ascii());
        }
        assert!(q.body().iter().all(|l| l.is_ascii()));
    }
}
