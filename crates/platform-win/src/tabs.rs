use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

use input::Key;
use input::field::Field;
use layout::Rect;
use layout::icon::{self, Icon, Place};
use layout::tabs::{Strip, TabId};

use crate::panes::Panes;
use crate::session::{self, Session};
use crate::sidebar::Item;

#[derive(Default)]
struct Meta {
    dir: Option<PathBuf>,
    folder: String,
    path: String,
    name: Option<String>,
    activity: bool,
    command: Option<String>,
    place: Place,
    /// Until a restored tab is shown, what it prints is its shell starting.
    unseen: bool,
}

impl Meta {
    /// The `.git` probe only runs when the directory changes: OSC 7 reports it
    /// once per prompt, and this is called every frame.
    fn show(&mut self, dir: Option<&Path>, home: Option<&Path>) {
        if self.dir.as_deref() == dir {
            return;
        }
        self.dir = dir.map(Path::to_path_buf);
        self.folder = dir.map(folder_name).unwrap_or_default();
        self.path = dir.map(|d| display_path(d, home)).unwrap_or_default();
        self.place = dir
            .map(|d| place(d, home, |p| p.exists()))
            .unwrap_or_default();
    }

    fn title(&self) -> &str {
        self.name.as_deref().unwrap_or(&self.folder)
    }

    fn icon(&self) -> Icon {
        icon::pick(self.command.as_deref(), self.place)
    }
}

struct Rename {
    tab: TabId,
    field: Field,
    was: String,
}

fn renamed(typed: &str, was: &str, custom: Option<String>) -> Option<String> {
    let name = typed.trim();
    if name.is_empty() {
        None
    } else if typed == was {
        custom
    } else {
        Some(name.to_string())
    }
}

pub fn folder_name(dir: &Path) -> String {
    match dir.file_name() {
        Some(name) => name.to_string_lossy().into_owned(),
        None => dir.display().to_string(),
    }
}

// Windows paths ignore case, and `Path::strip_prefix` does not.
fn under<'a>(dir: &'a Path, base: &Path) -> Option<&'a Path> {
    let folded = |part: &std::ffi::OsStr| part.to_string_lossy().to_lowercase();
    let mut rest = dir.components();
    for want in base.components() {
        if folded(rest.next()?.as_os_str()) != folded(want.as_os_str()) {
            return None;
        }
    }
    Some(rest.as_path())
}

pub fn display_path(dir: &Path, home: Option<&Path>) -> String {
    if let Some(home) = home
        && let Some(rest) = under(dir, home)
    {
        return if rest.as_os_str().is_empty() {
            "~".to_string()
        } else {
            format!("~\\{}", rest.display())
        };
    }
    dir.display().to_string()
}

fn is_home(dir: &Path, home: Option<&Path>) -> bool {
    home.is_some_and(|home| under(dir, home).is_some_and(|rest| rest.as_os_str().is_empty()))
}

// `.git` is a directory in a clone but a file holding a `gitdir:` line in a
// worktree or a submodule, so the test is existence, never `is_dir`.
fn place(dir: &Path, home: Option<&Path>, exists: impl Fn(&Path) -> bool) -> Place {
    if is_home(dir, home) {
        Place::Home
    } else if dir.ancestors().any(|up| exists(&up.join(".git"))) {
        Place::Repo
    } else {
        Place::Folder
    }
}

fn expand_tilde(text: &str, home: Option<&Path>) -> PathBuf {
    match (text.strip_prefix('~'), home) {
        (Some(""), Some(home)) => home.to_path_buf(),
        (Some(rest), Some(home)) if rest.starts_with(['\\', '/']) => {
            home.join(rest.trim_start_matches(['\\', '/']))
        }
        _ => PathBuf::from(text),
    }
}

pub fn new_tab_dir(
    setting: Option<&str>,
    home: Option<&Path>,
    current: Option<&Path>,
    is_dir: impl Fn(&Path) -> bool,
) -> (Option<PathBuf>, Option<String>) {
    let fallback = home.or(current).map(Path::to_path_buf);
    let Some(wanted) = setting.map(str::trim).filter(|s| !s.is_empty()) else {
        return (fallback, None);
    };
    let dir = expand_tilde(wanted, home);
    if is_dir(&dir) {
        (Some(dir), None)
    } else {
        (
            fallback,
            Some(format!(
                "working-directory '{wanted}' is not a directory: the tab opens in the home directory"
            )),
        )
    }
}

pub fn close_message(title: &str) -> String {
    format!("\"{title}\" still has a command running. Closing the tab ends it.\n\nClose it anyway?")
}

pub fn close_window_message(panes: usize, tabs: usize) -> String {
    let running = match (panes, tabs) {
        (1, _) => "1 pane is still running a command".to_string(),
        (panes, 1) => format!("{panes} panes are still running commands"),
        (panes, tabs) => format!("{panes} panes in {tabs} tabs are still running commands"),
    };
    let ends = if panes == 1 { "it" } else { "them" };
    format!("{running}. Closing the window ends {ends}.\n\nClose anyway?")
}

pub struct Pumped {
    pub visible: bool,
    pub flagged: bool,
    pub more: bool,
    pub moved: bool,
}

pub struct Reaped {
    pub any: bool,
    pub switched: bool,
}

pub struct Tabs {
    strip: Strip,
    background: HashMap<TabId, Panes>,
    meta: HashMap<TabId, Meta>,
    home: Option<PathBuf>,
    rename: Option<Rename>,
}

impl Tabs {
    pub fn new(home: Option<PathBuf>) -> Self {
        let strip = Strip::new();
        let meta = HashMap::from([(strip.active(), Meta::default())]);
        Self {
            strip,
            background: HashMap::new(),
            meta,
            home,
            rename: None,
        }
    }

    pub fn restored(
        home: Option<PathBuf>,
        tabs: Vec<(Option<String>, Panes)>,
        active: usize,
    ) -> Option<(Self, Panes)> {
        let mut strip = Strip::new();
        let mut ids = vec![strip.active()];
        for _ in 1..tabs.len() {
            ids.push(strip.add());
        }
        strip.go_to(if active < tabs.len() { active } else { 0 });
        let shown = strip.active();

        let mut front = None;
        let mut background = HashMap::new();
        let mut meta = HashMap::new();
        for (id, (name, mut panes)) in ids.into_iter().zip(tabs) {
            meta.insert(
                id,
                Meta {
                    name,
                    unseen: id != shown,
                    ..Default::default()
                },
            );
            if id == shown {
                panes.shown();
                front = Some(panes);
            } else {
                background.insert(id, panes);
            }
        }
        let tabs = Self {
            strip,
            background,
            meta,
            home,
            rename: None,
        };
        Some((tabs, front?))
    }

    pub fn snapshot(&self, active: &Panes) -> Session {
        let shown = self.strip.active();
        let mut tabs: Vec<session::Tab> = Vec::new();
        let mut at = 0;
        for id in self.strip.tabs() {
            let panes = if *id == shown {
                at = tabs.len();
                active
            } else if let Some(hidden) = self.background.get(id) {
                hidden
            } else {
                continue;
            };
            let name = self.meta.get(id).and_then(|meta| meta.name.clone());
            tabs.push(panes.snapshot(name));
        }
        Session { tabs, active: at }
    }

    pub fn len(&self) -> usize {
        self.strip.len()
    }

    pub fn active(&self) -> TabId {
        self.strip.active()
    }

    pub fn active_index(&self) -> usize {
        self.strip.active_index()
    }

    pub fn id_at(&self, index: usize) -> Option<TabId> {
        self.strip.tabs().get(index).copied()
    }

    fn refresh(&mut self, active: &Panes) {
        let shown = self.strip.active();
        for (id, meta) in &mut self.meta {
            let panes = if *id == shown {
                Some(active)
            } else {
                self.background.get(id)
            };
            let Some(panes) = panes else { continue };
            meta.show(panes.dir(), self.home.as_deref());
            if meta.command.as_deref() != panes.command() {
                meta.command = panes.command().map(str::to_string);
            }
        }
    }

    pub fn title(&mut self, active: &Panes, id: TabId) -> &str {
        self.refresh(active);
        self.meta.get(&id).map_or("", Meta::title)
    }

