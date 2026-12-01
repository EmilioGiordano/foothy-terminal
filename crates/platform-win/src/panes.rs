use std::collections::HashMap;
use std::io::Write;
use std::path::{Component, Path, PathBuf, Prefix};
use std::sync::Arc;
use std::time::{Duration, Instant};

use layout::{Direction, Divider, DividerId, DropZone, PaneId, Rect, Tree};
use portable_pty::CommandBuilder;
use vt_core::pty::Pty;
use vt_core::{CursorShape, TermEvent, TermSize, Terminal};

use crate::agent;
use crate::session;

/// ConPTY leaves bytes in flight past the child's exit, so reading has to go on
/// for a while or the last output is lost.
pub const TAIL_GRACE: Duration = Duration::from_millis(60);
const READS_PER_TURN: usize = 10;

/// Hit target for a divider. Wider than what is drawn, because grabbing a
/// one-pixel line with a mouse is miserable.
pub const DIVIDER_HIT: f32 = 8.0;
pub const DIVIDER_DRAW: usize = 1;

/// Breathing room on the sides of every pane so text never touches the divider.
/// Sides only: vertical space is scarce and the header already separates panes.
pub const PANE_PAD_X: usize = 6;

pub struct Pane {
    pub term: Terminal,
    pub pty: Option<Pty>,
    /// Set once the child exits: the pane keeps draining until this passes.
    pub ending: Option<std::time::Instant>,
    /// Order of opening, shown in the header so panes stay distinguishable.
    pub number: usize,
    pub title: String,
    pub cwd: Option<PathBuf>,
    pub agent: agent::State,
}

impl Pane {
    pub fn label(&self) -> String {
        match short_title(&self.title) {
            Some(t) => format!(" {}  {t} ", self.number),
            None => format!(" {} ", self.number),
        }
    }
}

/// Shells announce their own executable path as the title, which says nothing.
/// Keep the last path segment, which is either the program or the directory.
fn short_title(title: &str) -> Option<String> {
    let trimmed = title.trim();
    if trimmed.is_empty() {
        return None;
    }
    let tail = trimmed.rsplit(['\\', '/']).next().unwrap_or(trimmed).trim();
    (!tail.is_empty()).then(|| tail.to_string())
}

// The replies answer `ESC [ 6 n`: ConPTY blocks the child until they arrive.
fn feed_and_reply(term: &mut Terminal, bytes: &[u8], out: &mut impl Write) {
    term.feed(bytes);
    let replies = term.take_pty_replies();
    if !replies.is_empty() {
        let _ = out.write_all(&replies).and_then(|()| out.flush());
    }
}

// The shell reports its directory at every prompt, not only when it changes:
// without this a session write would land on every Enter.
fn is_elsewhere(recorded: Option<&Path>, reported: &Path) -> bool {
    recorded != Some(reported)
}

// The directory is whatever the pane's output claimed. A UNC path is refused:
// a shell started there would log in to the server the output named.
fn split_dir(
    reported: Option<&Path>,
    fallback: Option<&Path>,
    is_dir: impl Fn(&Path) -> bool,
) -> Option<PathBuf> {
    let on_a_drive = |dir: &Path| {
        matches!(
            dir.components().next(),
            Some(Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::Disk(_))
        )
    };
    reported
        .filter(|dir| on_a_drive(dir) && is_dir(dir))
        .or(fallback)
        .map(Path::to_path_buf)
}

pub struct Plan {
    tree: Tree,
    dirs: Vec<(PaneId, Option<PathBuf>)>,
    /// One per entry of `dirs`, in the same order.
    agents: Vec<Option<agent::Saved>>,
    focus: PaneId,
}

pub fn plan(
    tab: &session::Tab,
    fallback: Option<&Path>,
    is_dir: impl Fn(&Path) -> bool,
) -> Option<Plan> {
    let (tree, panes) = Tree::from_shape(&tab.shape)?;
    if panes.len() != tab.dirs.len() {
        return None;
    }
    let focus = *panes.get(tab.focus).or(panes.first())?;
    let dirs = panes
        .iter()
        .zip(&tab.dirs)
        .map(|(id, saved)| (*id, split_dir(saved.as_deref(), fallback, &is_dir)))
        .collect();
    let agents = panes
        .iter()
        .enumerate()
        .map(|(at, _)| tab.agents.get(at).cloned().flatten())
        .collect();
    Some(Plan {
        tree,
        dirs,
        agents,
        focus,
    })
}

/// Every pane, the tree that arranges them, and which one has the keyboard.
pub struct Panes {
    pub tree: Tree,
    pub panes: HashMap<PaneId, Pane>,
    pub focus: PaneId,
    next_number: usize,
    header_h: usize,
    cell_w: usize,
    /// Base64 for `-EncodedCommand`, set once at startup so every pane opens
    /// with the same prompt.
    prompt: Option<String>,
    cwd: Option<PathBuf>,
    host: Option<String>,
    /// Set while a restored tab is off screen: its panes must not all start an
    /// agent CLI the moment the window opens.
    held: bool,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Pump {
    pub read: bool,
    /// The per-turn cap was hit: bytes are waiting and no waker will say so.
    pub more: bool,
    pub moved: bool,
}

impl Panes {
    pub fn new(header_h: usize, cell_w: usize) -> Self {
        Self {
            tree: Tree::new(),
            panes: HashMap::new(),
            focus: 0,
            next_number: 1,
            header_h,
            cell_w,
            prompt: None,
            cwd: None,
            host: None,
            held: false,
        }
    }

    pub fn set_prompt(&mut self, encoded: Option<String>) {
        self.prompt = encoded;
    }

    pub fn set_cwd(&mut self, cwd: Option<PathBuf>) {
        self.cwd = cwd;
    }

    pub fn set_host(&mut self, host: Option<String>) {
        self.host = host;
    }

    pub fn dir(&self) -> Option<&Path> {
        self.focused()
            .and_then(|pane| pane.cwd.as_deref())
            .or(self.cwd.as_deref())
    }

    pub fn sibling(&self, cwd: Option<PathBuf>) -> Self {
        Self {
            prompt: self.prompt.clone(),
            host: self.host.clone(),
            cwd,
            ..Self::new(self.header_h, self.cell_w)
        }
    }

    pub fn is_empty(&self) -> bool {
        self.panes.is_empty()
    }

    pub fn set_metrics(&mut self, header_h: usize, cell_w: usize) {
        self.header_h = header_h;
        self.cell_w = cell_w;
    }

    pub fn len(&self) -> usize {
        self.panes.len()
    }

    pub fn focused(&self) -> Option<&Pane> {
        self.panes.get(&self.focus)
    }

    pub fn focused_mut(&mut self) -> Option<&mut Pane> {
        self.panes.get_mut(&self.focus)
    }

    fn shell(&self) -> CommandBuilder {
        let mut cmd = CommandBuilder::new("powershell.exe");
        cmd.arg("-NoLogo");
        if let Some(encoded) = self.prompt.as_deref() {
            // -NoExit keeps the shell interactive after the script runs, and the
            // script runs after the profile, so it is ours that wins.
            cmd.args(["-NoExit", "-EncodedCommand", encoded]);
        }
        cmd
    }

    /// Creates the terminal and shell behind one pane.
    pub fn open(&mut self, id: PaneId, size: TermSize, waker: Option<Arc<dyn Fn() + Send + Sync>>) {
        let cmd = self.shell();
        self.open_with(id, size, waker, cmd);
    }

    pub(crate) fn open_with(
        &mut self,
        id: PaneId,
        size: TermSize,
        waker: Option<Arc<dyn Fn() + Send + Sync>>,
        cmd: CommandBuilder,
    ) {
        let dir = self.cwd.clone();
        self.spawn(id, size, waker, cmd, dir);
    }

