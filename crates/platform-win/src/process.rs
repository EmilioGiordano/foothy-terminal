use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};

/// Walks every process on the machine: only on a close and while the question
/// it raised is open, never on an idle turn (docs/02 §3: idle costs 0% CPU).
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
    use std::io::Write;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_TERMINATE, TerminateProcess,
    };

    fn children_of(parent: u32) -> Vec<u32> {
        let mut out = Vec::new();
        scan(&[parent], |entry| out.push(entry.th32ProcessID));
        out
    }

    fn kill(pid: u32) {
        let handle = unsafe { OpenProcess(PROCESS_TERMINATE, 0, pid) };
        assert!(!handle.is_null(), "no handle on {pid}");
        unsafe {
            TerminateProcess(handle, 1);
            CloseHandle(handle);
        }
    }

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
    fn a_child_that_exits_stops_naming_its_parent() {
        // Not this process as the parent: other tests spawn shells of their
        // own under it, and their children would answer for ours.
        let mut shell = Command::new("cmd.exe")
            .args(["/d", "/q", "/k"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn cmd.exe");
        let pid = shell.id();
        let mut stdin = shell.stdin.take().expect("a pipe to cmd.exe");
        writeln!(stdin, "ping.exe -n 60 127.0.0.1").expect("write to cmd.exe");

        let wait_until = |busy: bool| {
            let deadline = Instant::now() + Duration::from_secs(30);
            while busy_among(&[pid]).contains(&pid) != busy {
                assert!(
                    Instant::now() < deadline,
                    "timed out waiting for {pid} to be {}",
                    if busy { "busy" } else { "idle" }
                );
                std::thread::sleep(Duration::from_millis(20));
            }
        };
        wait_until(true);
        let kids = children_of(pid);
        assert!(!kids.is_empty(), "the grandchild must be in the snapshot");
        // The shell outlives its own child here on purpose: kill() is
        // TerminateProcess, which never takes a tree with it.
        for kid in kids {
            kill(kid);
        }
        wait_until(false);

        let _ = shell.kill();
        let _ = shell.wait();
    }
}