    pub fn items(&mut self, active: &Panes) -> Vec<Item<'_>> {
        self.refresh(active);
        let shown = self.strip.active();
        self.strip
            .tabs()
            .iter()
            .filter_map(|id| {
                let meta = self.meta.get(id)?;
                let edit = self.rename.as_ref().filter(|r| r.tab == *id);
                Some(Item {
                    title: edit.map_or(meta.title(), |r| r.field.text()),
                    path: &meta.path,
                    active: *id == shown,
                    activity: meta.activity,
                    cursor: edit.map(|r| r.field.cursor()),
                    icon: meta.icon(),
                    command: meta.command.as_deref(),
                })
            })
            .collect()
    }

    pub fn renaming(&self) -> Option<usize> {
        let tab = self.rename.as_ref()?.tab;
        self.strip.tabs().iter().position(|id| *id == tab)
    }

    pub fn rename_start(&mut self, active: &Panes) {
        self.rename_confirm();
        let tab = self.strip.active();
        let was = self.title(active, tab).to_string();
        self.rename = Some(Rename {
            tab,
            field: Field::new(&was),
            was,
        });
    }

    pub fn rename_key(&mut self, key: &Key) -> bool {
        self.rename.as_mut().is_some_and(|r| r.field.key(key))
    }

    pub fn rename_confirm(&mut self) -> bool {
        let Some(edit) = self.rename.take() else {
            return false;
        };
        if let Some(meta) = self.meta.get_mut(&edit.tab) {
            meta.name = renamed(edit.field.text(), &edit.was, meta.name.take());
        }
        true
    }

    pub fn rename_cancel(&mut self) -> bool {
        self.rename.take().is_some()
    }

    pub fn add(&mut self, active: &mut Panes, fresh: Panes) -> TabId {
        self.rename_confirm();
        let was = self.strip.active();
        let id = self.strip.add();
        self.meta.insert(id, Meta::default());
        self.background
            .insert(was, std::mem::replace(active, fresh));
        id
    }

    fn follow(&mut self, active: &mut Panes, was: TabId) -> bool {
        let now = self.strip.active();
        if now == was {
            return false;
        }
        let Some(incoming) = self.background.remove(&now) else {
            self.strip.activate(was);
            return false;
        };
        self.rename_confirm();
        self.background
            .insert(was, std::mem::replace(active, incoming));
        active.shown();
        if let Some(meta) = self.meta.get_mut(&now) {
            meta.activity = false;
            meta.unseen = false;
        }
        true
    }

    pub fn activate(&mut self, active: &mut Panes, id: TabId) -> bool {
        let was = self.strip.active();
        self.strip.activate(id);
        self.follow(active, was)
    }

    pub fn select_next(&mut self, active: &mut Panes) -> bool {
        let was = self.strip.active();
        self.strip.select_next();
        self.follow(active, was)
    }

    pub fn select_previous(&mut self, active: &mut Panes) -> bool {
        let was = self.strip.active();
        self.strip.select_previous();
        self.follow(active, was)
    }

    pub fn go_to(&mut self, active: &mut Panes, index: usize) -> bool {
        let was = self.strip.active();
        self.strip.go_to(index);
        self.follow(active, was)
    }

    pub fn move_up(&mut self) -> bool {
        self.strip.move_up()
    }

    pub fn move_down(&mut self) -> bool {
        self.strip.move_down()
    }

    pub fn index_of(&self, id: TabId) -> Option<usize> {
        self.strip.index_of(id)
    }

    pub fn move_to(&mut self, id: TabId, index: usize) -> bool {
        self.strip.move_to(id, index)
    }

    /// Returns false for the last tab, which the caller closes by exiting.
    pub fn close(&mut self, active: &mut Panes, id: TabId) -> bool {
        let was = self.strip.active();
        if !self.strip.close(id) {
            return false;
        }
        self.meta.remove(&id);
        if self.rename.as_ref().is_some_and(|r| r.tab == id) {
            self.rename = None;
        }
        if id != was {
            self.background.remove(&id);
            return true;
        }
        let now = self.strip.active();
        if let Some(incoming) = self.background.remove(&now) {
            *active = incoming;
            active.shown();
        }
        if let Some(meta) = self.meta.get_mut(&now) {
            meta.activity = false;
            meta.unseen = false;
        }
        true
    }

    /// Hidden tabs are drained too: a ConPTY nobody reads blocks its child.
    pub fn pump(&mut self, active: &mut Panes, now: Instant) -> Pumped {
        let front = active.pump(now);
        let mut out = Pumped {
            visible: front.read,
            flagged: false,
            more: front.more,
            moved: front.moved,
        };
        for (id, panes) in &mut self.background {
            let back = panes.pump(now);
            out.more |= back.more;
            out.moved |= back.moved;
            if back.read
                && let Some(meta) = self.meta.get_mut(id)
                && !meta.activity
                && !meta.unseen
            {
                meta.activity = true;
                out.flagged = true;
            }
        }
        out
    }

    pub fn reap(&mut self, active: &mut Panes, now: Instant, area: Rect) -> Reaped {
        let front = active.reap(now, area);
        let mut any = front;
        let mut emptied = Vec::new();
        for (id, panes) in &mut self.background {
            if panes.reap(now, area) {
                any = true;
                if panes.is_empty() {
                    emptied.push(*id);
                }
            }
        }
        for id in emptied {
            self.close(active, id);
        }
        let switched = front && active.is_empty() && self.close(active, self.strip.active());
        Reaped { any, switched }
    }

    pub fn ending_deadline(&self, active: &Panes) -> Option<Instant> {
        self.background
            .values()
            .chain(std::iter::once(active))
            .filter_map(Panes::ending_deadline)
            .min()
    }

    pub fn set_metrics(&mut self, header_h: usize, cell_w: usize) {
        for panes in self.background.values_mut() {
            panes.set_metrics(header_h, cell_w);
        }
    }

    pub fn shell_pids(&self, active: &Panes, id: TabId) -> Vec<u32> {
        if id == self.strip.active() {
            active.shell_pids()
        } else {
            self.background
                .get(&id)
                .map(Panes::shell_pids)
                .unwrap_or_default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent;
    use crate::panes::fake::{Wire, report, wired};
    use crate::panes::{Pane, TAIL_GRACE};
    use portable_pty::CommandBuilder;
    use std::time::Duration;
    use vt_core::{CursorShape, TermSize, Terminal};

    const WAIT: Duration = Duration::from_secs(20);
    const AREA: Rect = Rect {
        x: 0.0,
        y: 0.0,
        w: 800.0,
        h: 600.0,
    };

    fn bare(tag: &str) -> Pane {
        Pane {
            term: Terminal::with_cursor(TermSize::new(20, 5), CursorShape::Beam),
            pty: None,
            ending: None,
            number: 1,
            title: tag.to_string(),
            cwd: Some(dir(tag)),
            agent: Default::default(),
        }
    }

    fn tagged(tag: &str) -> Panes {
        let mut p = Panes::new(19, 10);
        p.panes.insert(0, bare(tag));
        p
    }

    fn at(dir: &Path) -> Panes {
        let mut p = Panes::new(19, 10);
        let mut pane = bare("at");
        pane.cwd = Some(dir.to_path_buf());
        p.panes.insert(0, pane);
        p
    }

    fn on_a_wire(start: &Path) -> (Panes, Wire) {
        let (mut pane, wire) = wired(1);
        pane.cwd = Some(start.to_path_buf());
        let mut p = Panes::new(19, 10);
        p.panes.insert(0, pane);
        (p, wire)
    }

    fn row(tabs: &mut Tabs, active: &Panes, index: usize) -> (String, String) {
        let items = tabs.items(active);
        (
            items[index].title.to_string(),
            items[index].path.to_string(),
        )
    }

    fn type_in(tabs: &mut Tabs, text: &str) {
        for c in text.chars() {
            assert!(tabs.rename_key(&Key::Char(c)), "{c:?} was not taken");
        }
    }

    fn rename(tabs: &mut Tabs, active: &Panes, name: &str) {
        tabs.rename_start(active);
        while !tabs.items(active).iter().any(|i| i.cursor == Some(0)) {
            assert!(tabs.rename_key(&Key::Backspace));
        }
        type_in(tabs, name);
        assert!(tabs.rename_confirm());
    }

    fn tag(p: &Panes) -> &str {
        &p.panes[&0].title
    }

    fn dir(tag: &str) -> PathBuf {
        PathBuf::from(format!(r"C:\work\{tag}"))
    }

    fn shell(args: &[&str]) -> Panes {
        let mut cmd = CommandBuilder::new("cmd.exe");
        cmd.args(args);
        let mut p = Panes::new(19, 10);
        p.open_with(0, TermSize::new(80, 10), None, cmd);
        p
    }

    fn strip_of(tags: &[&str]) -> (Tabs, Panes, Vec<TabId>) {
        let mut tabs = Tabs::new(None);
        let mut active = tagged(tags[0]);
        let mut ids = vec![tabs.active()];
        for t in &tags[1..] {
            ids.push(tabs.add(&mut active, tagged(t)));
        }
        (tabs, active, ids)
    }

    fn sorted(mut ids: Vec<TabId>) -> Vec<TabId> {
        ids.sort_unstable();
        ids
    }

    fn check(tabs: &mut Tabs, active: &Panes) {
        let shown = tabs.active();
        assert_eq!(tag(active), tabs.title(active, shown), "on screen");
        let hidden = sorted(tabs.background.keys().copied().collect());
        let expected = sorted(
            tabs.strip
                .tabs()
                .iter()
                .copied()
                .filter(|id| *id != shown)
                .collect(),
        );
        assert_eq!(hidden, expected, "the hidden tabs");
        let tags: Vec<(TabId, String)> = tabs
            .background
            .iter()
            .map(|(id, panes)| (*id, tag(panes).to_string()))
            .collect();
        for (id, tag) in tags {
            assert_eq!(tag, tabs.title(active, id), "hidden tab {id}");
        }
        assert_eq!(
            sorted(tabs.meta.keys().copied().collect()),
            sorted(tabs.strip.tabs().to_vec()),
            "the tabs with a title"
        );
    }

    fn titles(tabs: &mut Tabs, active: &Panes) -> Vec<String> {
        tabs.items(active)
            .iter()
            .map(|i| i.title.to_string())
            .collect()
    }

    #[test]
    fn a_new_tab_takes_the_screen_and_the_old_one_waits_behind_it() {
        let mut tabs = Tabs::new(None);
        let mut active = tagged("a");
        let first = tabs.active();
        check(&mut tabs, &active);

        let second = tabs.add(&mut active, tagged("b"));
        assert_ne!(first, second);
        assert_eq!(tabs.active(), second);
        assert_eq!(tabs.len(), 2);
        assert_eq!(tag(&active), "b");
        check(&mut tabs, &active);
        assert_eq!(titles(&mut tabs, &active), ["a", "b"]);
    }

    #[test]
    fn every_way_of_switching_brings_that_tabs_own_panes() {
        let (mut tabs, mut active, ids) = strip_of(&["a", "b", "c"]);
        assert_eq!(tag(&active), "c");

        assert!(tabs.activate(&mut active, ids[0]));
        assert_eq!(tag(&active), "a");
        check(&mut tabs, &active);

        assert!(tabs.select_next(&mut active));
        assert_eq!(tag(&active), "b");
        check(&mut tabs, &active);

        assert!(tabs.select_previous(&mut active));
        assert_eq!(tag(&active), "a");
        assert!(tabs.select_previous(&mut active), "previous wraps");
        assert_eq!(tag(&active), "c");
        assert!(tabs.select_next(&mut active), "next wraps");
        assert_eq!(tag(&active), "a");
        check(&mut tabs, &active);

        assert!(tabs.go_to(&mut active, 2));
        assert_eq!(tag(&active), "c");
        assert_eq!(tabs.active_index(), 2);
        check(&mut tabs, &active);
    }

    #[test]
    fn a_switch_that_goes_nowhere_changes_nothing() {
        let (mut tabs, mut active, ids) = strip_of(&["a", "b"]);
        assert!(!tabs.activate(&mut active, ids[1]), "already on screen");
        assert!(!tabs.activate(&mut active, 99), "no such tab");
        assert!(!tabs.go_to(&mut active, 2), "no such position");
        assert_eq!(tabs.active(), ids[1]);
        assert_eq!(tag(&active), "b");
        check(&mut tabs, &active);

        let (mut one, mut only, _) = strip_of(&["a"]);
        assert!(!one.select_next(&mut only));
        assert!(!one.select_previous(&mut only));
        assert_eq!(tag(&only), "a");
        check(&mut one, &only);
    }

    #[test]
    fn a_tab_whose_panes_are_missing_cannot_take_the_screen() {
        let (mut tabs, mut active, ids) = strip_of(&["a", "b"]);
        tabs.background.remove(&ids[0]);
        assert!(!tabs.activate(&mut active, ids[0]));
        assert_eq!(tabs.active(), ids[1], "the strip moved without its panes");
        assert_eq!(tag(&active), "b");
    }

    #[test]
    fn moving_a_tab_reorders_the_list_and_keeps_its_panes_on_screen() {
        let (mut tabs, mut active, ids) = strip_of(&["a", "b", "c"]);
        assert!(tabs.move_up());
        assert_eq!(titles(&mut tabs, &active), ["a", "c", "b"]);
        assert!(tabs.move_up());
        assert_eq!(titles(&mut tabs, &active), ["c", "a", "b"]);
        assert!(!tabs.move_up(), "already first");
        assert!(tabs.move_down());
        assert_eq!(titles(&mut tabs, &active), ["a", "c", "b"]);
        assert_eq!(tabs.active(), ids[2]);
        assert_eq!(tabs.active_index(), 1);
        assert_eq!(tabs.id_at(0), Some(ids[0]));
        assert_eq!(tabs.id_at(2), Some(ids[1]));
        assert_eq!(tabs.id_at(3), None);
        check(&mut tabs, &active);
        assert!(tabs.activate(&mut active, ids[1]));
        assert_eq!(tag(&active), "b");
    }

    #[test]
    fn a_tab_dropped_elsewhere_takes_its_title_and_its_panes_along() {
        let (mut tabs, mut active, ids) = strip_of(&["a", "b", "c", "d"]);
        assert_eq!(tabs.index_of(ids[3]), Some(3));
        assert!(tabs.move_to(ids[3], 0), "the tab on screen");
        assert_eq!(titles(&mut tabs, &active), ["d", "a", "b", "c"]);
        assert_eq!(tabs.active(), ids[3]);
        assert_eq!(tabs.active_index(), 0);
        assert_eq!(tag(&active), "d");
        check(&mut tabs, &active);

        assert!(tabs.move_to(ids[0], 3), "a hidden tab");
        assert_eq!(titles(&mut tabs, &active), ["d", "b", "c", "a"]);
        assert_eq!(tabs.active(), ids[3], "the screen did not change hands");
        assert_eq!(tabs.index_of(ids[0]), Some(3));
        check(&mut tabs, &active);

        assert!(!tabs.move_to(ids[1], 1), "already there");
        assert!(!tabs.move_to(99, 0), "no such tab");
        assert_eq!(tabs.index_of(99), None);
        assert_eq!(titles(&mut tabs, &active), ["d", "b", "c", "a"]);
        assert!(tabs.activate(&mut active, ids[0]));
        assert_eq!(tag(&active), "a");
    }

    #[test]
    fn closing_a_hidden_tab_leaves_the_screen_alone() {
        let (mut tabs, mut active, ids) = strip_of(&["a", "b", "c"]);
        assert!(tabs.close(&mut active, ids[0]));
        assert_eq!(tabs.len(), 2);
        assert_eq!(tabs.active(), ids[2]);
        assert_eq!(tag(&active), "c");
        assert_eq!(titles(&mut tabs, &active), ["b", "c"]);
        check(&mut tabs, &active);
        assert!(!tabs.close(&mut active, ids[0]), "it is already gone");
    }

    #[test]
    fn closing_the_tab_on_screen_shows_its_neighbour() {
        let (mut tabs, mut active, ids) = strip_of(&["a", "b", "c"]);
        tabs.activate(&mut active, ids[1]);
        assert!(tabs.close(&mut active, ids[1]));
        assert_eq!(tabs.active(), ids[2], "the tab after it");
        assert_eq!(tag(&active), "c");
        check(&mut tabs, &active);

        assert!(tabs.close(&mut active, ids[2]));
        assert_eq!(tag(&active), "a", "the tab before, when none follows");
        check(&mut tabs, &active);
    }

    #[test]
    fn the_last_tab_does_not_close() {
        let (mut tabs, mut active, ids) = strip_of(&["a"]);
        assert!(!tabs.close(&mut active, ids[0]));
        assert_eq!(tabs.len(), 1);
        assert_eq!(tag(&active), "a");
        check(&mut tabs, &active);
    }

    fn pump_until(
        tabs: &mut Tabs,
        active: &mut Panes,
        what: &str,
        done: impl Fn(&Tabs, &Panes) -> bool,
    ) -> (usize, usize) {
        let start = Instant::now();
        let (mut visible, mut flagged) = (0, 0);
        while !done(tabs, active) {
            assert!(start.elapsed() < WAIT, "timed out waiting for {what}");
            let pumped = tabs.pump(active, Instant::now());
            visible += pumped.visible as usize;
            flagged += pumped.flagged as usize;
            std::thread::sleep(Duration::from_millis(10));
        }
        (visible, flagged)
    }

    fn hidden_screen(tabs: &Tabs, id: TabId) -> String {
        tabs.background[&id].panes[&0].term.screen_text()
    }

    #[test]
    fn a_hidden_tab_keeps_reading_and_is_flagged_once() {
        let mut tabs = Tabs::new(None);
        let first = tabs.active();
        let mut active = shell(&[
            "/D",
            "/C",
            "echo early-4410 & ping -n 2 127.0.0.1 > nul & echo late-4410",
        ]);
        let second = tabs.add(&mut active, tagged("b"));
        assert!(!tabs.items(&active)[0].activity);

        let (_, early) = pump_until(&mut tabs, &mut active, "the first output", |t, _| {
            hidden_screen(t, first).contains("early-4410")
        });
        assert_eq!(early, 1, "the first bytes flag the tab");
        let (visible, late) = pump_until(&mut tabs, &mut active, "the late output", |t, _| {
            hidden_screen(t, first).contains("late-4410")
        });
        assert_eq!(late, 0, "one flag per look, not one per chunk");
        assert_eq!(visible, 0, "the tab on screen read nothing");

        let items = tabs.items(&active);
        assert!(items[0].activity, "the hidden tab shows no activity");
        assert!(!items[1].activity);
        assert!(!items[0].active && items[1].active);
        drop(items);

        assert!(tabs.activate(&mut active, first));
        assert!(
            !tabs.items(&active)[0].activity,
            "looking at it clears the flag"
        );
        assert!(
            active.panes[&0].term.screen_text().contains("late-4410"),
            "the grid it comes back with is stale"
        );
        assert!(tabs.activate(&mut active, second));
        assert!(
            !tabs.items(&active)[0].activity,
            "nothing new arrived since"
        );
    }

    #[test]
    fn output_on_screen_is_reported_as_visible_and_flags_no_tab() {
        let mut tabs = Tabs::new(None);
        let mut active = tagged("a");
        tabs.add(&mut active, shell(&["/D", "/K"]));

        let (visible, flagged) = pump_until(&mut tabs, &mut active, "the prompt", |_, a| {
            a.panes[&0].term.screen_text().contains('>')
        });
        assert!(visible > 0, "the screen changed and nobody was told");
        assert_eq!(flagged, 0);
        assert!(tabs.items(&active).iter().all(|i| !i.activity));
    }

    #[test]
    fn a_hidden_shell_that_exits_starts_its_grace_period() {
        let mut tabs = Tabs::new(None);
        let mut active = shell(&["/D", "/C", "exit"]);
        tabs.add(&mut active, tagged("b"));

        let now = Instant::now();
        while tabs.ending_deadline(&active).is_none() {
            assert!(now.elapsed() < WAIT, "the exit was never noticed");
            tabs.pump(&mut active, now);
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(tabs.ending_deadline(&active), Some(now + TAIL_GRACE));
    }

    #[test]
    fn closing_the_tab_on_screen_clears_the_flag_of_the_one_that_replaces_it() {
        let (mut tabs, mut active, ids) = strip_of(&["a", "b"]);
        tabs.meta.get_mut(&ids[0]).unwrap().activity = true;
        assert!(tabs.close(&mut active, ids[1]));
        assert!(!tabs.items(&active)[0].activity);
    }

    #[test]
    fn a_hidden_tab_whose_last_shell_exited_is_closed() {
        let now = Instant::now();
        let mut tabs = Tabs::new(None);
        let mut active = tagged("a");
        active.panes.get_mut(&0).unwrap().ending = Some(now);
        tabs.add(&mut active, tagged("b"));

        let early = tabs.reap(&mut active, now - Duration::from_millis(1), AREA);
        assert!(
            !early.any && !early.switched,
            "its grace period is not over"
        );
        assert_eq!(tabs.len(), 2);

        let reaped = tabs.reap(&mut active, now, AREA);
        assert!(reaped.any);
        assert!(!reaped.switched, "the tab on screen did not change");
        assert_eq!(titles(&mut tabs, &active), ["b"]);
        assert_eq!(tag(&active), "b");
        check(&mut tabs, &active);
    }

    #[test]
    fn a_hidden_tab_that_lost_one_pane_of_two_stays_open() {
        let now = Instant::now();
        let mut tabs = Tabs::new(None);
        let first = tabs.active();
        let mut active = tagged("a");
        active.tree.split(0, layout::Orientation::Horizontal);
        let mut second = bare("a-right");
        second.ending = Some(now);
        active.panes.insert(1, second);
        tabs.add(&mut active, tagged("b"));

        let reaped = tabs.reap(&mut active, now, AREA);
        assert!(reaped.any && !reaped.switched);
        assert_eq!(tabs.len(), 2);
        assert_eq!(tabs.background[&first].len(), 1);
        check(&mut tabs, &active);
    }

    #[test]
    fn when_the_tab_on_screen_runs_out_of_panes_its_neighbour_takes_over() {
        let now = Instant::now();
        let (mut tabs, mut active, ids) = strip_of(&["a", "b"]);
        active.panes.get_mut(&0).unwrap().ending = Some(now);

        let reaped = tabs.reap(&mut active, now, AREA);
        assert!(reaped.any && reaped.switched);
        assert_eq!(tabs.active(), ids[0]);
        assert_eq!(tag(&active), "a");
        assert_eq!(tabs.len(), 1);
        check(&mut tabs, &active);
    }

    #[test]
    fn the_last_tab_running_out_of_panes_is_left_empty_for_the_caller() {
        let now = Instant::now();
        let (mut tabs, mut active, _) = strip_of(&["a"]);
        active.panes.get_mut(&0).unwrap().ending = Some(now);

        let reaped = tabs.reap(&mut active, now, AREA);
        assert!(reaped.any);
        assert!(!reaped.switched);
        assert!(active.is_empty());
        assert_eq!(tabs.len(), 1);
    }

    #[test]
    fn losing_one_pane_of_two_on_screen_is_not_a_switch() {
        let now = Instant::now();
        let (mut tabs, mut active, ids) = strip_of(&["a", "b"]);
        active.tree.split(0, layout::Orientation::Horizontal);
        let mut second = bare("b-right");
        second.ending = Some(now);
        active.panes.insert(1, second);

        let reaped = tabs.reap(&mut active, now, AREA);
        assert!(reaped.any && !reaped.switched);
        assert_eq!(tabs.active(), ids[1]);
        assert_eq!(active.len(), 1);
        check(&mut tabs, &active);

        let nothing = tabs.reap(&mut active, now, AREA);
        assert!(!nothing.any && !nothing.switched);
    }

    #[test]
    fn the_deadline_is_the_earliest_across_every_tab() {
        let now = Instant::now();
        let (mut tabs, mut active, ids) = strip_of(&["a", "b", "c"]);
        assert_eq!(tabs.ending_deadline(&active), None);

        active.panes.get_mut(&0).unwrap().ending = Some(now + TAIL_GRACE);
        assert_eq!(tabs.ending_deadline(&active), Some(now + TAIL_GRACE));

        let hidden = tabs.background.get_mut(&ids[0]).unwrap();
        hidden.panes.get_mut(&0).unwrap().ending = Some(now);
        assert_eq!(tabs.ending_deadline(&active), Some(now), "a hidden tab");

        active.panes.get_mut(&0).unwrap().ending = Some(now - TAIL_GRACE);
        assert_eq!(tabs.ending_deadline(&active), Some(now - TAIL_GRACE));
    }

    #[test]
    fn new_metrics_reach_the_hidden_tabs() {
        let (mut tabs, active, ids) = strip_of(&["a", "b"]);
        tabs.set_metrics(31, 12);
        let (header, _) = tabs.background[&ids[0]].chrome(AREA, true);
        assert_eq!(header.h, 31);
        let (header, _) = active.chrome(AREA, true);
        assert_eq!(header.h, 19, "the tab on screen is the caller's to update");
    }

    #[test]
    fn the_shells_of_a_tab_are_its_own() {
        let mut tabs = Tabs::new(None);
        let first = tabs.active();
        let mut active = shell(&["/D", "/K"]);
        let hidden_pid = active.shell_pids();
        let second = tabs.add(&mut active, shell(&["/D", "/K"]));
        let shown_pid = active.shell_pids();

        assert_eq!(hidden_pid.len(), 1);
        assert_eq!(shown_pid.len(), 1);
        assert_ne!(hidden_pid, shown_pid);
        assert_eq!(tabs.shell_pids(&active, first), hidden_pid);
        assert_eq!(tabs.shell_pids(&active, second), shown_pid);
        assert_eq!(tabs.shell_pids(&active, 99), Vec::<u32>::new());
    }

    #[test]
    fn a_tab_is_named_after_its_folder_and_shows_the_path_from_home() {
        let home = Path::new(r"C:\Users\ana");
        let mut tabs = Tabs::new(Some(home.to_path_buf()));
        let active = at(Path::new(r"C:\Users\ana\code\foothy"));
        let items = tabs.items(&active);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].title, "foothy");
        assert_eq!(items[0].path, r"~\code\foothy");
        assert!(items[0].active);
        assert!(!items[0].activity);
        let shown = tabs.active();
        assert_eq!(tabs.title(&active, shown), "foothy");
        assert_eq!(tabs.title(&active, 99), "");

        assert_eq!(folder_name(home), "ana");
        assert_eq!(folder_name(Path::new(r"C:\")), r"C:\");
        assert_eq!(display_path(home, Some(home)), "~");
        assert_eq!(display_path(Path::new(r"D:\work"), Some(home)), r"D:\work");
        assert_eq!(
            display_path(Path::new(r"C:\Users\anabel\x"), Some(home)),
            r"C:\Users\anabel\x",
            "a folder that only starts with the same letters is not under home"
        );
        assert_eq!(
            display_path(Path::new(r"C:\Users\ana\x"), None),
            r"C:\Users\ana\x"
        );
    }

    #[test]
    fn a_tab_follows_the_directory_its_shell_reports() {
        let home = Path::new(r"C:\Users\ana");
        let mut tabs = Tabs::new(Some(home.to_path_buf()));
        let (mut active, wire) = on_a_wire(home);
        assert_eq!(row(&mut tabs, &active, 0), ("ana".into(), "~".into()));

        wire.say(&report(&home.join("code").join("foothy")));
        let pumped = tabs.pump(&mut active, Instant::now());
        assert!(
            pumped.visible,
            "the tab on screen moved and asked for no repaint"
        );
        assert_eq!(
            row(&mut tabs, &active, 0),
            ("foothy".into(), r"~\code\foothy".into())
        );

        wire.say(b"output that names no directory");
        tabs.pump(&mut active, Instant::now());
        assert_eq!(row(&mut tabs, &active, 0).0, "foothy");

        wire.say(&report(Path::new(r"D:\")));
        tabs.pump(&mut active, Instant::now());
        assert_eq!(row(&mut tabs, &active, 0), (r"D:\".into(), r"D:\".into()));
        let shown = tabs.active();
        assert_eq!(tabs.title(&active, shown), r"D:\");
    }

    #[test]
    fn a_hidden_tab_that_moves_asks_for_no_repaint_and_is_right_when_shown() {
        let home = Path::new(r"C:\Users\ana");
        let mut tabs = Tabs::new(Some(home.to_path_buf()));
        let first = tabs.active();
        let (mut active, wire) = on_a_wire(home);
        tabs.add(&mut active, at(Path::new(r"D:\front")));

        wire.say(&report(&home.join("one")));
        let pumped = tabs.pump(&mut active, Instant::now());
        assert!(!pumped.visible);
        assert!(pumped.flagged, "its first bytes show the dot");

        wire.say(&report(&home.join("two")));
        let pumped = tabs.pump(&mut active, Instant::now());
        assert!(
            !pumped.visible && !pumped.flagged,
            "a directory change behind the screen repaints nothing"
        );
        assert_eq!(row(&mut tabs, &active, 0), ("two".into(), r"~\two".into()));
        assert_eq!(row(&mut tabs, &active, 1).0, "front");
        assert_eq!(tabs.title(&active, first), "two");

        assert!(tabs.activate(&mut active, first));
        assert_eq!(row(&mut tabs, &active, 0), ("two".into(), r"~\two".into()));
        assert_eq!(
            row(&mut tabs, &active, 1),
            ("front".into(), r"D:\front".into())
        );
    }

    #[test]
    fn the_title_follows_the_focus_between_splits() {
        let mut tabs = Tabs::new(None);
        let mut active = at(Path::new(r"C:\work\left"));
        active.tree.split(0, layout::Orientation::Horizontal);
        let mut right = bare("right");
        right.cwd = Some(PathBuf::from(r"C:\work\right"));
        active.panes.insert(1, right);

        active.focus = 0;
        assert_eq!(
            row(&mut tabs, &active, 0),
            ("left".into(), r"C:\work\left".into())
        );
        active.focus = 1;
        assert_eq!(
            row(&mut tabs, &active, 0),
            ("right".into(), r"C:\work\right".into())
        );
        active.focus = 0;
        assert_eq!(row(&mut tabs, &active, 0).0, "left", "and back");
    }

    #[test]
    fn a_renamed_tab_keeps_its_name_while_its_path_follows_the_shell() {
        let home = Path::new(r"C:\Users\ana");
        let mut tabs = Tabs::new(Some(home.to_path_buf()));
        let (mut active, wire) = on_a_wire(&home.join("code"));

        rename(&mut tabs, &active, "build");
        assert_eq!(
            row(&mut tabs, &active, 0),
            ("build".into(), r"~\code".into())
        );
        let shown = tabs.active();
        assert_eq!(tabs.title(&active, shown), "build");

        wire.say(&report(&home.join("other")));
        tabs.pump(&mut active, Instant::now());
        assert_eq!(
            row(&mut tabs, &active, 0),
            ("build".into(), r"~\other".into()),
            "a name the user gave is not the shell's to change"
        );
    }

    #[test]
    fn confirming_an_empty_name_hands_the_title_back_to_the_folder() {
        let home = Path::new(r"C:\Users\ana");
        for blank in ["", "   "] {
            let mut tabs = Tabs::new(Some(home.to_path_buf()));
            let (mut active, wire) = on_a_wire(&home.join("code"));
            rename(&mut tabs, &active, "build");
            rename(&mut tabs, &active, blank);
            assert_eq!(row(&mut tabs, &active, 0).0, "code", "{blank:?}");

            wire.say(&report(&home.join("other")));
            tabs.pump(&mut active, Instant::now());
            assert_eq!(row(&mut tabs, &active, 0).0, "other", "{blank:?}");
        }
    }

    #[test]
    fn a_name_confirmed_as_it_was_pins_nothing() {
        let home = Path::new(r"C:\Users\ana");
        let mut tabs = Tabs::new(Some(home.to_path_buf()));
        let (mut active, wire) = on_a_wire(&home.join("code"));

        tabs.rename_start(&active);
        assert_eq!(tabs.renaming(), Some(0));
        assert!(tabs.rename_confirm());
        assert_eq!(tabs.renaming(), None);
        assert!(!tabs.rename_confirm(), "there is nothing left to confirm");
        wire.say(&report(&home.join("other")));
        tabs.pump(&mut active, Instant::now());
        assert_eq!(
            row(&mut tabs, &active, 0).0,
            "other",
            "looking at a name must not freeze it"
        );

        rename(&mut tabs, &active, "build");
        tabs.rename_start(&active);
        assert!(tabs.rename_confirm());
        assert_eq!(row(&mut tabs, &active, 0).0, "build");
    }

    #[test]
    fn the_rule_for_a_confirmed_name() {
        let kept = Some("kept".to_string());
        assert_eq!(renamed("build", "code", None), Some("build".into()));
        assert_eq!(renamed("build", "kept", kept.clone()), Some("build".into()));
        assert_eq!(renamed("  build  ", "code", None), Some("build".into()));
        assert_eq!(renamed("my build", "code", None), Some("my build".into()));
        assert_eq!(renamed("code", "code", None), None);
        assert_eq!(renamed("kept", "kept", kept.clone()), kept);
        assert_eq!(renamed("", "kept", kept.clone()), None);
        assert_eq!(renamed(" \t ", "kept", kept.clone()), None);
        assert_eq!(renamed("", "", None), None);
        assert_eq!(renamed("code ", "code", None), Some("code".into()));
    }

    #[test]
    fn escape_leaves_the_name_as_it_was() {
        let mut tabs = Tabs::new(None);
        let active = at(Path::new(r"C:\work\code"));
        assert!(!tabs.rename_cancel(), "nothing is being edited");

        tabs.rename_start(&active);
        type_in(&mut tabs, "-wip");
        assert_eq!(row(&mut tabs, &active, 0).0, "code-wip");
        assert!(tabs.rename_cancel());
        assert_eq!(tabs.renaming(), None);
        assert_eq!(row(&mut tabs, &active, 0).0, "code");
        assert!(!tabs.rename_key(&Key::Char('x')), "the edit is over");
        assert!(!tabs.rename_confirm());

        rename(&mut tabs, &active, "build");
        tabs.rename_start(&active);
        type_in(&mut tabs, "-wip");
        assert!(tabs.rename_cancel());
        assert_eq!(row(&mut tabs, &active, 0).0, "build");
    }

    #[test]
    fn the_row_being_renamed_shows_what_is_typed_and_where_the_cursor_is() {
        let (mut tabs, active, _) = strip_of(&["a", "b", "c"]);
        tabs.rename_start(&active);
        {
            let items = tabs.items(&active);
            assert_eq!(items[2].title, "c", "the edit starts from the name");
            assert_eq!(items[2].cursor, Some(1), "with the cursor after it");
            assert!(items[2].active);
            assert_eq!((items[0].cursor, items[1].cursor), (None, None));
        }

        type_in(&mut tabs, "\u{f1}d");
        assert!(tabs.rename_key(&Key::Left));
        assert!(tabs.rename_key(&Key::Left));
        assert!(tabs.rename_key(&Key::Backspace));
        assert!(!tabs.rename_key(&Key::Enter), "Enter is the caller's");
        {
            let items = tabs.items(&active);
            assert_eq!((items[2].title, items[2].cursor), ("\u{f1}d", Some(0)));
            assert_eq!(items[0].title, "a");
        }
        let shown = tabs.active();
        assert_eq!(
            tabs.title(&active, shown),
            "c",
            "nothing is renamed before it is confirmed"
        );

        assert_eq!(tabs.renaming(), Some(2));
        assert!(tabs.move_up());
        assert_eq!(tabs.renaming(), Some(1), "the edit moves with its tab");
        assert_eq!(tabs.items(&active)[1].cursor, Some(0));
        assert!(tabs.rename_confirm());
        assert_eq!(titles(&mut tabs, &active), ["a", "\u{f1}d", "b"]);
    }

    #[test]
    fn leaving_the_tab_confirms_the_name_being_typed() {
        type Leave = fn(&mut Tabs, &mut Panes, &[TabId]) -> bool;
        let ways: [(&str, Leave); 5] = [
            ("a click on another tab", |t, a, ids| t.activate(a, ids[0])),
            ("the next tab", |t, a, _| t.select_next(a)),
            ("the previous tab", |t, a, _| t.select_previous(a)),
            ("a tab by number", |t, a, _| t.go_to(a, 1)),
            ("a new tab", |t, a, _| {
                t.add(a, tagged("d"));
                true
            }),
        ];
        for (what, leave) in ways {
            let (mut tabs, mut active, ids) = strip_of(&["a", "b", "c"]);
            tabs.rename_start(&active);
            type_in(&mut tabs, "!");
            assert!(leave(&mut tabs, &mut active, &ids), "{what}");
            assert_eq!(tabs.renaming(), None, "{what}");
            assert_eq!(titles(&mut tabs, &active)[..3], ["a", "b", "c!"], "{what}");
            assert!(!tabs.rename_key(&Key::Char('x')), "{what}");
        }

        let (mut tabs, mut active, ids) = strip_of(&["a", "b", "c"]);
        tabs.rename_start(&active);
        type_in(&mut tabs, "!");
        assert!(!tabs.activate(&mut active, ids[2]), "already on screen");
        assert!(!tabs.activate(&mut active, 99), "no such tab");
        assert_eq!(tabs.renaming(), Some(2), "going nowhere ends nothing");
        assert!(tabs.rename_key(&Key::Char('?')));
        assert_eq!(tabs.items(&active)[2].title, "c!?");

        tabs.rename_start(&active);
        assert_eq!(
            titles(&mut tabs, &active),
            ["a", "b", "c!?"],
            "starting again confirms what was there"
        );
    }

    #[test]
    fn closing_the_tab_being_renamed_drops_the_edit() {
        let (mut tabs, mut active, ids) = strip_of(&["a", "b", "c"]);
        tabs.rename_start(&active);
        type_in(&mut tabs, "!");
        assert!(tabs.close(&mut active, ids[2]));
        assert_eq!(tabs.renaming(), None);
        assert!(
            !tabs.rename_key(&Key::Char('x')),
            "keys are the shell's again"
        );
        assert!(!tabs.rename_confirm());
        assert_eq!(titles(&mut tabs, &active), ["a", "b"]);

        tabs.rename_start(&active);
        type_in(&mut tabs, "!");
        assert!(tabs.close(&mut active, ids[0]), "a hidden tab");
        assert_eq!(tabs.renaming(), Some(0), "another tab closing ends nothing");
        assert!(tabs.rename_confirm());
        assert_eq!(titles(&mut tabs, &active), ["b!"]);
    }

    #[test]
    fn the_home_prefix_matches_whatever_its_case() {
        let home = Path::new(r"C:\Users\José");
        assert_eq!(
            display_path(Path::new(r"c:\users\JOSÉ\Code"), Some(home)),
            r"~\Code",
            "the rest keeps the case it was given in"
        );
        assert_eq!(display_path(Path::new(r"c:\USERS\josé"), Some(home)), "~");
        assert_eq!(
            display_path(Path::new(r"c:\users\jos"), Some(home)),
            r"c:\users\jos",
            "a shorter name is another folder"
        );
        assert_eq!(
            display_path(Path::new(r"d:\users\josé\code"), Some(home)),
            r"d:\users\josé\code",
            "another drive is not under home"
        );
    }

    #[test]
    fn a_shell_shows_whether_it_sits_in_a_repo_in_its_home_or_in_a_plain_folder() {
        let home = Path::new(r"C:\Users\ana");
        let repo = Path::new(r"C:\Users\ana\code\foothy");
        let dot_git = repo.join(".git");
        let found = |p: &Path| p == dot_git;
        assert_eq!(place(repo, Some(home), found), Place::Repo);
        assert_eq!(
            place(&repo.join(r"crates\layout"), Some(home), found),
            Place::Repo,
            "a subdirectory of a repository is in the repository"
        );
        assert_eq!(place(home, Some(home), |_| false), Place::Home);
        assert_eq!(
            place(Path::new(r"c:\users\ANA"), Some(home), |_| false),
            Place::Home,
            "home matches whatever its case"
        );
        assert_eq!(
            place(home, Some(home), |_| true),
            Place::Home,
            "home is home even when it is also a repository"
        );
        assert_eq!(
            place(&home.join("notes"), Some(home), |_| false),
            Place::Folder,
            "inside home is not home"
        );
        assert_eq!(place(repo, None, |_| false), Place::Folder);
    }

    #[test]
    fn the_dot_git_a_worktree_leaves_behind_is_a_file_and_still_counts() {
        let root = std::env::temp_dir().join(format!("foothy-worktree-{}", std::process::id()));
        std::fs::create_dir_all(&root).expect("a temporary directory");
        std::fs::write(root.join(".git"), "gitdir: C:\\repo\\.git\\worktrees\\wt\n")
            .expect("a .git file");
        let mut meta = Meta::default();
        meta.show(Some(&root), None);
        assert_eq!(meta.icon(), Icon::Place(Place::Repo));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_row_carries_the_command_its_shell_reported_and_the_icon_for_it() {
        let home = Path::new(r"C:\Users\ana");
        let mut tabs = Tabs::new(Some(home.to_path_buf()));
        let (mut active, wire) = on_a_wire(home);
        let icon_of = |tabs: &mut Tabs, active: &Panes| tabs.items(active)[0].icon;
        let command_of =
            |tabs: &mut Tabs, active: &Panes| tabs.items(active)[0].command.map(str::to_string);
        assert_eq!(icon_of(&mut tabs, &active), Icon::Place(Place::Home));
        assert_eq!(command_of(&mut tabs, &active), None);

        wire.say(b"\x1b]133;C;cmd=codex\x1b\\");
        tabs.pump(&mut active, Instant::now());
        assert_eq!(icon_of(&mut tabs, &active), Icon::Agent(['C', 'x']));
        assert_eq!(command_of(&mut tabs, &active).as_deref(), Some("codex"));

        wire.say(b"\x1b]133;D;0\x1b\\");
        tabs.pump(&mut active, Instant::now());
        assert_eq!(icon_of(&mut tabs, &active), Icon::Place(Place::Home));
        assert_eq!(command_of(&mut tabs, &active), None);
    }

    #[test]
    fn a_running_command_takes_the_icon_over_and_gives_it_back_when_it_ends() {
        let mut meta = Meta::default();
        meta.show(
            Some(Path::new(r"C:\Users\ana")),
            Some(Path::new(r"C:\Users\ana")),
        );
        assert_eq!(meta.icon(), Icon::Place(Place::Home));

        meta.command = Some("claude".to_string());
        assert_eq!(meta.icon(), Icon::Claude);
        meta.command = Some(r"C:\tools\codex.exe --yolo".to_string());
        assert_eq!(meta.icon(), Icon::Agent(['C', 'x']));
        meta.command = Some("cargo test".to_string());
        assert_eq!(meta.icon(), Icon::Command);

        meta.command = None;
        assert_eq!(
            meta.icon(),
            Icon::Place(Place::Home),
            "the place is still known once nothing runs"
        );
    }

    #[test]
    fn a_tab_added_later_gets_its_own_name_and_path() {
        let home = Path::new(r"C:\Users\ana");
        let mut tabs = Tabs::new(Some(home.to_path_buf()));
        let mut active = at(home);
        tabs.add(&mut active, at(&home.join("x")));
        let items = tabs.items(&active);
        assert_eq!((items[0].title, items[0].path), ("ana", "~"));
        assert_eq!((items[1].title, items[1].path), ("x", r"~\x"));
    }

    #[test]
    fn a_new_tab_opens_in_the_configured_directory_or_in_home() {
        let home = Path::new(r"C:\Users\ana");
        let any = |_: &Path| true;
        let none = |_: &Path| false;
        let at_home = Some(home.to_path_buf());

        assert_eq!(
            new_tab_dir(None, Some(home), None, none),
            (at_home.clone(), None)
        );
        assert_eq!(
            new_tab_dir(Some("  "), Some(home), None, none),
            (at_home.clone(), None)
        );
        assert_eq!(new_tab_dir(None, None, None, any), (None, None));
        assert_eq!(
            new_tab_dir(Some(r"D:\work"), Some(home), None, any),
            (Some(PathBuf::from(r"D:\work")), None)
        );
        assert_eq!(
            new_tab_dir(Some(r" D:\my work "), Some(home), None, any).0,
            Some(PathBuf::from(r"D:\my work"))
        );
        assert_eq!(new_tab_dir(Some("~"), Some(home), None, any).0, at_home);
        for text in [r"~\code\x", "~/code/x"] {
            let (got, note) = new_tab_dir(Some(text), Some(home), None, any);
            assert_eq!(got, Some(home.join("code").join("x")), "{text}");
            assert_eq!(note, None);
        }
        assert_eq!(
            new_tab_dir(Some("~tmp"), Some(home), None, any).0,
            Some(PathBuf::from("~tmp")),
            "only a ~ on its own stands for home"
        );
        assert_eq!(
            new_tab_dir(Some(r"~\code"), None, None, any).0,
            Some(PathBuf::from(r"~\code")),
            "with no home there is nothing to expand to"
        );
    }

    #[test]
    fn with_no_home_a_new_tab_opens_where_the_app_started() {
        let home = Path::new(r"C:\Users\ana");
        let start = Path::new(r"D:\started\here");
        let none = |_: &Path| false;
        assert_eq!(
            new_tab_dir(None, None, Some(start), none),
            (Some(start.to_path_buf()), None)
        );
        assert_eq!(
            new_tab_dir(None, Some(home), Some(start), none).0,
            Some(home.to_path_buf()),
            "home comes first"
        );
        let (got, note) = new_tab_dir(Some(r"Z:\gone"), None, Some(start), none);
        assert_eq!(got, Some(start.to_path_buf()));
        assert!(note.is_some());
        assert_eq!(
            new_tab_dir(Some(r"~\code"), None, Some(start), |_| true).0,
            Some(PathBuf::from(r"~\code")),
            "the start directory is not what ~ stands for"
        );
    }

    #[test]
    fn a_directory_that_does_not_exist_falls_back_to_home_and_says_so() {
        let home = Path::new(r"C:\Users\ana");
        let asked = std::cell::RefCell::new(Vec::new());
        let only_home = |p: &Path| {
            asked.borrow_mut().push(p.to_path_buf());
            p == home
        };
        let (got, note) = new_tab_dir(Some(r"~\gone"), Some(home), None, only_home);
        assert_eq!(got, Some(home.to_path_buf()));
        let note = note.expect("a note for stderr");
        assert!(note.contains(r"~\gone"), "{note}");
        assert!(note.contains("home"), "{note}");
        assert_eq!(
            *asked.borrow(),
            [home.join("gone")],
            "the expanded path is the one to check"
        );

        let real = std::env::temp_dir();
        let missing = real.join("foothy-no-such-directory-8841");
        let is_dir = |p: &Path| p.is_dir();
        assert_eq!(
            new_tab_dir(real.to_str(), Some(home), None, is_dir),
            (Some(real.clone()), None)
        );
        let (got, note) = new_tab_dir(missing.to_str(), Some(home), None, is_dir);
        assert_eq!(got, Some(home.to_path_buf()));
        assert!(note.is_some());
    }

    #[test]
    fn the_question_names_the_tab_and_what_closing_does() {
        assert_eq!(
            close_message("foothy"),
            "\"foothy\" still has a command running. Closing the tab ends it.\n\nClose it anyway?"
        );
    }

    #[test]
    fn the_window_question_counts_what_closing_would_end() {
        assert_eq!(
            close_window_message(1, 1),
            "1 pane is still running a command. Closing the window ends it.\n\nClose anyway?"
        );
        assert_eq!(
            close_window_message(3, 1),
            "3 panes are still running commands. Closing the window ends them.\n\nClose anyway?"
        );
        assert_eq!(
            close_window_message(4, 2),
            "4 panes in 2 tabs are still running commands. Closing the window ends them.\n\nClose anyway?"
        );
        assert_eq!(
            close_window_message(1, 3),
            "1 pane is still running a command. Closing the window ends it.\n\nClose anyway?",
            "one pane names no tab count, whatever the tab it sits in"
        );
    }

    fn names(session: &Session) -> Vec<&str> {
        session
            .tabs
            .iter()
            .map(|tab| tab.name.as_deref().unwrap_or("-"))
            .collect()
    }

    fn folders(session: &Session) -> Vec<String> {
        session
            .tabs
            .iter()
            .map(|tab| tab.dirs[0].as_deref().map(folder_name).unwrap_or_default())
            .collect()
    }

    fn three(named: Option<&str>) -> Vec<(Option<String>, Panes)> {
        vec![
            (None, tagged("a")),
            (named.map(str::to_string), tagged("b")),
            (None, tagged("c")),
        ]
    }

    #[test]
    fn a_snapshot_follows_every_tab_opened_renamed_moved_and_closed() {
        let (mut tabs, mut active, ids) = strip_of(&["a", "b"]);
        let saved = tabs.snapshot(&active);
        assert_eq!(folders(&saved), ["a", "b"]);
        assert_eq!(names(&saved), ["-", "-"]);
        assert_eq!(saved.active, 1);
        assert_eq!(saved.tabs[1], active.snapshot(None));

        tabs.add(&mut active, tagged("c"));
        rename(&mut tabs, &active, "build");
        let saved = tabs.snapshot(&active);
        assert_eq!(folders(&saved), ["a", "b", "c"]);
        assert_eq!(names(&saved), ["-", "-", "build"]);
        assert_eq!(saved.active, 2);

        assert!(tabs.move_up());
        let saved = tabs.snapshot(&active);
        assert_eq!(folders(&saved), ["a", "c", "b"]);
        assert_eq!(names(&saved), ["-", "build", "-"]);
        assert_eq!(saved.active, 1);

        assert!(tabs.activate(&mut active, ids[0]));
        let saved = tabs.snapshot(&active);
        assert_eq!(folders(&saved), ["a", "c", "b"]);
        assert_eq!(saved.active, 0);

        assert!(tabs.close(&mut active, ids[1]));
        let saved = tabs.snapshot(&active);
        assert_eq!(folders(&saved), ["a", "c"]);
        assert_eq!(names(&saved), ["-", "build"]);
        assert_eq!(saved.active, 0);

        tabs.rename_start(&active);
        type_in(&mut tabs, "-wip");
        assert_eq!(
            names(&tabs.snapshot(&active)),
            ["-", "build"],
            "a name still being typed is not one yet"
        );
    }

    #[test]
    fn restored_tabs_come_back_in_order_with_their_names_and_the_one_that_was_on_screen() {
        let home = Some(PathBuf::from(r"C:\Users\ana"));
        let (mut tabs, active) = Tabs::restored(home.clone(), three(Some("build")), 1).unwrap();
        assert_eq!(tabs.len(), 3);
        assert_eq!(tabs.active_index(), 1);
        assert_eq!(tag(&active), "b");
        assert_eq!(titles(&mut tabs, &active), ["a", "build", "c"]);
        assert_eq!(tabs.home, home);
        assert_eq!(tabs.renaming(), None);
        let saved = tabs.snapshot(&active);
        assert_eq!(folders(&saved), ["a", "b", "c"]);
        assert_eq!(names(&saved), ["-", "build", "-"]);
        assert_eq!(saved.active, 1);

        for (asked, shown) in [(0, "a"), (2, "c"), (3, "a"), (usize::MAX, "a")] {
            let (mut tabs, active) = Tabs::restored(None, three(None), asked).unwrap();
            assert_eq!(tag(&active), shown, "asked for tab {asked}");
            check(&mut tabs, &active);
        }

        let (mut one, only) = Tabs::restored(None, vec![(None, tagged("a"))], 0).unwrap();
        assert_eq!(one.len(), 1);
        check(&mut one, &only);
        assert!(Tabs::restored(None, Vec::new(), 0).is_none());
    }

    #[test]
    fn a_restored_strip_is_a_working_one() {
        let (mut tabs, mut active) = Tabs::restored(None, three(None), 1).unwrap();
        let ids: Vec<TabId> = (0..3).map(|i| tabs.id_at(i).unwrap()).collect();

        assert!(tabs.select_next(&mut active));
        assert_eq!(tag(&active), "c");
        check(&mut tabs, &active);

        let fourth = tabs.add(&mut active, tagged("d"));
        assert!(!ids.contains(&fourth), "tab {fourth} already exists");
        assert_eq!(titles(&mut tabs, &active), ["a", "b", "c", "d"]);
        check(&mut tabs, &active);

        assert!(tabs.move_up());
        assert!(tabs.close(&mut active, ids[0]));
        assert_eq!(titles(&mut tabs, &active), ["b", "d", "c"]);
        assert!(tabs.activate(&mut active, ids[1]));
        assert_eq!(tag(&active), "b");
        check(&mut tabs, &active);
    }

    #[test]
    fn a_restored_tab_is_not_flagged_for_what_its_shell_prints_before_it_is_first_shown() {
        let home = Path::new(r"C:\Users\ana");
        let (hidden, wire) = on_a_wire(home);
        let built = vec![(None, hidden), (None, tagged("b"))];
        let (mut tabs, mut active) = Tabs::restored(None, built, 1).unwrap();
        let (first, second) = (tabs.id_at(0).unwrap(), tabs.id_at(1).unwrap());

        wire.say(b"PS C:\\Users\\ana> ");
        let pumped = tabs.pump(&mut active, Instant::now());
        assert!(!pumped.flagged && !pumped.visible);
        assert!(
            !tabs.items(&active)[0].activity,
            "a shell starting up is not news"
        );
        assert!(
            hidden_screen(&tabs, first).contains("PS C:"),
            "it is still read"
        );

        assert!(tabs.activate(&mut active, first));
        assert!(tabs.activate(&mut active, second));
        wire.say(b"done");
        let pumped = tabs.pump(&mut active, Instant::now());
        assert!(
            pumped.flagged,
            "once it has been seen, output is news again"
        );
        assert!(tabs.items(&active)[0].activity);
    }

    #[test]
    fn a_restored_tab_shown_because_its_neighbour_closed_counts_as_seen() {
        let (hidden, wire) = on_a_wire(Path::new(r"C:\Users\ana"));
        let built = vec![(None, tagged("a")), (None, hidden)];
        let (mut tabs, mut active) = Tabs::restored(None, built, 0).unwrap();
        let first = tabs.id_at(0).unwrap();

        assert!(tabs.close(&mut active, first));
        tabs.add(&mut active, tagged("c"));
        wire.say(b"done");
        assert!(tabs.pump(&mut active, Instant::now()).flagged);
    }

    #[test]
    fn the_restored_tab_that_starts_on_screen_has_been_seen() {
        let (front, wire) = on_a_wire(Path::new(r"C:\Users\ana"));
        let built = vec![(None, front), (None, tagged("b"))];
        let (mut tabs, mut active) = Tabs::restored(None, built, 0).unwrap();

        assert!(tabs.select_next(&mut active));
        wire.say(b"done");
        assert!(tabs.pump(&mut active, Instant::now()).flagged);
    }

    const ID: &str = "91d8dce8-4bf0-4390-b4f1-c6dac4301076";

    fn waiting_for(id: Option<&str>) -> (Panes, Wire) {
        let (mut panes, wire) = on_a_wire(Path::new(r"C:\Users\ana"));
        panes.panes.get_mut(&0).unwrap().agent = agent::State::restored(agent::Saved {
            agent: agent::Agent::Claude,
            id: id.map(str::to_string),
        });
        crate::panes::fake::held(&mut panes);
        (panes, wire)
    }

    fn resume_line(id: &str) -> Vec<u8> {
        format!("claude --resume {id}\r").into_bytes()
    }

    #[test]
    fn the_tab_on_screen_resumes_its_agents_and_a_hidden_one_waits_its_turn() {
        let (front, shown) = waiting_for(Some(ID));
        let (back, hidden) = waiting_for(Some(ID));
        let built = vec![(None, front), (None, back)];
        let (mut tabs, mut active) = Tabs::restored(None, built, 0).unwrap();
        let second = tabs.id_at(1).unwrap();

        shown.say(b"PS C:\\Users\\ana> \x1b]133;A\x1b\\");
        hidden.say(b"PS C:\\Users\\ana> \x1b]133;A\x1b\\");
        tabs.pump(&mut active, Instant::now());
        assert_eq!(shown.written.taken(), resume_line(ID));
        assert_eq!(hidden.written.taken(), b"", "that tab is not on screen");

        assert!(tabs.activate(&mut active, second));
        assert_eq!(hidden.written.taken(), resume_line(ID));
    }

    #[test]
    fn a_hidden_tab_shown_because_its_neighbour_closed_resumes_its_agents() {
        let (back, hidden) = waiting_for(None);
        let built = vec![(None, tagged("a")), (None, back)];
        let (mut tabs, mut active) = Tabs::restored(None, built, 0).unwrap();
        let first = tabs.id_at(0).unwrap();

        hidden.say(b"PS C:\\Users\\ana> \x1b]133;A\x1b\\");
        tabs.pump(&mut active, Instant::now());
        assert_eq!(hidden.written.taken(), b"");

        assert!(tabs.close(&mut active, first));
        assert_eq!(
            hidden.written.taken(),
            b"claude --continue",
            "with no id to run, the line waits for a human"
        );
    }

    #[test]
    fn a_session_saved_and_restored_is_the_session_that_was_saved() {
        let root =
            std::env::temp_dir().join(format!("foothy-session-cycle-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for sub in ["left", "right", "solo"] {
            std::fs::create_dir_all(root.join(sub)).unwrap();
        }

        let mut tabs = Tabs::new(None);
        let mut active = at(&root.join("left"));
        let split = active.split(layout::DropZone::Right).expect("a split");
        let mut right = bare("right");
        right.cwd = Some(root.join("right"));
        right.agent = agent::State::restored(agent::Saved {
            agent: agent::Agent::Claude,
            id: Some(ID.to_string()),
        });
        active.panes.insert(split, right);
        let divider = Panes::divider_at(&active.dividers(AREA), 400.0, 300.0).expect("a divider");
        assert!(active.drag(divider.id, -200.0, AREA));
        active.focus = 0;
        tabs.add(&mut active, at(&root.join("solo")));
        rename(&mut tabs, &active, "notes");
        assert!(tabs.move_up());
        let saved = tabs.snapshot(&active);
        assert_eq!(names(&saved), ["notes", "-"]);
        assert_eq!(saved.tabs[1].dirs.len(), 2);
        assert_eq!(
            saved.tabs[1].agents[1].as_ref().map(|s| s.agent),
            Some(agent::Agent::Claude),
            "the pane running an agent is the one that saves it"
        );

        session::save_in(&root, &saved).unwrap();
        let text = session::read_in(&root)
            .expect("a readable file")
            .expect("a file");
        let salvaged = session::Session::parse(&text).expect("a session");
        assert_eq!(salvaged.dropped, 0);
        let loaded = salvaged.session;
        assert_eq!(loaded, saved);

        let template = Panes::new(19, 10);
        let built = loaded
            .tabs
            .iter()
            .map(|tab| {
                let made = crate::panes::plan(tab, None, |d| d.is_dir()).expect("a plan");
                let cells = |w: usize, h: usize| TermSize::new(w / 10, h / 19);
                let panes = template.restore_with(made, None, AREA, cells, None, |_| {
                    let mut cmd = CommandBuilder::new("cmd.exe");
                    cmd.args(["/D", "/K"]);
                    cmd
                });
                (tab.name.clone(), panes)
            })
            .collect();
        let (mut restored, front) = Tabs::restored(None, built, loaded.active).expect("tabs");

        assert_eq!(restored.snapshot(&front), saved);
        assert_eq!(titles(&mut restored, &front), ["notes", "left"]);
        assert_eq!(front.len(), 1);
        assert_eq!(
            restored
                .shell_pids(&front, restored.id_at(1).unwrap())
                .len(),
            2
        );

        drop((restored, front));
        let _ = std::fs::remove_dir_all(&root);
    }
}
