use std::path::PathBuf;

use Orientation::{Horizontal, Vertical};
use layout::{Orientation, Shape};

use super::{Session, Tab};

pub fn branch(orientation: Orientation, children: Vec<Shape>, flex: &[f32]) -> Shape {
    Shape::Branch {
        orientation,
        children,
        flex: flex.to_vec(),
    }
}

pub fn dir(path: &str) -> Option<PathBuf> {
    Some(PathBuf::from(path))
}

pub fn lone(path: &str) -> Tab {
    Tab {
        name: None,
        shape: Shape::Leaf,
        dirs: vec![dir(path)],
        agents: vec![None],
        focus: 0,
    }
}

pub fn three_tabs() -> Session {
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
                agents: vec![None, None, None],
                focus: 2,
            },
            Tab {
                name: Some("logs".to_string()),
                shape: branch(Vertical, vec![Shape::Leaf, Shape::Leaf], &[0.5, 0.5]),
                dirs: vec![None, dir(r"E:\logs")],
                agents: vec![None, None],
                focus: 1,
            },
        ],
        active: 1,
    }
}

/// Per process and emptied first: the suite runs these in parallel threads.
pub fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("foothy-session-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}
