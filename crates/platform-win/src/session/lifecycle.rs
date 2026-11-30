use std::path::Path;

use super::format::{FILE, Refusal, Session, Tab, active_after, read_in, save_in};
use crate::config_file;

pub const REJECTED: &str = "session.rejected.json";
pub const BACKUP: &str = "session.bak.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Launch {
    pub restore: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Restored<P> {
    pub tabs: Vec<(Option<String>, P)>,
    pub active: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Opened<P> {
    pub restored: Option<Restored<P>>,
    pub note: Option<String>,
}

impl<P> Default for Opened<P> {
    fn default() -> Self {
        Self {
            restored: None,
            note: None,
        }
    }
}

pub fn open<P>(launch: Launch, enabled: bool, plan: impl Fn(&Tab) -> Option<P>) -> Opened<P> {
    match config_file::dir() {
        Some(dir) => open_in(&dir, launch, enabled, plan),
        None => Opened::default(),
    }
}

/// A file this build cannot use is renamed aside here, before anything else
/// can run: the saves that follow are what would otherwise destroy it.
pub fn open_in<P>(
    dir: &Path,
    launch: Launch,
    enabled: bool,
    plan: impl Fn(&Tab) -> Option<P>,
) -> Opened<P> {
    if !owns_the_file(launch, enabled) {
        return Opened::default();
    }
    let text = match read_in(dir) {
        Ok(None) => return Opened::default(),
        Ok(Some(text)) => text,
        // An I/O error says nothing about the content, so the file stays where
        // it is: moving one we could not read would lose a good session.
        Err(Refusal::Unreadable(why)) => {
            return Opened {
                restored: None,
                note: Some(format!("{FILE} {why}. Left as it is.")),
            };
        }
        Err(Refusal::Unusable(why)) => return reject(dir, &why),
    };
    let salvaged = match Session::parse(&text) {
        Ok(salvaged) => salvaged,
        Err(why) => return reject(dir, &why),
    };
    let (restored, lost) = plans(salvaged.session, plan);
    let Some(restored) = restored else {
        return reject(dir, "has no tab that can be rebuilt");
    };
    // The file is known good at this one moment, and nine save points must not
    // each pay for a copy.
    let failed = std::fs::copy(dir.join(FILE), dir.join(BACKUP))
        .err()
        .map(|e| format!("Could not copy {FILE} to {BACKUP}, so there is no spare ({e})."));
    Opened {
        restored: Some(restored),
        note: one_note([failed, dropped_note(salvaged.dropped + lost)]),
    }
}

pub fn save(launch: Launch, enabled: bool, session: &Session) -> std::io::Result<()> {
    let dir = config_file::dir()
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "APPDATA is not set"))?;
    at_save_point(&dir, launch, enabled, session)
}

/// Reading and writing answer to the one gate: a build that will not read the
/// file must not write over it either.
fn owns_the_file(launch: Launch, enabled: bool) -> bool {
    launch.restore && enabled
}

fn at_save_point(
    dir: &Path,
    launch: Launch,
    enabled: bool,
    session: &Session,
) -> std::io::Result<()> {
    if !owns_the_file(launch, enabled) {
        return Ok(());
    }
    save_in(dir, session)
}

pub fn save_note() -> String {
    format!("Could not save {FILE}: this layout will not come back.")
}

fn plans<P>(session: Session, plan: impl Fn(&Tab) -> Option<P>) -> (Option<Restored<P>>, usize) {
    let mut tabs = Vec::new();
    let mut kept = Vec::new();
    for (at, tab) in session.tabs.iter().enumerate() {
        if let Some(plan) = plan(tab) {
            kept.push(at);
            tabs.push((tab.name.clone(), plan));
        }
    }
    let dropped = session.tabs.len() - tabs.len();
    if tabs.is_empty() {
        return (None, dropped);
    }
    let active = active_after(session.active, &kept);
    (Some(Restored { tabs, active }), dropped)
}

