//! Finds the longest `powershell.exe ... -EncodedCommand <arg>` command line
//! that `Pty::spawn` still accepts, by bisection.
//!
//! `cargo run -p vt-core --example spawn_limit`

use std::time::{Duration, Instant};

use portable_pty::CommandBuilder;
use vt_core::pty::Pty;
use vt_core::{TermSize, Terminal};

fn b64(bytes: &[u8]) -> String {
    const T: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = ((b[0] as u32) << 16) | ((b[1] as u32) << 8) | b[2] as u32;
        out.push(T[(n >> 18 & 63) as usize] as char);
        out.push(T[(n >> 12 & 63) as usize] as char);
        out.push(if chunk.len() > 1 {
            T[(n >> 6 & 63) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            T[(n & 63) as usize] as char
        } else {
            '='
        });
    }
    out
}

fn utf16le(s: &str) -> Vec<u8> {
    s.encode_utf16().flat_map(|u| u.to_le_bytes()).collect()
}

const ARGS: [&str; 4] = ["-NoLogo", "-NoProfile", "-NoExit", "-EncodedCommand"];

fn script_of(len: usize) -> String {
    let mut s = String::from("#");
    s.push_str(&"x".repeat(len.saturating_sub(6)));
    s.push_str("\nexit");
    s
}

/// The command line portable-pty hands to CreateProcessW: the exe, quoted, then
/// each argument.
fn cmdline_len(encoded: &str) -> usize {
    let exe = r"C:\WINDOWS\System32\WindowsPowerShell\v1.0\powershell.exe";
    exe.len() + 2 + ARGS.iter().map(|a| a.len() + 1).sum::<usize>() + 1 + encoded.len()
}

fn spawns(encoded: &str) -> Result<(), String> {
    let size = TermSize::new(100, 20);
    let mut cmd = CommandBuilder::new("powershell.exe");
    cmd.args(ARGS);
    cmd.arg(encoded);
    let mut pty = match Pty::spawn(cmd, size) {
        Ok(pty) => pty,
        Err(e) => return Err(format!("{e}")),
    };
    let mut term = Terminal::new(size);
    let _ = pty.write(b"exit\r");
    let deadline = Instant::now() + Duration::from_secs(10);
    while pty.child_exited().is_none() && Instant::now() < deadline {
        let bytes = pty.drain(20).bytes;
        if bytes.is_empty() {
            std::thread::sleep(Duration::from_millis(5));
            continue;
        }
        term.feed(&bytes);
        let replies = term.take_pty_replies();
        if !replies.is_empty() {
            let _ = pty.write(&replies);
        }
    }
    Ok(())
}

fn main() {
    let mut lo = 0usize;
    let mut hi = 40_000usize;
    let mut last_err = String::new();
    while hi - lo > 1 {
        let mid = (lo + hi) / 2;
        let encoded = b64(&utf16le(&script_of(mid)));
        match spawns(&encoded) {
            Ok(()) => {
                println!("script {mid} -> arg {} chars: ok", encoded.len());
                lo = mid;
            }
            Err(e) => {
                println!("script {mid} -> arg {} chars: {e}", encoded.len());
                last_err = e;
                hi = mid;
            }
        }
    }
    let ok = b64(&utf16le(&script_of(lo)));
    let bad = b64(&utf16le(&script_of(hi)));
    println!();
    println!(
        "largest script that spawns: {lo} bytes, arg {} chars, command line {} chars",
        ok.len(),
        cmdline_len(&ok)
    );
    println!(
        "smallest that fails: {hi} bytes, arg {} chars, command line {} chars",
        bad.len(),
        cmdline_len(&bad)
    );
    println!("the failure: {last_err}");
}
