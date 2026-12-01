use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};

/// Walks every process on the machine: called when the user closes a tab or the window, and from
/// a pane's read bursts under the probe's budget, never from a timer (docs/02 §3: idle 0% CPU).
pub fn children_of(parents: &[u32]) -> Vec<u32> {
    let mut out = Vec::new();
    scan(parents, |entry| out.push(entry.th32ProcessID));
    out
}

/// The parents in `parents` that have at least one child, in one walk.
pub fn busy_among(parents: &[u32]) -> Vec<u32> {
    let mut out = Vec::new();
    scan(parents, |entry| {
        let parent = entry.th32ParentProcessID;
        if !out.contains(&parent) {
            out.push(parent);
        }
    });
    out
}

fn scan(parents: &[u32], mut matched: impl FnMut(&PROCESSENTRY32W)) {
    if parents.is_empty() {
        return;
    }
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot == INVALID_HANDLE_VALUE {
        return;
    }
    let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
    // Process32FirstW fails unless dwSize is filled in first.
    entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
    let mut more = unsafe { Process32FirstW(snapshot, &mut entry) } != 0;
    while more {
        if parents.contains(&entry.th32ParentProcessID) {
            matched(&entry);
        }
        more = unsafe { Process32NextW(snapshot, &mut entry) } != 0;
    }
    unsafe { CloseHandle(snapshot) };
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Command, Stdio};

    fn sleeper() -> std::process::Child {
        Command::new("ping.exe")
            .args(["-n", "60", "127.0.0.1"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn ping.exe")
    }

    #[test]
    fn a_spawned_child_is_listed_under_its_parent_and_under_nobody_else() {
        let me = std::process::id();
        let mut child = sleeper();
        let mine = children_of(&[me]);
        let its_own = children_of(&[child.id()]);
        let among_several = children_of(&[u32::MAX, me]);
        let _ = child.kill();
        let _ = child.wait();

        assert!(
            mine.contains(&child.id()),
            "{} is missing from the children of {me}: {mine:?}",
            child.id()
        );
        assert!(
            !mine.contains(&me),
            "a process is not its own child: {mine:?}"
        );
        assert!(
            !its_own.contains(&child.id()),
            "listed under a parent that is not its own: {its_own:?}"
        );
        assert!(
            among_several.contains(&child.id()),
            "every parent in the list must be looked at: {among_several:?}"
        );
    }

    #[test]
    fn a_parent_with_two_children_is_reported_once_and_a_childless_one_never() {
        let me = std::process::id();
        let mut first = sleeper();
        let mut second = sleeper();
        let busy = busy_among(&[u32::MAX, me, first.id()]);
        let alone = busy_among(&[first.id(), second.id()]);
        let nobody = busy_among(&[]);
        let _ = first.kill();
        let _ = first.wait();
        let _ = second.kill();
        let _ = second.wait();

        assert_eq!(
            busy,
            vec![me],
            "two children must name their parent once, and a parent with none must not appear"
        );
        assert!(alone.is_empty(), "childless parents reported: {alone:?}");
        assert!(nobody.is_empty(), "an empty list must walk nothing");
    }

    #[test]
    fn a_child_that_exited_is_no_longer_listed() {
        let me = std::process::id();
        let mut child = sleeper();
        let pid = child.id();
        assert!(
            children_of(&[me]).contains(&pid),
            "the child must be listed while it runs, or its absence proves nothing"
        );
        child.kill().expect("kill");
        child.wait().expect("wait");
        let after = children_of(&[me]);
        assert!(!after.contains(&pid), "{pid} is still listed: {after:?}");
    }
}