    fn spawn(
        &mut self,
        id: PaneId,
        size: TermSize,
        waker: Option<Arc<dyn Fn() + Send + Sync>>,
        mut cmd: CommandBuilder,
        dir: Option<PathBuf>,
    ) {
        if let Some(dir) = dir.as_ref() {
            cmd.cwd(dir);
        }
        let mut term = Terminal::with_cursor(size, CursorShape::Beam);
        term.set_local_host(self.host.as_deref());
        // The grid clamps its width, so the shell is born knowing what it took.
        let pty = match Pty::spawn_with_waker(cmd, term.size(), waker) {
            Ok(pty) => Some(pty),
            Err(e) => {
                eprintln!("could not open the PTY: {e}");
                None
            }
        };
        self.panes.insert(
            id,
            Pane {
                term,
                pty,
                ending: None,
                number: self.next_number,
                title: String::new(),
                cwd: dir,
                agent: agent::State::default(),
            },
        );
        self.next_number += 1;
    }

    pub fn snapshot(&self, name: Option<String>) -> session::Tab {
        let order = self.tree.panes();
        session::Tab {
            name,
            shape: self.tree.to_shape(),
            dirs: order
                .iter()
                .map(|id| self.panes.get(id).and_then(|pane| pane.cwd.clone()))
                .collect(),
            agents: order
                .iter()
                .map(|id| self.panes.get(id).and_then(|pane| pane.agent.saved()))
                .collect(),
            focus: order.iter().position(|id| *id == self.focus).unwrap_or(0),
        }
    }

    pub fn restore(
        &self,
        plan: Plan,
        cwd: Option<PathBuf>,
        area: Rect,
        grid: impl Fn(usize, usize) -> TermSize,
        waker: Option<Arc<dyn Fn() + Send + Sync>>,
    ) -> Self {
        self.restore_with(plan, cwd, area, grid, waker, Self::shell)
    }

    pub(crate) fn restore_with(
        &self,
        plan: Plan,
        cwd: Option<PathBuf>,
        area: Rect,
        grid: impl Fn(usize, usize) -> TermSize,
        waker: Option<Arc<dyn Fn() + Send + Sync>>,
        cmd: impl Fn(&Self) -> CommandBuilder,
    ) -> Self {
        let mut out = self.sibling(cwd);
        let show_header = plan.dirs.len() > 1;
        let rects = plan.tree.layout(area);
        out.tree = plan.tree;
        out.focus = plan.focus;
        out.held = true;
        for (at, (id, dir)) in plan.dirs.into_iter().enumerate() {
            let rect = rects.get(&id).copied().unwrap_or(area);
            let (_, inside) = out.chrome(rect, show_header);
            let cmd = cmd(&out);
            out.spawn(id, grid(inside.w, inside.h), waker.clone(), cmd, dir);
            if let Some(saved) = plan.agents.get(at).and_then(Option::as_ref)
                && let Some(pane) = out.panes.get_mut(&id)
            {
                pane.agent = agent::State::restored(saved.clone());
            }
        }
        out
    }

    /// The tab is on screen now, so whatever it was restored for may be typed.
    pub fn shown(&mut self) {
        self.held = false;
        self.resume_due();
    }

    pub fn split_open(
        &mut self,
        zone: DropZone,
        size: TermSize,
        waker: Option<Arc<dyn Fn() + Send + Sync>>,
    ) -> Option<PaneId> {
        let cmd = self.shell();
        self.split_with(zone, size, waker, cmd)
    }

    pub(crate) fn split_with(
        &mut self,
        zone: DropZone,
        size: TermSize,
        waker: Option<Arc<dyn Fn() + Send + Sync>>,
        cmd: CommandBuilder,
    ) -> Option<PaneId> {
        // Read before `split` moves the focus to a pane that has no directory yet.
        let dir = split_dir(self.dir(), self.cwd.as_deref(), |d| d.is_dir());
        let new = self.split(zone)?;
        self.spawn(new, size, waker, cmd, dir);
        Some(new)
    }

    /// Runs for hidden tabs as well: an unanswered `ESC [ 6 n` or a full pipe
    /// blocks the child whether or not anyone is looking at it.
    pub fn pump(&mut self, now: Instant) -> Pump {
        let mut out = Pump::default();
        for pane in self.panes.values_mut() {
            let Some(pty) = pane.pty.as_mut() else {
                continue;
            };
            let read = pty.drain(READS_PER_TURN);
            let exited = pty.child_exited().is_some();
            out.more |= read.more;

            if !read.bytes.is_empty() {
                out.read = true;
                feed_and_reply(&mut pane.term, &read.bytes, pty);
                if let Some(dir) = pane.term.take_cwd() {
                    out.moved |= is_elsewhere(pane.cwd.as_deref(), &dir);
                    pane.cwd = Some(dir);
                }
                for event in pane.term.drain_events() {
                    if let TermEvent::Title(t) = event {
                        pane.title = t;
                    }
                }
                pane.agent.observe(&pane.term, pty.process_id());
            }
            if (read.eof || exited) && pane.ending.is_none() {
                pane.ending = Some(now + TAIL_GRACE);
            }
        }
        self.resume_due();
        out
    }

    /// A line written before the shell's first prompt arrives mangled, so the
    /// mark is what releases it: no timer, no retry.
    fn resume_due(&mut self) {
        if self.held {
            return;
        }
        for pane in self.panes.values_mut() {
            let Some(pty) = pane.pty.as_mut() else {
                continue;
            };
            if let Some(line) = pane.agent.due(&pane.term) {
                let _ = pty.write(&line.bytes());
            }
        }
    }

    /// The tail is collected over the following turns, never by sleeping here:
    /// this runs on the UI thread.
    pub fn end(&mut self, id: PaneId, now: Instant) {
        if let Some(pane) = self.panes.get_mut(&id)
            && pane.ending.is_none()
        {
            pane.ending = Some(now + TAIL_GRACE);
        }
    }

    /// Drops every pane whose grace period is over. The last one leaves the
    /// map but stays in the tree, which cannot be empty.
    pub fn reap(&mut self, now: Instant, area: Rect) -> bool {
        let done: Vec<PaneId> = self
            .panes
            .iter()
            .filter(|(_, p)| p.ending.is_some_and(|deadline| now >= deadline))
            .map(|(id, _)| *id)
            .collect();

        for id in &done {
            if !self.close(*id, area) {
                self.panes.remove(id);
            }
        }
        !done.is_empty()
    }

    pub fn ending_deadline(&self) -> Option<Instant> {
        self.panes.values().filter_map(|p| p.ending).min()
    }

    pub fn shell_pids(&self) -> Vec<u32> {
        self.panes
            .values()
            .filter_map(|p| p.pty.as_ref())
            .filter(|pty| pty.child_exited().is_none())
            .filter_map(Pty::process_id)
            .collect()
    }

    /// What the focused pane's shell last said it was running. A shell whose
    /// child is gone is running nothing, whatever its last mark claimed.
    pub fn command(&self) -> Option<&str> {
        let pane = self.focused()?;
        let live = pane
            .pty
            .as_ref()
            .is_some_and(|pty| pty.child_exited().is_none());
        live.then(|| pane.term.command_name()).flatten()
    }

    /// Splits the focused pane towards `zone` and focuses the new one.
    pub fn split(&mut self, zone: DropZone) -> Option<PaneId> {
        let new = self.tree.split_towards(self.focus, zone)?;
        self.focus = new;
        Some(new)
    }

