use std::io::Read;
use std::path::{Path, PathBuf};

use layout::{Orientation, Shape, Tree};
use serde_json::{Value, json};

use crate::agent::{self, Saved};
use crate::config_file;

pub const FILE: &str = "session.json";
const VERSION: u64 = 1;
pub(super) const MAX_BYTES: usize = 1 << 20;
/// Every pane restored is a shell started, so this bounds what a file can cost.
const MAX_PANES: usize = 128;
const MAX_NAME: usize = 256;

/// Both strings complete the sentence "session.json ...".
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    Unreadable(String),
    Unusable(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Tab {
    pub name: Option<String>,
    pub shape: Shape,
    /// One per leaf of `shape`, in leaf order.
    pub dirs: Vec<Option<PathBuf>>,
    /// One per entry of `dirs`, in the same order.
    pub agents: Vec<Option<Saved>>,
    pub focus: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Session {
    pub tabs: Vec<Tab>,
    pub active: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Salvaged {
    pub session: Session,
    pub dropped: usize,
}

const ROW: &str = "row";
const COLUMN: &str = "column";

/// `agent` and `session` are left out when there is nothing to say, so a build
/// that does not know them reads the file it would have written.
fn leaf_json(cwd: Option<String>, agent: Option<&Saved>) -> Value {
    let mut leaf = json!({ "cwd": cwd });
    if let Some(saved) = agent {
        leaf["agent"] = json!(saved.agent.key());
        if let Some(id) = saved.id.as_deref().and_then(agent::session_id) {
            leaf["session"] = json!(id);
        }
    }
    leaf
}

fn node_json(shape: &Shape, leaves: &mut impl Iterator<Item = Value>) -> Value {
    match shape {
        Shape::Leaf => leaves.next().unwrap_or_else(|| leaf_json(None, None)),
        Shape::Branch {
            orientation,
            children,
            flex,
        } => {
            let axis = match orientation {
                Orientation::Horizontal => ROW,
                Orientation::Vertical => COLUMN,
            };
            let children: Vec<Value> = children.iter().map(|c| node_json(c, leaves)).collect();
            json!({ "axis": axis, "flex": flex, "children": children })
        }
    }
}

/// A field this build cannot make sense of costs the agent and nothing else:
/// the pane still comes back in its own directory.
fn agent(value: &Value) -> Option<Saved> {
    let agent = agent::Agent::from_key(value.get("agent")?.as_str()?)?;
    let id = value
        .get("session")
        .and_then(Value::as_str)
        .and_then(agent::session_id)
        .map(str::to_string);
    Some(Saved { agent, id })
}

fn node(value: &Value, leaves: &mut Leaves, budget: &mut usize) -> Result<Shape, String> {
    if !value.is_object() {
        return Err("has a pane that is not an object".to_string());
    }
    let Some(children) = value.get("children") else {
        *budget = budget
            .checked_sub(1)
            .ok_or_else(|| format!("has more than {MAX_PANES} panes"))?;
        leaves
            .dirs
            .push(value.get("cwd").and_then(Value::as_str).map(PathBuf::from));
        leaves.agents.push(agent(value));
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
        .map(|child| node(child, leaves, budget))
        .collect::<Result<_, _>>()?;
    Ok(Shape::Branch {
        orientation,
        children,
        flex,
    })
}

/// `kept` holds the original index of each survivor, in order. A tab that was
/// dropped hands the focus to the one that took its place.
pub(super) fn active_after(wanted: usize, kept: &[usize]) -> usize {
    let at = kept.iter().filter(|was| **was < wanted).count();
    at.min(kept.len().saturating_sub(1))
}

fn index(value: Option<&Value>, len: usize) -> usize {
    value
        .and_then(Value::as_u64)
        .and_then(|i| usize::try_from(i).ok())
        .filter(|i| *i < len)
        .unwrap_or(0)
}

/// Unicode category Cf. The name goes verbatim into a Win32 MessageBox, which
/// applies bidi, so an override or an isolate can turn the question backwards.
const FORMAT: [(char, char); 20] = [
    ('\u{00ad}', '\u{00ad}'),
    ('\u{0600}', '\u{0605}'),
    ('\u{061c}', '\u{061c}'),
    ('\u{06dd}', '\u{06dd}'),
    ('\u{070f}', '\u{070f}'),
    ('\u{0890}', '\u{0891}'),
    ('\u{08e2}', '\u{08e2}'),
    ('\u{180e}', '\u{180e}'),
    ('\u{200b}', '\u{200f}'),
    ('\u{202a}', '\u{202e}'),
    ('\u{2060}', '\u{206f}'),
    ('\u{feff}', '\u{feff}'),
    ('\u{fff9}', '\u{fffb}'),
    ('\u{110bd}', '\u{110bd}'),
    ('\u{110cd}', '\u{110cd}'),
    ('\u{13430}', '\u{1343f}'),
    ('\u{1bca0}', '\u{1bca3}'),
    ('\u{1d173}', '\u{1d17a}'),
    ('\u{e0001}', '\u{e0001}'),
    ('\u{e0020}', '\u{e007f}'),
];

fn unprintable(c: char) -> bool {
    c.is_control() || FORMAT.iter().any(|(low, high)| (*low..=*high).contains(&c))
}

fn name(value: Option<&Value>) -> Option<String> {
    let name = value?.as_str()?.trim();
    let sound =
        !name.is_empty() && name.chars().count() <= MAX_NAME && !name.chars().any(unprintable);
    sound.then(|| name.to_string())
}

#[derive(Default)]
struct Leaves {
    dirs: Vec<Option<PathBuf>>,
    agents: Vec<Option<Saved>>,
}

fn tab(value: &Value, budget: &mut usize) -> Result<Tab, String> {
    let tree = value.get("tree").ok_or("has a tab with no tree")?;
    let mut leaves = Leaves::default();
    let shape = node(tree, &mut leaves, budget)?;
    let (tree, _) = Tree::from_shape(&shape).ok_or("has a tab whose tree cannot be rebuilt")?;
    Ok(Tab {
        name: name(value.get("name")),
        shape: tree.to_shape(),
        focus: index(value.get("focus"), leaves.dirs.len()),
        dirs: leaves.dirs,
        agents: leaves.agents,
    })
}

impl Session {
    pub fn to_json(&self) -> String {
        let tabs: Vec<Value> = self
            .tabs
            .iter()
            .map(|tab| {
                let mut leaves = tab.dirs.iter().enumerate().map(|(at, dir)| {
                    leaf_json(
                        dir.as_deref().and_then(Path::to_str).map(str::to_string),
                        tab.agents.get(at).and_then(Option::as_ref),
                    )
                });
                json!({
                    "name": tab.name,
                    "focus": tab.focus,
                    "tree": node_json(&tab.shape, &mut leaves),
                })
            })
            .collect();
        let root = json!({ "version": VERSION, "active": self.active, "tabs": tabs });
        format!("{root:#}\n")
    }

    /// A tab that cannot be read is dropped and the rest are kept; the error
    /// is for a file no tab survives, and completes the sentence
    /// "session.json ...".
    pub fn parse(text: &str) -> Result<Salvaged, String> {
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
        let values = root
            .get("tabs")
            .and_then(Value::as_array)
            .filter(|tabs| !tabs.is_empty())
            .ok_or("has no tabs")?;
        let mut budget = MAX_PANES;
        let mut tabs = Vec::new();
        let mut kept = Vec::new();
        let mut why = None;
        for (at, value) in values.iter().enumerate() {
            match tab(value, &mut budget) {
                Ok(tab) => {
                    kept.push(at);
                    tabs.push(tab);
                }
                Err(said) => {
                    why.get_or_insert(said);
                }
            }
        }
        if tabs.is_empty() {
            return Err(why.unwrap_or_else(|| "has no tabs".to_string()));
        }
        let wanted = index(root.get("active"), values.len());
        Ok(Salvaged {
            dropped: values.len() - tabs.len(),
            session: Self {
                active: active_after(wanted, &kept),
                tabs,
            },
        })
    }
}

pub fn read_in(dir: &Path) -> Result<Option<String>, Refusal> {
    let unreadable = |e: std::io::Error| Refusal::Unreadable(format!("could not be read ({e})"));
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
        return Err(Refusal::Unusable(format!(
            "is larger than {MAX_BYTES} bytes"
        )));
    }
    String::from_utf8(bytes)
        .map(Some)
        .map_err(|_| Refusal::Unusable("is not UTF-8 text".to_string()))
}

pub fn save_in(dir: &Path, session: &Session) -> std::io::Result<()> {
    config_file::write_replacing(dir, FILE, &session.to_json())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::fixture::{branch, dir, lone, scratch, three_tabs};
    use Orientation::{Horizontal, Vertical};

    fn parsed(text: &str) -> Result<Session, String> {
        Session::parse(text).map(|salvaged| salvaged.session)
    }

    fn refusal(text: &str) -> String {
        match parsed(text) {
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
        assert_eq!(parsed(&text), Ok(session.clone()));
        assert_eq!(
            parsed(&text).unwrap().to_json(),
            text,
            "a second save must not drift"
        );

        let one = Session {
            tabs: vec![lone(r"C:\one")],
            active: 0,
        };
        assert_eq!(parsed(&one.to_json()), Ok(one));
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
                agents: vec![None, None, None],
                focus: 1,
            }],
            active: 0,
        };

        let back = parsed(&session.to_json()).unwrap();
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
                    agents: vec![None, None, None],
                    focus: 2,
                },
            ],
            active: 1,
        };
        assert_eq!(parsed(text), Ok(want.clone()));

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
            r#"{"version":1,"tabs":[{"name":"no tree"},{"also":"no tree"}]}"#,
        ] {
            assert_eq!(refusal(text), "has a tab with no tree", "{text:?}");
        }
    }

    #[test]
    fn a_tab_that_cannot_be_read_costs_that_tab_and_not_the_file() {
        let of =
            |tabs: &str| Session::parse(&format!(r#"{{"version":1,"tabs":[{tabs}]}}"#)).unwrap();
        let good = r#"{"name":"keep","tree":{"cwd":"C:\\a"}}"#;
        let broken = r#"{"name":"lose"}"#;

        let one_bad = of(&format!("{good},{broken},{good}"));
        assert_eq!(one_bad.dropped, 1);
        assert_eq!(one_bad.session.tabs.len(), 2);
        for tab in &one_bad.session.tabs {
            assert_eq!(tab.name.as_deref(), Some("keep"));
            assert_eq!(tab.dirs, [dir(r"C:\a")]);
        }

        let kept = of(&format!("{broken},{good},{broken}"));
        assert_eq!((kept.dropped, kept.session.tabs.len()), (2, 1));
    }

    #[test]
    fn the_tab_that_was_on_screen_keeps_the_focus_when_another_is_dropped() {
        let of = |tabs: &str, active: usize| {
            let text = format!(r#"{{"version":1,"active":{active},"tabs":[{tabs}]}}"#);
            Session::parse(&text).unwrap().session
        };
        let good = r#"{"tree":{}}"#;
        let bad = r#"{}"#;
        let named = |name: &str| format!(r#"{{"name":"{name}","tree":{{}}}}"#);

        let tabs = format!("{bad},{},{bad},{}", named("second"), named("fourth"));
        let names = |active: usize| {
            let session = of(&tabs, active);
            let at = session.active;
            session.tabs[at].name.clone().unwrap()
        };
        assert_eq!(names(1), "second", "the active tab survived");
        assert_eq!(names(3), "fourth", "the active tab survived");
        assert_eq!(names(0), "second", "a dropped tab hands the focus on");
        assert_eq!(names(2), "fourth", "a dropped tab hands the focus on");

        let trailing = format!("{},{bad},{bad}", named("only"));
        assert_eq!(of(&trailing, 2).active, 0, "clamped to what is left");
        assert_eq!(of(&format!("{good},{good}"), 1).active, 1);
    }

    #[test]
    fn a_file_cut_short_anywhere_is_refused() {
        let whole = three_tabs().to_json();
        let whole = whole.trim_end();
        assert!(parsed(whole).is_ok());
        for end in (0..whole.len()).filter(|end| whole.is_char_boundary(*end)) {
            assert!(
                parsed(&whole[..end]).is_err(),
                "the first {end} bytes were read as a session"
            );
        }
    }

    #[test]
    fn only_version_1_is_read() {
        let of = |version: &str| format!(r#"{{"version":{version},"tabs":[{{"tree":{{}}}}]}}"#);
        assert!(parsed(&of("1")).is_ok());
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
            let session = parsed(&two(extra, tab)).unwrap();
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
            parsed(&text).unwrap().tabs.remove(0).name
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
            "\"are\\u202eyes evil\"",
            "\"iso\\u2066late\"",
            "\"pop\\u2069\"",
            "\"zero\\u200bwidth\"",
            "\"soft\\u00adhyphen\"",
            "\"bom\\ufeff\"",
            "\"tag\\udb40\\udc41\"",
        ] {
            assert_eq!(named(unusable), None, "{unusable}");
        }
        assert_eq!(
            named("\"two\\u00a0words\""),
            Some("two\u{a0}words".to_string()),
            "a no-break space is a space a keyboard can produce"
        );
        assert_eq!(named("\"\\u00a0\""), None, "nothing but spaces");
        let long = |chars: usize| format!("\"{}\"", "ñ".repeat(chars));
        assert_eq!(named(&long(MAX_NAME)), Some("ñ".repeat(MAX_NAME)));
        assert_eq!(named(&long(MAX_NAME + 1)), None);
    }

    #[test]
    fn a_directory_is_kept_as_written_and_anything_else_is_none() {
        let read = |tree: &str| parsed(&with_tree(tree)).unwrap().tabs.remove(0).dirs;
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

    const ID: &str = "91d8dce8-4bf0-4390-b4f1-c6dac4301076";

    fn with_leaf(leaf: &str) -> String {
        format!(r#"{{"version":1,"tabs":[{{"tree":{{{leaf}}}}}]}}"#)
    }

    fn read_leaf(leaf: &str) -> (Vec<Option<PathBuf>>, Vec<Option<Saved>>) {
        let tab = parsed(&with_leaf(leaf)).unwrap().tabs.remove(0);
        (tab.dirs, tab.agents)
    }

    fn running(agent: agent::Agent, id: Option<&str>) -> Vec<Option<Saved>> {
        vec![Some(Saved {
            agent,
            id: id.map(str::to_string),
        })]
    }

    #[test]
    fn an_agent_and_its_session_come_back_from_the_file_with_the_pane() {
        let tab = Tab {
            name: None,
            shape: branch(Horizontal, vec![Shape::Leaf, Shape::Leaf], &[0.5, 0.5]),
            dirs: vec![dir(r"C:\a"), dir(r"C:\b")],
            agents: vec![
                Some(Saved {
                    agent: agent::Agent::Claude,
                    id: Some(ID.to_string()),
                }),
                Some(Saved {
                    agent: agent::Agent::Codex,
                    id: None,
                }),
            ],
            focus: 0,
        };
        let session = Session {
            tabs: vec![tab],
            active: 0,
        };
        let text = session.to_json();
        assert!(text.contains(ID), "the id was not written: {text}");
        assert_eq!(parsed(&text), Ok(session.clone()));
        assert_eq!(
            parsed(&text).unwrap().to_json(),
            text,
            "a second save drifted"
        );
    }

    #[test]
    fn a_pane_with_no_agent_writes_no_agent_field_at_all() {
        let text = three_tabs().to_json();
        assert!(!text.contains("agent"), "{text}");
        assert!(!text.contains("session\""), "{text}");
    }

    #[test]
    fn an_agent_field_that_is_damaged_costs_the_agent_and_not_the_pane() {
        assert_eq!(
            read_leaf(&format!(
                r#""cwd":"C:\\a","agent":"claude","session":"{ID}""#
            )),
            (vec![dir(r"C:\a")], running(agent::Agent::Claude, Some(ID)))
        );
        for session in [
            "\"\"",
            "null",
            "7",
            "\"--last\"",
            "\"x; shutdown /s\"",
            "\"91D8DCE8-4BF0-4390-B4F1-C6DAC4301076\"",
            &format!("\"{ID} \""),
            &format!("[\"{ID}\"]"),
        ] {
            let leaf = format!(r#""cwd":"C:\\a","agent":"claude","session":{session}"#);
            assert_eq!(
                read_leaf(&leaf),
                (vec![dir(r"C:\a")], running(agent::Agent::Claude, None)),
                "{session}"
            );
        }
        for name in [
            "\"\"",
            "null",
            "7",
            "\"Claude\"",
            "\"gemini\"",
            "\"claude.exe\"",
            "\" claude\"",
            "[\"claude\"]",
            "{\"name\":\"claude\"}",
        ] {
            let leaf = format!(r#""cwd":"C:\\a","agent":{name},"session":"{ID}""#);
            assert_eq!(read_leaf(&leaf), (vec![dir(r"C:\a")], vec![None]), "{name}");
        }
        assert_eq!(
            read_leaf(&format!(r#""agent":"claude","session":"{ID}""#)),
            (vec![None], running(agent::Agent::Claude, Some(ID))),
            "an agent with no directory"
        );
        assert_eq!(
            read_leaf(r#""cwd":"C:\\a","session":"not-a-uuid""#),
            (vec![dir(r"C:\a")], vec![None]),
            "a session with no agent names nothing to resume"
        );
    }

    #[test]
    fn an_id_a_file_got_wrong_is_never_written_back() {
        let tab = Tab {
            agents: vec![Some(Saved {
                agent: agent::Agent::Claude,
                id: Some("x; shutdown /s".to_string()),
            })],
            ..lone(r"C:\a")
        };
        let text = Session {
            tabs: vec![tab],
            active: 0,
        }
        .to_json();
        assert!(!text.contains("shutdown"), "{text}");
        assert!(text.contains("\"agent\": \"claude\""), "{text}");
    }

    #[test]
    fn every_leaf_keeps_the_agent_of_its_own_pane() {
        let tree = r#"{"axis":"row","children":[
            {"cwd":"C:\\a","agent":"claude","session":"91d8dce8-4bf0-4390-b4f1-c6dac4301076"},
            {"axis":"column","children":[
                {"cwd":"C:\\b"},
                {"cwd":"C:\\c","agent":"agy"}
            ]}
        ]}"#;
        let tab = parsed(&with_tree(tree)).unwrap().tabs.remove(0);
        assert_eq!(tab.dirs, [dir(r"C:\a"), dir(r"C:\b"), dir(r"C:\c")]);
        assert_eq!(
            tab.agents,
            [
                Some(Saved {
                    agent: agent::Agent::Claude,
                    id: Some(ID.to_string())
                }),
                None,
                Some(Saved {
                    agent: agent::Agent::Agy,
                    id: None
                }),
            ]
        );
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
            match parsed(&with_tree(&tree)).unwrap().tabs.remove(0).shape {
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
        let tab = parsed(&with_tree(nested)).unwrap().tabs.remove(0);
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
        assert_eq!(parsed(&nested(8)).unwrap().tabs[0].dirs.len(), 9);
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
    fn no_more_shells_start_than_the_limit_allows() {
        let row = |panes: usize| {
            let panes = vec!["{}"; panes].join(",");
            format!(r#"{{"tree":{{"axis":"row","children":[{panes}]}}}}"#)
        };
        let of = |tabs: &[String]| format!(r#"{{"version":1,"tabs":[{}]}}"#, tabs.join(","));

        let full = parsed(&of(&[row(MAX_PANES)])).unwrap();
        assert_eq!(full.tabs[0].dirs.len(), MAX_PANES);
        let why = refusal(&of(&[row(MAX_PANES + 1)]));
        assert_eq!(why, format!("has more than {MAX_PANES} panes"));

        let split = [row(MAX_PANES - 2), row(2)];
        assert_eq!(parsed(&of(&split)).unwrap().tabs.len(), 2);
        let over = [row(MAX_PANES - 2), row(2), r#"{"tree":{}}"#.to_string()];
        let salvaged = Session::parse(&of(&over)).unwrap();
        assert_eq!(
            (salvaged.session.tabs.len(), salvaged.dropped),
            (2, 1),
            "the limit is for the whole file, not for one tab"
        );

        let lone_tabs = vec![r#"{"tree":{}}"#.to_string(); 100_000];
        let many = Session::parse(&of(&lone_tabs)).unwrap();
        assert_eq!(many.session.tabs.len(), MAX_PANES);
        assert_eq!(many.dropped, 100_000 - MAX_PANES);
    }

    #[test]
    fn saving_replaces_the_file_whole_and_leaves_nothing_else_behind() {
        let dir = scratch("save");
        assert_eq!(read_in(&dir), Ok(None), "no file yet");

        save_in(&dir, &three_tabs()).unwrap();
        let first = read_in(&dir).unwrap().expect("a file");
        assert_eq!(parsed(&first), Ok(three_tabs()));

        let smaller = Session {
            tabs: vec![lone(r"C:\one")],
            active: 0,
        };
        save_in(&dir, &smaller).unwrap();
        let second = read_in(&dir).unwrap().expect("a file");
        assert_eq!(parsed(&second), Ok(smaller));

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
    fn reading_tells_bad_content_apart_from_a_file_it_could_not_open() {
        let dir = scratch("read");
        let path = dir.join(FILE);
        let huge = vec![b' '; MAX_BYTES + 1];
        let unusable: [(&str, &[u8], &str); 2] = [
            ("not text", &[0xff, 0xfe, 0x00, 0x7b], "is not UTF-8 text"),
            ("too large", &huge, "is larger than"),
        ];
        for (what, bytes, why) in unusable {
            std::fs::write(&path, bytes).unwrap();
            match read_in(&dir) {
                Err(Refusal::Unusable(said)) => assert!(said.contains(why), "{what}: {said}"),
                got => panic!("{what}: {got:?}"),
            }
            assert_eq!(std::fs::read(&path).unwrap(), bytes, "{what} was touched");
        }

        let mut at_the_limit = three_tabs().to_json();
        at_the_limit.push_str(&" ".repeat(MAX_BYTES - at_the_limit.len()));
        std::fs::write(&path, &at_the_limit).unwrap();
        assert_eq!(read_in(&dir), Ok(Some(at_the_limit)), "one byte under");

        // A directory at the file's path is the cheapest read error that is
        // not a missing file.
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        match read_in(&dir) {
            Err(Refusal::Unreadable(said)) => {
                assert!(said.contains("could not be read"), "{said}");
            }
            got => panic!("a directory: {got:?}"),
        }
        assert!(path.is_dir());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
