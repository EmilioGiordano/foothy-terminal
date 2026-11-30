use std::io::Read;
use std::path::{Path, PathBuf};

use layout::{Orientation, Shape, Tree};
use serde_json::{Value, json};

use crate::config_file;

pub const FILE: &str = "session.json";
const VERSION: u64 = 1;
const MAX_BYTES: usize = 1 << 20;
/// Every pane restored is a shell started, so this bounds what a file can cost.
const MAX_PANES: usize = 128;
const MAX_NAME: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Launch {
    pub restore: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Tab {
    pub name: Option<String>,
    pub shape: Shape,
    /// One per leaf of `shape`, in leaf order.
    pub dirs: Vec<Option<PathBuf>>,
    pub focus: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Session {
    pub tabs: Vec<Tab>,
    pub active: usize,
}

const ROW: &str = "row";
const COLUMN: &str = "column";

fn node_json(shape: &Shape, dirs: &mut impl Iterator<Item = Option<String>>) -> Value {
    match shape {
        Shape::Leaf => json!({ "cwd": dirs.next().flatten() }),
        Shape::Branch {
            orientation,
            children,
            flex,
        } => {
            let axis = match orientation {
                Orientation::Horizontal => ROW,
                Orientation::Vertical => COLUMN,
            };
            let children: Vec<Value> = children.iter().map(|c| node_json(c, dirs)).collect();
            json!({ "axis": axis, "flex": flex, "children": children })
        }
    }
}

fn node(
    value: &Value,
    dirs: &mut Vec<Option<PathBuf>>,
    budget: &mut usize,
) -> Result<Shape, String> {
    if !value.is_object() {
        return Err("has a pane that is not an object".to_string());
    }
    let Some(children) = value.get("children") else {
        *budget = budget
            .checked_sub(1)
            .ok_or_else(|| format!("has more than {MAX_PANES} panes"))?;
        dirs.push(value.get("cwd").and_then(Value::as_str).map(PathBuf::from));
        return Ok(Shape::Leaf);
    };
    let children = children
        .as_array()
        .ok_or("has a split whose children are not a list")?;
    let orientation = match value.get("axis").and_then(Value::as_str) {
        Some(ROW) => Orientation::Horizontal,
        Some(COLUMN) => Orientation::Vertical,
        _ => return Err("has a split that is neither a row nor a column".to_string()),
    };
    let flex = value
        .get("flex")
        .and_then(Value::as_array)
        .map(|shares| {
            shares
                .iter()
                .map(|share| share.as_f64().map_or(f32::NAN, |share| share as f32))
                .collect()
        })
        .unwrap_or_default();
    let children = children
        .iter()
        .map(|child| node(child, dirs, budget))
        .collect::<Result<_, _>>()?;
    Ok(Shape::Branch {
        orientation,
        children,
        flex,
    })
}

fn index(value: Option<&Value>, len: usize) -> usize {
    value
        .and_then(Value::as_u64)
        .and_then(|i| usize::try_from(i).ok())
        .filter(|i| *i < len)
        .unwrap_or(0)
}

fn name(value: Option<&Value>) -> Option<String> {
    let name = value?.as_str()?.trim();
    let sound =
        !name.is_empty() && name.chars().count() <= MAX_NAME && !name.chars().any(char::is_control);
    sound.then(|| name.to_string())
}

fn tab(value: &Value, budget: &mut usize) -> Result<Tab, String> {
    let tree = value.get("tree").ok_or("has a tab with no tree")?;
    let mut dirs = Vec::new();
    let shape = node(tree, &mut dirs, budget)?;
    let (tree, _) = Tree::from_shape(&shape).ok_or("has a tab whose tree cannot be rebuilt")?;
    Ok(Tab {
        name: name(value.get("name")),
        shape: tree.to_shape(),
        focus: index(value.get("focus"), dirs.len()),
        dirs,
    })
}

impl Session {
    pub fn to_json(&self) -> String {
        let tabs: Vec<Value> = self
            .tabs
            .iter()
            .map(|tab| {
                let mut dirs = tab
                    .dirs
                    .iter()
                    .map(|dir| dir.as_deref().and_then(Path::to_str).map(str::to_string));
                json!({
                    "name": tab.name,
                    "focus": tab.focus,
                    "tree": node_json(&tab.shape, &mut dirs),
                })
            })
            .collect();
        let root = json!({ "version": VERSION, "active": self.active, "tabs": tabs });
        format!("{root:#}\n")
    }

    /// The error completes the sentence "session.json ...".
    pub fn parse(text: &str) -> Result<Self, String> {
        let root: Value =
            serde_json::from_str(text).map_err(|e| format!("is not valid JSON ({e})"))?;
        match root.get("version") {
            Some(version) if version.as_u64() == Some(VERSION) => {}
            Some(version) => {
                return Err(format!(
                    "is version {version}, and this build reads version {VERSION}"
                ));
            }
            None => return Err("has no version".to_string()),
        }
        let tabs = root
            .get("tabs")
            .and_then(Value::as_array)
            .filter(|tabs| !tabs.is_empty())
            .ok_or("has no tabs")?;
        let mut budget = MAX_PANES;
        let tabs = tabs
            .iter()
            .map(|value| tab(value, &mut budget))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self {
            active: index(root.get("active"), tabs.len()),
            tabs,
        })
    }
}

pub fn read_in(dir: &Path) -> Result<Option<String>, String> {
    let unreadable = |e: std::io::Error| format!("could not be read ({e})");
    let file = match std::fs::File::open(dir.join(FILE)) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(unreadable(e)),
    };
    let mut bytes = Vec::new();
    file.take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(unreadable)?;
    if bytes.len() > MAX_BYTES {
        return Err(format!("is larger than {MAX_BYTES} bytes"));
    }
    String::from_utf8(bytes)
        .map(Some)
        .map_err(|_| "is not UTF-8 text".to_string())
}

