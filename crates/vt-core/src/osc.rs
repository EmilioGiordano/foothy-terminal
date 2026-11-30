use std::path::PathBuf;

use crate::shell::Marks;

const ESC: u8 = 0x1b;
const BEL: u8 = 0x07;
const CAN: u8 = 0x18;
const SUB: u8 = 0x1a;
const MAX_PAYLOAD: usize = 4096;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum State {
    #[default]
    Ground,
    Escape,
    Osc,
    OscEscape,
}

#[derive(Default)]
pub(crate) struct Scanner {
    state: State,
    payload: Vec<u8>,
    overflowed: bool,
    host: Option<String>,
    marks: Marks,
}

impl Scanner {
    pub fn set_host(&mut self, host: Option<&str>) {
        self.host = host.map(str::to_string);
    }

    pub fn marks(&self) -> &Marks {
        &self.marks
    }

    pub fn feed(&mut self, bytes: &[u8]) -> Option<PathBuf> {
        let mut latest = None;
        let mut rest = bytes;
        while let Some((&byte, tail)) = rest.split_first() {
            rest = tail;
            self.state = match self.state {
                State::Ground if byte == ESC => State::Escape,
                State::Ground => match rest.iter().position(|b| *b == ESC) {
                    Some(at) => {
                        rest = &rest[at + 1..];
                        State::Escape
                    }
                    None => break,
                },
                State::Escape | State::OscEscape if byte == b']' => {
                    self.payload.clear();
                    self.overflowed = false;
                    State::Osc
                }
                State::OscEscape if byte == b'\\' => {
                    latest = self.report().or(latest);
                    State::Ground
                }
                State::Escape | State::OscEscape if byte == ESC => State::Escape,
                State::Escape | State::OscEscape => State::Ground,
                State::Osc => match byte {
                    BEL => {
                        latest = self.report().or(latest);
                        State::Ground
                    }
                    ESC => State::OscEscape,
                    CAN | SUB => State::Ground,
                    0x00..=0x1f => State::Osc,
                    _ => {
                        // Hostile output must not grow the buffer without bound.
                        if self.payload.len() < MAX_PAYLOAD {
                            self.payload.push(byte);
                        } else {
                            self.overflowed = true;
                        }
                        State::Osc
                    }
                },
            };
        }
        latest
    }

    fn report(&mut self) -> Option<PathBuf> {
        if self.overflowed {
            return None;
        }
        if let Some(mark) = self.payload.strip_prefix(b"133;") {
            self.marks.apply(mark);
            return None;
        }
        decode(self.payload.strip_prefix(b"7;")?, self.host.as_deref())
    }
}

fn decode(uri: &[u8], local: Option<&str>) -> Option<PathBuf> {
    let rest = uri.strip_prefix(b"file://")?;
    let (host, path) = rest.split_at(rest.iter().position(|b| *b == b'/')?);
    // A path reported by another machine names nothing on this one.
    let ours = host.is_empty()
        || host.eq_ignore_ascii_case(b"localhost")
        || local.is_some_and(|name| host.eq_ignore_ascii_case(name.as_bytes()));
    if !ours {
        return None;
    }
    windows_path(&String::from_utf8(percent_decoded(path)).ok()?)
}

fn percent_decoded(text: &[u8]) -> Vec<u8> {
    let hex = |b: u8| (b as char).to_digit(16).map(|d| d as u8);
    let mut out = Vec::with_capacity(text.len());
    let mut rest = text;
    while let Some((&byte, tail)) = rest.split_first() {
        rest = tail;
        if byte == b'%'
            && let [high, low, after @ ..] = tail
            && let (Some(high), Some(low)) = (hex(*high), hex(*low))
        {
            out.push(high << 4 | low);
            rest = after;
        } else {
            out.push(byte);
        }
    }
    out
}

pub(crate) fn is_format(c: char) -> bool {
    matches!(c, '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{FEFF}')
}