/// `why` completes the sentence "session.json ...".
fn reject<P>(dir: &Path, why: &str) -> Opened<P> {
    let kept = dir.join(REJECTED);
    // rename replaces the destination on Windows, and the first refused file is
    // the one closest to the workspace the user had.
    let note = if kept.exists() {
        format!("{FILE} {why}. An earlier {REJECTED} is kept instead of this one.")
    } else {
        match std::fs::rename(dir.join(FILE), &kept) {
            Ok(()) => format!("{FILE} {why}. Kept as {REJECTED}."),
            Err(e) => format!("{FILE} {why}. It stays, and the next save replaces it ({e})."),
        }
    };
    Opened {
        restored: None,
        note: Some(note),
    }
}

fn one_note<const N: usize>(notes: [Option<String>; N]) -> Option<String> {
    let said: Vec<String> = notes.into_iter().flatten().collect();
    (!said.is_empty()).then(|| said.join(" "))
}

fn dropped_note(dropped: usize) -> Option<String> {
    match dropped {
        0 => None,
        1 => Some("1 saved tab could not be restored.".to_string()),
        many => Some(format!("{many} saved tabs could not be restored.")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::fixture::{lone, scratch, three_tabs};
    use crate::session::format::MAX_BYTES;

    const RESTORE: Launch = Launch { restore: true };

    /// Every tab restores, which is what a refusal test must not be able to
    /// lean on: it has to fail when the file is accepted.
    fn all(_: &Tab) -> Option<usize> {
        Some(0)
    }

    fn files(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    fn written(path: &Path) -> String {
        std::fs::read_to_string(path).unwrap()
    }

    fn put(dir: &Path, bytes: &[u8]) {
        std::fs::write(dir.join(FILE), bytes).unwrap();
    }

    #[test]
    fn a_file_this_build_refuses_is_moved_aside_and_survives_every_later_save() {
        let dir = scratch("rejected");
        let newer = br#"{"version":2,"tabs":[{"tree":{}}]}"#;
        put(&dir, newer);

        let opened = open_in(&dir, RESTORE, true, all);
        assert!(opened.restored.is_none(), "version 2 was restored");
        let note = opened.note.expect("a note");
        assert!(note.contains("is version 2"), "{note}");
        assert!(note.contains(REJECTED), "{note}");
        assert_eq!(files(&dir), [REJECTED]);

        save_in(&dir, &three_tabs()).unwrap();
        save_in(
            &dir,
            &Session {
                tabs: vec![lone(r"C:\one")],
                active: 0,
            },
        )
        .unwrap();
        assert_eq!(
            std::fs::read(dir.join(REJECTED)).unwrap(),
            newer,
            "a later save destroyed the refused file"
        );
        assert_eq!(files(&dir), [FILE, REJECTED]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn every_reason_a_file_is_refused_moves_it_to_the_same_place() {
        let deep = {
            let mut tree = "{}".to_string();
            for level in 0..40 {
                let axis = if level % 2 == 0 { "row" } else { "column" };
                tree = format!(r#"{{"axis":"{axis}","children":[{{}},{tree}]}}"#);
            }
            format!(r#"{{"version":1,"tabs":[{{"tree":{tree}}}]}}"#).into_bytes()
        };
        let truncated = {
            let whole = three_tabs().to_json();
            whole.as_bytes()[..whole.len() / 2].to_vec()
        };
        let over_size = vec![b' '; MAX_BYTES + 1];
        let cases: [(&str, Vec<u8>, &str); 5] = [
            (
                "a newer version",
                br#"{"version":2,"tabs":[{"tree":{}}]}"#.to_vec(),
                "is version 2",
            ),
            ("cut short", truncated, "is not valid JSON"),
            ("over size", over_size, "is larger than"),
            ("too deep", deep, "cannot be rebuilt"),
            (
                "not text",
                vec![0xff, 0xfe, 0x00, 0x7b],
                "is not UTF-8 text",
            ),
        ];
        // A directory of its own per case: emptying one between cases is what
        // hid a second refusal overwriting the first.
        for (what, bytes, why) in cases {
            let dir = scratch(&format!("reasons-{}", what.replace(' ', "-")));
            put(&dir, &bytes);
            let opened = open_in(&dir, RESTORE, true, all);
            assert!(opened.restored.is_none(), "{what} was restored");
            let note = opened.note.expect(what);
            assert!(
                note.contains(why) && note.contains(REJECTED),
                "{what}: {note}"
            );
            assert_eq!(files(&dir), [REJECTED], "{what}");
            assert_eq!(std::fs::read(dir.join(REJECTED)).unwrap(), bytes, "{what}");
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn a_second_refused_file_leaves_the_first_one_kept_where_it_is() {
        let dir = scratch("twice-refused");
        let first = br#"{"version":2,"tabs":[{"tree":{}}]}"#;
        put(&dir, first);
        assert!(open_in(&dir, RESTORE, true, all).restored.is_none());
        assert_eq!(files(&dir), [REJECTED]);

        let second = b"not a session at all";
        put(&dir, second);
        let opened = open_in(&dir, RESTORE, true, all);
        assert!(opened.restored.is_none(), "nonsense was restored");
        let note = opened.note.expect("a note");
        assert!(note.contains("is not valid JSON"), "{note}");
        assert!(note.contains(REJECTED), "{note}");
        assert_eq!(
            std::fs::read(dir.join(REJECTED)).unwrap(),
            first,
            "the second refusal destroyed the first file kept"
        );
        assert_eq!(std::fs::read(dir.join(FILE)).unwrap(), second);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_launch_with_no_file_to_read_refuses_nothing_and_writes_nothing() {
        let dir = scratch("missing");
        assert_eq!(open_in(&dir, RESTORE, true, all), Opened::default());
        assert!(files(&dir).is_empty(), "a missing file was refused");

        put(&dir, three_tabs().to_json().as_bytes());
        let was = written(&dir.join(FILE));
        for (launch, enabled) in [
            (Launch { restore: false }, true),
            (RESTORE, false),
            (Launch { restore: false }, false),
        ] {
            assert_eq!(open_in(&dir, launch, enabled, all), Opened::default());
            assert_eq!(files(&dir), [FILE], "the file was touched");
            assert_eq!(written(&dir.join(FILE)), was);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_build_that_will_not_restore_the_session_never_saves_over_it() {
        let dir = scratch("no-restore");
        let newer = br#"{"version":2,"tabs":[{"tree":{}}]}"#;
        put(&dir, newer);

        for (launch, enabled) in [
            (Launch { restore: false }, true),
            (RESTORE, false),
            (Launch { restore: false }, false),
        ] {
            assert_eq!(open_in(&dir, launch, enabled, all), Opened::default());
            at_save_point(&dir, launch, enabled, &three_tabs()).unwrap();
            assert_eq!(files(&dir), [FILE], "a save point wrote a file of its own");
            assert_eq!(
                std::fs::read(dir.join(FILE)).unwrap(),
                newer,
                "a save point overwrote the file this build refuses to read"
            );
        }

        at_save_point(&dir, RESTORE, true, &three_tabs()).unwrap();
        assert_eq!(
            written(&dir.join(FILE)),
            three_tabs().to_json(),
            "the instance that does restore must still save"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_that_cannot_be_opened_is_left_where_it_is() {
        let dir = scratch("unreadable");
        std::fs::create_dir(dir.join(FILE)).unwrap();
        let opened = open_in(&dir, RESTORE, true, all);
        assert!(opened.restored.is_none());
        let note = opened.note.expect("a note");
        assert!(note.contains("could not be read"), "{note}");
        assert!(!note.contains(REJECTED), "{note}");
        assert_eq!(files(&dir), [FILE], "an unreadable file was moved");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_good_load_is_backed_up_once_and_no_save_rewrites_the_copy() {
        let dir = scratch("backup");
        let was = three_tabs().to_json();
        put(&dir, was.as_bytes());

        let opened = open_in(&dir, RESTORE, true, all);
        let restored = opened.restored.expect("three tabs");
        assert_eq!(restored.tabs.len(), 3);
        assert_eq!(restored.active, 1);
        assert_eq!(opened.note, None);
        assert_eq!(files(&dir), [BACKUP, FILE]);
        assert_eq!(written(&dir.join(BACKUP)), was);

        let smaller = Session {
            tabs: vec![lone(r"C:\one")],
            active: 0,
        };
        save_in(&dir, &smaller).unwrap();
        assert_eq!(written(&dir.join(BACKUP)), was, "a save rewrote the backup");
        assert_eq!(written(&dir.join(FILE)), smaller.to_json());
        assert_eq!(files(&dir), [BACKUP, FILE]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_copy_that_could_not_be_made_is_said_out_loud_with_whatever_else_went_wrong() {
        let dir = scratch("backup-blocked");
        put(&dir, three_tabs().to_json().as_bytes());
        // A directory at the copy's path is the cheapest write error there is.
        std::fs::create_dir(dir.join(BACKUP)).unwrap();

        let opened = open_in(&dir, RESTORE, true, all);
        assert_eq!(opened.restored.expect("three tabs").tabs.len(), 3);
        let note = opened.note.expect("a note");
        assert!(note.contains(BACKUP), "{note}");

        put(
            &dir,
            br#"{"version":1,"tabs":[{"tree":{}},{"name":"no tree"}]}"#,
        );
        let both = open_in(&dir, RESTORE, true, all).note.expect("a note");
        assert!(
            both.contains(BACKUP) && both.contains("1 saved tab"),
            "{both}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_tab_that_cannot_be_rebuilt_is_dropped_and_the_others_come_back() {
        let dir = scratch("salvage");
        let named = |name: &str| format!(r#"{{"name":"{name}","tree":{{}}}}"#);
        let text = format!(
            r#"{{"version":1,"active":2,"tabs":[{},{{}},{},{}]}}"#,
            named("first"),
            named("lost"),
            named("last")
        );
        put(&dir, text.as_bytes());

        let refuse_lost = |tab: &Tab| (tab.name.as_deref() != Some("lost")).then_some(0);
        let opened = open_in(&dir, RESTORE, true, refuse_lost);
        let restored = opened.restored.expect("two tabs");
        let names: Vec<Option<&str>> = restored
            .tabs
            .iter()
            .map(|(name, _)| name.as_deref())
            .collect();
        assert_eq!(names, [Some("first"), Some("last")]);
        assert_eq!(restored.active, 1, "a dropped tab hands the focus on");
        assert_eq!(
            opened.note.as_deref(),
            Some("2 saved tabs could not be restored."),
            "one bad tab in the file, one the window refused"
        );
        assert_eq!(files(&dir), [BACKUP, FILE], "a salvaged file is kept");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_whose_every_tab_fails_starts_fresh_with_the_file_moved_aside() {
        let dir = scratch("nothing-usable");
        let text = three_tabs().to_json();
        put(&dir, text.as_bytes());

        let none = |_: &Tab| Option::<usize>::None;
        let opened = open_in(&dir, RESTORE, true, none);
        assert!(opened.restored.is_none(), "nothing could be rebuilt");
        let note = opened.note.expect("a note");
        assert!(note.contains("no tab that can be rebuilt"), "{note}");
        assert!(note.contains(REJECTED), "{note}");
        assert_eq!(files(&dir), [REJECTED]);
        assert_eq!(written(&dir.join(REJECTED)), text);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn one_lost_tab_is_counted_as_one() {
        let dir = scratch("one-lost");
        let text = r#"{"version":1,"tabs":[{"tree":{}},{"name":"no tree"}]}"#;
        put(&dir, text.as_bytes());
        let opened = open_in(&dir, RESTORE, true, all);
        assert_eq!(opened.restored.expect("one tab").tabs.len(), 1);
        assert_eq!(
            opened.note.as_deref(),
            Some("1 saved tab could not be restored.")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
