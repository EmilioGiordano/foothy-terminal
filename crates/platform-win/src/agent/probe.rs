use std::io::Read;
use std::path::{Path, PathBuf};

use windows_sys::Win32::Foundation::{CloseHandle, FILETIME};
use windows_sys::Win32::System::Threading::{
    GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
};

use super::policy;

/// Another program writes these files, so the cap is what keeps one that is
/// absurd from being read into memory whole.
const MAX_BYTES: u64 = 64 * 1024;

pub fn sessions_dir() -> Option<PathBuf> {
    let home = std::env::var_os("USERPROFILE")?;
    Some(PathBuf::from(home).join(".claude").join("sessions"))
}

/// Walks the process table on every read burst of a running agent, which is what the `LOOKS`
/// budget bounds; never from a timer (docs/02 §3: idle costs 0% CPU).
pub fn claude_id_in(dir: &Path, shell: u32) -> Option<String> {
    crate::process::children_of(&[shell])
        .into_iter()
        .find_map(|child| {
            let created = created_at(child)?;
            let text = read_capped(&dir.join(format!("{child}.json")))?;
            policy::registry_id(&text, child, created)
        })
}

/// A pid plus its creation time is an identity a reused pid cannot forge.
pub fn created_at(pid: u32) -> Option<u64> {
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if process.is_null() {
        return None;
    }
    let zero = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let (mut created, mut exit, mut kernel, mut user) = (zero, zero, zero, zero);
    let ok = unsafe { GetProcessTimes(process, &mut created, &mut exit, &mut kernel, &mut user) };
    unsafe { CloseHandle(process) };
    (ok != 0).then(|| (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime))
}

fn read_capped(path: &Path) -> Option<String> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() as u64 <= MAX_BYTES).then_some(())?;
    String::from_utf8(bytes).ok()
}