fn windows_path(path: &str) -> Option<PathBuf> {
    // Bidi overrides would reorder the tab name inside the native close dialog.
    if path.chars().any(|c| c.is_control() || is_format(c)) {
        return None;
    }
    let path = path.replace('/', "\\");
    let rest = path.strip_prefix('\\')?;
    if let Some(unc) = rest.strip_prefix('\\') {
        let server_and_share = unc.split('\\').take(2).filter(|part| !part.is_empty());
        return (server_and_share.count() == 2).then(|| PathBuf::from(&path));
    }
    let (drive, tail) = (rest.get(..2)?, rest.get(2..)?);
    let letter = drive.as_bytes()[0].is_ascii_alphabetic() && drive.ends_with(':');
    if !letter || !(tail.is_empty() || tail.starts_with('\\')) {
        return None;
    }
    Some(PathBuf::from(format!(
        "{drive}\\{}",
        tail.trim_matches('\\')
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shell::CommandState::{self, Idle, Running};

    fn osc7(uri: &str) -> Vec<u8> {
        format!("\x1b]7;{uri}\x1b\\").into_bytes()
    }

    fn scanner() -> Scanner {
        let mut s = Scanner::default();
        s.set_host(Some("WORKBOX"));
        s
    }

    fn told(uri: &str) -> Option<PathBuf> {
        scanner().feed(&osc7(uri))
    }

    fn path(text: &str) -> Option<PathBuf> {
        Some(PathBuf::from(text))
    }

    #[test]
    fn a_report_becomes_a_windows_path() {
        assert_eq!(
            told("file://localhost/C:/Users/ana/code"),
            path(r"C:\Users\ana\code")
        );
        assert_eq!(told("file:///d:/work"), path(r"d:\work"));
        assert_eq!(told("file:///C:/"), path(r"C:\"));
        assert_eq!(told("file:///C:"), path(r"C:\"), "a bare drive is its root");
        assert_eq!(told("file:///C:/Users/ana/"), path(r"C:\Users\ana"));
        assert_eq!(
            told(r"file:///C:\Users\ana"),
            path(r"C:\Users\ana"),
            "cmd's $P reports backslashes"
        );
        assert_eq!(
            told("file://WORKBOX//server/share/dir"),
            path(r"\\server\share\dir")
        );
        assert_eq!(told("file:////server/share"), path(r"\\server\share"));
    }

    #[test]
    fn both_terminators_end_a_report() {
        let mut s = scanner();
        assert_eq!(s.feed(b"\x1b]7;file:///C:/st\x1b\\"), path(r"C:\st"));
        assert_eq!(s.feed(b"\x1b]7;file:///C:/bel\x07"), path(r"C:\bel"));
    }

    #[test]
    fn a_report_split_anywhere_across_reads_still_arrives_once() {
        let bytes = osc7("file://localhost/C:/Users/ana/my%20code");
        let want = path(r"C:\Users\ana\my code");
        for cut in 1..bytes.len() {
            let mut s = scanner();
            assert_eq!(s.feed(&bytes[..cut]), None, "cut at {cut}: too early");
            assert_eq!(s.feed(&bytes[cut..]), want, "cut at {cut}");
            assert_eq!(s.feed(b"plain text"), None, "cut at {cut}: told twice");
        }

        let mut s = scanner();
        let mut got = Vec::new();
        for byte in &bytes {
            got.extend(s.feed(std::slice::from_ref(byte)));
        }
        assert_eq!(got, [want.unwrap()], "one byte per read");
    }

    #[test]
    fn percent_escapes_are_decoded_as_utf8_bytes() {
        assert_eq!(
            told("file:///C:/a%20b/100%25/c%23/%C3%B1and%C3%BA/%E4%B8%AD"),
            path(r"C:\a b\100%\c#\ñandú\中")
        );
        assert_eq!(told("file:///C:/lower%c3%b1"), path(r"C:\lowerñ"));
        assert_eq!(
            told("file:///C:/50%zz/%2"),
            path(r"C:\50%zz\%2"),
            "foot keeps a % that starts no escape (uri.c:205)"
        );
        assert_eq!(told("file:///C:/tail%"), path(r"C:\tail%"));
        assert_eq!(told("file:///C%3A/Users"), path(r"C:\Users"));
        assert_eq!(told("file:///C:/a%2Fb"), path(r"C:\a\b"));
    }

    #[test]
    fn only_this_machine_is_believed() {
        assert_eq!(told("file://WORKBOX/C:/x"), path(r"C:\x"));
        assert_eq!(told("file://workbox/C:/x"), path(r"C:\x"));
        assert_eq!(told("file://LocalHost/C:/x"), path(r"C:\x"));
        assert_eq!(told("file:///C:/x"), path(r"C:\x"));
        assert_eq!(told("file://otherbox/C:/x"), None);
        assert_eq!(told("file://WORKBOX2/C:/x"), None);
        assert_eq!(told("file://ana@WORKBOX/C:/x"), None);
        assert_eq!(told("file://WORKBOX:80/C:/x"), None);

        let mut nameless = Scanner::default();
        assert_eq!(nameless.feed(&osc7("file://WORKBOX/C:/x")), None);
        assert_eq!(nameless.feed(&osc7("file://localhost/C:/x")), path(r"C:\x"));
    }

    #[test]
    fn a_malformed_report_is_ignored() {
        for uri in [
            "",
            "C:/Users/ana",
            "/C:/Users/ana",
            "file:",
            "file:/C:/x",
            "file://",
            "file://localhost",
            "file:///",
            "file:////",
            "file:////server",
            "file://///server/share",
            "file:///home/ana",
            "file:///C",
            "file:///CD:/x",
            "file:///1:/x",
            "file:///C:x",
            "file:///é:/x",
            "http://localhost/C:/x",
            "FILE:///C:/x",
            "file:///C:/bad%FFutf8",
            "file:///C:/line%0Abreak",
            "file:///C:/nul%00",
            "file:///C:/esc%1B",
            "file:///C:/del%7F",
            "file:///C:/x%E2%80%AEtxt.exe",
            "file:///C:/zero%E2%80%8Bwidth",
            "file:///C:/isolate%E2%81%A6x",
        ] {
            assert_eq!(told(uri), None, "{uri:?}");
        }
        assert_eq!(scanner().feed(b"\x1b]7\x07"), None);
        assert_eq!(scanner().feed(b"\x1b]7;\x07"), None);
        assert_eq!(scanner().feed(b"\x1b]\x07"), None);
    }

    #[test]
    fn other_sequences_are_not_reports() {
        let mut s = scanner();
        for bytes in [
            &b"\x1b]0;file:///C:/title\x07"[..],
            b"\x1b]70;file:///C:/x\x07",
            b"\x1b]17;file:///C:/x\x07",
            b"\x1b]8;;file:///C:/x\x1b\\",
            b"\x1b[7;file:///C:/x\x07",
            b"]7;file:///C:/x\x07",
            b"\x1bP7;file:///C:/x\x1b\\",
            b"7;file:///C:/x\x07",
        ] {
            assert_eq!(s.feed(bytes), None, "{:?}", String::from_utf8_lossy(bytes));
        }
        assert_eq!(s.feed(&osc7("file:///C:/real")), path(r"C:\real"));
    }

    #[test]
    fn a_report_that_is_cut_short_is_dropped() {
        let mut s = scanner();
        assert_eq!(s.feed(b"\x1b]7;file:///C:/a\x1bx\x07"), None, "ESC x");
        assert_eq!(s.feed(b"\x1b]7;file:///C:/a\x18\x07"), None, "CAN");
        assert_eq!(s.feed(b"\x1b]7;file:///C:/a\x1a\x1b\\"), None, "SUB");
        assert_eq!(
            s.feed(b"\x1b]7;file:///C:/a\x1b]7;file:///C:/b\x07"),
            path(r"C:\b"),
            "a new sequence starts over"
        );
        assert_eq!(
            s.feed(b"\x1b]7;file:///C:/a\x1b\x1b]7;file:///C:/c\x1b\\"),
            path(r"C:\c")
        );
        assert_eq!(s.feed(b"\x1b\x1b\x1b]7;file:///C:/d\x07"), path(r"C:\d"));
        assert_eq!(
            s.feed(b"\x1b]7;file:///C:/e\x00\x1ff\x07"),
            path(r"C:\ef"),
            "vte skips C0 bytes inside an OSC, so the scanner does too"
        );
    }

    #[test]
    fn the_last_report_of_a_read_wins_and_a_bad_one_does_not_erase_it() {
        let mut s = scanner();
        let mut bytes = osc7("file:///C:/one");
        bytes.extend(b"output in between");
        bytes.extend(osc7("file:///C:/two"));
        assert_eq!(s.feed(&bytes), path(r"C:\two"));

        bytes.extend(osc7("file://otherbox/C:/three"));
        assert_eq!(s.feed(&bytes), path(r"C:\two"));
    }

    #[test]
    fn an_oversized_report_is_dropped_and_holds_no_more_than_the_cap() {
        let mut s = scanner();
        let fits = format!("file:///C:/{}", "a".repeat(MAX_PAYLOAD - 2 - 11));
        assert_eq!(fits.len() + 2, MAX_PAYLOAD);
        assert!(s.feed(&osc7(&fits)).is_some(), "the cap itself fits");

        let over = format!("{fits}a");
        assert_eq!(s.feed(&osc7(&over)), None, "one byte over");

        assert_eq!(s.feed(b"\x1b]7;file:///C:/"), None);
        for _ in 0..256 {
            assert_eq!(s.feed(&[b'a'; 4096]), None);
            assert!(s.payload.len() <= MAX_PAYLOAD, "{}", s.payload.len());
            assert!(s.payload.capacity() <= 2 * MAX_PAYLOAD);
        }
        assert_eq!(s.feed(b"\x07"), None, "truncated, so not a path");
        assert_eq!(s.feed(&osc7("file:///C:/after")), path(r"C:\after"));
    }

    #[test]
    fn hostile_bytes_never_panic_and_never_outgrow_the_cap() {
        const PIECES: [&[u8]; 24] = [
            b"\x1b]7;",
            b"\x1b]7;file://",
            b"\x1b]",
            b"\x1b",
            b"\x1b\\",
            b"\x07",
            b"\x18",
            b"\x00",
            b"7;",
            b"file://",
            b"localhost",
            b"WORKBOX",
            b"otherbox",
            b"/C:",
            b"/",
            b"//",
            b"\\",
            b"%2F",
            b"%0A",
            b"%",
            b"\xff",
            b"\xc3\xb1",
            b"dir",
            b"]",
        ];
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut next = move |below: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % below as u64) as usize
        };
        let mut stream = Vec::new();
        while stream.len() < 400_000 {
            stream.extend_from_slice(PIECES[next(PIECES.len())]);
        }

        let mut s = scanner();
        let mut told = 0;
        let mut rest = &stream[..];
        while !rest.is_empty() {
            let (chunk, tail) = rest.split_at(next(64).min(rest.len()));
            rest = tail;
            if let Some(dir) = s.feed(chunk) {
                told += 1;
                let text = dir.to_string_lossy().into_owned();
                let rooted = text.starts_with(r"\\") || text.starts_with(r"C:\");
                assert!(rooted, "{text:?}");
                assert!(!text.chars().any(char::is_control), "{text:?}");
            }
            assert!(s.payload.len() <= MAX_PAYLOAD);
        }
        assert!(told >= 10, "the stream must hold real reports: {told}");
        assert_eq!(
            s.feed(&osc7("file:///C:/still/alive")),
            path(r"C:\still\alive")
        );
    }

    fn mark(body: &str) -> Vec<u8> {
        format!("\x1b]133;{body}\x1b\\").into_bytes()
    }

    fn shell(s: &Scanner) -> (CommandState, Option<i32>) {
        (s.marks().state, s.marks().last_exit)
    }

    fn name(s: &Scanner) -> Option<String> {
        s.marks().command.clone()
    }

    #[test]
    fn a_command_mark_moves_the_state_with_either_terminator() {
        let mut s = scanner();
        assert_eq!(shell(&s), (Idle, None));
        assert_eq!(s.feed(&mark("C")), None, "a mark is not a directory");
        assert_eq!(shell(&s), (Running, None));
        assert_eq!(s.feed(b"\x1b]133;D;3\x07"), None);
        assert_eq!(shell(&s), (Idle, Some(3)));
        s.feed(b"\x1b]133;C\x07");
        assert_eq!(shell(&s), (Running, Some(3)));
        s.feed(&mark("A"));
        assert_eq!(shell(&s), (Idle, Some(3)));
    }

    #[test]
    fn a_mark_split_anywhere_across_reads_lands_once_it_is_whole() {
        let bytes = mark("D;42");
        for cut in 1..bytes.len() {
            let mut s = scanner();
            s.feed(&mark("C"));
            s.feed(&bytes[..cut]);
            assert_eq!(shell(&s), (Running, None), "cut at {cut}: too early");
            s.feed(&bytes[cut..]);
            assert_eq!(shell(&s), (Idle, Some(42)), "cut at {cut}");
        }

        let mut s = scanner();
        for byte in mark("C") {
            assert_eq!(shell(&s), (Idle, None), "before the last byte");
            s.feed(&[byte]);
        }
        assert_eq!(shell(&s), (Running, None), "one byte per read");

        let named = mark("C;cmd=claude");
        for cut in 1..named.len() {
            let mut s = scanner();
            s.feed(&named[..cut]);
            assert_eq!(name(&s), None, "cut at {cut}: too early");
            s.feed(&named[cut..]);
            assert_eq!(name(&s).as_deref(), Some("claude"), "cut at {cut}");
        }
    }

    #[test]
    fn marks_in_one_read_apply_in_order_and_do_not_hide_a_directory() {
        let mut s = scanner();
        let mut bytes = mark("D;7");
        bytes.extend(mark("A"));
        bytes.extend(osc7("file:///C:/here"));
        bytes.extend(b"prompt> ");
        bytes.extend(mark("B"));
        bytes.extend(b"make\r\n");
        bytes.extend(mark("C"));
        assert_eq!(s.feed(&bytes), path(r"C:\here"));
        assert_eq!(shell(&s), (Running, Some(7)));

        let mut bytes = mark("C");
        bytes.extend(b"output");
        bytes.extend(mark("D;0"));
        assert_eq!(s.feed(&bytes), None);
        assert_eq!(shell(&s), (Idle, Some(0)), "the last mark of a read wins");
    }

    #[test]
    fn sequences_that_only_look_like_a_mark_are_ignored() {
        let mut s = scanner();
        for bytes in [
            &b"\x1b]1337;C\x07"[..],
            b"\x1b]13;3;C\x07",
            b"\x1b]133C\x07",
            b"\x1b]133\x07",
            b"\x1b]133:C\x07",
            b"\x1b]0;133;C\x07",
            b"\x1b]7;133;C\x07",
            b"\x1b] 133;C\x07",
            b"\x1b[133;C\x07",
            b"\x1bP133;C\x1b\\",
            b"]133;C\x07",
            b"133;C\x07",
        ] {
            s.feed(bytes);
            assert_eq!(
                shell(&s),
                (Idle, None),
                "{:?}",
                String::from_utf8_lossy(bytes)
            );
        }
        s.feed(&mark("C"));
        assert_eq!(shell(&s), (Running, None));
    }

    #[test]
    fn a_mark_that_is_cut_short_is_dropped() {
        let mut s = scanner();
        s.feed(b"\x1b]133;C\x1bx\x07");
        assert_eq!(shell(&s), (Idle, None), "ESC x");
        s.feed(b"\x1b]133;C\x18\x07");
        assert_eq!(shell(&s), (Idle, None), "CAN");
        s.feed(b"\x1b]133;C\x1a\x1b\\");
        assert_eq!(shell(&s), (Idle, None), "SUB");
        s.feed(b"\x1b]133;C;cmd=ls\x18\x07");
        assert_eq!((shell(&s), name(&s)), ((Idle, None), None), "a cut name");
        s.feed(b"\x1b]133;C");
        assert_eq!(shell(&s), (Idle, None), "no terminator yet");
        s.feed(b"\x1b]133;D;9\x07");
        assert_eq!(shell(&s), (Idle, Some(9)), "a new sequence starts over");
        s.feed(b"\x1b]133;D;5\x1b]133;C\x07");
        assert_eq!(shell(&s), (Running, Some(9)), "the D mark never ended");
        s.feed(b"\x1b]133;\x00D\x1f;6\x07");
        assert_eq!(
            shell(&s),
            (Idle, Some(6)),
            "vte skips C0 bytes inside an OSC, so the scanner does too"
        );
    }

    #[test]
    fn an_oversized_mark_is_dropped_and_holds_no_more_than_the_cap() {
        let mut s = scanner();
        let fits = format!("C;{}", "a".repeat(MAX_PAYLOAD - 4 - 2));
        assert_eq!(fits.len() + 4, MAX_PAYLOAD);
        s.feed(&mark(&fits));
        assert_eq!(shell(&s), (Running, None), "the cap itself fits");
        s.feed(&mark("D;1"));

        s.feed(&mark(&format!("{fits}a")));
        assert_eq!(shell(&s), (Idle, Some(1)), "one byte over");

        let huge = format!("C;cmd={}", "a".repeat(MAX_PAYLOAD));
        s.feed(&mark(&huge));
        assert_eq!(
            (shell(&s), name(&s)),
            ((Idle, Some(1)), None),
            "an oversized mark never starts a command, named or not"
        );

        s.feed(b"\x1b]133;D;");
        for _ in 0..256 {
            s.feed(&[b'9'; 4096]);
            assert!(s.payload.len() <= MAX_PAYLOAD, "{}", s.payload.len());
            assert!(s.payload.capacity() <= 2 * MAX_PAYLOAD);
        }
        s.feed(b"\x07");
        assert_eq!(shell(&s), (Idle, Some(1)), "truncated, so not a mark");
        s.feed(&mark("C"));
        assert_eq!(shell(&s), (Running, Some(1)));
    }

    #[test]
    fn hostile_marks_never_panic_and_leave_the_scanner_usable() {
        const PIECES: [&[u8]; 23] = [
            b"\x1b]133;",
            b"\x1b]133;C",
            b"\x1b]133;C;cmd=",
            b"cmd=",
            b"cmd=\x1b]133;C",
            b"\x1b]133;D;",
            b"\x1b]",
            b"\x1b",
            b"\x1b\\",
            b"\x07",
            b"\x18",
            b"\x00",
            b"133;",
            b"A",
            b"C",
            b"D",
            b";",
            b"-",
            b"7",
            b"99999999999",
            b"\xff",
            b"\xd9\xa3",
            b"text",
        ];
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = move |below: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % below as u64) as usize
        };
        let mut stream = Vec::new();
        while stream.len() < 400_000 {
            stream.extend_from_slice(PIECES[next(PIECES.len())]);
        }

        let mut s = scanner();
        let (mut flips, mut codes) = (0, 0);
        let mut rest = &stream[..];
        while !rest.is_empty() {
            let (chunk, tail) = rest.split_at(next(64).min(rest.len()));
            rest = tail;
            let before = shell(&s);
            s.feed(chunk);
            flips += (shell(&s).0 != before.0) as usize;
            codes += (shell(&s).1 != before.1) as usize;
            if let Some(got) = name(&s) {
                assert!(got.len() <= 128, "{got:?}");
                assert!(!got.chars().any(char::is_control), "{got:?}");
                assert_eq!(shell(&s).0, Running, "a name with nothing running");
            }
            assert!(s.payload.len() <= MAX_PAYLOAD);
        }
        assert!(flips >= 100, "the stream must hold real marks: {flips}");
        assert!(codes >= 100, "the stream must hold real codes: {codes}");
        s.feed(b"\x07");
        s.feed(&mark("C"));
        assert_eq!(shell(&s).0, Running);
        s.feed(&mark("D;4"));
        assert_eq!(shell(&s), (Idle, Some(4)));
        s.feed(&mark("C;cmd=claude"));
        assert_eq!(name(&s).as_deref(), Some("claude"));
    }
}
