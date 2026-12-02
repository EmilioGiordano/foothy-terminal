// A terminal must not open a console window of its own. Left on in debug so
// eprintln diagnostics still have somewhere to go.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod chrome;
mod clipboard;
mod config_file;
mod frame;
mod instance;
mod logo;
mod modal;
mod overlay;
mod palette;
mod panes;
mod process;
mod prompt;
mod session;
mod sidebar;
mod tabs;
mod tooltip;

use std::collections::HashMap;
use std::num::NonZeroU32;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use input::paste::{self, Risk};
use input::{Key, Mods};
use layout::tabs::{Closed, Geometry, Hit, Metrics, Sidebar, TabId};
use layout::{Direction, Divider, DividerId, DropZone, Orientation, PaneId, Rect};
use panes::{DIVIDER_HIT, Panes};
use render::{CursorLook, Renderer};
use tabs::Tabs;
use vt_core::{CursorShape, Scroll, SelectionType, Side, TermSize};
use winit::application::ApplicationHandler;
use winit::event::{ElementState, KeyEvent, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::keyboard::{Key as WKey, NamedKey};
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::{CursorIcon, Window, WindowId};

const FONT_PATH: &str = r"C:\Windows\Fonts\CascadiaMono.ttf";
const LINES_PER_NOTCH: i32 = 3;

const DROP_ALPHA: u8 = 110;
const PREVIEW_FADE: Duration = Duration::from_millis(90);
const PREVIEW_GLIDE: Duration = Duration::from_millis(90);
const PREVIEW_FRAME: Duration = Duration::from_millis(8);
/// Picked at runtime: a font without the glyph draws tofu instead.
const CLOSE_GLYPHS: [char; 4] = ['×', '╳', '⨯', 'x'];
const FOCUS_GLYPHS: [char; 3] = ['▍', '▌', '|'];

fn prompt_command(cfg: &config::Config, renderer: &Renderer) -> Option<String> {
    prompt_command_in(cfg, |c| renderer.has_glyph(c), &config_file::scratch_dir())
}

fn prompt_command_in(
    cfg: &config::Config,
    has_glyph: impl Fn(char) -> bool,
    dir: &std::path::Path,
) -> Option<String> {
    if !cfg.prompt {
        return None;
    }
    let glyphs = prompt::Glyphs::pick(has_glyph);
    let text = prompt::script(&glyphs, Some(&dir.join(config_file::chip_file())));
    let path = dir.join(config_file::script_file());
    if let Err(e) = config_file::save_script_in(dir, &text) {
        eprintln!("foothy: could not write {}: {e}", path.display());
        return None;
    }
    Some(prompt::encoded_command(&prompt::bootstrap(&path)))
}

fn chip_values(cfg: &config::Config, renderer: &Renderer) -> Option<String> {
    if !cfg.prompt {
        return None;
    }
    let glyphs = prompt::Glyphs::pick(|c| renderer.has_glyph(c));
    Some(prompt::values_file(&glyphs))
}

// The palette clips a note to the overlay width, so the path and the error go
// to stderr and the note stays short.
const CHIP_NOTE: &str = "Could not save the prompt chip: it keeps the colours it has.";

fn state_note() -> String {
    format!(
        "Could not save {}: the pick applies to this session only.",
        config_file::STATE_FILE
    )
}

fn log_chip_failure(e: &std::io::Error) {
    eprintln!(
        "foothy: could not write {}: {e}",
        config_file::chip_path().display()
    );
}

fn preview(text: &str) -> String {
    let first = text.lines().next().unwrap_or("").trim();
    let shown: String = first.chars().take(70).collect();
    if first.chars().count() > 70 {
        format!("{shown}…")
    } else {
        shown
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CtrlC {
    Copy,
    CopyOrInterrupt,
    Interrupt,
}

/// Ctrl+Shift+C must never reach `input::encode`, which sends 0x03. A
/// click-only selection holds no text, so plain Ctrl+C lets the copy decide.
fn ctrl_c_action(shift: bool, has_selection: bool) -> CtrlC {
    match (shift, has_selection) {
        (true, _) => CtrlC::Copy,
        (false, true) => CtrlC::CopyOrInterrupt,
        (false, false) => CtrlC::Interrupt,
    }
}

/// state.ini is a text file anyone can edit: the width is clamped on the way in.
fn sidebar_from(state: &config_file::State) -> Sidebar {
    Sidebar {
        width: state
            .sidebar_width
            .map_or(layout::tabs::DEFAULT_WIDTH, |w| {
                layout::tabs::clamp_width(w as f32)
            }),
        collapsed: state.sidebar_collapsed.unwrap_or(false),
    }
}

/// Reduced to the cases that paint differently, so moving within one of them
/// does not repaint the window.
fn hover_of(hit: Hit) -> Hit {
    match hit {
        Hit::Edge | Hit::Blank | Hit::Content => Hit::Content,
        painted => painted,
    }
}

fn tooltip_at(hover: Hit, collapsed: bool, since: Instant) -> Option<Instant> {
    (collapsed && matches!(hover, Hit::Row(_))).then(|| since + tooltip::DELAY)
}

fn soonest(deadline: Instant, other: Option<Instant>) -> Instant {
    other.map_or(deadline, |at| at.min(deadline))
}

fn side_cursor(hit: Hit) -> CursorIcon {
    match hit {
        Hit::Edge => CursorIcon::ColResize,
        Hit::Row(_) | Hit::Close(_) | Hit::NewTab | Hit::Toggle => CursorIcon::Pointer,
        Hit::Blank | Hit::Content => CursorIcon::Default,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TabKey {
    New,
    Next,
    Previous,
    GoTo(usize),
    MoveUp,
    MoveDown,
    ToggleSidebar,
}

impl TabKey {
    fn reorders(self) -> bool {
        matches!(self, TabKey::MoveUp | TabKey::MoveDown)
    }

    /// A held key repeats: without this, Ctrl+Shift+T opens a shell per repeat.
    fn once_per_press(self) -> bool {
        matches!(self, TabKey::New | TabKey::ToggleSidebar)
    }
}

/// Alt is refused: Windows reports AltGr as Ctrl+Alt, and AltGr types characters.
fn tab_key(key: &WKey, mods: Mods) -> Option<TabKey> {
    if !mods.ctrl || mods.alt {
        return None;
    }
    Some(match (key, mods.shift) {
        (WKey::Named(NamedKey::Tab), false) => TabKey::Next,
        (WKey::Named(NamedKey::Tab), true) => TabKey::Previous,
        (WKey::Named(NamedKey::PageUp), true) => TabKey::MoveUp,
        (WKey::Named(NamedKey::PageDown), true) => TabKey::MoveDown,
        (WKey::Character(c), true) if c.eq_ignore_ascii_case("t") => TabKey::New,
        (WKey::Character(c), true) if c.eq_ignore_ascii_case("b") => TabKey::ToggleSidebar,
        (WKey::Character(c), false) => {
            let mut chars = c.chars();
            let digit = chars.next()?.to_digit(10).filter(|d| *d >= 1)?;
            if chars.next().is_some() {
                return None;
            }
            TabKey::GoTo(digit as usize - 1)
        }
        _ => return None,
    })
}

#[derive(Debug, PartialEq, Eq)]
enum RenameInput {
    Edit(Key),
    Confirm,
    Cancel,
    Ignore,
    Leave,
}

fn rename_input(key: &WKey, text: Option<&str>, mods: Mods) -> RenameInput {
    let palette = mods.ctrl
        && mods.shift
        && !mods.alt
        && matches!(key, WKey::Character(c) if c.eq_ignore_ascii_case("p"));
    if palette || tab_key(key, mods).is_some() {
        return RenameInput::Leave;
    }
    // Ctrl with Alt is AltGr, which types characters: only one of the two is a
    // shortcut, and it must not reach the name as a letter.
    if mods.ctrl != mods.alt {
        return RenameInput::Ignore;
    }
    match translate(key, text) {
        Some(Key::Enter) => RenameInput::Confirm,
        Some(Key::Escape) => RenameInput::Cancel,
        Some(key) => RenameInput::Edit(key),
        None => RenameInput::Ignore,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TabMenu {
    Rename,
    Close,
}

const TAB_MENU: [(TabMenu, &str); 2] = [
    (TabMenu::Rename, "Rename tab"),
    (TabMenu::Close, "Close tab"),
];

// Ids start at 1: the menu answers 0 when it is dismissed.
fn tab_menu_items() -> Vec<(u32, &'static str)> {
    (1..)
        .zip(TAB_MENU)
        .map(|(id, (_, label))| (id, label))
        .collect()
}

fn tab_menu_pick(picked: u32) -> Option<TabMenu> {
    let index = (picked as usize).checked_sub(1)?;
    TAB_MENU.get(index).map(|(action, _)| *action)
}

fn tab_menu_row(hit: Hit) -> Option<usize> {
    match hit {
        Hit::Row(index) | Hit::Close(index) => Some(index),
        Hit::Content | Hit::Edge | Hit::NewTab | Hit::Toggle | Hit::Blank => None,
    }
}

const DOUBLE_CLICK: Duration = Duration::from_millis(400);
const CWD_SAVE_FLOOR: Duration = Duration::from_secs(1);
const TAB_SCROLL_EVERY: Duration = Duration::from_millis(150);
const RUNNING_CHECK_FLOOR: Duration = Duration::from_millis(150);
const POLL_BUDGET: Duration = Duration::from_secs(10);

fn is_double_click(last: Option<(Instant, usize)>, now: Instant, row: usize) -> bool {
    last.is_some_and(|(at, on)| on == row && now.duration_since(at) < DOUBLE_CLICK)
}

fn warning_for(risk: Risk, text: &str) -> Option<String> {
    match risk {
        Risk::Safe => None,
        Risk::MultiLine { lines, bracketed } => Some(format!(
            "You are about to paste {lines} lines.\n\n{}\n\n\
             It starts with:\n    {}\n\nPaste anyway?",
            if bracketed {
                "The running program asked for bracketed paste, so it should receive the \
                 line breaks as text rather than run them. It is free to run them anyway."
            } else {
                "The running program did not ask for bracketed paste, so every line break \
                 runs just as if you had pressed Enter."
            },
            preview(text)
        )),
        Risk::Large { bytes } => Some(format!(
            "You are about to paste {bytes} bytes on a single line.\n\n\
             It starts with:\n    {}\n\nPaste anyway?",
            preview(text)
        )),
    }
}

fn due(last: Option<Instant>, now: Instant, floor: Duration) -> bool {
    last.is_none_or(|at| now.duration_since(at) >= floor)
}

// A pane that reports a different directory on every line would otherwise
// write the session at the output's rate (docs/02 §3: bounded work per turn).
fn cwd_save_due(last: Option<Instant>, now: Instant) -> bool {
    due(last, now, CWD_SAVE_FLOOR)
}

/// Walking the process table costs a few milliseconds, and a noisy pane wakes
/// the loop far more often than this (docs/02 §3: bounded work per turn).
fn running_check_due(last: Option<Instant>, now: Instant) -> bool {
    due(last, now, RUNNING_CHECK_FLOOR)
}

/// The check and the wake that arms it read the same budget: a wake armed past
/// it would spin, because nothing moves the last check on any more.
fn poll_budget_left(opened: Option<Instant>, now: Instant) -> bool {
    opened.is_some_and(|at| now.duration_since(at) < POLL_BUDGET)
}

/// No wildcard arm: a new target cannot compile without saying whether the
/// question is about one tab or the whole window.
fn only_tab(target: modal::Target) -> Option<TabId> {
    match target {
        modal::Target::Tab(id) => Some(id),
        modal::Target::Window => None,
    }
}

#[derive(PartialEq, Eq, Debug)]
enum Route {
    Proceed,
    Panel(modal::Question),
    Dialog(modal::Question),
}

/// Lazy on purpose: the question walks the process table, and a window told
/// not to ask must not pay for a snapshot it then throws away.
fn route(suppressed: bool, question: impl FnOnce() -> Option<(modal::Question, bool)>) -> Route {
    if suppressed {
        return Route::Proceed;
    }
    match question() {
        None => Route::Proceed,
        Some((q, true)) => Route::Panel(q),
        Some((q, false)) => Route::Dialog(q),
    }
}

#[derive(PartialEq, Eq, Debug)]
enum Panel {
    Idle,
    Draw,
    Wait,
    Cancel,
}

/// A question whose panel does not fit is cancelled, never merely hidden: it
/// would otherwise hold the keyboard with nothing to answer with. A minimised
/// window fits nothing either, and a cancel there spends a ticked suppress.
fn panel(pending: bool, shown: bool, fits: bool) -> Panel {
    match (pending, shown, fits) {
        (false, _, _) => Panel::Idle,
        (true, false, _) => Panel::Wait,
        (true, true, true) => Panel::Draw,
        (true, true, false) => Panel::Cancel,
    }
}

struct Answer {
    repaint: bool,
    close: Option<modal::Target>,
}

/// Every answer repaints, including one that closed a tab already gone: the
/// panel would otherwise stay on screen until an unrelated event.
fn answer(outcome: modal::Outcome) -> Answer {
    let close = match outcome {
        modal::Outcome::Stay | modal::Outcome::Cancel => None,
        modal::Outcome::Close(target) => Some(target),
    };
    Answer {
        repaint: true,
        close,
    }
}

/// A poll that changed nothing must not even repaint: it runs once a floor for
/// as long as the question is open.
fn poll_answered(outcome: modal::Outcome) -> bool {
    outcome != modal::Outcome::Stay
}

#[derive(PartialEq, Eq, Debug)]
enum Act {
    Nothing,
    Exit,
    Switched,
}

/// No wildcard arm: only the last tab ends the window.
fn after_close(outcome: Closed) -> Act {
    match outcome {
        Closed::NoSuchTab => Act::Nothing,
        Closed::LastTab => Act::Exit,
        Closed::Done => Act::Switched,
    }
}

/// Only while a question is open and its poll has budget left: a command that
/// ends answers it, and the end of a command is not an event of its own.
fn next_wake(polling: bool, checked: Option<Instant>, tooltip: Option<Instant>) -> Option<Instant> {
    let Some(at) = checked.filter(|_| polling) else {
        return tooltip;
    };
    Some(soonest(at + RUNNING_CHECK_FLOOR, tooltip))
}

fn flow(wake: Option<Instant>) -> ControlFlow {
    match wake {
        Some(at) => ControlFlow::WaitUntil(at),
        None => ControlFlow::Wait,
    }
}

fn confirm_key(key: &WKey, mods: Mods) -> Option<modal::Key> {
    Some(match key {
        WKey::Named(NamedKey::Escape) => modal::Key::Esc,
        WKey::Named(NamedKey::Enter) => modal::Key::Enter,
        WKey::Named(NamedKey::Space) => modal::Key::Space,
        WKey::Character(c) if c == " " => modal::Key::Space,
        WKey::Named(NamedKey::Tab) if mods.shift => modal::Key::BackTab,
        WKey::Named(NamedKey::Tab) => modal::Key::Tab,
        _ => return None,
    })
}

fn translate(key: &WKey, text: Option<&str>) -> Option<Key> {
    Some(match key {
        WKey::Named(NamedKey::Enter) => Key::Enter,
        WKey::Named(NamedKey::Backspace) => Key::Backspace,
        WKey::Named(NamedKey::Tab) => Key::Tab,
        WKey::Named(NamedKey::Escape) => Key::Escape,
        WKey::Named(NamedKey::Delete) => Key::Delete,
        WKey::Named(NamedKey::Insert) => Key::Insert,
        WKey::Named(NamedKey::Home) => Key::Home,
        WKey::Named(NamedKey::End) => Key::End,
        WKey::Named(NamedKey::PageUp) => Key::PageUp,
        WKey::Named(NamedKey::PageDown) => Key::PageDown,
        WKey::Named(NamedKey::ArrowUp) => Key::Up,
        WKey::Named(NamedKey::ArrowDown) => Key::Down,
        WKey::Named(NamedKey::ArrowLeft) => Key::Left,
        WKey::Named(NamedKey::ArrowRight) => Key::Right,
        WKey::Named(NamedKey::Space) => Key::Char(' '),
        WKey::Named(NamedKey::F1) => Key::F(1),
        WKey::Named(NamedKey::F2) => Key::F(2),
        WKey::Named(NamedKey::F3) => Key::F(3),
        WKey::Named(NamedKey::F4) => Key::F(4),
        WKey::Named(NamedKey::F5) => Key::F(5),
        WKey::Named(NamedKey::F6) => Key::F(6),
        WKey::Named(NamedKey::F7) => Key::F(7),
        WKey::Named(NamedKey::F8) => Key::F(8),
        WKey::Named(NamedKey::F9) => Key::F(9),
        WKey::Named(NamedKey::F10) => Key::F(10),
        WKey::Named(NamedKey::F11) => Key::F(11),
        WKey::Named(NamedKey::F12) => Key::F(12),
        WKey::Character(s) => Key::Char(s.chars().next()?),
        _ => Key::Char(text?.chars().next()?),
    })
}

fn arrow_zone(key: &WKey) -> Option<DropZone> {
    match key {
        WKey::Named(NamedKey::ArrowLeft) => Some(DropZone::Left),
        WKey::Named(NamedKey::ArrowRight) => Some(DropZone::Right),
        WKey::Named(NamedKey::ArrowUp) => Some(DropZone::Top),
        WKey::Named(NamedKey::ArrowDown) => Some(DropZone::Bottom),
        _ => None,
    }
}

/// Keys the palette answers to. Everything else becomes filter text, and a
/// control character is dropped here: Tab and Ctrl+letter arrive as text too,
/// and neither matches nor draws.
fn palette_key(key: &WKey, text: Option<&str>) -> Option<palette::Key> {
    Some(match key {
        WKey::Named(NamedKey::ArrowUp) => palette::Key::Up,
        WKey::Named(NamedKey::ArrowDown) => palette::Key::Down,
        WKey::Named(NamedKey::Home) => palette::Key::Home,
        WKey::Named(NamedKey::End) => palette::Key::End,
        WKey::Named(NamedKey::Enter) => palette::Key::Enter,
        WKey::Named(NamedKey::Escape) => palette::Key::Esc,
        WKey::Named(NamedKey::Backspace) => palette::Key::Backspace,
        _ => {
            let c = text?.chars().next().filter(|c| !c.is_control())?;
            palette::Key::Char(c)
        }
    })
}

fn arrow_direction(key: &WKey) -> Option<Direction> {
    match key {
        WKey::Named(NamedKey::ArrowLeft) => Some(Direction::Left),
        WKey::Named(NamedKey::ArrowRight) => Some(Direction::Right),
        WKey::Named(NamedKey::ArrowUp) => Some(Direction::Up),
        WKey::Named(NamedKey::ArrowDown) => Some(Direction::Down),
        _ => None,
    }
}

fn ease_out(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

fn lerp_rect(from: Rect, to: Rect, t: f32) -> Rect {
    let at = |a: f32, b: f32| a + (b - a) * t;
    Rect::new(
        at(from.x, to.x),
        at(from.y, to.y),
        at(from.w, to.w),
        at(from.h, to.h),
    )
}

struct DropPreview {
    target: (PaneId, DropZone),
    from: Rect,
    to: Rect,
    moved: Instant,
    /// Kept across retargets: a fade restarted per zone would blink.
    shown: Instant,
}

impl DropPreview {
    fn new(target: (PaneId, DropZone), rect: Rect) -> Self {
        let now = Instant::now();
        Self {
            target,
            from: rect,
            to: rect,
            moved: now,
            shown: now,
        }
    }

    fn retarget(&mut self, target: (PaneId, DropZone), rect: Rect) {
        self.from = self.rect();
        self.to = rect;
        self.moved = Instant::now();
        self.target = target;
    }

    fn rect(&self) -> Rect {
        let t = self.moved.elapsed().div_duration_f32(PREVIEW_GLIDE);
        lerp_rect(self.from, self.to, ease_out(t))
    }

    fn fade(&self) -> f32 {
        ease_out(self.shown.elapsed().div_duration_f32(PREVIEW_FADE))
    }

    fn alpha(&self) -> u8 {
        (DROP_ALPHA as f32 * self.fade()).round() as u8
    }

    fn outline_alpha(&self) -> u8 {
        (255.0 * self.fade()).round() as u8
    }

    fn animating(&self) -> bool {
        self.moved.elapsed() < PREVIEW_GLIDE || self.shown.elapsed() < PREVIEW_FADE
    }
}

struct App {
    proxy: EventLoopProxy<()>,
    window: Option<Rc<Window>>,
    surface: Option<softbuffer::Surface<Rc<Window>, Rc<Window>>>,
    _context: Option<softbuffer::Context<Rc<Window>>>,
    renderer: Renderer,
    panes: Panes,
    tabs: Tabs,
    sidebar: Sidebar,
    side: Geometry,
    side_hover: Hit,
    side_hover_at: Instant,
    tip_shown: bool,
    side_glyphs: sidebar::Glyphs,
    logos: logo::Logos,
    resizing_sidebar: bool,
    home: Option<PathBuf>,
    mods: Mods,
    size: TermSize,
    dirty: bool,
    hwnd: isize,
    mouse: (f64, f64),
    selecting: bool,
    /// Rebuilt only when the layout changes: a mouse move used to recompute it
    /// half a dozen times, allocating a map each time.
    rects: HashMap<PaneId, Rect>,
    dividers: Vec<Divider>,
    dragging: Option<DividerId>,
    divider_moved: bool,
    last_cwd_save: Option<Instant>,
    moving: Option<PaneId>,
    preview: Option<DropPreview>,
    last_frame: Instant,
    cursor_icon: CursorIcon,
    hover_close: Option<PaneId>,
    close_glyph: char,
    focus_glyph: char,
    last_click: Option<(Instant, usize, usize)>,
    click_streak: u8,
    side_click: Option<(Instant, usize)>,
    tab_drag: Option<layout::tabs::Drag>,
    tab_scrolled: Instant,
    right_cancelled: bool,
    focused: bool,
    blink: Option<Duration>,
    blink_on: bool,
    blink_since: Instant,
    /// The look currently painted, which a preview replaces and Esc restores.
    cfg: config::Config,
    chrome: config::ChromeColors,
    /// state.ini and foothy.ini without a theme under them: a preview composes
    /// from this, so the user's own colours stay on top of the candidate.
    files: config::Partial,
    pins: config_file::Pins,
    confirm: modal::Confirm,
    asked_running: Option<Instant>,
    checked_running: Option<Instant>,
    current_theme: Option<String>,
    state: config_file::State,
    /// ~86 theme files: built on the first open and kept, so opening the
    /// palette stays bounded work (docs/02 §3 rule 7).
    themes: Option<overlay::ThemeList>,
    open: Option<Opened>,
    /// Shown in the palette footer, cleared when it opens and on every mode
    /// change. A failed write has nowhere else to go: stderr is gone in
    /// release (windows_subsystem).
    status: Option<String>,
    /// A note from startup, which no palette has shown yet: the first open
    /// keeps it instead of clearing it.
    status_unread: bool,
    launch: session::Launch,
}

struct Opened {
    palette: palette::Palette,
    /// Restored by Esc, including the titlebar variant.
    saved: config::Config,
    /// Last previewed row, so a repeated index does not repaint. Keyed by
    /// mode: two lists number their rows from zero.
    shown: Option<(palette::Mode, usize)>,
}

fn side_metrics(renderer: &Renderer) -> Metrics {
    let (cell_w, cell_h) = renderer.cell_size();
    Metrics {
        cell_w: cell_w as f32,
        cell_h: cell_h as f32,
        edge_hit: DIVIDER_HIT,
    }
}

/// What is painted and where a release lands come from one call, so the line
/// can never point at a place the drop does not go.
fn drag_view(
    side: &Geometry,
    drag: &layout::tabs::Drag,
    from: usize,
    y: f32,
) -> Option<(sidebar::Drag, Option<usize>)> {
    let row = side.floating(drag.top(y))?;
    let landing = side.landing(from, y);
    let shown = sidebar::Drag {
        tab: from,
        row,
        line: landing.map(|(_, line)| line),
    };
    Some((shown, landing.map(|(index, _)| index)))
}

/// A file that exists is not a font, so both the read and the parse fall back.
fn build_renderer(font: Option<&str>, px: f32, palette: &[u32; 256]) -> anyhow::Result<Renderer> {
    if let Some(path) = font {
        match std::fs::read(path).map_err(|e| anyhow::anyhow!("{e}")) {
            Ok(bytes) => match Renderer::new(&bytes, px, palette) {
                Ok(r) => return Ok(r),
                Err(e) => eprintln!("foothy: font '{path}': {e}"),
            },
            Err(e) => eprintln!("foothy: font '{path}': {e}"),
        }
    }
    Renderer::new(&std::fs::read(FONT_PATH)?, px, palette)
}

impl App {
    fn new(proxy: EventLoopProxy<()>, role: instance::Role) -> anyhow::Result<Self> {
        let loaded = config_file::load_from_disk();
        for problem in &loaded.problems {
            eprintln!("foothy: {problem}");
        }
        let cfg = loaded.config;
        let current_theme = loaded.files.settings.theme.clone();
        let state = loaded.state.clone();

        let mut renderer = build_renderer(cfg.font.as_deref(), cfg.font_size, &cfg.colors.palette)?;
        renderer.set_padding(cfg.pad as usize);
        renderer.set_colors(cfg.colors.foreground, cfg.colors.background);
        renderer.set_color_aliases(&config::chip_aliases(&cfg.colors, cfg.prompt_style));
        let header_h = renderer.header_height();
        let cell_w = renderer.cell_size().0;
        let pick = |candidates: &[char], fallback: char| {
            candidates
                .iter()
                .copied()
                .find(|c| renderer.has_glyph(*c))
                .unwrap_or(fallback)
        };
        let close_glyph = pick(&CLOSE_GLYPHS, 'x');
        let focus_glyph = pick(&FOCUS_GLYPHS, '|');

        let side_glyphs = sidebar::Glyphs::pick(|c| renderer.has_glyph(c), close_glyph);
        let home = std::env::var_os("USERPROFILE").map(PathBuf::from);
        let start = std::env::current_dir().ok().or_else(|| home.clone());
        let tabs = Tabs::new(home.clone());
        let sidebar = sidebar_from(&state);
        let nowhere = Rect::new(0.0, 0.0, 0.0, 0.0);
        let side = layout::tabs::geometry(nowhere, sidebar, 1, 0, side_metrics(&renderer));

        let mut panes = Panes::new(header_h, cell_w);
        panes.set_prompt(prompt_command(&cfg, &renderer));
        panes.set_cwd(start);
        panes.set_host(std::env::var("COMPUTERNAME").ok());
        if let Some(e) = chip_values(&cfg, &renderer).and_then(|t| config_file::save_chip(&t).err())
        {
            log_chip_failure(&e);
        }
        Ok(Self {
            proxy,
            window: None,
            surface: None,
            _context: None,
            renderer,
            panes,
            tabs,
            sidebar,
            side,
            side_hover: Hit::Content,
            side_hover_at: Instant::now(),
            tip_shown: false,
            side_glyphs,
            logos: logo::Logos::new(config_file::icons_dir(), cfg.tab_icons.clone()),
            resizing_sidebar: false,
            home,
            mods: Mods::default(),
            size: TermSize::new(100, 30),
            dirty: true,
            hwnd: 0,
            mouse: (0.0, 0.0),
            selecting: false,
            rects: HashMap::new(),
            dividers: Vec::new(),
            dragging: None,
            divider_moved: false,
            last_cwd_save: None,
            moving: None,
            preview: None,
            last_frame: Instant::now(),
            cursor_icon: CursorIcon::Default,
            hover_close: None,
            close_glyph,
            focus_glyph,
            last_click: None,
            click_streak: 0,
            side_click: None,
            tab_drag: None,
            tab_scrolled: Instant::now(),
            right_cancelled: false,
            focused: true,
            blink: None,
            blink_on: true,
            blink_since: Instant::now(),
            chrome: config::chrome_colors(&cfg.colors),
            cfg,
            files: loaded.files,
            pins: loaded.pins,
            confirm: modal::Confirm::default(),
            asked_running: None,
            checked_running: None,
            current_theme,
            state,
            themes: None,
            open: None,
            status: None,
            status_unread: false,
            launch: role.launch(),
        })
    }

    fn waker(&self) -> Arc<dyn Fn() + Send + Sync> {
        let proxy = self.proxy.clone();
        Arc::new(move || {
            let _ = proxy.send_event(());
        })
    }

    fn window_px(&self) -> (usize, usize) {
        self.window
            .as_ref()
            .map(|w| {
                let s = w.inner_size();
                (s.width as usize, s.height as usize)
            })
            .unwrap_or((0, 0))
    }

    fn window_rect(&self) -> Rect {
        let (w, h) = self.window_px();
        Rect::new(0.0, 0.0, w as f32, h as f32)
    }

    fn content(&self) -> Rect {
        layout::tabs::content(self.window_rect(), self.sidebar)
    }

    fn lone_pane_size(&self) -> TermSize {
        let (_, area) = self.panes.chrome(self.content(), false);
        self.renderer.grid_size(area.w, area.h)
    }

    fn show_headers(&self) -> bool {
        self.panes.len() > 1
    }

    fn send(&mut self, bytes: &[u8]) {
        if let Some(pane) = self.panes.focused_mut()
            && let Some(pty) = pane.pty.as_mut()
        {
            let _ = pty.write(bytes);
        }
    }

    fn pump(&mut self) {
        let now = Instant::now();
        let pumped = self.tabs.pump(&mut self.panes, now);
        // A hidden tab repaints once, to show its dot, and never again for the
        // output that follows.
        if pumped.visible || pumped.flagged {
            self.dirty = true;
        }
        self.reap_ending();

        if pumped.moved && cwd_save_due(self.last_cwd_save, now) {
            self.last_cwd_save = Some(now);
            self.save_session();
        }

        // Work is capped per turn, so the leftovers have to be claimed here: the
        // waker only fires for new bytes.
        if pumped.more {
            let _ = self.proxy.send_event(());
        }
    }

    fn end_pane(&mut self, id: PaneId) {
        self.panes.end(id, Instant::now());
    }

    fn reap_ending(&mut self) {
        let area = self.content();
        let reaped = self.tabs.reap(&mut self.panes, Instant::now(), area);
        if !reaped.any {
            return;
        }
        if reaped.switched {
            self.forget_pane_state();
            self.restart_blink();
        }
        if !self.panes.is_empty() {
            self.relayout();
            self.save_session();
        }
        // about_to_wait reaches here and schedules no frame of its own: without
        // this the closed pane stays painted until the next input.
        self.redraw_soon();
    }

    fn ending_deadline(&self) -> Option<Instant> {
        self.tabs.ending_deadline(&self.panes)
    }

    /// Pane ids are per tab: anything keyed by one would point at a stranger
    /// once another tab is on screen.
    fn forget_pane_state(&mut self) {
        self.end_divider_drag();
        self.moving = None;
        self.preview = None;
        self.selecting = false;
        self.hover_close = None;
        self.last_click = None;
        self.click_streak = 0;
    }

    fn tab_changed(&mut self) {
        self.forget_pane_state();
        self.relayout();
        self.restart_blink();
        self.redraw_soon();
    }

    fn fresh_dir(&self) -> Option<PathBuf> {
        let current = std::env::current_dir().ok();
        let (dir, note) = tabs::new_tab_dir(
            self.cfg.working_directory.as_deref(),
            self.home.as_deref(),
            current.as_deref(),
            |p| p.is_dir(),
        );
        if let Some(note) = note {
            eprintln!("foothy: {note}");
        }
        dir
    }

    fn new_tab(&mut self) {
        let dir = self.fresh_dir();
        let mut fresh = self.panes.sibling(dir);
        fresh.open(0, self.lone_pane_size(), Some(self.waker()));
        self.tabs.add(&mut self.panes, fresh);
        self.tab_changed();
        self.save_session();
    }

    fn side_hit(&self) -> Hit {
        self.side.hit(self.mouse.0 as f32, self.mouse.1 as f32)
    }

    // Written when the drag ends: a write per mouse move would hit the disk at
    // the pointer's rate.
    fn end_divider_drag(&mut self) {
        let moved = std::mem::take(&mut self.divider_moved);
        if self.dragging.take().is_some() && moved {
            self.save_session();
        }
    }

    // A window that never opened would save its one empty tab over the session
    // the next launch should restore.
    fn save_session(&mut self) {
        if self.window.is_none() {
            return;
        }
        let session = self.tabs.snapshot(&self.panes);
        if let Err(e) = session::save(self.launch, self.cfg.restore_session, &session) {
            eprintln!("foothy: could not write {}: {e}", session::FILE);
            self.note_session(session::save_note());
        }
    }

    fn note_session(&mut self, note: String) {
        self.status = Some(note);
    }

    fn restore_session(&mut self) -> bool {
        let dir = self.fresh_dir();
        let wanted = self.cfg.restore_session;
        let plan = |tab: &session::Tab| panes::plan(tab, dir.as_deref(), |p| p.is_dir());
        let opened = session::open(self.launch, wanted, plan);
        if let Some(note) = opened.note {
            eprintln!("foothy: {note}");
            self.note_session(note);
            self.status_unread = true;
        }
        let Some(restored) = opened.restored else {
            return false;
        };

        let area = self.content();
        let waker = self.waker();
        let renderer = &self.renderer;
        let built = restored
            .tabs
            .into_iter()
            .map(|(name, plan)| {
                let grid = |w, h| renderer.grid_size(w, h);
                let panes = self
                    .panes
                    .restore(plan, dir.clone(), area, grid, Some(waker.clone()));
                (name, panes)
            })
            .collect();
        let Some((tabs, panes)) = Tabs::restored(self.home.clone(), built, restored.active) else {
            return false;
        };
        self.tabs = tabs;
        self.panes = panes;
        true
    }

    /// The width is written once, here: a write per mouse move would hit the
    /// disk at the pointer's rate.
    fn end_sidebar_drag(&mut self) {
        if !std::mem::take(&mut self.resizing_sidebar) {
            return;
        }
        let width = Some(self.sidebar.width as u32);
        if self.state.sidebar_width != width {
            self.state.sidebar_width = width;
            self.save_state(config_file::Field::SidebarWidth);
        }
    }

    fn rename_tab(&mut self) {
        if self.sidebar.collapsed {
            self.toggle_sidebar();
        }
        self.tabs.rename_start(&self.panes);
        self.redraw_soon();
    }

    fn end_rename(&mut self, keep: bool) {
        let ended = if keep {
            self.tabs.rename_confirm()
        } else {
            self.tabs.rename_cancel()
        };
        if ended {
            self.restart_blink();
            self.redraw_soon();
            if keep {
                self.save_session();
            }
        }
    }

    fn key_goes_to_rename(&mut self, event: &KeyEvent) -> bool {
        let text = event.text.as_ref().map(|s| s.as_str());
        match rename_input(&event.logical_key, text, self.mods) {
            RenameInput::Leave => {
                self.end_rename(true);
                return false;
            }
            RenameInput::Confirm => self.end_rename(true),
            RenameInput::Cancel => self.end_rename(false),
            RenameInput::Edit(key) => {
                if self.tabs.rename_key(&key) {
                    self.redraw_soon();
                }
            }
            RenameInput::Ignore => {}
        }
        true
    }

    fn click_stays_in_rename(&mut self) -> bool {
        let Some(row) = self.tabs.renaming() else {
            return false;
        };
        if self.side_hit() == Hit::Row(row) {
            return true;
        }
        self.end_rename(true);
        false
    }

    fn tab_menu(&mut self, index: usize, event_loop: &ActiveEventLoop) {
        let Some(id) = self.tabs.id_at(index) else {
            return;
        };
        let picked = chrome::popup_menu(self.hwnd as _, &tab_menu_items());
        match tab_menu_pick(picked) {
            Some(TabMenu::Rename) => {
                if self.tabs.activate(&mut self.panes, id) {
                    self.tab_changed();
                }
                self.rename_tab();
            }
            Some(TabMenu::Close) => self.close_tab(id, event_loop),
            None => {}
        }
    }

    fn sidebar_press(&mut self, hit: Hit, event_loop: &ActiveEventLoop) {
        let last = self.side_click.take();
        match hit {
            Hit::Edge => self.resizing_sidebar = true,
            Hit::Row(index) => {
                let now = Instant::now();
                // Taken before the switch: past the fold it moves the rows, and
                // the grab point must come from the row that was pressed.
                let (x, y) = (self.mouse.0 as f32, self.mouse.1 as f32);
                let grabbed = self
                    .tabs
                    .id_at(index)
                    .and_then(|id| self.side.grab(id, x, y));
                if let Some(id) = self.tabs.id_at(index)
                    && self.tabs.activate(&mut self.panes, id)
                {
                    self.tab_changed();
                }
                let on_screen = index == self.tabs.active_index();
                if is_double_click(last, now, index) && on_screen && !self.sidebar.collapsed {
                    self.rename_tab();
                } else {
                    self.side_click = Some((now, index));
                    self.tab_drag = grabbed;
                }
            }
            Hit::Close(index) => {
                if let Some(id) = self.tabs.id_at(index) {
                    self.close_tab(id, event_loop);
                }
            }
            Hit::NewTab => self.new_tab(),
            Hit::Toggle => self.toggle_sidebar(),
            Hit::Blank | Hit::Content => {}
        }
    }

    fn tab_drag_moved(&mut self) -> bool {
        let at = (self.mouse.0 as f32, self.mouse.1 as f32);
        let Some(drag) = self.tab_drag.as_mut() else {
            return false;
        };
        let was_moving = drag.is_moving();
        if !drag.pointer(at.0, at.1) {
            return false;
        }
        if !was_moving {
            self.end_rename(true);
            self.set_cursor(CursorIcon::Grabbing);
        }
        self.scroll_tab_drag();
        self.redraw_soon();
        true
    }

    /// Returns when the next step is due, so the loop can wake for it: a row
    /// held still against an end of the list sends no mouse event.
    fn scroll_tab_drag(&mut self) -> Option<Instant> {
        let drag = self.tab_drag.filter(layout::tabs::Drag::is_moving)?;
        // The tab can be closed, or its shell can exit, with the button still
        // down: nothing is painted then, and this would scroll under nothing.
        self.tabs.index_of(drag.tab())?;
        let top = drag.top(self.mouse.1 as f32);
        let first = self.side.edge_scroll(top, self.tabs.len())?;
        let now = Instant::now();
        if now >= self.tab_scrolled + TAB_SCROLL_EVERY {
            self.side.first = first;
            self.tab_scrolled = now;
            self.redraw_soon();
        }
        Some(self.tab_scrolled + TAB_SCROLL_EVERY)
    }

    fn tab_drag_view(&self) -> Option<(sidebar::Drag, Option<usize>)> {
        let drag = self.tab_drag.filter(layout::tabs::Drag::is_moving)?;
        let from = self.tabs.index_of(drag.tab())?;
        drag_view(&self.side, &drag, from, self.mouse.1 as f32)
    }

    fn drop_tab(&mut self) {
        let view = self.tab_drag_view();
        let Some(drag) = self.tab_drag.take().filter(layout::tabs::Drag::is_moving) else {
            return;
        };
        // A press that became a drag is not half of a double click, and the row
        // it began on may now hold another tab.
        self.side_click = None;
        if let Some((_, Some(index))) = view {
            self.tabs.move_to(drag.tab(), index);
        }
        self.settle_tab_drag();
    }

    fn cancel_tab_drag(&mut self) -> bool {
        let moving = self.tab_drag.take().is_some_and(|drag| drag.is_moving());
        if moving {
            self.side_click = None;
            self.settle_tab_drag();
        }
        moving
    }

    // The relayout puts back the rows a scroll at the edge moved.
    fn settle_tab_drag(&mut self) {
        self.relayout();
        self.set_cursor(side_cursor(self.side_hit()));
        self.redraw_soon();
    }

    fn toggle_sidebar(&mut self) {
        self.sidebar.collapsed = !self.sidebar.collapsed;
        self.side_hover_at = Instant::now();
        self.tip_shown = false;
        self.state.sidebar_collapsed = Some(self.sidebar.collapsed);
        self.save_state(config_file::Field::SidebarCollapsed);
        self.relayout();
        self.redraw_soon();
    }

    /// The dwell clock restarts with the target: a tooltip must never be due
    /// the moment the pointer reaches the next row.
    fn set_side_hover(&mut self, hit: Hit) -> bool {
        if self.side_hover == hit {
            return false;
        }
        self.side_hover = hit;
        self.side_hover_at = Instant::now();
        self.tip_shown = false;
        true
    }

    fn tooltip_tab(&self) -> Option<usize> {
        match self.side_hover {
            Hit::Row(tab) if self.tip_shown => Some(tab),
            _ => None,
        }
    }

    fn arm_tooltip(&mut self) -> Option<Instant> {
        let due = tooltip_at(self.side_hover, self.sidebar.collapsed, self.side_hover_at)?;
        if self.tip_shown {
            return None;
        }
        if Instant::now() < due {
            return Some(due);
        }
        self.tip_shown = true;
        self.redraw_soon();
        None
    }

    fn tab_action(&mut self, action: TabKey) {
        let changed = match action {
            TabKey::New => {
                self.new_tab();
                return;
            }
            TabKey::ToggleSidebar => {
                self.toggle_sidebar();
                return;
            }
            TabKey::Next => self.tabs.select_next(&mut self.panes),
            TabKey::Previous => self.tabs.select_previous(&mut self.panes),
            TabKey::GoTo(index) => self.tabs.go_to(&mut self.panes, index),
            TabKey::MoveUp => self.tabs.move_up(),
            TabKey::MoveDown => self.tabs.move_down(),
        };
        if changed {
            self.tab_changed();
            if action.reorders() {
                self.save_session();
            }
        }
    }

    /// A pane counts as running when its shell has a child of its own.
    fn running_tabs(&self, only: Option<TabId>) -> Vec<(TabId, Vec<panes::Shell>)> {
        let per_tab: Vec<(TabId, Vec<panes::Shell>)> = (0..self.tabs.len())
            .filter_map(|index| self.tabs.id_at(index))
            .filter(|id| only.is_none_or(|wanted| wanted == *id))
            .map(|id| (id, self.tabs.shells(&self.panes, id)))
            .collect();
        let pids: Vec<u32> = per_tab
            .iter()
            .flat_map(|(_, shells)| shells.iter().map(|shell| shell.pid))
            .collect();
        let busy = process::busy_among(&pids);
        per_tab
            .into_iter()
            .map(|(id, shells)| {
                let running = shells
                    .into_iter()
                    .filter(|shell| busy.contains(&shell.pid))
                    .collect();
                (id, running)
            })
            .filter(|(_, running): &(TabId, Vec<panes::Shell>)| !running.is_empty())
            .collect()
    }

    fn still_running(&self, target: modal::Target) -> bool {
        !self.running_tabs(only_tab(target)).is_empty()
    }

    /// The duration is read here, once: the panel does not tick.
    fn question(&mut self, target: modal::Target) -> Option<modal::Question> {
        let found = self.running_tabs(only_tab(target));
        let (first, _) = *found.first()?;
        let now = Instant::now();
        let running = found
            .iter()
            .flat_map(|(_, shells)| shells)
            .map(|shell| modal::Running {
                command: shell.command.clone(),
                elapsed: shell.started.map(|at| now.duration_since(at)),
            })
            .collect();
        // Named only while one tab holds every running pane: with more, the
        // sentence counts them instead.
        let tab = if found.len() == 1 {
            self.tabs.title(&self.panes, first).to_string()
        } else {
            String::new()
        };
        modal::Question::new(target, &tab, found.len(), running)
    }

    fn ask(&mut self, target: modal::Target) -> modal::Ask {
        let routed = route(self.confirm.suppressed(), || {
            let question = self.question(target)?;
            let fits = self.confirm_box(&question).is_some();
            Some((question, fits))
        });
        match routed {
            Route::Proceed => modal::Ask::Proceed,
            // Blocks the event loop until it is answered: only ever from a
            // close, never from a redraw or a resize.
            Route::Dialog(question) => {
                let body = question.body().join("\n");
                if chrome::confirm(self.hwnd as _, question.label(), &body) {
                    modal::Ask::Proceed
                } else {
                    modal::Ask::Refused
                }
            }
            Route::Panel(question) => {
                let asked = self.confirm.ask(question);
                if asked == modal::Ask::Asked {
                    let now = Instant::now();
                    self.asked_running = Some(now);
                    self.checked_running = Some(now);
                    self.redraw_soon();
                }
                asked
            }
        }
    }

    fn resolve(&mut self, outcome: modal::Outcome, event_loop: &ActiveEventLoop) {
        let Answer { repaint, close } = answer(outcome);
        if repaint {
            self.redraw_soon();
        }
        match close {
            None => {}
            Some(modal::Target::Window) => event_loop.exit(),
            Some(modal::Target::Tab(id)) => self.close_tab_now(id, event_loop),
        }
    }

    /// Answered between the question and here: the tab may be gone, and the
    /// command may have ended on its own.
    fn recheck_confirm(&mut self, event_loop: &ActiveEventLoop) {
        let Some(target) = self.confirm.pending().map(modal::Question::target) else {
            return;
        };
        let now = Instant::now();
        if !poll_budget_left(self.asked_running, now)
            || !running_check_due(self.checked_running, now)
        {
            return;
        }
        self.checked_running = Some(now);
        let outcome = self.confirm.recheck(self.still_running(target));
        if poll_answered(outcome) {
            self.resolve(outcome, event_loop);
        }
    }

    fn confirm_box(&self, question: &modal::Question) -> Option<overlay::ConfirmBox> {
        overlay::confirm_box(self.window_px(), self.renderer.cell_size(), question)
    }

    fn confirm_panel(&self) -> Option<overlay::ConfirmBox> {
        self.confirm_box(self.confirm.pending()?)
    }

    fn cancel_if_unshowable(&mut self) -> bool {
        let pending = self.confirm.pending();
        let state = panel(
            pending.is_some(),
            self.window_px() != (0, 0),
            pending.is_some_and(|q| self.confirm_box(q).is_some()),
        );
        if state != Panel::Cancel {
            return false;
        }
        self.confirm.cancel();
        self.redraw_soon();
        true
    }

    fn confirm_hit(&self) -> Option<modal::Hit> {
        self.confirm_panel()?.hit(self.mouse.0, self.mouse.1)
    }

    fn confirm_event(&mut self, event: &WindowEvent, event_loop: &ActiveEventLoop) -> bool {
        if self.confirm.pending().is_none() || self.cancel_if_unshowable() {
            return false;
        }
        match event {
            WindowEvent::KeyboardInput { event, .. } => {
                if event.state == ElementState::Pressed
                    && let Some(key) = confirm_key(&event.logical_key, self.mods)
                {
                    let outcome = self.confirm.key(key);
                    self.resolve(outcome, event_loop);
                }
                true
            }
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: MouseButton::Left,
                ..
            } => {
                let outcome = self.confirm.click(self.confirm_hit());
                self.resolve(outcome, event_loop);
                true
            }
            WindowEvent::MouseInput { .. } | WindowEvent::MouseWheel { .. } => true,
            WindowEvent::CursorMoved { position, .. } => {
                self.mouse = (position.x, position.y);
                true
            }
            _ => false,
        }
    }

    fn close_window(&mut self, event_loop: &ActiveEventLoop) {
        if self.ask(modal::Target::Window) != modal::Ask::Proceed {
            return;
        }
        event_loop.exit();
    }

    fn close_tab(&mut self, id: TabId, event_loop: &ActiveEventLoop) {
        if self.ask(modal::Target::Tab(id)) != modal::Ask::Proceed {
            return;
        }
        self.close_tab_now(id, event_loop);
    }

    fn close_tab_now(&mut self, id: TabId, event_loop: &ActiveEventLoop) {
        match after_close(self.tabs.close(&mut self.panes, id)) {
            Act::Nothing => {}
            Act::Exit => event_loop.exit(),
            Act::Switched => {
                self.tab_changed();
                self.save_session();
            }
        }
    }

    fn relayout(&mut self) {
        self.cancel_if_unshowable();
        self.side = layout::tabs::geometry(
            self.window_rect(),
            self.sidebar,
            self.tabs.len(),
            self.tabs.active_index(),
            side_metrics(&self.renderer),
        );
        if !self.selecting {
            self.set_side_hover(hover_of(self.side_hit()));
        }
        let area = self.content();
        if area.w <= 0.0 || area.h <= 0.0 {
            // A window no wider than the sidebar shows no pane: rectangles kept
            // from before would still take clicks.
            self.rects.clear();
            self.dividers.clear();
            return;
        }
        let show = self.show_headers();
        self.rects = self.panes.rects(area);
        self.dividers = self.panes.dividers(area);
        let rects = self.rects.clone();
        for (id, rect) in rects {
            let (_, term_area) = self.panes.chrome(rect, show);
            let size = self.renderer.grid_size(term_area.w, term_area.h);
            if let Some(pane) = self.panes.panes.get_mut(&id) {
                let before = pane.term.size();
                pane.term.resize(size);
                let after = pane.term.size();
                // The grid clamps its width, so the PTY must follow what it took:
                // given the unclamped size the shell draws at the wrong width.
                if after != before
                    && let Some(pty) = pane.pty.as_ref()
                {
                    let _ = pty.resize(after);
                }
            }
        }
        self.dirty = true;
    }

    fn pane_at(&self, x: f64, y: f64) -> Option<PaneId> {
        Panes::pane_at(&self.rects, x, y)
    }

    fn divider_at(&self, x: f64, y: f64) -> Option<Divider> {
        Panes::divider_at(&self.dividers, x, y)
    }

    fn header_at(&self, x: f64, y: f64) -> Option<PaneId> {
        self.panes.header_at(&self.rects, x, y, self.show_headers())
    }

    fn close_button_at(&self, x: f64, y: f64) -> Option<PaneId> {
        self.panes
            .close_button_at(&self.rects, x, y, self.show_headers())
    }

    /// Returns `(pane, row, col, right_half)`.
    fn hit(&self, x: f64, y: f64) -> Option<(PaneId, usize, usize, bool)> {
        let id = self.pane_at(x, y)?;
        let rect = *self.rects.get(&id)?;
        let (_, term_area) = self.panes.chrome(rect, self.show_headers());
        let pane = self.panes.panes.get(&id)?;
        let (row, col, right) = self.renderer.cell_at(
            x - term_area.x as f64,
            y - term_area.y as f64,
            term_area.w,
            term_area.h,
            pane.term.size(),
        );
        Some((id, row, col, right))
    }

    fn split(&mut self, zone: DropZone) {
        let size = self
            .panes
            .focused()
            .map(|p| p.term.size())
            .unwrap_or(self.size);
        let waker = self.waker();
        if self.panes.split_open(zone, size, Some(waker)).is_some() {
            self.relayout();
            self.redraw_soon();
            self.save_session();
        }
    }

    fn close_focused(&mut self, event_loop: &ActiveEventLoop) {
        if self.panes.len() <= 1 {
            self.close_tab(self.tabs.active(), event_loop);
            return;
        }
        self.end_pane(self.panes.focus);
        self.redraw_soon();
    }

    fn navigate(&mut self, direction: Direction) {
        let area = self.content();
        if self.panes.navigate(direction, area) {
            self.restart_blink();
            self.redraw_soon();
        }
    }

    fn copy_selection(&mut self) -> bool {
        match self.panes.focused().and_then(|p| p.term.selection_text()) {
            Some(text) => clipboard::set_text(&text),
            None => false,
        }
    }

    /// Copying clears the selection, like foot. Shared by Ctrl+C, Ctrl+Shift+C
    /// and the palette, so they cannot drift apart.
    fn copy(&mut self) -> bool {
        if !self.copy_selection() {
            return false;
        }
        if let Some(pane) = self.panes.focused_mut() {
            pane.term.clear_selection();
        }
        self.redraw_soon();
        true
    }

    /// None once the text is on the clipboard. The two failures read
    /// differently on purpose: one is the user's to fix, the other is not.
    fn copy_notice(&mut self) -> Option<String> {
        // selection_text, not has_selection: a click leaves a range that holds
        // no text, and "copy failed" would be a lie for it.
        if self
            .panes
            .focused()
            .and_then(|p| p.term.selection_text())
            .is_none()
        {
            return Some("Nothing selected: select with the mouse, then copy.".into());
        }
        if !self.copy() {
            return Some("Copy failed: the clipboard would not take the text.".into());
        }
        None
    }

    fn theme_list(&mut self) -> &overlay::ThemeList {
        self.themes.get_or_insert_with(|| {
            let (list, problems) = overlay::ThemeList::build();
            for problem in problems {
                eprintln!("foothy: {problem}");
            }
            list
        })
    }

    fn open_palette(&mut self) {
        if self.open.is_some() {
            return;
        }
        // The guard swallows the button release, so anything armed by the
        // mouse would resume once the palette closes.
        self.dragging = None;
        self.moving = None;
        self.preview = None;
        self.selecting = false;
        self.end_sidebar_drag();
        self.cancel_tab_drag();
        self.set_cursor(CursorIcon::Default);
        // A notice belongs to the session that produced it.
        if !std::mem::take(&mut self.status_unread) {
            self.status = None;
        }

        let current = self.current_theme.clone();
        let style = self.cfg.prompt_style;
        let entries = self.theme_list().entries.clone();
        self.open = Some(Opened {
            palette: palette::Palette::commands(entries, current.as_deref(), style),
            saved: self.cfg.clone(),
            shown: None,
        });
        self.redraw_soon();
    }

    /// Composed through the same function `load` uses, so what a preview
    /// paints is what Enter will commit.
    fn composed(&self, theme: config::Partial) -> config::Config {
        config_file::compose(&self.files, theme, &|k| std::env::var(k).ok())
    }

    fn apply_look(&mut self, cfg: &config::Config) {
        self.chrome = config::chrome_colors(&cfg.colors);
        self.renderer
            .set_colors(cfg.colors.foreground, cfg.colors.background);
        self.renderer.set_palette(&cfg.colors.palette);
        // Without this the chip paints its sentinels raw.
        self.renderer
            .set_color_aliases(&config::chip_aliases(&cfg.colors, cfg.prompt_style));
        if self.hwnd != 0 {
            chrome::set_dark_titlebar(self.hwnd as _, cfg.variant == config::Variant::Dark);
        }
    }

    fn show_theme(&mut self, i: usize) {
        let Some(layer) = self.themes.as_ref().map(|l| l.layers[i].clone()) else {
            return;
        };
        let cfg = self.composed(layer);
        self.apply_look(&cfg);
        self.cfg = cfg;
    }

    fn show_style(&mut self, style: config::ChipStyle) {
        let mut cfg = self.cfg.clone();
        cfg.prompt_style = style;
        self.apply_look(&cfg);
        self.cfg = cfg;
    }

    /// `shown` has to be cleared here: left set, re-entering the theme list on
    /// the same index would be taken for a repeat and skip the repaint.
    fn restore_look(&mut self) {
        let Some(open) = self.open.as_mut() else {
            return;
        };
        if open.shown.take().is_none() {
            return;
        }
        let saved = open.saved.clone();
        self.apply_look(&saved);
        self.cfg = saved;
    }

    fn close_palette(&mut self, restore: bool) {
        if self.open.is_none() {
            return;
        }
        if restore {
            self.restore_look();
        }
        self.open = None;
        self.redraw_soon();
    }

    fn palette_key(&mut self, event: &KeyEvent, event_loop: &ActiveEventLoop) {
        let text = event.text.as_ref().map(|s| s.as_str());
        let Some(key) = palette_key(&event.logical_key, text) else {
            return;
        };
        let Some(open) = self.open.as_mut() else {
            return;
        };
        let outcome = open.palette.key(key);
        self.palette_outcome(outcome, event_loop);
    }

    fn palette_wheel(&mut self, down: bool, event_loop: &ActiveEventLoop) {
        let Some(open) = self.open.as_mut() else {
            return;
        };
        let outcome = open.palette.wheel(down);
        self.palette_outcome(outcome, event_loop);
    }

    fn palette_outcome(&mut self, outcome: palette::Outcome, event_loop: &ActiveEventLoop) {
        // Before the match: an arm that sets a notice this turn must keep it.
        if let Some(open) = self.open.as_mut()
            && open.palette.take_mode_change()
        {
            self.status = None;
        }
        match outcome {
            palette::Outcome::Stay => self.redraw_soon(),
            palette::Outcome::Preview(i) => {
                let Some(mode) = self.open.as_ref().map(|o| o.palette.mode()) else {
                    return;
                };
                // Backspace on an empty filter and the wheel at its clamp both
                // repeat the index; repainting the window for that is waste.
                let repeat = self
                    .open
                    .as_ref()
                    .is_some_and(|o| o.shown == Some((mode, i)));
                if !repeat {
                    if let Some(open) = self.open.as_mut() {
                        open.shown = Some((mode, i));
                    }
                    match mode {
                        palette::Mode::Themes => self.show_theme(i),
                        palette::Mode::Styles => {
                            if let Some(style) = palette::style(i) {
                                self.show_style(style);
                            }
                        }
                        palette::Mode::Commands => {}
                    }
                }
                self.redraw_soon();
            }
            palette::Outcome::Commit(i) => {
                let failed = match self.open.as_ref().map(|o| o.palette.mode()) {
                    Some(palette::Mode::Themes) => self.commit_theme(i),
                    Some(palette::Mode::Styles) => self.commit_style(i),
                    Some(palette::Mode::Commands) | None => false,
                };
                if failed {
                    // The notice is drawn inside the palette and nowhere else,
                    // so a failed save keeps it open to be read. Esc must then
                    // keep the pick, or the notice becomes a lie.
                    if let Some(open) = self.open.as_mut() {
                        open.saved = self.cfg.clone();
                        open.palette.set_current_style(self.cfg.prompt_style);
                        if let Some(name) = &self.current_theme {
                            open.palette.set_current(name);
                        }
                    }
                } else {
                    self.open = None;
                }
                self.redraw_soon();
            }
            // Copy and Paste can have nothing to do, and a row that does
            // nothing and says nothing is indistinguishable from a bug. The
            // notice lives in the palette footer, so they are answered here,
            // before the close.
            palette::Outcome::Run(palette::Action::Copy) => match self.copy_notice() {
                Some(note) => {
                    self.status = Some(note);
                    self.redraw_soon();
                }
                None => self.close_palette(true),
            },
            palette::Outcome::Run(palette::Action::Paste) => {
                match clipboard::get_text().filter(|t| !t.is_empty()) {
                    Some(text) => {
                        // Closed first: the paste warning is a modal dialog.
                        self.close_palette(true);
                        self.paste_text(&text);
                        self.redraw_soon();
                    }
                    None => {
                        self.status = Some("Nothing to paste: the clipboard has no text.".into());
                        self.redraw_soon();
                    }
                }
            }
            palette::Outcome::Run(action) => {
                // Closed first: Close pane may exit.
                self.close_palette(true);
                self.run_action(action, event_loop);
            }
            palette::Outcome::Restore => {
                self.restore_look();
                self.redraw_soon();
            }
            palette::Outcome::Cancel => self.close_palette(true),
        }
    }

    fn commit_theme(&mut self, i: usize) -> bool {
        let Some(name) = self.themes.as_ref().map(|l| l.entries[i].name.clone()) else {
            return false;
        };
        self.show_theme(i);
        let chip = self.save_chip();
        self.current_theme = Some(name.clone());
        self.state.theme = Some(name);
        let failed = self.save_state(config_file::Field::Theme);
        failed | self.note_chip(chip)
    }

    fn commit_style(&mut self, i: usize) -> bool {
        let Some(style) = palette::style(i) else {
            return false;
        };
        self.show_style(style);
        let chip = self.save_chip();
        // Also into `files`: a later theme preview re-composes from it and
        // would otherwise bring the old style back.
        self.files.settings.prompt_style = Some(style);
        self.state.prompt_style = Some(style);
        let failed = self.save_state(config_file::Field::PromptStyle);
        failed | self.note_chip(chip)
    }

    // Commits only: written from a preview, the file would outlive Esc.
    fn save_chip(&self) -> std::io::Result<()> {
        match chip_values(&self.cfg, &self.renderer) {
            Some(text) => config_file::save_chip(&text),
            None => Ok(()),
        }
    }

    fn note_chip(&mut self, out: std::io::Result<()>) -> bool {
        match out {
            Ok(()) => false,
            Err(e) => {
                log_chip_failure(&e);
                if self.status.is_none() {
                    self.status = Some(CHIP_NOTE.to_string());
                }
                true
            }
        }
    }

    fn save_state(&mut self, field: config_file::Field) -> bool {
        match config_file::save_state(&self.state, field) {
            Ok(()) => {
                self.status = None;
                false
            }
            Err(e) => {
                eprintln!("foothy: could not write {}: {e}", config_file::STATE_FILE);
                self.status = Some(state_note());
                true
            }
        }
    }

    fn run_action(&mut self, action: palette::Action, event_loop: &ActiveEventLoop) {
        match action {
            // The state machine answers this one by switching mode.
            palette::Action::SelectTheme | palette::Action::SelectPromptStyle => {}
            palette::Action::SplitRight => self.split(DropZone::Right),
            palette::Action::SplitDown => self.split(DropZone::Bottom),
            palette::Action::ClosePane => self.close_focused(event_loop),
            // Both answered in palette_outcome, where the palette is still
            // open to carry their notice.
            palette::Action::Copy | palette::Action::Paste => {}
            palette::Action::ZoomIn => self.zoom(1),
            palette::Action::ZoomOut => self.zoom(-1),
            palette::Action::ResetZoom => self.reset_zoom(),
            palette::Action::ScrollToTop => self.scroll_focused(Scroll::Top),
            palette::Action::RenameTab => self.rename_tab(),
        }
    }

    /// While the palette is open nothing reaches the panes or the PTY. Returns
    /// true when the event was the palette's.
    fn palette_event(&mut self, event: &WindowEvent, event_loop: &ActiveEventLoop) -> bool {
        match event {
            WindowEvent::KeyboardInput { event, .. } => {
                if event.state == ElementState::Pressed {
                    self.palette_key(event, event_loop);
                }
                true
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let down = match delta {
                    MouseScrollDelta::LineDelta(_, y) => *y < 0.0,
                    MouseScrollDelta::PixelDelta(p) => p.y < 0.0,
                };
                self.palette_wheel(down, event_loop);
                true
            }
            WindowEvent::MouseInput { .. } => true,
            WindowEvent::CursorMoved { position, .. } => {
                self.mouse = (position.x, position.y);
                true
            }
            _ => false,
        }
    }

    /// The pin notice belongs with the theme list, where it is read before
    /// Enter: a successful commit closes the palette and nobody would see it.
    /// A failed save, and a command with nothing to do, keep the palette open
    /// for their own notice.
    fn palette_notes(&self, mode: palette::Mode) -> Vec<String> {
        let mut notes = Vec::new();
        if let Some(status) = self.status.clone() {
            notes.push(status);
        }
        match mode {
            palette::Mode::Themes => notes.extend(self.pins.notes()),
            palette::Mode::Styles => notes.extend(self.pins.style_notes()),
            palette::Mode::Commands => {}
        }
        notes
    }

    fn paste(&mut self) {
        if let Some(text) = clipboard::get_text().filter(|t| !t.is_empty()) {
            self.paste_text(&text);
        }
    }

    /// Split from the clipboard read so the palette can report an empty
    /// clipboard before it closes.
    fn paste_text(&mut self, text: &str) {
        let bracketed = self
            .panes
            .focused()
            .is_some_and(|p| p.term.bracketed_paste());

        if self.cfg.paste_warning
            && let Some(message) = warning_for(paste::assess(text, bracketed), text)
            && !chrome::confirm(self.hwnd as _, "Confirm paste", &message)
        {
            return;
        }

        let text = paste::normalize(text);
        if bracketed {
            self.send(&paste::bracket(&text));
        } else {
            self.send(paste::sanitize(&text, false).as_bytes());
        }
        if let Some(pane) = self.panes.focused_mut() {
            pane.term.scroll(Scroll::Bottom);
        }
    }

    /// Back to the configured size, not to a hardcoded one.
    fn reset_zoom(&mut self) {
        let base = self.cfg.font_size;
        self.apply_font_size(base);
    }

    fn scroll_focused(&mut self, scroll: Scroll) {
        if let Some(pane) = self.panes.focused_mut() {
            pane.term.scroll(scroll);
        }
        self.redraw_soon();
    }

    fn zoom(&mut self, steps: i32) {
        let target = render::step_font_size(self.renderer.font_size(), steps);
        self.apply_font_size(target);
    }

    fn apply_font_size(&mut self, px: f32) {
        if !self.renderer.set_font_size(px) {
            return;
        }
        let (header_h, cell_w) = (self.renderer.header_height(), self.renderer.cell_size().0);
        self.panes.set_metrics(header_h, cell_w);
        self.tabs.set_metrics(header_h, cell_w);
        self.relayout();
        self.redraw_soon();
    }

    fn cursor_look(&self) -> CursorLook {
        if !self.focused || self.tabs.renaming().is_some() {
            return CursorLook::Hollow;
        }
        if !self.blink_on {
            return CursorLook::Hidden;
        }
        match self.panes.focused().map(|p| p.term.cursor_style().shape) {
            Some(CursorShape::Block) => CursorLook::Block,
            Some(CursorShape::Underline) => CursorLook::Underline,
            Some(CursorShape::Beam) => CursorLook::Beam,
            Some(CursorShape::HollowBlock) => CursorLook::Hollow,
            Some(CursorShape::Hidden) | None => CursorLook::Hidden,
        }
    }

    fn restart_blink(&mut self) {
        self.blink_on = true;
        self.blink_since = Instant::now();
    }

    fn set_cursor(&mut self, icon: CursorIcon) {
        if self.cursor_icon == icon {
            return;
        }
        self.cursor_icon = icon;
        if let Some(w) = self.window.as_ref() {
            w.set_cursor(icon);
        }
    }

    fn redraw_soon(&mut self) {
        self.dirty = true;
        if let Some(w) = self.window.as_ref() {
            w.request_redraw();
        }
    }

    fn redraw(&mut self) {
        let look = self.cursor_look();
        let show = self.show_headers();
        let focus = self.panes.focus;

        let Some(window) = self.window.clone() else {
            return;
        };
        let phys = window.inner_size();
        let (Some(nw), Some(nh)) = (NonZeroU32::new(phys.width), NonZeroU32::new(phys.height))
        else {
            return;
        };
        let (w, h) = (phys.width as usize, phys.height as usize);

        let preview = self
            .preview
            .as_ref()
            .map(|p| (p.rect(), p.alpha(), p.outline_alpha()));
        let hover_close = self.hover_close;
        let notes = self
            .open
            .as_ref()
            .map(|o| self.palette_notes(o.palette.mode()))
            .unwrap_or_default();
        let close_glyph = self.close_glyph.to_string();
        let focus_glyph = self.focus_glyph;
        let chrome = self.chrome;
        let tab_drag = self.tab_drag_view().map(|(shown, _)| shown);
        let tip = if tab_drag.is_some() {
            None
        } else {
            self.tooltip_tab()
        };

        let Some(surface) = self.surface.as_mut() else {
            return;
        };
        if surface.resize(nw, nh).is_err() {
            return;
        }
        let Ok(mut buffer) = surface.buffer_mut() else {
            return;
        };

        self.renderer.clear(&mut buffer);

        // Sorted so panes always paint in the same order.
        let mut ordered: Vec<(PaneId, Rect)> = self.rects.iter().map(|(id, r)| (*id, *r)).collect();
        ordered.sort_by_key(|(id, _)| *id);

        for (id, rect) in ordered {
            let (header, term_area) = self.panes.chrome(rect, show);
            let is_focus = id == focus;

            if show && header.h > 0 {
                let label = self
                    .panes
                    .panes
                    .get(&id)
                    .map(|p| p.label())
                    .unwrap_or_default();
                // A marker, not colour alone, says which pane has the keyboard.
                let text = if is_focus {
                    format!("{focus_glyph}{label}")
                } else {
                    format!(" {label}")
                };
                frame::header(
                    &mut self.renderer,
                    &mut buffer,
                    (w, h),
                    &self.panes,
                    header,
                    &frame::HeaderState {
                        text: &text,
                        close_glyph: &close_glyph,
                        focused: is_focus,
                        close_hovered: hover_close == Some(id),
                    },
                    &chrome,
                );
            }

            if let Some(pane) = self.panes.panes.get(&id) {
                let cursor = if is_focus { look } else { CursorLook::Hollow };
                self.renderer
                    .draw_into(&pane.term, &mut buffer, w, h, term_area.tuple(), cursor);
            }
        }

        frame::dividers(
            &self.renderer,
            &mut buffer,
            (w, h),
            &self.dividers,
            chrome.divider,
        );

        if let Some((rect, alpha, outline)) = preview {
            let area = (
                rect.x.round().max(0.0) as usize,
                rect.y.round().max(0.0) as usize,
                rect.w.round().max(0.0) as usize,
                rect.h.round().max(0.0) as usize,
            );
            self.renderer
                .tint_area(&mut buffer, w, h, area, chrome.accent, alpha);
            self.renderer
                .outline_area(&mut buffer, w, h, area, chrome.accent, outline);
        }

        let items = self.tabs.items(&self.panes);
        let hover = if tab_drag.is_some() {
            Hit::Content
        } else {
            self.side_hover
        };
        sidebar::draw(
            &mut self.renderer,
            &mut buffer,
            (w, h),
            &self.side,
            &items,
            hover,
            &self.side_glyphs,
            &chrome,
            &mut self.logos,
        );
        if let Some(drag) = &tab_drag {
            sidebar::draw_drag(
                &mut self.renderer,
                &mut buffer,
                (w, h),
                &self.side,
                &items,
                drag,
                &self.side_glyphs,
                &chrome,
                &mut self.logos,
            );
        }
        if let Some(tab) = tip
            && let Some(item) = items.get(tab)
        {
            tooltip::draw(
                &mut self.renderer,
                &mut buffer,
                (w, h),
                &self.side,
                tab,
                item,
                &self.side_glyphs,
                &chrome,
                &mut self.logos,
            );
        }

        if let Some(open) = self.open.as_ref()
            && let Some(list) = self.themes.as_ref()
        {
            overlay::draw(
                &mut self.renderer,
                &mut buffer,
                (w, h),
                &open.palette,
                list,
                &self.cfg,
                &notes,
            );
        }

        if let Some(question) = self.confirm.pending() {
            overlay::confirm(&mut self.renderer, &mut buffer, (w, h), question, &chrome);
        }

        let _ = buffer.present();
        self.dirty = false;
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let (cw, ch) = self.renderer.cell_size();
        let attrs = Window::default_attributes()
            .with_title("foot-win")
            // Physical, not logical: the cell metrics are already in pixels, so
            // scaling them again by the DPI factor oversizes the window.
            .with_inner_size(winit::dpi::PhysicalSize::new(
                (cw * self.size.columns) as u32 + self.sidebar.shown_width() as u32,
                (ch * self.size.screen_lines) as u32,
            ));
        let window = Rc::new(event_loop.create_window(attrs).expect("create window"));

        let context = softbuffer::Context::new(window.clone()).expect("softbuffer context");
        let surface =
            softbuffer::Surface::new(&context, window.clone()).expect("softbuffer surface");

        if let Ok(handle) = window.window_handle()
            && let RawWindowHandle::Win32(w) = handle.as_raw()
        {
            self.hwnd = w.hwnd.get();
            let cfg = self.cfg.clone();
            self.apply_look(&cfg);
            chrome::set_opacity(self.hwnd as _, cfg.alpha);
        }

        self.blink = match self.cfg.blink {
            config::Blink::System => chrome::caret_blink(),
            config::Blink::Off => None,
            config::Blink::Ms(ms) => Some(Duration::from_millis(ms)),
        };
        if self.blink.is_none() {
            self.blink_on = true;
        }

        self.window = Some(window);
        self._context = Some(context);
        self.surface = Some(surface);

        self.size = self.lone_pane_size();
        if !self.restore_session() {
            let waker = self.waker();
            self.panes.open(0, self.size, Some(waker));
        }
        self.relayout();
    }

    fn user_event(&mut self, _event_loop: &ActiveEventLoop, _: ()) {
        self.pump();
        if let Some(w) = self.window.as_ref()
            && self.dirty
        {
            w.request_redraw();
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        if self.confirm_event(&event, event_loop) {
            return;
        }
        if self.open.is_some() && self.palette_event(&event, event_loop) {
            return;
        }
        if let WindowEvent::MouseInput {
            state: ElementState::Pressed,
            ..
        } = &event
            && self.click_stays_in_rename()
        {
            return;
        }
        match event {
            WindowEvent::CloseRequested => self.close_window(event_loop),

            WindowEvent::Focused(focused) => {
                self.focused = focused;
                // The button release lands on whoever stole the focus, so a drag
                // left armed here resumes on the next mouse move.
                if !focused {
                    self.end_rename(true);
                    self.end_divider_drag();
                    self.moving = None;
                    self.preview = None;
                    self.selecting = false;
                    self.end_sidebar_drag();
                    self.cancel_tab_drag();
                    self.right_cancelled = false;
                    self.set_cursor(CursorIcon::Default);
                }
                self.restart_blink();
                self.redraw_soon();
            }

            WindowEvent::Resized(size) => {
                // Minimising reports 0x0; resizing to it reflows every scrollback
                // through the minimum grid, destroying it.
                if size.width == 0 || size.height == 0 {
                    return;
                }
                self.relayout();
                self.redraw_soon();
            }

            WindowEvent::ModifiersChanged(m) => {
                let s = m.state();
                self.mods = Mods {
                    ctrl: s.control_key(),
                    alt: s.alt_key(),
                    shift: s.shift_key(),
                };
            }

            WindowEvent::KeyboardInput { event, .. } => {
                if event.state != ElementState::Pressed {
                    return;
                }

                if event.logical_key == WKey::Named(NamedKey::Escape) && self.cancel_tab_drag() {
                    return;
                }

                if self.tabs.renaming().is_some() && self.key_goes_to_rename(&event) {
                    return;
                }

                if self.mods.alt
                    && !self.mods.ctrl
                    && let Some(dir) = arrow_direction(&event.logical_key)
                {
                    self.navigate(dir);
                    return;
                }

                if let Some(action) = tab_key(&event.logical_key, self.mods) {
                    if !(event.repeat && action.once_per_press()) {
                        self.tab_action(action);
                    }
                    return;
                }

                if self.mods.ctrl && self.mods.shift {
                    if let Some(zone) = arrow_zone(&event.logical_key) {
                        self.split(zone);
                        return;
                    }
                    if let WKey::Character(c) = &event.logical_key
                        && c.eq_ignore_ascii_case("w")
                    {
                        self.close_focused(event_loop);
                        return;
                    }
                    if let WKey::Character(c) = &event.logical_key
                        && c.eq_ignore_ascii_case("p")
                    {
                        self.open_palette();
                        return;
                    }
                }

                if self.mods.ctrl {
                    let zoom = match &event.logical_key {
                        WKey::Character(c) if c == "+" || c == "=" => Some(1),
                        WKey::Character(c) if c == "-" => Some(-1),
                        WKey::Character(c) if c == "0" => Some(0),
                        _ => None,
                    };
                    if let Some(steps) = zoom {
                        if steps == 0 {
                            self.reset_zoom();
                        } else {
                            self.zoom(steps);
                        }
                        return;
                    }

                    let has_selection =
                        self.panes.focused().is_some_and(|p| p.term.has_selection());
                    match &event.logical_key {
                        WKey::Character(c) if c.eq_ignore_ascii_case("c") => {
                            match ctrl_c_action(self.mods.shift, has_selection) {
                                CtrlC::Copy => {
                                    self.copy();
                                    return;
                                }
                                CtrlC::CopyOrInterrupt => {
                                    if self.copy() {
                                        return;
                                    }
                                }
                                CtrlC::Interrupt => {}
                            }
                        }
                        WKey::Character(c) if c.eq_ignore_ascii_case("v") => {
                            self.paste();
                            self.redraw_soon();
                            return;
                        }
                        _ => {}
                    }
                }

                if self.mods.shift {
                    let page = match &event.logical_key {
                        WKey::Named(NamedKey::PageUp) => Some(Scroll::PageUp),
                        WKey::Named(NamedKey::PageDown) => Some(Scroll::PageDown),
                        WKey::Named(NamedKey::Home) => Some(Scroll::Top),
                        WKey::Named(NamedKey::End) => Some(Scroll::Bottom),
                        _ => None,
                    };
                    if let Some(scroll) = page {
                        self.scroll_focused(scroll);
                        return;
                    }
                }

                let text = event.text.as_ref().map(|s| s.as_str());
                if let Some(key) = translate(&event.logical_key, text)
                    && let Some(bytes) = input::encode(&key, self.mods)
                {
                    if let Some(pane) = self.panes.focused_mut() {
                        pane.term.scroll(Scroll::Bottom);
                        pane.term.clear_selection();
                    }
                    self.restart_blink();
                    self.send(&bytes);
                }
            }

            WindowEvent::CursorMoved { position, .. } => {
                let previous = self.mouse;
                self.mouse = (position.x, position.y);

                if self.resizing_sidebar {
                    let width = layout::tabs::clamp_width(position.x as f32);
                    if width != self.sidebar.width {
                        self.sidebar.width = width;
                        self.relayout();
                        self.redraw_soon();
                    }
                    return;
                }

                if self.tab_drag_moved() {
                    return;
                }

                if self.moving.is_some() {
                    let area = self.content();
                    let current = self.preview.as_ref().map(|p| p.target);
                    // move_pane rejects a pane landing next to itself, so
                    // previewing it would promise a drop that never happens.
                    let next = self
                        .panes
                        .drop_target(position.x, position.y, area, current)
                        .filter(|(target, _, _)| Some(*target) != self.moving);
                    if next.map(|(p, z, _)| (p, z)) != current {
                        self.preview = match (next, self.preview.take()) {
                            (Some((pane, zone, rect)), Some(mut p)) => {
                                p.retarget((pane, zone), rect);
                                Some(p)
                            }
                            (Some((pane, zone, rect)), None) => {
                                Some(DropPreview::new((pane, zone), rect))
                            }
                            (None, _) => None,
                        };
                        self.redraw_soon();
                    }
                    return;
                }

                if let Some(id) = self.dragging {
                    let area = self.content();
                    let divider = self.panes.dividers(area).into_iter().find(|d| d.id == id);
                    let delta = match divider.map(|d| d.orientation) {
                        Some(Orientation::Horizontal) => position.x - previous.0,
                        Some(Orientation::Vertical) => position.y - previous.1,
                        None => 0.0,
                    };
                    if delta != 0.0 && self.panes.drag(id, delta as f32, area) {
                        self.divider_moved = true;
                        self.relayout();
                        self.redraw_soon();
                    }
                    return;
                }

                // A selection dragged out over the sidebar is still a selection.
                let side = if self.selecting {
                    Hit::Content
                } else {
                    self.side_hit()
                };
                if self.set_side_hover(hover_of(side)) {
                    self.redraw_soon();
                }
                if side != Hit::Content {
                    if self.hover_close.take().is_some() {
                        self.redraw_soon();
                    }
                    self.set_cursor(side_cursor(side));
                    return;
                }

                let over_close = self.close_button_at(position.x, position.y);
                if over_close != self.hover_close {
                    self.hover_close = over_close;
                    self.redraw_soon();
                }

                let icon = match self.divider_at(position.x, position.y) {
                    Some(d) if d.orientation == Orientation::Horizontal => CursorIcon::ColResize,
                    Some(_) => CursorIcon::RowResize,
                    None if over_close.is_some() => CursorIcon::Pointer,
                    None if self.header_at(position.x, position.y).is_some() => CursorIcon::Grab,
                    None => CursorIcon::Default,
                };
                self.set_cursor(icon);

                if self.selecting
                    && let Some((id, row, col, right)) = self.hit(position.x, position.y)
                    && id == self.panes.focus
                    && let Some(pane) = self.panes.focused_mut()
                {
                    let side = if right { Side::Right } else { Side::Left };
                    pane.term.update_selection(row, col, side);
                    self.redraw_soon();
                }
            }

            WindowEvent::MouseInput {
                state,
                button: MouseButton::Left,
                ..
            } => match state {
                ElementState::Pressed => {
                    self.cancel_tab_drag();
                    let side = self.side_hit();
                    if side != Hit::Content {
                        self.sidebar_press(side, event_loop);
                        return;
                    }

                    // A divider takes precedence: its hit area overlaps the panes.
                    if let Some(d) = self.divider_at(self.mouse.0, self.mouse.1) {
                        self.dragging = Some(d.id);
                        return;
                    }

                    // The close button sits inside the header: check it first.
                    if let Some(id) = self.close_button_at(self.mouse.0, self.mouse.1) {
                        if self.panes.len() <= 1 {
                            self.close_tab(self.tabs.active(), event_loop);
                        } else {
                            self.end_pane(id);
                            self.redraw_soon();
                        }
                        return;
                    }

                    if let Some(id) = self.header_at(self.mouse.0, self.mouse.1) {
                        self.panes.focus = id;
                        self.moving = Some(id);
                        self.preview = None;
                        self.set_cursor(CursorIcon::Grabbing);
                        self.restart_blink();
                        self.redraw_soon();
                        return;
                    }

                    let Some((id, row, col, right)) = self.hit(self.mouse.0, self.mouse.1) else {
                        return;
                    };
                    if self.panes.focus != id {
                        self.panes.focus = id;
                        self.restart_blink();
                    }

                    let now = Instant::now();
                    let same_spot = self.last_click.is_some_and(|(t, r, c)| {
                        (r, c) == (row, col) && now.duration_since(t) < DOUBLE_CLICK
                    });
                    self.click_streak = if same_spot {
                        (self.click_streak + 1).min(2)
                    } else {
                        0
                    };
                    self.last_click = Some((now, row, col));

                    let ty = match self.click_streak {
                        0 => SelectionType::Simple,
                        1 => SelectionType::Semantic,
                        _ => SelectionType::Lines,
                    };
                    let side = if right { Side::Right } else { Side::Left };
                    if let Some(pane) = self.panes.focused_mut() {
                        pane.term.start_selection(row, col, side, ty);
                    }
                    self.selecting = self.click_streak == 0;
                    self.redraw_soon();
                }
                ElementState::Released => {
                    self.selecting = false;
                    self.end_divider_drag();
                    self.end_sidebar_drag();
                    self.drop_tab();

                    if let Some(pane) = self.moving.take() {
                        // The landing slot comes from the target, not from the
                        // rectangle on screen, which may still be sliding.
                        if let Some((target, zone)) = self.preview.take().map(|p| p.target)
                            && self.panes.move_pane(pane, target, zone)
                        {
                            self.relayout();
                            self.save_session();
                        }
                        self.set_cursor(CursorIcon::Default);
                        self.redraw_soon();
                    }
                }
            },

            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: MouseButton::Middle,
                ..
            } => {
                if self.side_hit() != Hit::Content {
                    return;
                }
                self.paste();
                self.redraw_soon();
            }

            WindowEvent::MouseInput {
                state,
                button: MouseButton::Right,
                ..
            } => match state {
                ElementState::Pressed => self.right_cancelled = self.cancel_tab_drag(),
                ElementState::Released => {
                    // The click that cancelled a drag must not open the menu too.
                    if !std::mem::take(&mut self.right_cancelled)
                        && let Some(index) = tab_menu_row(self.side_hit())
                    {
                        self.tab_menu(index, event_loop);
                    }
                }
            },

            WindowEvent::MouseWheel { delta, .. } if self.mods.ctrl => {
                let up = match delta {
                    MouseScrollDelta::LineDelta(_, y) => y > 0.0,
                    MouseScrollDelta::PixelDelta(p) => p.y > 0.0,
                };
                self.zoom(if up { 1 } else { -1 });
            }

            WindowEvent::MouseWheel { delta, .. } => {
                let lines = match delta {
                    MouseScrollDelta::LineDelta(_, y) => (y * LINES_PER_NOTCH as f32) as i32,
                    MouseScrollDelta::PixelDelta(p) => {
                        (p.y / self.renderer.cell_size().1 as f64) as i32
                    }
                };
                if lines == 0 || self.side_hit() != Hit::Content {
                    return;
                }
                let target = self
                    .hit(self.mouse.0, self.mouse.1)
                    .map(|(id, ..)| id)
                    .unwrap_or(self.panes.focus);
                if let Some(pane) = self.panes.panes.get_mut(&target) {
                    pane.term.scroll(Scroll::Delta(lines));
                    self.redraw_soon();
                }
            }

            WindowEvent::CursorLeft { .. } => {
                // A drag keeps reporting from outside the window and measures
                // from the last position, so that one is left alone.
                let dragging = self.dragging.is_some()
                    || self.moving.is_some()
                    || self.selecting
                    || self.resizing_sidebar
                    || self.tab_drag.is_some_and(|drag| drag.is_moving());
                if !dragging {
                    self.mouse = (-1.0, -1.0);
                    if self.set_side_hover(Hit::Content) {
                        self.redraw_soon();
                    }
                }
            }

            WindowEvent::RedrawRequested => self.redraw(),

            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if self.panes.panes.is_empty() {
            event_loop.exit();
            return;
        }

        self.recheck_confirm(event_loop);

        let polling = self.confirm.pending().is_some()
            && poll_budget_left(self.asked_running, Instant::now());
        let wake = next_wake(polling, self.checked_running, self.arm_tooltip());

        // A pane in its grace period needs one more visit even if the child has
        // gone quiet, or it would never be reaped.
        if let Some(deadline) = self.ending_deadline() {
            self.reap_ending();
            event_loop.set_control_flow(ControlFlow::WaitUntil(deadline));
            return;
        }

        if self.preview.as_ref().is_some_and(DropPreview::animating) {
            let now = Instant::now();
            if now >= self.last_frame + PREVIEW_FRAME {
                self.last_frame = now;
                if let Some(w) = self.window.as_ref() {
                    w.request_redraw();
                }
            }
            event_loop.set_control_flow(ControlFlow::WaitUntil(self.last_frame + PREVIEW_FRAME));
            return;
        }

        if let Some(due) = self.scroll_tab_drag() {
            event_loop.set_control_flow(ControlFlow::WaitUntil(due));
            return;
        }

        // With no blink nothing is scheduled: the loop sleeps until the next real
        // event, which is what keeps idle CPU at zero.
        let Some(period) = self.blink.filter(|_| self.focused) else {
            event_loop.set_control_flow(flow(wake));
            return;
        };

        if self.blink_since.elapsed() >= period {
            self.blink_on = !self.blink_on;
            self.blink_since = Instant::now();
            if let Some(w) = self.window.as_ref() {
                w.request_redraw();
            }
            event_loop.set_control_flow(ControlFlow::WaitUntil(soonest(
                Instant::now() + period,
                wake,
            )));
        } else {
            event_loop.set_control_flow(ControlFlow::WaitUntil(soonest(
                self.blink_since + period,
                wake,
            )));
        }
    }
}

fn main() -> anyhow::Result<()> {
    let claim = instance::claim(config_file::dir().as_deref());
    let event_loop = EventLoop::<()>::with_user_event().build()?;
    event_loop.set_control_flow(ControlFlow::Wait);
    let mut app = App::new(event_loop.create_proxy(), claim.role())?;
    let out = event_loop.run_app(&mut app);
    app.save_session();
    config_file::remove_chip();
    config_file::remove_script();
    out?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const CTRL: Mods = Mods {
        ctrl: true,
        alt: false,
        shift: false,
    };
    const CTRL_SHIFT: Mods = Mods {
        ctrl: true,
        alt: false,
        shift: true,
    };
    const SHIFT: Mods = Mods {
        ctrl: false,
        alt: false,
        shift: true,
    };
    const NONE: Mods = Mods {
        ctrl: false,
        alt: false,
        shift: false,
    };

    #[test]
    fn a_directory_change_saves_at_most_once_per_floor() {
        let start = Instant::now();
        assert!(
            cwd_save_due(None, start),
            "the first move of the session has nothing to wait for"
        );
        assert!(!cwd_save_due(Some(start), start + CWD_SAVE_FLOOR / 2));
        assert!(cwd_save_due(Some(start), start + CWD_SAVE_FLOOR));
        assert!(cwd_save_due(Some(start), start + CWD_SAVE_FLOOR * 3));
    }

    fn ch(text: &str) -> WKey {
        WKey::Character(text.into())
    }

    fn named(key: NamedKey) -> WKey {
        WKey::Named(key)
    }

    #[test]
    fn while_a_tab_is_renamed_keys_edit_the_name() {
        use RenameInput::{Cancel, Confirm, Edit, Ignore};
        let alt_gr = Mods {
            ctrl: true,
            alt: true,
            shift: false,
        };

        assert_eq!(
            rename_input(&ch("a"), Some("a"), NONE),
            Edit(Key::Char('a'))
        );
        assert_eq!(
            rename_input(&ch("A"), Some("A"), SHIFT),
            Edit(Key::Char('A'))
        );
        assert_eq!(
            rename_input(&named(NamedKey::Space), Some(" "), NONE),
            Edit(Key::Char(' '))
        );
        assert_eq!(
            rename_input(&ch("@"), Some("@"), alt_gr),
            Edit(Key::Char('@')),
            "AltGr types a character"
        );
        for (key, edit) in [
            (NamedKey::Backspace, Key::Backspace),
            (NamedKey::Delete, Key::Delete),
            (NamedKey::ArrowLeft, Key::Left),
            (NamedKey::ArrowRight, Key::Right),
            (NamedKey::Home, Key::Home),
            (NamedKey::End, Key::End),
        ] {
            assert_eq!(rename_input(&named(key), None, NONE), Edit(edit), "{key:?}");
        }
        assert_eq!(
            rename_input(&named(NamedKey::Enter), Some("\r"), NONE),
            Confirm
        );
        assert_eq!(
            rename_input(&named(NamedKey::Escape), Some("\x1b"), NONE),
            Cancel
        );
        assert_eq!(rename_input(&named(NamedKey::Shift), None, SHIFT), Ignore);
    }

    #[test]
    fn while_a_tab_is_renamed_a_shortcut_never_types_into_the_name() {
        use RenameInput::{Ignore, Leave};
        let alt = Mods {
            ctrl: false,
            alt: true,
            shift: false,
        };

        for (key, text, mods) in [
            (ch("c"), Some("\x03"), CTRL),
            (ch("v"), Some("\x16"), CTRL),
            (ch("a"), Some("\x01"), CTRL),
            (ch("W"), None, CTRL_SHIFT),
            (ch("0"), None, CTRL),
            (named(NamedKey::ArrowRight), None, CTRL_SHIFT),
            (named(NamedKey::Enter), Some("\r"), CTRL),
            (named(NamedKey::ArrowLeft), None, alt),
            (ch("x"), Some("x"), alt),
            (named(NamedKey::Backspace), Some("\x08"), CTRL),
        ] {
            assert_eq!(
                rename_input(&key, text, mods),
                Ignore,
                "{key:?} with {mods:?}"
            );
        }

        for (key, mods) in [
            (named(NamedKey::Tab), CTRL),
            (named(NamedKey::Tab), CTRL_SHIFT),
            (ch("T"), CTRL_SHIFT),
            (ch("B"), CTRL_SHIFT),
            (ch("2"), CTRL),
            (named(NamedKey::PageUp), CTRL_SHIFT),
            (ch("P"), CTRL_SHIFT),
            (ch("p"), CTRL_SHIFT),
        ] {
            assert_eq!(
                rename_input(&key, None, mods),
                Leave,
                "{key:?} with {mods:?} still has to run"
            );
        }
        assert_eq!(rename_input(&ch("p"), Some("\x10"), CTRL), Ignore);
    }

    #[test]
    fn every_entry_of_the_tab_menu_runs_the_action_its_label_names() {
        let items = tab_menu_items();
        assert_eq!(items, [(1, "Rename tab"), (2, "Close tab")]);
        let picks: Vec<Option<TabMenu>> = items.iter().map(|(id, _)| tab_menu_pick(*id)).collect();
        assert_eq!(picks, [Some(TabMenu::Rename), Some(TabMenu::Close)]);

        assert_eq!(tab_menu_pick(0), None, "the menu was dismissed");
        assert_eq!(tab_menu_pick(3), None);
        assert_eq!(tab_menu_pick(u32::MAX), None);
    }

    #[test]
    fn a_right_click_opens_the_tab_menu_only_on_a_tab() {
        assert_eq!(tab_menu_row(Hit::Row(3)), Some(3));
        assert_eq!(tab_menu_row(Hit::Row(0)), Some(0));
        assert_eq!(
            tab_menu_row(Hit::Close(2)),
            Some(2),
            "the cross is part of its row"
        );
        for elsewhere in [
            Hit::Content,
            Hit::Edge,
            Hit::NewTab,
            Hit::Toggle,
            Hit::Blank,
        ] {
            assert_eq!(tab_menu_row(elsewhere), None, "{elsewhere:?}");
        }
    }

    #[test]
    fn a_second_click_renames_only_when_it_is_quick_and_on_the_same_row() {
        let first = Instant::now();
        let soon = first + DOUBLE_CLICK - Duration::from_millis(1);
        assert!(is_double_click(Some((first, 2)), soon, 2));
        assert!(is_double_click(Some((first, 0)), first, 0));
        assert!(!is_double_click(None, first, 2), "the first click");
        assert!(
            !is_double_click(Some((first, 2)), first + DOUBLE_CLICK, 2),
            "too slow"
        );
        assert!(!is_double_click(Some((first, 1)), soon, 2), "another row");
    }

    #[test]
    fn a_dragged_tab_is_painted_where_it_is_held_and_drops_where_its_line_is() {
        let metrics = Metrics {
            cell_w: 10.0,
            cell_h: 19.0,
            edge_hit: 8.0,
        };
        let window = Rect::new(0.0, 0.0, 1200.0, 700.0);
        let side = layout::tabs::geometry(window, Sidebar::default(), 4, 0, metrics);
        let rows = side.rows.clone();
        assert_eq!(rows[0].h, 46.0, "the offsets below assume this row height");
        let drag = layout::tabs::Drag::new(7, (50.0, rows[0].y + 10.0), rows[0]);

        let just_past_the_middle_of_row_two = rows[2].y + 28.0;
        let (shown, index) = drag_view(&side, &drag, 0, just_past_the_middle_of_row_two).unwrap();
        assert_eq!(shown.tab, 0);
        assert_eq!(
            shown.row,
            Rect::new(rows[0].x, rows[2].y + 18.0, rows[0].w, rows[0].h),
            "the point it was grabbed by stays under the pointer"
        );
        assert_eq!(shown.line, side.slot_line(3));
        assert!(shown.line.is_some());
        assert_eq!(index, Some(2), "under row 2, which closes up to 1");

        let (shown, index) = drag_view(&side, &drag, 0, rows[0].y + 15.0).unwrap();
        assert_eq!(shown.row.y, rows[0].y + 5.0);
        assert_eq!((shown.line, index), (None, None), "over its own row");

        let (shown, index) = drag_view(&side, &drag, 3, -80.0).unwrap();
        assert_eq!(shown.tab, 3);
        assert_eq!(shown.row, rows[0], "held in the list");
        assert_eq!(shown.line, side.slot_line(0));
        assert_eq!(index, Some(0));

        let nowhere = Rect::new(0.0, 0.0, 0.0, 0.0);
        let none = layout::tabs::geometry(nowhere, Sidebar::default(), 4, 0, metrics);
        assert_eq!(drag_view(&none, &drag, 0, 30.0), None);
    }

    #[test]
    fn the_tab_shortcuts_map_to_their_actions() {
        for t in ["t", "T"] {
            assert_eq!(tab_key(&ch(t), CTRL_SHIFT), Some(TabKey::New), "{t}");
        }
        for b in ["b", "B"] {
            assert_eq!(
                tab_key(&ch(b), CTRL_SHIFT),
                Some(TabKey::ToggleSidebar),
                "{b}"
            );
        }
        assert_eq!(tab_key(&named(NamedKey::Tab), CTRL), Some(TabKey::Next));
        assert_eq!(
            tab_key(&named(NamedKey::Tab), CTRL_SHIFT),
            Some(TabKey::Previous)
        );
        assert_eq!(
            tab_key(&named(NamedKey::PageUp), CTRL_SHIFT),
            Some(TabKey::MoveUp)
        );
        assert_eq!(
            tab_key(&named(NamedKey::PageDown), CTRL_SHIFT),
            Some(TabKey::MoveDown)
        );
        for n in 1..=9usize {
            assert_eq!(
                tab_key(&ch(&n.to_string()), CTRL),
                Some(TabKey::GoTo(n - 1)),
                "Ctrl+{n}"
            );
        }
    }

    #[test]
    fn the_tab_shortcuts_leave_every_other_shortcut_alone() {
        for mods in [CTRL, CTRL_SHIFT] {
            for key in ["c", "v", "p", "w", "C", "V", "P", "W", "+", "=", "-", "0"] {
                assert_eq!(tab_key(&ch(key), mods), None, "{key} with {mods:?}");
            }
            for arrow in [
                NamedKey::ArrowLeft,
                NamedKey::ArrowRight,
                NamedKey::ArrowUp,
                NamedKey::ArrowDown,
            ] {
                assert_eq!(tab_key(&named(arrow), mods), None, "{arrow:?}");
            }
        }
        for key in [NamedKey::PageUp, NamedKey::PageDown] {
            assert_eq!(tab_key(&named(key), SHIFT), None, "Shift+{key:?} scrolls");
            assert_eq!(tab_key(&named(key), CTRL), None, "Ctrl+{key:?}");
        }
        assert_eq!(tab_key(&ch("t"), CTRL), None, "Ctrl+T is the shell's");
        assert_eq!(tab_key(&ch("b"), CTRL), None, "Ctrl+B is the shell's");
        assert_eq!(tab_key(&ch("1"), CTRL_SHIFT), None);
        assert_eq!(tab_key(&ch("12"), CTRL), None);
        assert_eq!(tab_key(&ch("x"), CTRL), None);
    }

    #[test]
    fn nothing_is_a_tab_shortcut_without_ctrl_or_with_alt() {
        let keys = [
            ch("t"),
            ch("b"),
            ch("1"),
            named(NamedKey::Tab),
            named(NamedKey::PageUp),
            named(NamedKey::PageDown),
        ];
        for key in &keys {
            for mods in [NONE, SHIFT] {
                assert_eq!(tab_key(key, mods), None, "{key:?} with {mods:?}");
            }
            for shift in [false, true] {
                let alt_gr = Mods {
                    ctrl: true,
                    alt: true,
                    shift,
                };
                assert_eq!(tab_key(key, alt_gr), None, "{key:?} with AltGr");
            }
        }
    }

    #[test]
    fn only_opening_a_tab_and_toggling_the_sidebar_ignore_key_repeat() {
        assert!(TabKey::New.once_per_press());
        assert!(TabKey::ToggleSidebar.once_per_press());
        for held in [
            TabKey::Next,
            TabKey::Previous,
            TabKey::GoTo(3),
            TabKey::MoveUp,
            TabKey::MoveDown,
        ] {
            assert!(!held.once_per_press(), "{held:?}");
        }
    }

    #[test]
    fn only_moving_a_tab_changes_the_order_a_session_saves() {
        assert!(TabKey::MoveUp.reorders());
        assert!(TabKey::MoveDown.reorders());
        for other in [
            TabKey::New,
            TabKey::Next,
            TabKey::Previous,
            TabKey::GoTo(3),
            TabKey::ToggleSidebar,
        ] {
            assert!(!other.reorders(), "{other:?}");
        }
    }

    #[test]
    fn only_what_paints_differently_counts_as_a_hover() {
        for plain in [Hit::Edge, Hit::Blank, Hit::Content] {
            assert_eq!(hover_of(plain), Hit::Content, "{plain:?}");
        }
        for painted in [Hit::Row(2), Hit::Close(2), Hit::NewTab, Hit::Toggle] {
            assert_eq!(hover_of(painted), painted);
        }
    }

    #[test]
    fn a_tooltip_is_due_a_dwell_after_the_pointer_settles_on_a_rail_row() {
        let now = Instant::now();
        assert_eq!(
            tooltip_at(Hit::Row(2), true, now),
            Some(now + tooltip::DELAY)
        );
        assert!(
            tooltip::DELAY >= Duration::from_millis(200),
            "a tooltip that opens while the pointer crosses the rail is noise"
        );
        for elsewhere in [
            Hit::Content,
            Hit::Blank,
            Hit::Edge,
            Hit::NewTab,
            Hit::Toggle,
            Hit::Close(1),
        ] {
            assert_eq!(tooltip_at(elsewhere, true, now), None, "{elsewhere:?}");
        }
        assert_eq!(
            tooltip_at(Hit::Row(0), false, now),
            None,
            "an expanded row already shows its title and path"
        );

        let later = now + Duration::from_secs(1);
        assert_eq!(soonest(later, None), later);
        assert_eq!(
            soonest(later, Some(now)),
            now,
            "the tooltip wakes it sooner"
        );
        assert_eq!(soonest(now, Some(later)), now, "and never delays the blink");
    }

    #[test]
    fn the_pointer_says_what_a_click_on_the_sidebar_would_do() {
        assert_eq!(side_cursor(Hit::Edge), CursorIcon::ColResize);
        for clickable in [Hit::Row(0), Hit::Close(0), Hit::NewTab, Hit::Toggle] {
            assert_eq!(side_cursor(clickable), CursorIcon::Pointer, "{clickable:?}");
        }
        for inert in [Hit::Blank, Hit::Content] {
            assert_eq!(side_cursor(inert), CursorIcon::Default, "{inert:?}");
        }
    }

    #[test]
    fn the_saved_sidebar_is_clamped_and_defaults_to_expanded() {
        let state = |width, collapsed| config_file::State {
            sidebar_width: width,
            sidebar_collapsed: collapsed,
            ..Default::default()
        };
        assert_eq!(sidebar_from(&state(None, None)), Sidebar::default());
        assert_eq!(
            sidebar_from(&state(Some(300), Some(true))),
            Sidebar {
                width: 300.0,
                collapsed: true,
            }
        );
        assert_eq!(
            sidebar_from(&state(Some(5), Some(false))).width,
            layout::tabs::MIN_WIDTH
        );
        assert_eq!(
            sidebar_from(&state(Some(90_000), None)).width,
            layout::tabs::MAX_WIDTH
        );
    }

    #[test]
    fn an_unreadable_and_an_unparsable_font_both_fall_back() {
        let bad = std::env::temp_dir().join("foothy-not-a-font.ttf");
        std::fs::write(&bad, b"not a font at all").unwrap();
        let built = build_renderer(bad.to_str(), 16.0, &config::default_palette());
        let _ = std::fs::remove_file(&bad);
        assert!(built.is_ok(), "{:?}", built.err());

        assert!(
            build_renderer(
                Some(r"Z:\does-not-exist.ttf"),
                16.0,
                &config::default_palette()
            )
            .is_ok()
        );
    }

    #[test]
    fn the_preview_starts_where_it_is_and_ends_where_it_goes() {
        let from = Rect::new(0.0, 0.0, 100.0, 100.0);
        let to = Rect::new(50.0, 20.0, 50.0, 80.0);

        let start = lerp_rect(from, to, ease_out(0.0));
        assert_eq!(
            (start.x, start.y, start.w, start.h),
            (0.0, 0.0, 100.0, 100.0)
        );

        let end = lerp_rect(from, to, ease_out(1.0));
        assert_eq!((end.x, end.y, end.w, end.h), (50.0, 20.0, 50.0, 80.0));
    }

    #[test]
    fn the_easing_never_goes_backwards_and_never_overshoots() {
        let mut previous = 0.0;
        for step in 0..=20 {
            let t = ease_out(step as f32 / 20.0);
            assert!(t >= previous, "eased backwards at {step}");
            assert!((0.0..=1.0).contains(&t), "out of range at {step}: {t}");
            previous = t;
        }
        assert_eq!(ease_out(4.0), 1.0);
        assert_eq!(ease_out(-1.0), 0.0);
    }

    #[test]
    fn a_fresh_preview_is_still_and_only_fades() {
        let rect = Rect::new(10.0, 10.0, 40.0, 40.0);
        let p = DropPreview::new((0, DropZone::Left), rect);
        let now = p.rect();
        assert_eq!((now.x, now.y, now.w, now.h), (10.0, 10.0, 40.0, 40.0));
        assert!(p.alpha() < DROP_ALPHA, "the tint must ramp, not appear");
        assert!(p.outline_alpha() < 255, "so must the outline");
        assert!(p.animating());
    }

    #[test]
    fn retargeting_slides_from_where_the_preview_already_is() {
        let mut p = DropPreview::new((0, DropZone::Left), Rect::new(0.0, 0.0, 50.0, 100.0));
        let shown = p.shown;
        p.retarget((0, DropZone::Right), Rect::new(50.0, 0.0, 50.0, 100.0));

        let now = p.rect();
        assert!(now.x < 50.0, "jumped straight to the new slot: {}", now.x);
        assert_eq!(p.shown, shown);
    }

    #[test]
    fn the_preview_stops_animating_and_the_loop_can_sleep_again() {
        let mut p = DropPreview::new((0, DropZone::Left), Rect::new(0.0, 0.0, 50.0, 50.0));
        p.retarget((0, DropZone::Right), Rect::new(50.0, 0.0, 50.0, 50.0));

        std::thread::sleep(PREVIEW_GLIDE.max(PREVIEW_FADE) + Duration::from_millis(20));

        assert!(!p.animating());
        assert_eq!(p.alpha(), DROP_ALPHA);
        assert_eq!(p.outline_alpha(), 255);
        let settled = p.rect();
        assert_eq!((settled.x, settled.w), (50.0, 50.0));
    }

    #[test]
    fn ctrl_shift_c_never_interrupts() {
        assert_eq!(ctrl_c_action(true, true), CtrlC::Copy);
        assert_eq!(ctrl_c_action(true, false), CtrlC::Copy);
    }

    #[test]
    fn ctrl_c_copies_a_selection_and_otherwise_interrupts() {
        assert_eq!(ctrl_c_action(false, true), CtrlC::CopyOrInterrupt);
        assert_eq!(ctrl_c_action(false, false), CtrlC::Interrupt);
    }

    #[test]
    fn ctrl_shift_c_never_yields_interrupt() {
        for has_selection in [true, false] {
            assert_ne!(
                ctrl_c_action(true, has_selection),
                CtrlC::Interrupt,
                "has_selection={has_selection} would send 0x03"
            );
        }
    }

    #[test]
    fn safe_paste_asks_nothing() {
        assert_eq!(warning_for(Risk::Safe, "cargo build"), None);
    }

    #[test]
    fn multiline_warning_names_the_line_count_and_shows_the_start() {
        let text = "rm -rf /tmp/rubbish\ncargo build\n";
        let msg = warning_for(
            Risk::MultiLine {
                lines: 3,
                bracketed: false,
            },
            text,
        )
        .unwrap();
        assert!(msg.contains("3 lines"), "{msg}");
        assert!(msg.contains("rm -rf /tmp/rubbish"), "{msg}");
        assert!(msg.contains("did not ask for bracketed paste"), "{msg}");
    }

    #[test]
    fn a_bracketed_multiline_paste_is_not_told_the_program_refused_brackets() {
        let msg = warning_for(
            Risk::MultiLine {
                lines: 50,
                bracketed: true,
            },
            "one\ntwo",
        )
        .unwrap();
        assert!(msg.contains("50 lines"), "{msg}");
        assert!(!msg.contains("did not ask"), "{msg}");
    }

    #[test]
    fn large_warning_names_the_size() {
        let msg = warning_for(Risk::Large { bytes: 9000 }, "x").unwrap();
        assert!(msg.contains("9000 bytes"), "{msg}");
    }

    #[test]
    fn preview_is_first_line_only_and_bounded() {
        assert_eq!(preview("  hello  \nworld"), "hello");
        let long = "a".repeat(200);
        let shown = preview(&long);
        assert!(shown.chars().count() <= 71, "{}", shown.chars().count());
        assert!(shown.ends_with('…'));
    }

    #[test]
    fn ctrl_shift_arrows_split_towards_that_side() {
        assert_eq!(
            arrow_zone(&WKey::Named(NamedKey::ArrowLeft)),
            Some(DropZone::Left)
        );
        assert_eq!(
            arrow_zone(&WKey::Named(NamedKey::ArrowRight)),
            Some(DropZone::Right)
        );
        assert_eq!(
            arrow_zone(&WKey::Named(NamedKey::ArrowUp)),
            Some(DropZone::Top)
        );
        assert_eq!(
            arrow_zone(&WKey::Named(NamedKey::ArrowDown)),
            Some(DropZone::Bottom)
        );
        assert_eq!(arrow_zone(&WKey::Named(NamedKey::Enter)), None);
    }

    fn asked() -> modal::Question {
        modal::Question::new(
            modal::Target::Tab(7),
            "foot-terminal",
            1,
            vec![modal::Running::default()],
        )
        .expect("a question")
    }

    #[test]
    fn a_suppressed_window_proceeds_without_walking_the_process_table() {
        let walks = std::cell::Cell::new(0);
        let question = || {
            walks.set(walks.get() + 1);
            Some((asked(), true))
        };

        assert_eq!(route(true, question), Route::Proceed);
        assert_eq!(
            walks.get(),
            0,
            "a window told not to ask must not pay for a snapshot"
        );
        assert_eq!(route(false, || None), Route::Proceed, "nothing is running");
        assert_eq!(route(false, question), Route::Panel(asked()));
        assert_eq!(
            route(false, || Some((asked(), false))),
            Route::Dialog(asked()),
            "a window too small for the panel asks in a dialog"
        );
        assert_eq!(walks.get(), 1, "and a window that asks pays once");
    }

    #[test]
    fn a_question_the_window_cannot_show_is_cancelled() {
        assert_eq!(panel(false, true, false), Panel::Idle);
        assert_eq!(panel(false, true, true), Panel::Idle);
        assert_eq!(panel(true, true, true), Panel::Draw);
        assert_eq!(
            panel(true, true, false),
            Panel::Cancel,
            "a pending question with no panel must release the input"
        );
    }

    #[test]
    fn a_minimised_window_keeps_its_question_instead_of_spending_it() {
        for fits in [false, true] {
            assert_eq!(
                panel(true, false, fits),
                Panel::Wait,
                "a 0x0 window must show the question again on restore"
            );
        }
        assert_eq!(panel(false, false, false), Panel::Idle);
    }

    #[test]
    fn every_answer_repaints_and_only_a_close_closes() {
        let outcomes = [
            modal::Outcome::Stay,
            modal::Outcome::Cancel,
            modal::Outcome::Close(modal::Target::Window),
            modal::Outcome::Close(modal::Target::Tab(3)),
        ];
        for outcome in outcomes {
            assert!(
                answer(outcome).repaint,
                "{outcome:?} must take the panel off the screen"
            );
        }
        assert!(
            !poll_answered(modal::Outcome::Stay),
            "a poll that changed nothing must leave the screen alone"
        );
        for outcome in &outcomes[1..] {
            assert!(poll_answered(*outcome), "{outcome:?} is an answer");
        }
        assert_eq!(answer(modal::Outcome::Stay).close, None);
        assert_eq!(answer(modal::Outcome::Cancel).close, None);
        assert_eq!(
            answer(modal::Outcome::Close(modal::Target::Window)).close,
            Some(modal::Target::Window)
        );
        assert_eq!(
            answer(modal::Outcome::Close(modal::Target::Tab(3))).close,
            Some(modal::Target::Tab(3))
        );
    }

    #[test]
    fn only_the_last_tab_ends_the_window() {
        assert_eq!(
            after_close(Closed::NoSuchTab),
            Act::Nothing,
            "a tab that was already gone must not end the window"
        );
        assert_eq!(after_close(Closed::LastTab), Act::Exit);
        assert_eq!(after_close(Closed::Done), Act::Switched);
    }

    #[test]
    fn an_open_question_wakes_the_loop_one_floor_after_the_last_check() {
        let now = Instant::now();
        let later = now + Duration::from_secs(5);
        assert_eq!(
            next_wake(false, Some(now), None),
            None,
            "with no question the loop sleeps until a real event"
        );
        assert_eq!(next_wake(false, Some(now), Some(later)), Some(later));
        assert_eq!(
            next_wake(true, Some(now), None),
            Some(now + RUNNING_CHECK_FLOOR),
            "a finished command must get a turn to answer the question"
        );
        assert_eq!(
            next_wake(true, Some(now), Some(later)),
            Some(now + RUNNING_CHECK_FLOOR),
            "the sooner of the two deadlines wins"
        );
        assert_eq!(next_wake(true, Some(later), Some(now)), Some(now));
        assert_eq!(
            next_wake(true, None, Some(later)),
            Some(later),
            "an unchecked question arms nothing of its own: a wake for now would spin"
        );
        assert_eq!(next_wake(true, None, None), None);
    }

    #[test]
    fn the_poll_stops_walking_the_table_once_its_budget_is_spent() {
        let opened = Instant::now();
        assert!(!poll_budget_left(None, opened), "no question, no poll");
        assert!(poll_budget_left(Some(opened), opened));
        assert!(
            poll_budget_left(
                Some(opened),
                opened + POLL_BUDGET - Duration::from_millis(1)
            ),
            "a command that ends just inside the budget still answers the question"
        );
        assert!(
            !poll_budget_left(Some(opened), opened + POLL_BUDGET),
            "the budget is spent at the boundary, not one floor after it"
        );
        assert!(
            !poll_budget_left(
                Some(opened),
                opened + POLL_BUDGET + Duration::from_secs(3600)
            ),
            "a question left open for an hour must cost nothing"
        );
        assert_eq!(
            flow(next_wake(false, Some(opened), None)),
            ControlFlow::Wait,
            "a spent budget must let the window sleep with the panel still up"
        );
        assert_eq!(flow(Some(opened)), ControlFlow::WaitUntil(opened));
    }

    #[test]
    fn the_confirmation_answers_only_its_own_keys() {
        let plain = Mods::default();
        let shift = Mods {
            shift: true,
            ..Mods::default()
        };
        for (key, want) in [
            (named(NamedKey::Escape), modal::Key::Esc),
            (named(NamedKey::Enter), modal::Key::Enter),
            (named(NamedKey::Space), modal::Key::Space),
            (ch(" "), modal::Key::Space),
            (named(NamedKey::Tab), modal::Key::Tab),
        ] {
            assert_eq!(confirm_key(&key, plain), Some(want), "{key:?}");
        }
        assert_eq!(
            confirm_key(&named(NamedKey::Tab), shift),
            Some(modal::Key::BackTab)
        );
        // A stray letter must not answer: y and n are not buttons here.
        for key in [
            named(NamedKey::ArrowDown),
            named(NamedKey::Backspace),
            named(NamedKey::F4),
            ch("y"),
            ch("n"),
            ch("w"),
        ] {
            assert_eq!(confirm_key(&key, plain), None, "{key:?}");
        }
    }

    #[test]
    fn the_palette_takes_its_keys_and_turns_the_rest_into_filter_text() {
        let named = |n: NamedKey| palette_key(&WKey::Named(n), None);
        assert_eq!(named(NamedKey::ArrowUp), Some(palette::Key::Up));
        assert_eq!(named(NamedKey::ArrowDown), Some(palette::Key::Down));
        assert_eq!(named(NamedKey::Home), Some(palette::Key::Home));
        assert_eq!(named(NamedKey::End), Some(palette::Key::End));
        assert_eq!(named(NamedKey::Enter), Some(palette::Key::Enter));
        assert_eq!(named(NamedKey::Escape), Some(palette::Key::Esc));
        assert_eq!(named(NamedKey::Backspace), Some(palette::Key::Backspace));

        let typed = |s: &str| palette_key(&WKey::Character(s.into()), Some(s));
        assert_eq!(typed("n"), Some(palette::Key::Char('n')));
        assert_eq!(
            palette_key(&WKey::Named(NamedKey::Space), Some(" ")),
            Some(palette::Key::Char(' '))
        );
        // Tab and Ctrl+letter both arrive as a control character.
        assert_eq!(palette_key(&WKey::Named(NamedKey::Tab), Some("\t")), None);
        assert_eq!(typed("\u{1}"), None);
        assert_eq!(palette_key(&WKey::Named(NamedKey::F5), None), None);
    }

    #[test]
    fn alt_arrows_map_to_directions() {
        assert_eq!(
            arrow_direction(&WKey::Named(NamedKey::ArrowLeft)),
            Some(Direction::Left)
        );
        assert_eq!(
            arrow_direction(&WKey::Named(NamedKey::ArrowDown)),
            Some(Direction::Down)
        );
        assert_eq!(arrow_direction(&WKey::Named(NamedKey::Enter)), None);
    }
    #[test]
    fn the_prompt_writes_the_script_the_command_line_points_at() {
        let dir = std::env::temp_dir().join(format!("foothy-test-wiring-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let cfg = config::Config {
            prompt: true,
            ..Default::default()
        };

        let arg = prompt_command_in(&cfg, |_| false, &dir).expect("a prompt command");
        let path = dir.join(config_file::script_file());
        assert_eq!(
            arg,
            prompt::encoded_command(&prompt::bootstrap(&path)),
            "the command line must carry the bootstrap for the file just written"
        );
        let text = std::fs::read_to_string(&path).expect("the script the bootstrap names");
        assert!(
            text.contains("__footReadLine"),
            "the file the bootstrap names must hold the prompt script"
        );
        assert!(
            text.contains(&dir.join(config_file::chip_file()).display().to_string()),
            "the script must read its colours from the same scratch directory"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_prompt_the_app_cannot_write_leaves_the_shell_its_own() {
        let file = std::env::temp_dir().join(format!("foothy-test-no-dir-{}", std::process::id()));
        std::fs::write(&file, "not a directory").expect("no file");
        let on = config::Config {
            prompt: true,
            ..Default::default()
        };
        assert_eq!(
            prompt_command_in(&on, |_| false, &file.join("scratch")),
            None,
            "a scratch directory that cannot be created must not reach -EncodedCommand"
        );
        let _ = std::fs::remove_file(&file);

        let off = config::Config {
            prompt: false,
            ..Default::default()
        };
        let unused = std::env::temp_dir().join("foothy-test-prompt-off");
        assert_eq!(prompt_command_in(&off, |_| false, &unused), None);
        assert!(!unused.exists(), "prompt=off must not write a script");
    }
}