    /// Closes a pane, moving focus to a neighbour. Returns false for the last one.
    pub fn close(&mut self, id: PaneId, area: Rect) -> bool {
        if self.tree.len() <= 1 {
            return false;
        }
        let next = self
            .tree
            .neighbour(id, Direction::Left, area)
            .or_else(|| self.tree.neighbour(id, Direction::Right, area))
            .or_else(|| self.tree.neighbour(id, Direction::Up, area))
            .or_else(|| self.tree.neighbour(id, Direction::Down, area));

        if !self.tree.close(id) {
            return false;
        }
        self.panes.remove(&id);
        if self.focus == id {
            self.focus = next
                .or_else(|| self.tree.panes().first().copied())
                .unwrap_or(0);
        }
        true
    }

    pub fn navigate(&mut self, direction: Direction, area: Rect) -> bool {
        match self.tree.neighbour(self.focus, direction, area) {
            Some(next) => {
                self.focus = next;
                true
            }
            None => false,
        }
    }

    pub fn rects(&self, area: Rect) -> HashMap<PaneId, Rect> {
        self.tree.layout(area)
    }

    pub fn dividers(&self, area: Rect) -> Vec<Divider> {
        self.tree.dividers(area, DIVIDER_HIT)
    }

    pub fn drag(&mut self, id: DividerId, delta: f32, area: Rect) -> bool {
        self.tree.drag_divider(id, delta, area)
    }

    /// Hit tests take the rectangles already computed instead of rebuilding the
    /// layout: the caller does it once per relayout, not once per mouse move.
    pub fn pane_at(rects: &HashMap<PaneId, Rect>, x: f64, y: f64) -> Option<PaneId> {
        let (x, y) = (x as f32, y as f32);
        rects.iter().find_map(|(id, r)| {
            (x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h).then_some(*id)
        })
    }

    pub fn divider_at(dividers: &[Divider], x: f64, y: f64) -> Option<Divider> {
        layout::divider_at(dividers, x as f32, y as f32)
    }

    pub fn header_at(
        &self,
        rects: &HashMap<PaneId, Rect>,
        x: f64,
        y: f64,
        show_header: bool,
    ) -> Option<PaneId> {
        if !show_header {
            return None;
        }
        let id = Self::pane_at(rects, x, y)?;
        let (header, _) = self.chrome(*rects.get(&id)?, true);
        let inside = x >= header.x as f64
            && x < (header.x + header.w) as f64
            && y >= header.y as f64
            && y < (header.y + header.h) as f64;
        inside.then_some(id)
    }

    pub fn close_button_at(
        &self,
        rects: &HashMap<PaneId, Rect>,
        x: f64,
        y: f64,
        show_header: bool,
    ) -> Option<PaneId> {
        let id = self.header_at(rects, x, y, show_header)?;
        let (header, _) = self.chrome(*rects.get(&id)?, true);
        let (bx, by, bw, bh) = self.close_button(header);
        let inside =
            x >= bx as f64 && x < (bx + bw) as f64 && y >= by as f64 && y < (by + bh) as f64;
        inside.then_some(id)
    }

    /// The close button sits at the right end of the header, one cell wide.
    pub fn close_button(&self, header: Header) -> (usize, usize, usize, usize) {
        let w = self.cell_w + PANE_PAD_X;
        let x = (header.x + header.w).saturating_sub(w);
        (x, header.y, w.min(header.w), header.h)
    }

    /// Where the glyph goes so it sits centred in the button rather than pinned
    /// to its left edge, which makes the hover highlight look lopsided.
    pub fn close_glyph_x(&self, header: Header) -> usize {
        let (x, _, w, _) = self.close_button(header);
        x + w.saturating_sub(self.cell_w) / 2
    }

    /// Where a pane dropped here would land, with the rectangle to preview.
    pub fn drop_target(
        &self,
        x: f64,
        y: f64,
        area: Rect,
        current: Option<(PaneId, DropZone)>,
    ) -> Option<(PaneId, DropZone, Rect)> {
        self.tree.drop_target(x as f32, y as f32, area, current)
    }

    pub fn move_pane(&mut self, pane: PaneId, target: PaneId, zone: DropZone) -> bool {
        self.tree.move_pane(pane, target, zone)
    }