#[cfg(test)]
pub(crate) mod fixture {
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command, Stdio};

    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_TERMINATE, TerminateProcess};

    pub fn sleeper() -> Child {
        Command::new("ping.exe")
            .args(["-n", "60", "127.0.0.1"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn ping.exe")
    }

    /// This process -> cmd.exe -> ping.exe, the shape a pane has: the shell is the middle one,
    /// so a lookup under this process's own pid reaches the shell and never the agent.
    pub fn nested() -> (Child, u32) {
        let mut shell = sleeper_under_cmd();
        let since = std::time::Instant::now();
        let mut agent = None;
        while agent.is_none() && since.elapsed() < std::time::Duration::from_secs(10) {
            agent = crate::process::children_of(&[shell.id()]).first().copied();
            if agent.is_none() {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        }
        match agent {
            Some(pid) => (shell, pid),
            None => {
                let _ = shell.kill();
                let _ = shell.wait();
                panic!("cmd.exe started no child of its own");
            }
        }
    }

    fn sleeper_under_cmd() -> Child {
        Command::new("cmd.exe")
            .args(["/c", "ping -n 60 127.0.0.1"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn cmd.exe")
    }

    /// Killing cmd.exe leaves its child running on Windows, so the grandchild goes first.
    pub fn end(shell: &mut Child, agent: u32) {
        let process = unsafe { OpenProcess(PROCESS_TERMINATE, 0, agent) };
        if !process.is_null() {
            unsafe { TerminateProcess(process, 1) };
            unsafe { CloseHandle(process) };
        }
        let _ = shell.kill();
        let _ = shell.wait();
    }

    pub fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("foothy-agent-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    pub fn record(pid: u32, start: &str, id: &str) -> String {
        format!(r#"{{"pid":{pid},"sessionId":"{id}","procStart":"{start}","kind":"interactive"}}"#)
    }

    pub fn registered(dir: &Path, pid: u32, id: &str) {
        let created = super::created_at(pid).expect("the creation time of a live child");
        let text = record(pid, &created.to_string(), id);
        std::fs::write(dir.join(format!("{pid}.json")), text).unwrap();
    }
}

#[cfg(test)]
mod tests {
    use super::fixture::{record, scratch, sleeper};
    use super::*;

    const ID: &str = "91d8dce8-4bf0-4390-b4f1-c6dac4301076";

    #[test]
    fn a_live_process_has_a_creation_time_and_a_pid_that_is_nobodys_has_none() {
        let mut child = sleeper();
        let mine = created_at(std::process::id()).expect("my own creation time");
        let its = created_at(child.id()).expect("the child's creation time");
        let _ = child.kill();
        let _ = child.wait();

        assert!(mine > 0, "a FILETIME of 0 is no answer");
        assert!(its >= mine, "the child was started after this process");
        assert_eq!(created_at(0xffff_fffe), None, "a pid that does not exist");

        // The value claude writes is a FILETIME: 100 ns ticks since 1601. Both
        // halves of it, in the right order, or a record will never match.
        let unix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap();
        let now = (unix.as_secs() + 11_644_473_600) * 10_000_000;
        assert!(
            its.abs_diff(now) < 60 * 10_000_000,
            "{its} is not a creation time of a moment ago ({now})"
        );
    }

    #[test]
    fn the_session_found_is_the_one_whose_record_matches_the_child_that_is_running() {
        let dir = scratch("registry");
        let mut child = sleeper();
        let pid = child.id();
        let created = created_at(pid).expect("creation time");
        let path = dir.join(format!("{pid}.json"));

        std::fs::write(&path, record(pid, &created.to_string(), ID)).unwrap();
        let found = claude_id_in(&dir, std::process::id());
        std::fs::write(&path, record(pid, &(created + 1).to_string(), ID)).unwrap();
        let stale = claude_id_in(&dir, std::process::id());
        std::fs::write(&path, record(pid, &created.to_string(), "--last")).unwrap();
        let hostile = claude_id_in(&dir, std::process::id());
        let elsewhere = claude_id_in(&dir, pid);
        let _ = child.kill();
        let _ = child.wait();

        assert_eq!(found.as_deref(), Some(ID));
        assert_eq!(stale, None, "the record belongs to a pid since reused");
        assert_eq!(hostile, None, "an id that is not a uuid");
        assert_eq!(elsewhere, None, "a shell with no children of its own");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_registry_that_is_missing_oversized_or_not_text_costs_nothing() {
        let dir = scratch("unreadable");
        let mut child = sleeper();
        let pid = child.id();
        let created = created_at(pid).expect("creation time").to_string();
        let path = dir.join(format!("{pid}.json"));
        let me = std::process::id();

        let absent = claude_id_in(&dir, me);
        let whole = record(pid, &created, ID);
        // Padded, not junk: a file this build refuses to read whole must be
        // refused even when what it holds would have been accepted.
        let padded = format!("{whole}{}", " ".repeat(MAX_BYTES as usize));
        std::fs::write(&path, &padded).unwrap();
        let huge = claude_id_in(&dir, me);
        std::fs::write(&path, [0xff, 0xfe, 0x00, 0x7b]).unwrap();
        let binary = claude_id_in(&dir, me);
        std::fs::write(&path, &whole[..whole.len() / 2]).unwrap();
        let cut = claude_id_in(&dir, me);
        std::fs::write(&path, &whole).unwrap();
        let good = claude_id_in(&dir, me);
        let no_dir = claude_id_in(&dir.join("gone"), me);
        let _ = child.kill();
        let _ = child.wait();

        assert_eq!(absent, None, "no file at all");
        assert_eq!(huge, None, "one byte over the cap");
        assert_eq!(binary, None, "not UTF-8");
        assert_eq!(cut, None, "written half way");
        assert_eq!(no_dir, None, "no sessions directory");
        assert_eq!(
            good.as_deref(),
            Some(ID),
            "the same walk does find a session"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