pub fn read() -> Result<Option<String>, String> {
    match config_file::dir() {
        Some(dir) => read_in(&dir),
        None => Ok(None),
    }
}

pub fn save_in(dir: &Path, session: &Session) -> std::io::Result<()> {
    config_file::write_replacing(dir, FILE, &session.to_json())
}

pub fn save(session: &Session) -> std::io::Result<()> {
    let dir = config_file::dir()
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "APPDATA is not set"))?;
    save_in(&dir, session)
}

/// `Ok(None)` is a start with nothing to restore; `Err` is one that had a file
/// and could not use it. Neither writes, so a file that was refused is kept.
pub fn load(
    launch: Launch,
    enabled: bool,
    read: impl FnOnce() -> Result<Option<String>, String>,
) -> Result<Option<Session>, String> {
    if !(launch.restore && enabled) {
        return Ok(None);
    }
    match read()? {
        Some(text) => Session::parse(&text).map(Some),
        None => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Orientation::{Horizontal, Vertical};

    const RESTORE: Launch = Launch { restore: true };

    fn branch(orientation: Orientation, children: Vec<Shape>, flex: &[f32]) -> Shape {
        Shape::Branch {
            orientation,
            children,
            flex: flex.to_vec(),
        }
    }

    fn dir(path: &str) -> Option<PathBuf> {
        Some(PathBuf::from(path))
    }

    fn lone(path: &str) -> Tab {
        Tab {
            name: None,
            shape: Shape::Leaf,
            dirs: vec![dir(path)],
            focus: 0,
        }
    }

    fn three_tabs() -> Session {
        Session {
            tabs: vec![
                lone(r"C:\Users\ana"),
                Tab {
                    name: Some("build \"all\" \\ ñ 中".to_string()),
                    shape: branch(
                        Horizontal,
                        vec![
                            Shape::Leaf,
                            branch(Vertical, vec![Shape::Leaf, Shape::Leaf], &[0.75, 0.25]),
                        ],
                        &[0.25, 0.75],
                    ),
                    dirs: vec![dir(r"D:\my work\ñandú"), None, dir(r"C:\")],
                    focus: 2,
                },
                Tab {
                    name: Some("logs".to_string()),
                    shape: branch(Vertical, vec![Shape::Leaf, Shape::Leaf], &[0.5, 0.5]),
                    dirs: vec![None, dir(r"E:\logs")],
                    focus: 1,
                },
            ],
            active: 1,
        }
    }

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("foothy-session-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn refusal(text: &str) -> String {
        match Session::parse(text) {
            Ok(session) => panic!("{text:?} was read as {session:?}"),
            Err(why) => why,
        }
    }

    fn with_tree(tree: &str) -> String {
        format!(r#"{{"version":1,"tabs":[{{"tree":{tree}}}]}}"#)
    }

    #[test]
    fn a_session_comes_back_from_its_own_text_unchanged() {
        let session = three_tabs();
        let text = session.to_json();
        assert_eq!(Session::parse(&text), Ok(session.clone()));
        assert_eq!(
            Session::parse(&text).unwrap().to_json(),
            text,
            "a second save must not drift"
        );

        let one = Session {
            tabs: vec![lone(r"C:\one")],
            active: 0,
        };
        assert_eq!(Session::parse(&one.to_json()), Ok(one));
    }

    #[test]
    fn a_tree_that_was_dragged_comes_back_with_every_pane_where_it_was() {
        let area = layout::Rect::new(0.0, 0.0, 1000.0, 600.0);
        let mut tree = Tree::new();
        let right = tree.split(0, Horizontal).unwrap();
        tree.split(right, Vertical).unwrap();
        for (x, y, delta) in [(500.0, 100.0, -137.0), (700.0, 300.0, 71.0)] {
            let divider = tree.divider_at(x, y, area, 8.0).expect("a divider");
            assert!(tree.drag_divider(divider.id, delta, area));
        }
        let session = Session {
            tabs: vec![Tab {
                name: None,
                shape: tree.to_shape(),
                dirs: vec![dir(r"C:\a"), dir(r"C:\b"), dir(r"C:\c")],
                focus: 1,
            }],
            active: 0,
        };

        let back = Session::parse(&session.to_json()).unwrap();
        assert_eq!(back.tabs[0].dirs, session.tabs[0].dirs);
        let (rebuilt, panes) = Tree::from_shape(&back.tabs[0].shape).unwrap();
        let (was, now) = (tree.layout(area), rebuilt.layout(area));
        for (old, new) in tree.panes().iter().zip(&panes) {
            let (a, b) = (was[old], now[new]);
            for (got, want) in [(b.x, a.x), (b.y, a.y), (b.w, a.w), (b.h, a.h)] {
                assert!((got - want).abs() < 0.01, "{b:?} was {a:?}");
            }
        }
        assert!((now[&panes[0]].w - 363.0).abs() < 0.01, "the drag was lost");
    }

    #[test]
    fn a_version_1_file_reads_the_way_it_was_written() {
        let text = r#"{
            "version": 1,
            "active": 1,
            "tabs": [
                { "name": null, "focus": 0, "tree": { "cwd": "C:\\Users\\ana" } },
                {
                    "name": "build",
                    "focus": 2,
                    "tree": {
                        "axis": "row",
                        "flex": [0.25, 0.75],
                        "children": [
                            { "cwd": "D:\\work" },
                            {
                                "axis": "column",
                                "flex": [0.5, 0.5],
                                "children": [{ "cwd": null }, { "cwd": "E:\\logs" }]
                            }
                        ]
                    }
                }
            ]
        }"#;
        let want = Session {
            tabs: vec![
                lone(r"C:\Users\ana"),
                Tab {
                    name: Some("build".to_string()),
                    shape: branch(
                        Horizontal,
                        vec![
                            Shape::Leaf,
                            branch(Vertical, vec![Shape::Leaf, Shape::Leaf], &[0.5, 0.5]),
                        ],
                        &[0.25, 0.75],
                    ),
                    dirs: vec![dir(r"D:\work"), None, dir(r"E:\logs")],
                    focus: 2,
                },
            ],
            active: 1,
        };
        assert_eq!(Session::parse(text), Ok(want.clone()));

        let written: Value = serde_json::from_str(&want.to_json()).unwrap();
        let golden: Value = serde_json::from_str(text).unwrap();
        assert_eq!(written, golden, "what is written is no longer version 1");
    }

    #[test]
    fn text_that_is_not_a_session_is_refused_and_says_why() {
        for text in ["", "   ", "{", "nonsense", "\u{feff}{}", "{\"version\":1,"] {
            let why = refusal(text);
            assert!(why.contains("not valid JSON"), "{text:?}: {why}");
        }
        for text in ["null", "[]", "42", "\"session\"", "{}", "{\"tabs\":[]}"] {
            assert_eq!(refusal(text), "has no version", "{text:?}");
        }
        for text in [
            r#"{"version":1}"#,
            r#"{"version":1,"tabs":[]}"#,
            r#"{"version":1,"tabs":{}}"#,
            r#"{"version":1,"tabs":"all"}"#,
        ] {
            assert_eq!(refusal(text), "has no tabs", "{text:?}");
        }
        for text in [
            r#"{"version":1,"tabs":[{}]}"#,
            r#"{"version":1,"tabs":[7]}"#,
            r#"{"version":1,"tabs":[{"tree":{}},{"name":"no tree"}]}"#,
        ] {
            assert_eq!(refusal(text), "has a tab with no tree", "{text:?}");
        }
    }

    #[test]
    fn a_file_cut_short_anywhere_is_refused() {
        let whole = three_tabs().to_json();
        let whole = whole.trim_end();
        assert!(Session::parse(whole).is_ok());
        for end in (0..whole.len()).filter(|end| whole.is_char_boundary(*end)) {
            assert!(
                Session::parse(&whole[..end]).is_err(),
                "the first {end} bytes were read as a session"
            );
        }
    }

    #[test]
    fn only_version_1_is_read() {
        let of = |version: &str| format!(r#"{{"version":{version},"tabs":[{{"tree":{{}}}}]}}"#);
        assert!(Session::parse(&of("1")).is_ok());
        for version in ["0", "2", "99", "-1", "1.5", "\"1\"", "null", "[1]", "true"] {
            let why = refusal(&of(version));
            assert!(
                why.contains(&format!("is version {version}")) && why.contains("reads version 1"),
                "{version}: {why}"
            );
        }
    }

    #[test]
    fn what_a_file_leaves_out_or_gets_wrong_about_focus_falls_back_to_the_first() {
        let two = |extra: &str, tab: &str| {
            format!(
                r#"{{"version":1{extra},"tabs":[{{"tree":{{}}}},{{"tree":{{"axis":"row","children":[{{}},{{}},{{}}]}}{tab}}}]}}"#
            )
        };
        let read = |extra: &str, tab: &str| {
            let session = Session::parse(&two(extra, tab)).unwrap();
            assert_eq!(session.tabs.len(), 2);
            (session.active, session.tabs[1].focus)
        };
        assert_eq!(read("", ""), (0, 0));
        assert_eq!(read(r#","active":1"#, r#","focus":2"#), (1, 2));
        assert_eq!(read(r#","active":2"#, r#","focus":3"#), (0, 0));
        assert_eq!(read(r#","active":-1"#, r#","focus":-1"#), (0, 0));
        assert_eq!(read(r#","active":"1""#, r#","focus":"2""#), (0, 0));
        assert_eq!(read(r#","active":1.5"#, r#","focus":null"#), (0, 0));
        assert_eq!(
            read(
                r#","active":18446744073709551615"#,
                r#","focus":99999999999999999999"#
            ),
            (0, 0)
        );
    }

    #[test]
    fn a_name_is_kept_only_when_it_could_have_been_typed() {
        let named = |name: &str| {
            let text = format!(r#"{{"version":1,"tabs":[{{"name":{name},"tree":{{}}}}]}}"#);
            Session::parse(&text).unwrap().tabs.remove(0).name
        };
        assert_eq!(named("\"build\""), Some("build".to_string()));
        assert_eq!(named("\"  my build \""), Some("my build".to_string()));
        assert_eq!(named("\"ñandú 中\""), Some("ñandú 中".to_string()));
        for unusable in [
            "\"\"",
            "\"   \"",
            "null",
            "7",
            "[\"build\"]",
            "\"two\\nlines\"",
            "\"bell\\u0007\"",
            "\"esc\\u001b[31m\"",
        ] {
            assert_eq!(named(unusable), None, "{unusable}");
        }
        let long = |chars: usize| format!("\"{}\"", "ñ".repeat(chars));
        assert_eq!(named(&long(MAX_NAME)), Some("ñ".repeat(MAX_NAME)));
        assert_eq!(named(&long(MAX_NAME + 1)), None);
    }

    #[test]
    fn a_directory_is_kept_as_written_and_anything_else_is_none() {
        let read = |tree: &str| {
            Session::parse(&with_tree(tree))
                .unwrap()
                .tabs
                .remove(0)
                .dirs
        };
        assert_eq!(read(r#"{"cwd":"C:\\work dir"}"#), [dir(r"C:\work dir")]);
        assert_eq!(
            read(r#"{"cwd":"\\\\server\\share"}"#),
            [dir(r"\\server\share")]
        );
        assert_eq!(read(r#"{"cwd":""}"#), [dir("")]);
        for none in [
            r#"{}"#,
            r#"{"cwd":null}"#,
            r#"{"cwd":7}"#,
            r#"{"cwd":["C:\\"]}"#,
        ] {
            assert_eq!(read(none), [None], "{none}");
        }
    }

    #[test]
    fn a_tree_that_is_not_a_tree_is_refused() {
        for (tree, why) in [
            ("7", "has a pane that is not an object"),
            ("null", "has a pane that is not an object"),
            ("[]", "has a pane that is not an object"),
            ("\"C:\\\\work\"", "has a pane that is not an object"),
            (
                r#"{"axis":"row","children":[{},7]}"#,
                "has a pane that is not an object",
            ),
            (
                r#"{"axis":"row","children":{}}"#,
                "has a split whose children are not a list",
            ),
            (
                r#"{"axis":"row","children":null}"#,
                "has a split whose children are not a list",
            ),
            (
                r#"{"children":[{},{}]}"#,
                "has a split that is neither a row nor a column",
            ),
            (
                r#"{"axis":"diagonal","children":[{},{}]}"#,
                "has a split that is neither a row nor a column",
            ),
            (
                r#"{"axis":7,"children":[{},{}]}"#,
                "has a split that is neither a row nor a column",
            ),
            (
                r#"{"axis":"row","children":[]}"#,
                "has a tab whose tree cannot be rebuilt",
            ),
            (
                r#"{"axis":"row","children":[{},{"axis":"column","children":[]}]}"#,
                "has a tab whose tree cannot be rebuilt",
            ),
        ] {
            assert_eq!(refusal(&with_tree(tree)), why, "{tree}");
        }
    }

    #[test]
    fn shares_a_file_gets_wrong_are_repaired_and_the_tab_is_kept() {
        let shares = |flex: &str| {
            let tree = format!(r#"{{"axis":"row"{flex},"children":[{{}},{{}}]}}"#);
            match Session::parse(&with_tree(&tree))
                .unwrap()
                .tabs
                .remove(0)
                .shape
            {
                Shape::Branch { flex, .. } => flex,
                Shape::Leaf => panic!("{tree} became one pane"),
            }
        };
        assert_eq!(shares(r#","flex":[0.25,0.75]"#), [0.25, 0.75]);
        assert_eq!(shares(r#","flex":[1,3]"#), [0.25, 0.75]);
        for equal in [
            "",
            r#","flex":null"#,
            r#","flex":"half""#,
            r#","flex":[]"#,
            r#","flex":[1]"#,
            r#","flex":[1,1,1]"#,
            r#","flex":[0.5,"0.5"]"#,
            r#","flex":[0.5,null]"#,
            r#","flex":[-1,2]"#,
            r#","flex":[0,1]"#,
            r#","flex":[1e300,1]"#,
            r#","flex":[3e38,3e38]"#,
        ] {
            assert_eq!(shares(equal), [0.5, 0.5], "{equal}");
        }
    }

    #[test]
    fn a_tree_that_is_repaired_keeps_each_directory_with_its_pane() {
        let nested = r#"{"axis":"row","flex":[0.5,0.5],"children":[
            {"cwd":"C:\\a"},
            {"axis":"row","flex":[0.5,0.5],"children":[
                {"cwd":"C:\\b"},
                {"axis":"column","children":[{"axis":"row","children":[{"cwd":"C:\\c"}]}]}
            ]}
        ]}"#;
        let tab = Session::parse(&with_tree(nested)).unwrap().tabs.remove(0);
        assert_eq!(
            tab.shape,
            branch(
                Horizontal,
                vec![Shape::Leaf, Shape::Leaf, Shape::Leaf],
                &[0.5, 0.25, 0.25]
            )
        );
        assert_eq!(tab.dirs, [dir(r"C:\a"), dir(r"C:\b"), dir(r"C:\c")]);
    }

    #[test]
    fn nesting_too_deep_to_follow_is_refused_without_following_it() {
        let nested = |depth: usize| {
            let mut tree = "{}".to_string();
            for level in 0..depth {
                let axis = if level % 2 == 0 { ROW } else { COLUMN };
                tree = format!(r#"{{"axis":"{axis}","children":[{{}},{tree}]}}"#);
            }
            with_tree(&tree)
        };
        assert_eq!(Session::parse(&nested(8)).unwrap().tabs[0].dirs.len(), 9);
        assert_eq!(
            refusal(&nested(40)),
            "has a tab whose tree cannot be rebuilt"
        );
        assert!(refusal(&nested(500)).contains("not valid JSON"));

        let bomb = format!(
            "{}{}",
            r#"{"version":1,"tabs":[{"tree":"#,
            r#"{"axis":"row","children":["#.repeat(200_000)
        );
        assert!(refusal(&bomb).contains("not valid JSON"));
        assert!(refusal(&"[".repeat(1_000_000)).contains("not valid JSON"));
    }

    #[test]
    fn a_file_asking_for_more_shells_than_the_limit_is_refused() {
        let row = |panes: usize| {
            let panes = vec!["{}"; panes].join(",");
            format!(r#"{{"tree":{{"axis":"row","children":[{panes}]}}}}"#)
        };
        let of = |tabs: &[String]| format!(r#"{{"version":1,"tabs":[{}]}}"#, tabs.join(","));

        let full = Session::parse(&of(&[row(MAX_PANES)])).unwrap();
        assert_eq!(full.tabs[0].dirs.len(), MAX_PANES);
        let why = refusal(&of(&[row(MAX_PANES + 1)]));
        assert_eq!(why, format!("has more than {MAX_PANES} panes"));

        let split = [row(MAX_PANES - 2), row(2)];
        assert_eq!(Session::parse(&of(&split)).unwrap().tabs.len(), 2);
        let over = [row(MAX_PANES - 2), row(2), r#"{"tree":{}}"#.to_string()];
        assert_eq!(
            refusal(&of(&over)),
            format!("has more than {MAX_PANES} panes"),
            "the limit is for the whole file, not for one tab"
        );

        let lone_tabs = vec![r#"{"tree":{}}"#.to_string(); 100_000];
        assert!(Session::parse(&of(&lone_tabs)).is_err());
    }

    #[test]
    fn saving_replaces_the_file_whole_and_leaves_nothing_else_behind() {
        let dir = scratch("save");
        assert_eq!(read_in(&dir), Ok(None), "no file yet");

        save_in(&dir, &three_tabs()).unwrap();
        let first = read_in(&dir).unwrap().expect("a file");
        assert_eq!(Session::parse(&first), Ok(three_tabs()));

        let smaller = Session {
            tabs: vec![lone(r"C:\one")],
            active: 0,
        };
        save_in(&dir, &smaller).unwrap();
        let second = read_in(&dir).unwrap().expect("a file");
        assert_eq!(Session::parse(&second), Ok(smaller));

        let names: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, [FILE]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn saving_creates_the_directory_it_needs() {
        let dir = scratch("fresh").join("foothy");
        save_in(&dir, &three_tabs()).unwrap();
        assert!(dir.join(FILE).is_file());
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    #[test]
    fn a_file_that_cannot_be_used_is_refused_and_left_exactly_as_it_was() {
        let dir = scratch("refused");
        let path = dir.join(FILE);
        let huge = vec![b' '; MAX_BYTES + 1];
        let cases: [(&str, &[u8], &str); 5] = [
            ("garbage", b"{ not json", "not valid JSON"),
            (
                "a newer version",
                br#"{"version":2,"tabs":[]}"#,
                "is version 2",
            ),
            ("not text", &[0xff, 0xfe, 0x00, 0x7b], "is not UTF-8 text"),
            ("too large", &huge, "is larger than"),
            ("empty", b"", "not valid JSON"),
        ];
        for (what, bytes, why) in cases {
            std::fs::write(&path, bytes).unwrap();
            let got = load(RESTORE, true, || read_in(&dir));
            let said = got.expect_err(what);
            assert!(said.contains(why), "{what}: {said}");
            assert_eq!(std::fs::read(&path).unwrap(), bytes, "{what} was touched");
        }

        let mut at_the_limit = three_tabs().to_json();
        at_the_limit.push_str(&" ".repeat(MAX_BYTES - at_the_limit.len()));
        std::fs::write(&path, &at_the_limit).unwrap();
        assert_eq!(
            load(RESTORE, true, || read_in(&dir)),
            Ok(Some(three_tabs()))
        );

        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        let said = load(RESTORE, true, || read_in(&dir)).expect_err("a directory");
        assert!(said.contains("could not be read"), "{said}");
        assert!(path.is_dir());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_session_is_loaded_only_on_a_launch_that_restores_with_the_setting_on() {
        let text = three_tabs().to_json();
        let file = || Ok(Some(text.clone()));
        assert_eq!(load(RESTORE, true, file), Ok(Some(three_tabs())));

        let never = || -> Result<Option<String>, String> { panic!("the file was read") };
        let fresh = Launch { restore: false };
        assert_eq!(load(fresh, true, never), Ok(None));
        assert_eq!(load(RESTORE, false, never), Ok(None));
        assert_eq!(load(fresh, false, never), Ok(None));

        assert_eq!(load(RESTORE, true, || Ok(None)), Ok(None), "no file");
        assert_eq!(
            load(RESTORE, true, || Err(
                "could not be read (denied)".to_string()
            )),
            Err("could not be read (denied)".to_string())
        );
        assert_eq!(
            load(RESTORE, true, || Ok(Some("{}".to_string()))),
            Err("has no version".to_string())
        );
    }
}