    /// A pane's rectangle split into its header and the terminal below it.
    pub fn chrome(&self, rect: Rect, show_header: bool) -> (Header, TerminalArea) {
        let header_h = if show_header { self.header_h } else { 0 };
        let x = rect.x.round().max(0.0) as usize;
        let y = rect.y.round().max(0.0) as usize;
        let w = rect.w.round().max(0.0) as usize;
        let h = rect.h.round().max(0.0) as usize;
        (
            Header {
                x,
                y,
                w,
                h: header_h.min(h),
            },
            TerminalArea {
                x: x + PANE_PAD_X,
                y: y + header_h.min(h),
                w: w.saturating_sub(2 * PANE_PAD_X),
                h: h.saturating_sub(header_h),
            },
        )
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Header {
    pub x: usize,
    pub y: usize,
    pub w: usize,
    pub h: usize,
}

#[derive(Debug, Clone, Copy)]
pub struct TerminalArea {
    pub x: usize,
    pub y: usize,
    pub w: usize,
    pub h: usize,
}

impl TerminalArea {
    pub fn tuple(self) -> (usize, usize, usize, usize) {
        (self.x, self.y, self.w, self.h)
    }
}

#[cfg(test)]
pub(crate) mod fake {
    use super::*;
    use std::sync::Mutex;
    use std::sync::mpsc::Sender;
    use vt_core::pty::PtyEvent;

    #[derive(Clone, Default)]
    pub struct Sink(Arc<Mutex<Vec<u8>>>);

    impl Sink {
        pub fn taken(&self) -> Vec<u8> {
            std::mem::take(&mut *self.0.lock().unwrap())
        }
    }

    impl Write for Sink {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    pub struct Wire {
        tx: Sender<PtyEvent>,
        pub written: Sink,
    }

    impl Wire {
        pub fn say(&self, bytes: &[u8]) {
            self.tx.send(PtyEvent::Output(bytes.to_vec())).unwrap();
        }
    }

    pub fn bare(number: usize) -> Pane {
        Pane {
            term: Terminal::with_cursor(TermSize::new(20, 5), CursorShape::Beam),
            pty: None,
            ending: None,
            number,
            title: String::new(),
            cwd: None,
            agent: agent::State::default(),
        }
    }

    pub fn report(dir: &Path) -> Vec<u8> {
        let path = dir.display().to_string().replace('\\', "/");
        format!("\x1b]7;file:///{path}\x1b\\").into_bytes()
    }

    /// A tab restored and not yet on screen. `restore_with` is what does this
    /// in the app, and it is what holds back the line each pane will type.
    pub fn held(p: &mut Panes) {
        p.held = true;
    }

    pub fn wired(number: usize) -> (Pane, Wire) {
        wired_under(number, None)
    }

    pub fn wired_under(number: usize, shell: Option<u32>) -> (Pane, Wire) {
        let written = Sink::default();
        let (pty, tx) = Pty::detached_as(shell, Box::new(written.clone()));
        let mut pane = bare(number);
        pane.pty = Some(pty);
        (pane, Wire { tx, written })
    }
}

#[cfg(test)]
mod tests {
    use super::fake::{bare, report, wired, wired_under};
    use super::*;
    use layout::{Orientation, Shape};

    /// Geometry only: no shells are spawned, so this stays headless.
    fn split_panes(orientation: Orientation) -> Panes {
        let mut p = Panes::new(19, 10);
        p.tree.split(0, orientation);
        p
    }

    const AREA: Rect = Rect {
        x: 0.0,
        y: 0.0,
        w: 1000.0,
        h: 570.0,
    };

    #[test]
    fn divider_is_grabbable_around_the_boundary() {
        let p = split_panes(Orientation::Horizontal);
        let d = p.dividers(AREA);
        assert!(
            Panes::divider_at(&d, 500.0, 300.0).is_some(),
            "at the centre"
        );
        assert!(Panes::divider_at(&d, 497.0, 300.0).is_some(), "left edge");
        assert!(Panes::divider_at(&d, 503.0, 300.0).is_some(), "right edge");
        assert!(Panes::divider_at(&d, 400.0, 300.0).is_none(), "far away");
    }

    #[test]
    fn dragging_the_divider_moves_the_boundary() {
        let mut p = split_panes(Orientation::Horizontal);
        let d = Panes::divider_at(&p.dividers(AREA), 500.0, 300.0).expect("divider");
        assert!(p.drag(d.id, -200.0, AREA), "the drag should apply");

        let rects = p.rects(AREA);
        let left = rects[&0];
        assert!(
            (left.w - 300.0).abs() < 1.0,
            "boundary landed at {}, expected 300",
            left.w
        );
    }

    #[test]
    fn pane_at_finds_each_side() {
        let p = split_panes(Orientation::Horizontal);
        let rects = p.rects(AREA);
        assert_eq!(Panes::pane_at(&rects, 100.0, 300.0), Some(0));
        assert_eq!(Panes::pane_at(&rects, 900.0, 300.0), Some(1));
    }

    #[test]
    fn chrome_puts_the_terminal_below_the_header() {
        let p = split_panes(Orientation::Horizontal);
        let rect = p.rects(AREA)[&0];
        let (header, term) = p.chrome(rect, true);
        assert_eq!(header.h, 19);
        assert_eq!(term.y, header.y + 19);
        assert_eq!(term.h, rect.h as usize - 19);
    }

    #[test]
    fn the_terminal_is_inset_sideways_but_not_vertically() {
        let p = split_panes(Orientation::Horizontal);
        let rect = p.rects(AREA)[&0];
        let (header, term) = p.chrome(rect, true);
        assert_eq!(term.x, rect.x as usize + PANE_PAD_X, "left inset");
        assert_eq!(
            term.w,
            rect.w as usize - 2 * PANE_PAD_X,
            "inset on both sides"
        );
        // Vertical stays tight: only the header separates panes.
        assert_eq!(term.y, header.y + header.h);
        assert_eq!(term.h, rect.h as usize - header.h);
    }

    #[test]
    fn the_close_button_sits_at_the_right_end_of_the_header() {
        let p = split_panes(Orientation::Horizontal);
        let rect = p.rects(AREA)[&0];
        let (header, _) = p.chrome(rect, true);
        let (bx, by, bw, bh) = p.close_button(header);
        assert_eq!(bx + bw, header.x + header.w, "flush with the right edge");
        assert_eq!(by, header.y);
        assert_eq!(bh, header.h);
        assert!(bw > 0 && bw < header.w, "sensible width: {bw}");
    }

    #[test]
    fn the_glyph_is_centred_in_its_button() {
        let p = split_panes(Orientation::Horizontal);
        let rect = p.rects(AREA)[&0];
        let (header, _) = p.chrome(rect, true);
        let (bx, _, bw, _) = p.close_button(header);
        let gx = p.close_glyph_x(header);

        let left = gx - bx;
        let right = (bx + bw) - (gx + p.cell_w);
        assert!(
            left.abs_diff(right) <= 1,
            "glyph off centre: {left} px left, {right} px right"
        );
    }

    #[test]
    fn clicking_the_button_hits_it_and_the_label_does_not() {
        let p = split_panes(Orientation::Horizontal);
        let rect = p.rects(AREA)[&0];
        let (header, _) = p.chrome(rect, true);
        let (bx, by, bw, _) = p.close_button(header);

        let inside_x = (bx + bw / 2) as f64;
        let y = (by + 5) as f64;
        let rects = p.rects(AREA);
        assert_eq!(p.close_button_at(&rects, inside_x, y, true), Some(0));
        // On the header label, not the button.
        assert_eq!(p.close_button_at(&rects, 20.0, y, true), None);
        // No headers, no button.
        assert_eq!(p.close_button_at(&rects, inside_x, y, false), None);
    }

    #[test]
    fn without_headers_the_terminal_takes_the_whole_pane() {
        let p = split_panes(Orientation::Vertical);
        let rect = p.rects(AREA)[&0];
        let (header, term) = p.chrome(rect, false);
        assert_eq!(header.h, 0);
        assert_eq!(term.y, rect.y as usize);
    }

    const WAIT: Duration = Duration::from_secs(20);

    fn cmd(args: &[&str]) -> CommandBuilder {
        let mut c = CommandBuilder::new("cmd.exe");
        c.args(args);
        c
    }

    fn screen(p: &Panes, id: PaneId) -> String {
        p.panes[&id].term.screen_text()
    }

    fn pump_until(p: &mut Panes, what: &str, done: impl Fn(&Panes) -> bool) -> bool {
        let start = Instant::now();
        let mut read = false;
        while !done(p) {
            assert!(
                start.elapsed() < WAIT,
                "timed out waiting for {what}; pane 0 shows: {:?}",
                p.panes.get(&0).map(|pane| pane.term.screen_text())
            );
            read |= p.pump(Instant::now()).read;
            std::thread::sleep(Duration::from_millis(10));
        }
        read
    }

    #[test]
    fn a_cursor_query_is_answered_on_the_writer() {
        let mut term = Terminal::new(TermSize::new(20, 5));
        let mut out = Vec::new();

        feed_and_reply(&mut term, b"ab", &mut out);
        assert_eq!(out, b"", "plain text asks for nothing");
        assert_eq!(term.line_text(0), "ab");

        feed_and_reply(&mut term, b"\x1b[6n", &mut out);
        assert_eq!(String::from_utf8_lossy(&out), "\x1b[1;3R");

        feed_and_reply(&mut term, b"\r\n\x1b[6n", &mut out);
        assert_eq!(
            String::from_utf8_lossy(&out),
            "\x1b[1;3R\x1b[2;1R",
            "each query gets its own answer, in order"
        );
        assert_eq!(term.take_pty_replies(), b"", "an answer is sent once");
    }

    #[test]
    fn pump_answers_the_cursor_query_of_every_pane_on_its_own_pty() {
        let mut p = split_panes(Orientation::Horizontal);
        let (first, one) = wired(1);
        let (second, two) = wired(2);
        p.panes.insert(0, first);
        p.panes.insert(1, second);
        p.focus = 0;

        one.say(b"\x1b[6n");
        two.say(b"xyz\x1b[6n");
        let pumped = p.pump(Instant::now());
        assert!(pumped.read);
        assert_eq!(String::from_utf8_lossy(&one.written.taken()), "\x1b[1;1R");
        assert_eq!(
            String::from_utf8_lossy(&two.written.taken()),
            "\x1b[1;4R",
            "the pane without the keyboard is answered too"
        );
        assert_eq!(screen(&p, 1), "xyz");

        let quiet = p.pump(Instant::now());
        assert!(!quiet.read);
        assert_eq!(one.written.taken(), b"");
        assert_eq!(p.ending_deadline(), None, "an open wire is a live pane");
    }

    #[test]
    fn a_sibling_shares_the_prompt_and_the_metrics_and_nothing_else() {
        let mut first = Panes::new(19, 10);
        first.set_prompt(Some("ZW5jb2RlZA==".to_string()));
        first.set_cwd(Some(PathBuf::from(r"C:\one")));
        first.set_host(Some("this-pc".to_string()));
        first.panes.insert(0, bare(1));
        first.next_number = 2;

        let second = first.sibling(Some(PathBuf::from(r"C:\two")));
        assert_eq!(second.cwd, Some(PathBuf::from(r"C:\two")));
        assert_eq!(first.cwd, Some(PathBuf::from(r"C:\one")));
        assert_eq!((second.header_h, second.cell_w), (19, 10));
        assert_eq!(second.host.as_deref(), Some("this-pc"));
        assert!(second.is_empty(), "a new tab starts with no panes");
        assert!(!first.is_empty());
        assert_eq!(second.next_number, 1, "panes are numbered per tab");

        let argv = second.shell().get_argv().clone();
        assert_eq!(&argv, first.shell().get_argv());
        assert!(
            argv.iter().any(|a| a == "ZW5jb2RlZA=="),
            "the prompt script was lost: {argv:?}"
        );
    }

    #[test]
    fn a_pane_starts_in_the_directory_of_its_tab() {
        let dir = std::env::temp_dir().join(format!("foothy-cwd-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let wanted = dir.display().to_string().to_lowercase();

        let mut p = Panes::new(19, 10);
        p.set_cwd(Some(dir.clone()));
        p.open_with(0, TermSize::new(200, 10), None, cmd(&["/D", "/C", "cd"]));
        pump_until(&mut p, "the directory to be printed", |p| {
            screen(p, 0).to_lowercase().contains(&wanted)
        });
        assert_eq!(p.panes[&0].cwd, Some(dir.clone()));
        assert_eq!(p.dir(), Some(dir.as_path()));
        drop(p);
        let _ = std::fs::remove_dir(&dir);
    }

    #[test]
    fn the_directory_is_the_focused_panes_and_the_tabs_until_it_has_one() {
        let mut p = split_panes(Orientation::Horizontal);
        assert_eq!(p.dir(), None);
        p.set_cwd(Some(PathBuf::from(r"C:\tab")));
        assert_eq!(p.dir(), Some(Path::new(r"C:\tab")), "no pane yet");

        let (mut left, wire) = wired(1);
        left.cwd = Some(PathBuf::from(r"C:\left"));
        p.panes.insert(0, left);
        p.panes.insert(1, bare(2));
        p.focus = 0;
        assert_eq!(p.dir(), Some(Path::new(r"C:\left")));
        p.focus = 1;
        assert_eq!(
            p.dir(),
            Some(Path::new(r"C:\tab")),
            "a pane that never said"
        );

        wire.say(&report(Path::new(r"C:\moved\on")));
        assert!(p.pump(Instant::now()).read);
        assert_eq!(p.dir(), Some(Path::new(r"C:\tab")), "another pane moved");
        assert_eq!(p.panes[&1].cwd, None);
        p.focus = 0;
        assert_eq!(p.dir(), Some(Path::new(r"C:\moved\on")));

        wire.say(b"\x1b]7;file://elsewhere/C:/remote\x1b\\plain text");
        assert!(p.pump(Instant::now()).read);
        assert_eq!(
            p.dir(),
            Some(Path::new(r"C:\moved\on")),
            "a report that is refused changes nothing"
        );
    }

    #[test]
    fn a_split_opens_where_the_focused_pane_is_and_not_where_the_tab_started() {
        let root = std::env::temp_dir().join(format!("foothy-split-{}", std::process::id()));
        let (tab, moved) = (root.join("tab"), root.join("moved"));
        std::fs::create_dir_all(&tab).unwrap();
        std::fs::create_dir_all(&moved).unwrap();
        let shows = |p: &Panes, id: PaneId, dir: &Path| {
            screen(p, id)
                .to_lowercase()
                .contains(&dir.display().to_string().to_lowercase())
        };

        let mut p = Panes::new(19, 10);
        p.set_cwd(Some(tab.clone()));
        let (mut first, wire) = wired(1);
        first.cwd = Some(tab.clone());
        p.panes.insert(0, first);
        wire.say(&report(&moved));
        p.pump(Instant::now());

        let size = TermSize::new(200, 10);
        let second = p
            .split_with(DropZone::Right, size, None, cmd(&["/D", "/C", "cd"]))
            .expect("a split");
        assert_eq!(p.focus, second);
        assert_eq!(p.panes[&second].cwd, Some(moved.clone()));
        pump_until(&mut p, "the split to print its directory", |p| {
            shows(p, second, &moved)
        });

        p.focus = 0;
        wire.say(&report(&root.join("gone")));
        p.pump(Instant::now());
        assert_eq!(p.dir(), Some(root.join("gone").as_path()));
        let third = p
            .split_with(DropZone::Bottom, size, None, cmd(&["/D", "/C", "cd"]))
            .expect("a split");
        assert_eq!(
            p.panes[&third].cwd,
            Some(tab.clone()),
            "a directory that is gone must not leave the pane without a shell"
        );
        assert!(p.panes[&third].pty.is_some());
        pump_until(&mut p, "the fallback to print its directory", |p| {
            shows(p, third, &tab)
        });

        drop(p);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_split_only_starts_a_shell_in_a_directory_that_is_safe_to_enter() {
        let tab = Path::new(r"C:\tab");
        let asked = std::cell::RefCell::new(Vec::new());
        let exists = |d: &Path| {
            asked.borrow_mut().push(d.to_path_buf());
            true
        };
        let pick = |reported: &str| split_dir(Some(Path::new(reported)), Some(tab), exists);

        assert_eq!(pick(r"D:\work"), Some(PathBuf::from(r"D:\work")));
        assert_eq!(*asked.borrow(), [PathBuf::from(r"D:\work")]);
        asked.borrow_mut().clear();

        for refused in [
            r"\\evil\share",
            r"\\evil\share\deep",
            r"relative\dir",
            r"\rooted",
        ] {
            assert_eq!(pick(refused), Some(tab.to_path_buf()), "{refused}");
        }
        assert_eq!(
            *asked.borrow(),
            Vec::<PathBuf>::new(),
            "looking at a share is already a login to its server"
        );

        let gone = |_: &Path| false;
        assert_eq!(
            split_dir(Some(Path::new(r"D:\gone")), Some(tab), gone),
            Some(tab.to_path_buf())
        );
        assert_eq!(split_dir(Some(Path::new(r"D:\gone")), None, gone), None);
        assert_eq!(split_dir(None, Some(tab), gone), Some(tab.to_path_buf()));
        assert_eq!(split_dir(None, None, exists), None);

        let share = Path::new(r"\\office\projects");
        assert_eq!(
            split_dir(Some(share), Some(share), gone),
            Some(share.to_path_buf()),
            "the directory the tab was opened in is the user's own choice"
        );
    }

    #[test]
    fn a_pane_believes_a_report_that_names_this_machine() {
        let mut p = Panes::new(19, 10);
        p.set_host(Some("foothy-host-7".to_string()));
        p.open_with(
            0,
            TermSize::new(80, 10),
            None,
            cmd(&[
                "/D",
                "/C",
                "echo \x1b]7;file://foothy-host-7/C:/reported/dir\x1b\\",
            ]),
        );
        pump_until(&mut p, "the report", |p| p.panes[&0].cwd.is_some());
        assert_eq!(p.panes[&0].cwd, Some(PathBuf::from(r"C:\reported\dir")));
    }

    #[test]
    fn pump_feeds_the_grid_and_marks_a_pane_whose_shell_exited() {
        let mut p = Panes::new(19, 10);
        p.open_with(
            0,
            TermSize::new(80, 10),
            None,
            cmd(&["/D", "/C", "echo marker-7391"]),
        );
        assert_eq!(p.ending_deadline(), None);

        let noticed = Instant::now();
        let mut read = false;
        while !screen(&p, 0).contains("marker-7391") || p.ending_deadline().is_none() {
            assert!(
                noticed.elapsed() < WAIT,
                "no output or no exit; the pane shows {:?}, ending {:?}",
                screen(&p, 0),
                p.ending_deadline()
            );
            read |= p.pump(noticed).read;
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(read, "the grid changed but pump reported nothing read");
        assert_eq!(
            p.ending_deadline(),
            Some(noticed + TAIL_GRACE),
            "the tail gets no grace"
        );

        p.pump(noticed + WAIT);
        assert_eq!(
            p.ending_deadline(),
            Some(noticed + TAIL_GRACE),
            "a later pump must not push the deadline back"
        );
    }

    #[test]
    fn pump_reports_nothing_read_once_the_shell_is_quiet() {
        let mut p = Panes::new(19, 10);
        p.open_with(0, TermSize::new(80, 10), None, cmd(&["/D", "/K"]));
        pump_until(&mut p, "the prompt", |p| screen(p, 0).contains('>'));

        let start = Instant::now();
        let mut quiet = 0;
        while quiet < 20 {
            assert!(start.elapsed() < WAIT, "pump never stops reporting bytes");
            quiet = if p.pump(Instant::now()).read {
                0
            } else {
                quiet + 1
            };
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(p.ending_deadline(), None, "a live shell is not ending");
    }

    #[test]
    fn the_title_a_shell_sets_reaches_its_pane() {
        let mut p = Panes::new(19, 10);
        p.open_with(
            0,
            TermSize::new(80, 10),
            None,
            cmd(&["/D", "/K", "title foothy-title-5127"]),
        );
        pump_until(&mut p, "the title", |p| {
            p.panes[&0].title.contains("foothy-title-5127")
        });
    }

    #[test]
    fn end_starts_the_grace_period_once() {
        let mut p = Panes::new(19, 10);
        p.panes.insert(0, bare(1));

        let now = Instant::now();
        p.end(0, now);
        assert_eq!(p.ending_deadline(), Some(now + TAIL_GRACE));

        p.end(0, now + WAIT);
        assert_eq!(p.ending_deadline(), Some(now + TAIL_GRACE));

        p.end(7, now);
        assert_eq!(p.len(), 1);
    }

    #[test]
    fn the_deadline_is_the_earliest_one() {
        let now = Instant::now();
        let mut p = Panes::new(19, 10);
        assert_eq!(p.ending_deadline(), None);
        for (id, ending) in [(0, Some(now + WAIT)), (1, None), (2, Some(now))] {
            let mut pane = bare(id as usize + 1);
            pane.ending = ending;
            p.panes.insert(id, pane);
        }
        assert_eq!(p.ending_deadline(), Some(now));
    }

    #[test]
    fn reap_closes_only_the_panes_whose_grace_period_is_over() {
        let now = Instant::now();
        let mut p = split_panes(Orientation::Horizontal);
        p.panes.insert(0, bare(1));
        p.panes.insert(1, bare(2));
        p.focus = 1;

        assert!(!p.reap(now, AREA), "nothing is ending");
        assert_eq!(p.len(), 2);

        p.panes.get_mut(&1).unwrap().ending = Some(now + TAIL_GRACE);
        assert!(!p.reap(now, AREA), "still inside its grace period");
        assert_eq!(p.len(), 2);

        assert!(p.reap(now + TAIL_GRACE, AREA), "the deadline itself counts");
        assert_eq!(p.panes.keys().copied().collect::<Vec<_>>(), vec![0]);
        assert_eq!(p.tree.panes(), vec![0], "the tree kept the closed pane");
        assert_eq!(p.focus, 0, "focus stayed on a pane that is gone");
        assert_eq!(p.rects(AREA)[&0].w, AREA.w, "the survivor takes the room");
    }

    #[test]
    fn reaping_the_last_pane_leaves_none() {
        let now = Instant::now();
        let mut p = Panes::new(19, 10);
        p.panes.insert(0, bare(1));
        p.panes.get_mut(&0).unwrap().ending = Some(now);
        assert!(p.reap(now, AREA));
        assert!(p.is_empty());
        assert_eq!(p.ending_deadline(), None);
    }

    #[test]
    fn shell_pids_lists_live_shells_only() {
        let mut p = split_panes(Orientation::Horizontal);
        p.tree.split(1, Orientation::Horizontal);
        p.open_with(0, TermSize::new(80, 10), None, cmd(&["/D", "/K"]));
        p.open_with(1, TermSize::new(80, 10), None, cmd(&["/D", "/C", "exit"]));
        p.panes.insert(2, bare(3));
        let live = p.panes[&0].pty.as_ref().unwrap().process_id().unwrap();
        let gone = p.panes[&1].pty.as_ref().unwrap().process_id().unwrap();
        assert_ne!(live, gone);

        pump_until(&mut p, "the second shell to exit", |p| {
            p.panes[&1].pty.as_ref().unwrap().child_exited().is_some()
        });
        assert_eq!(p.shell_pids(), vec![live]);
    }

    #[test]
    fn a_shell_running_a_command_has_a_child_and_an_idle_one_has_none() {
        let mut p = split_panes(Orientation::Horizontal);
        p.open_with(0, TermSize::new(80, 10), None, cmd(&["/D", "/K"]));
        p.open_with(1, TermSize::new(80, 10), None, cmd(&["/D", "/K"]));
        pump_until(&mut p, "both prompts", |p| {
            screen(p, 0).contains('>') && screen(p, 1).contains('>')
        });
        let idle = p.panes[&0].pty.as_ref().unwrap().process_id().unwrap();
        let busy = p.panes[&1].pty.as_ref().unwrap().process_id().unwrap();

        let pty = p.panes.get_mut(&1).unwrap().pty.as_mut().unwrap();
        pty.write(b"ping -n 60 127.0.0.1 > nul\r").unwrap();
        pump_until(&mut p, "the command to start", |_| {
            !crate::process::children_of(&[busy]).is_empty()
        });

        assert_eq!(
            crate::process::children_of(&[idle]),
            Vec::<u32>::new(),
            "an idle shell must not ask before closing"
        );
        assert!(!crate::process::children_of(&p.shell_pids()).is_empty());
    }

    #[test]
    fn the_focused_pane_reports_what_its_shell_said_it_is_running() {
        let mut p = split_panes(Orientation::Horizontal);
        let (first, wire) = wired(1);
        let (second, other) = wired(2);
        p.panes.insert(0, first);
        p.panes.insert(1, second);
        p.focus = 0;
        assert_eq!(p.command(), None, "nothing has been said yet");

        wire.say(b"\x1b]133;C;cmd=claude\x1b\\");
        other.say(b"\x1b]133;C;cmd=npm\x1b\\");
        p.pump(Instant::now());
        assert_eq!(p.command(), Some("claude"));
        p.focus = 1;
        assert_eq!(p.command(), Some("npm"), "the focused pane, not the first");
        p.focus = 0;

        wire.say(b"\x1b]133;D;0\x1b\\");
        p.pump(Instant::now());
        assert_eq!(p.command(), None, "the command ended");

        wire.say(b"\x1b]133;C;cmd=cargo\x1b\\");
        p.pump(Instant::now());
        assert_eq!(p.command(), Some("cargo"));
        p.panes.get_mut(&0).unwrap().pty = None;
        assert_eq!(p.command(), None, "a pane with no shell runs nothing");

        p.focus = 7;
        assert_eq!(p.command(), None, "no such pane");
    }

    #[test]
    fn only_a_report_from_a_new_directory_asks_for_a_save() {
        let here = PathBuf::from(r"C:\here");
        let there = PathBuf::from(r"C:\there");
        let mut p = Panes::new(19, 10);
        let (pane, wire) = wired(1);
        p.panes.insert(0, pane);

        wire.say(&report(&here));
        assert!(
            p.pump(Instant::now()).moved,
            "the first directory a pane reports is new"
        );
        assert_eq!(p.panes[&0].cwd, Some(here.clone()));

        wire.say(&report(&here));
        assert!(
            !p.pump(Instant::now()).moved,
            "the same directory is reported at every prompt and must not be a save point"
        );

        wire.say(&report(&there));
        assert!(p.pump(Instant::now()).moved, "a real move is a save point");
        assert_eq!(p.panes[&0].cwd, Some(there));
    }

    #[test]
    fn short_title_keeps_the_last_segment() {
        assert_eq!(
            short_title(r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe"),
            Some("powershell.exe".into())
        );
        assert_eq!(short_title("vim"), Some("vim".into()));
        assert_eq!(short_title("   "), None);
    }

    fn at(number: usize, dir: &str) -> Pane {
        let mut pane = bare(number);
        pane.cwd = Some(PathBuf::from(dir));
        pane
    }

    fn row(panes: usize, flex: &[f32]) -> Shape {
        Shape::Branch {
            orientation: Orientation::Horizontal,
            children: vec![Shape::Leaf; panes],
            flex: flex.to_vec(),
        }
    }

    fn saved(shape: Shape, dirs: &[Option<&str>], focus: usize) -> session::Tab {
        session::Tab {
            name: None,
            shape,
            dirs: dirs.iter().map(|d| d.map(PathBuf::from)).collect(),
            agents: vec![None; dirs.len()],
            focus,
        }
    }

    fn cells(w: usize, h: usize) -> TermSize {
        TermSize::new(w / 10, h / 19)
    }

    #[test]
    fn a_snapshot_lists_the_panes_in_leaf_order_with_their_directories_and_the_focus() {
        let mut p = Panes::new(19, 10);
        let right = p.tree.split(0, Orientation::Horizontal).unwrap();
        let below = p.tree.split(right, Orientation::Vertical).unwrap();
        assert!(p.tree.move_pane(0, below, DropZone::Bottom));
        assert_eq!(p.tree.panes(), vec![right, below, 0]);

        let (mut first, wire) = wired(1);
        first.cwd = Some(PathBuf::from(r"C:\zero"));
        p.panes.insert(0, first);
        p.panes.insert(right, at(2, r"C:\one"));
        p.panes.insert(below, bare(3));
        p.focus = 0;

        let tab = p.snapshot(Some("build".to_string()));
        assert_eq!(tab.name.as_deref(), Some("build"));
        assert_eq!(tab.shape, p.tree.to_shape());
        assert_eq!(
            tab.dirs,
            [
                Some(PathBuf::from(r"C:\one")),
                None,
                Some(PathBuf::from(r"C:\zero"))
            ]
        );
        assert_eq!(tab.focus, 2, "the focus is a place in the tree, not an id");

        wire.say(&report(Path::new(r"C:\moved\on")));
        p.pump(Instant::now());
        p.focus = right;
        let later = p.snapshot(None);
        assert_eq!(later.name, None);
        assert_eq!(later.focus, 0);
        assert_eq!(
            later.dirs[2],
            Some(PathBuf::from(r"C:\moved\on")),
            "the directory saved is the one the shell is in now"
        );

        p.panes.remove(&right);
        p.focus = 77;
        let reaped = p.snapshot(None);
        assert!(reaped.dirs[..2].iter().all(Option::is_none));
        assert_eq!(reaped.focus, 0);
    }

    #[test]
    fn a_restored_pane_starts_where_it_was_only_if_that_is_still_a_directory_on_a_drive() {
        let home = Path::new(r"C:\Users\ana");
        let asked = std::cell::RefCell::new(Vec::new());
        let is_dir = |d: &Path| {
            asked.borrow_mut().push(d.to_path_buf());
            d != Path::new(r"D:\gone")
        };
        let tab = saved(
            row(7, &[]),
            &[
                Some(r"D:\work"),
                Some(r"D:\gone"),
                Some(r"\\evil\share"),
                Some(r"\\evil\share\deep"),
                Some(r"relative\dir"),
                Some(""),
                None,
            ],
            4,
        );

        let made = plan(&tab, Some(home), is_dir).expect("a plan");
        let ids = made.tree.panes();
        assert_eq!(ids.len(), 7);
        let (panes, dirs): (Vec<PaneId>, Vec<Option<PathBuf>>) = made.dirs.iter().cloned().unzip();
        assert_eq!(panes, ids, "each directory goes with the pane of its leaf");
        let mut want = vec![Some(home.to_path_buf()); 7];
        want[0] = Some(PathBuf::from(r"D:\work"));
        assert_eq!(dirs, want);
        assert_eq!(
            *asked.borrow(),
            [PathBuf::from(r"D:\work"), PathBuf::from(r"D:\gone")],
            "looking at a share is already a login to its server"
        );
        assert_eq!(made.focus, ids[4]);

        let nowhere = plan(&tab, None, |_| false).expect("a plan");
        assert!(nowhere.dirs.iter().all(|(_, dir)| dir.is_none()));

        let mut lost = tab.clone();
        lost.focus = 7;
        let made = plan(&lost, Some(home), |_| true).expect("a plan");
        assert_eq!(made.focus, made.tree.panes()[0]);
    }

    const ID: &str = "91d8dce8-4bf0-4390-b4f1-c6dac4301076";

    fn running(agent: agent::Agent, id: Option<&str>) -> Option<agent::Saved> {
        Some(agent::Saved {
            agent,
            id: id.map(str::to_string),
        })
    }

    #[test]
    fn a_plan_keeps_each_panes_agent_with_its_pane() {
        let mut tab = saved(row(3, &[]), &[None, None, None], 0);
        tab.agents = vec![
            None,
            running(agent::Agent::Claude, Some(ID)),
            running(agent::Agent::Agy, None),
        ];
        let made = plan(&tab, None, |_| true).expect("a plan");
        let ids = made.tree.panes();
        assert_eq!(made.dirs.len(), 3);
        assert_eq!(
            made.agents, tab.agents,
            "in leaf order, like the directories"
        );

        tab.agents.clear();
        let bare = plan(&tab, None, |_| true).expect("a plan");
        assert_eq!(
            bare.agents,
            vec![None, None, None],
            "a file that says nothing about agents still restores every pane"
        );
        assert_eq!(bare.tree.panes(), ids);
    }

    #[test]
    fn a_restored_pane_asks_for_its_agent_back() {
        let mut tab = saved(row(2, &[0.5, 0.5]), &[None, None], 0);
        tab.agents = vec![running(agent::Agent::Claude, Some(ID)), None];
        let made = plan(&tab, None, |_| true).expect("a plan");
        let template = Panes::new(19, 10);
        let p = template.restore_with(made, None, AREA, cells, None, |_| cmd(&["/D", "/C", "rem"]));
        let ids = p.tree.panes();

        assert_eq!(
            p.panes[&ids[0]].agent.saved(),
            running(agent::Agent::Claude, Some(ID))
        );
        assert_eq!(p.panes[&ids[1]].agent.saved(), None);
        assert!(
            p.held,
            "a restored tab must type nothing before it is shown"
        );
        assert_eq!(
            p.snapshot(None).agents,
            [running(agent::Agent::Claude, Some(ID)), None],
            "the next save must not lose a session that has not come back yet"
        );
    }

    #[test]
    fn a_restored_pane_types_its_line_at_the_first_prompt_and_only_when_it_is_on_screen() {
        let mut p = split_panes(Orientation::Horizontal);
        let (mut first, wire) = wired(1);
        let (mut second, other) = wired(2);
        first.agent = agent::State::restored(agent::Saved {
            agent: agent::Agent::Claude,
            id: Some(ID.to_string()),
        });
        second.agent = agent::State::restored(agent::Saved {
            agent: agent::Agent::Codex,
            id: None,
        });
        p.panes.insert(0, first);
        p.panes.insert(1, second);
        p.held = true;

        wire.say(b"starting\r\n");
        other.say(b"starting\r\n");
        p.pump(Instant::now());
        assert_eq!(wire.written.taken(), b"", "no prompt has been printed yet");

        wire.say(b"PS C:\\> \x1b]133;A\x1b\\");
        other.say(b"PS C:\\> \x1b]133;A\x1b\\");
        p.pump(Instant::now());
        assert_eq!(wire.written.taken(), b"", "the tab is not on screen");
        assert_eq!(other.written.taken(), b"");

        p.shown();
        assert_eq!(
            wire.written.taken(),
            format!("claude --resume {ID}\r").as_bytes(),
            "an id we read runs itself"
        );
        assert_eq!(
            other.written.taken(),
            b"codex resume --last",
            "a guess is left on the prompt for a human"
        );

        wire.say(b"\x1b]133;A\x1b\\");
        p.pump(Instant::now());
        assert_eq!(
            wire.written.taken(),
            b"",
            "a line is typed once and once only"
        );
    }

    #[test]
    fn a_pane_on_screen_types_its_line_as_soon_as_the_prompt_arrives() {
        let mut p = Panes::new(19, 10);
        let (mut pane, wire) = wired(1);
        pane.agent = agent::State::restored(agent::Saved {
            agent: agent::Agent::Agy,
            id: None,
        });
        p.panes.insert(0, pane);

        wire.say(b"PS C:\\> \x1b]133;A\x1b\\");
        p.pump(Instant::now());
        assert_eq!(wire.written.taken(), b"agy --continue");
    }

    #[test]
    fn what_a_panes_shell_reports_running_is_what_the_snapshot_carries() {
        let mut p = split_panes(Orientation::Horizontal);
        let (first, wire) = wired(1);
        let (second, other) = wired(2);
        p.panes.insert(0, first);
        p.panes.insert(1, second);

        wire.say(b"\x1b]133;C;cmd=claude\x1b\\");
        other.say(b"\x1b]133;C;cmd=cargo test\x1b\\");
        p.pump(Instant::now());
        assert_eq!(
            p.snapshot(None).agents,
            [running(agent::Agent::Claude, None), None],
            "cargo is not an agent"
        );

        wire.say(b"\x1b]133;D;0\x1b\\");
        p.pump(Instant::now());
        assert_eq!(
            p.snapshot(None).agents,
            [None, None],
            "an agent that exited must not be resumed on the next launch"
        );
    }

    #[test]
    fn a_pane_saves_the_session_of_the_claude_running_under_its_own_shell() {
        let dir = agent::fixture::scratch("pane");
        let (mut shell, claude) = agent::fixture::nested();
        agent::fixture::registered(&dir, claude, ID);

        let mut p = Panes::new(19, 10);
        let (mut pane, wire) = wired_under(1, Some(shell.id()));
        pane.agent.sessions_in(dir.clone());
        p.panes.insert(0, pane);
        wire.say(b"\x1b]133;C;cmd=claude\x1b\\");
        p.pump(Instant::now());
        let agents = p.snapshot(None).agents;

        let mut window = Panes::new(19, 10);
        let (mut under_itself, hers) = wired_under(2, Some(std::process::id()));
        under_itself.agent.sessions_in(dir.clone());
        window.panes.insert(0, under_itself);
        hers.say(b"\x1b]133;C;cmd=claude\x1b\\");
        window.pump(Instant::now());
        let wrong_pid = window.snapshot(None).agents;

        agent::fixture::end(&mut shell, claude);
        let _ = std::fs::remove_dir_all(&dir);

        assert_eq!(
            agents,
            [running(agent::Agent::Claude, Some(ID))],
            "the pane's own shell pid is what the session is looked up under"
        );
        assert_eq!(
            wrong_pid,
            [running(agent::Agent::Claude, None)],
            "a lookup under the window's pid reaches the shell, not the agent below it"
        );
    }

    #[test]
    fn a_tab_whose_directories_do_not_match_its_panes_is_not_rebuilt() {
        let mut tab = saved(row(2, &[0.5, 0.5]), &[None, None], 0);
        assert!(plan(&tab, None, |_| true).is_some());
        tab.dirs.pop();
        assert!(plan(&tab, None, |_| true).is_none(), "one directory short");
        tab.dirs.extend([None, None]);
        assert!(plan(&tab, None, |_| true).is_none(), "one directory over");

        let empty = saved(row(0, &[]), &[], 0);
        assert!(plan(&empty, None, |_| true).is_none());
    }

    #[test]
    fn a_restored_tab_gets_its_tree_its_focus_and_a_shell_in_each_panes_directory() {
        let root = std::env::temp_dir().join(format!("foothy-restore-{}", std::process::id()));
        let (kept, tab_dir) = (root.join("kept"), root.join("tab"));
        std::fs::create_dir_all(&kept).unwrap();
        std::fs::create_dir_all(&tab_dir).unwrap();
        let shows = |p: &Panes, id: PaneId, dir: &Path| {
            screen(p, id)
                .to_lowercase()
                .contains(&dir.display().to_string().to_lowercase())
        };

        let gone = root.join("gone");
        let tab = session::Tab {
            name: None,
            shape: row(2, &[0.25, 0.75]),
            dirs: vec![Some(kept.clone()), Some(gone)],
            agents: vec![None, None],
            focus: 1,
        };
        let mut template = Panes::new(19, 10);
        template.set_prompt(Some("ZW5jb2RlZA==".to_string()));
        template.set_host(Some("this-pc".to_string()));
        template.panes.insert(0, bare(1));

        let area = Rect::new(0.0, 0.0, 4000.0, 570.0);
        let made = plan(&tab, Some(&tab_dir), |d| d.is_dir()).expect("a plan");
        let mut p = template.restore_with(made, Some(tab_dir.clone()), area, cells, None, |_| {
            cmd(&["/D", "/C", "cd"])
        });

        let ids = p.tree.panes();
        assert_eq!((ids.len(), p.len()), (2, 2));
        assert_eq!(p.tree.to_shape(), tab.shape);
        assert_eq!(p.focus, ids[1]);
        assert_eq!(p.cwd, Some(tab_dir.clone()));
        assert_eq!(p.panes[&ids[0]].cwd, Some(kept.clone()));
        assert_eq!(
            p.panes[&ids[1]].cwd,
            Some(tab_dir.clone()),
            "a directory that is gone must not leave the pane without a shell"
        );
        assert!(p.panes.values().all(|pane| pane.pty.is_some()));
        assert_eq!((p.panes[&ids[0]].number, p.panes[&ids[1]].number), (1, 2));

        let lines = (570 - 19) / 19;
        assert_eq!(
            p.panes[&ids[0]].term.size(),
            TermSize::new((1000 - 2 * PANE_PAD_X) / 10, lines)
        );
        assert_eq!(
            p.panes[&ids[1]].term.size(),
            TermSize::new((3000 - 2 * PANE_PAD_X) / 10, lines),
            "each grid is sized to its own rectangle, below a header"
        );

        assert_eq!(template.len(), 1, "the tab it was built from is left alone");
        assert_eq!(p.shell().get_argv(), template.shell().get_argv());
        assert_eq!(p.host.as_deref(), Some("this-pc"));

        pump_until(&mut p, "both shells to print their directory", |p| {
            shows(p, ids[0], &kept) && shows(p, ids[1], &tab_dir)
        });
        drop(p);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_restored_tab_of_one_pane_is_sized_without_a_header() {
        let tab = saved(Shape::Leaf, &[None], 0);
        let made = plan(&tab, None, |_| false).expect("a plan");
        let p =
            Panes::new(19, 10).restore_with(made, None, AREA, cells, None, |_| cmd(&["/D", "/K"]));
        let id = p.tree.panes()[0];
        assert_eq!(p.focus, id);
        assert_eq!(p.panes[&id].cwd, None);
        assert_eq!(
            p.panes[&id].term.size(),
            TermSize::new((1000 - 2 * PANE_PAD_X) / 10, 570 / 19)
        );
    }
}
