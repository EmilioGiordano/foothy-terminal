use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};

struct Entry {
    pid: u32,
    parent: u32,
    name: String,
}

fn entries() -> Vec<Entry> {
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot == INVALID_HANDLE_VALUE {
        return Vec::new();
    }
    let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
    // Process32FirstW fails unless dwSize is filled in first.
    entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
    let mut out = Vec::new();
    let mut more = unsafe { Process32FirstW(snapshot, &mut entry) } != 0;
    while more {
        let end = entry
            .szExeFile
            .iter()
            .position(|c| *c == 0)
            .unwrap_or(entry.szExeFile.len());
        out.push(Entry {
            pid: entry.th32ProcessID,
            parent: entry.th32ParentProcessID,
            name: String::from_utf16_lossy(&entry.szExeFile[..end]),
        });
        more = unsafe { Process32NextW(snapshot, &mut entry) } != 0;
    }
    unsafe { CloseHandle(snapshot) };
    out
}

/// Walks every process on the machine: call it when the user closes a tab,
/// never from a timer (docs/02 §3: idle costs 0% CPU).
pub fn children_of(parents: &[u32]) -> Vec<u32> {
    if parents.is_empty() {
        return Vec::new();
    }
    entries()
        .into_iter()
        .filter(|e| parents.contains(&e.parent))
        .map(|e| e.pid)
        .collect()
}

pub fn descendants(roots: &[u32]) -> Vec<(usize, String)> {
    if roots.is_empty() {
        return Vec::new();
    }
    let all = entries();
    let mut out = Vec::new();
    let mut frontier: Vec<u32> = roots.to_vec();
    let mut depth = 0;
    while !frontier.is_empty() {
        depth += 1;
        let mut next = Vec::new();
        for e in &all {
            if frontier.contains(&e.parent) && !roots.contains(&e.pid) {
                out.push((depth, e.name.clone()));
                next.push(e.pid);
            }
        }
        frontier = next;
    }
    out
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
    fn a_spawned_child_is_a_descendant_with_its_executable_name() {
        let me = std::process::id();
        let mut child = sleeper();
        let found = descendants(&[me]);
        let pid = child.id();
        let _ = child.kill();
        let _ = child.wait();
        assert!(
            found
                .iter()
                .any(|(depth, name)| *depth >= 1 && name.eq_ignore_ascii_case("ping.exe")),
            "ping.exe under {me} is missing: {found:?} (child {pid})"
        );
        assert!(descendants(&[]).is_empty());
        assert!(descendants(&[u32::MAX]).is_empty());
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
