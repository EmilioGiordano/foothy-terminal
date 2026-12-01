use std::io::{Read, Write};
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::sync::{Arc, Mutex};

use portable_pty::{CommandBuilder, MasterPty, PtySize, native_pty_system};

use crate::TermSize;

pub enum PtyEvent {
    Output(Vec<u8>),
    Eof,
}

/// Split out so it can be exercised without spawning a shell.
fn drain_from(rx: &Receiver<PtyEvent>, max_reads: usize) -> Drained {
    let mut bytes = Vec::new();
    let mut eof = false;
    let mut more = false;
    for i in 0..max_reads {
        match rx.try_recv() {
            Ok(PtyEvent::Output(mut b)) => {
                bytes.append(&mut b);
                more = i + 1 == max_reads;
            }
            Ok(PtyEvent::Eof) | Err(TryRecvError::Disconnected) => {
                eof = true;
                more = false;
                break;
            }
            Err(TryRecvError::Empty) => {
                more = false;
                break;
            }
        }
    }
    Drained { bytes, eof, more }
}

/// One bounded read of the child's output.
pub struct Drained {
    pub bytes: Vec<u8>,
    /// The session ended.
    pub eof: bool,
    /// The cap was reached and there is still data waiting.
    pub more: bool,
}

pub struct Pty {
    master: Option<Box<dyn MasterPty + Send>>,
    writer: Box<dyn Write + Send>,
    rx: Receiver<PtyEvent>,
    exit: Arc<Mutex<Option<portable_pty::ExitStatus>>>,
    pid: Option<u32>,
}

fn pty_size(size: TermSize) -> PtySize {
    PtySize {
        rows: size.screen_lines as u16,
        cols: size.columns as u16,
        pixel_width: 0,
        pixel_height: 0,
    }
}

pub type Waker = Arc<dyn Fn() + Send + Sync + 'static>;

impl Pty {
    pub fn spawn(cmd: CommandBuilder, size: TermSize) -> anyhow::Result<Self> {
        Self::spawn_with_waker(cmd, size, None)
    }

    /// `waker` is called whenever bytes arrive, so the UI can stay event-driven
    /// instead of polling (docs/02 §3 rule 10: idle must cost 0% CPU).
    pub fn spawn_with_waker(
        cmd: CommandBuilder,
        size: TermSize,
        waker: Option<Waker>,
    ) -> anyhow::Result<Self> {
        let pair = native_pty_system().openpty(pty_size(size))?;
        let mut child = pair.slave.spawn_command(cmd)?;
        let pid = child.process_id();

        // Holding the slave open keeps the master from ever seeing EOF.
        drop(pair.slave);

        let mut reader = pair.master.try_clone_reader()?;
        let writer = pair.master.take_writer()?;

        let (tx, rx) = channel();
        let read_waker = waker.clone();
        std::thread::spawn(move || {
            let mut buf = [0u8; 24 * 1024];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) | Err(_) => {
                        let _ = tx.send(PtyEvent::Eof);
                        if let Some(w) = &read_waker {
                            w();
                        }
                        break;
                    }
                    Ok(n) => {
                        if tx.send(PtyEvent::Output(buf[..n].to_vec())).is_err() {
                            break;
                        }
                        if let Some(w) = &read_waker {
                            w();
                        }
                    }
                }
            }
        });

        // ConPTY keeps the master open after the child exits, so the child's
        // status is the only end-of-session signal. It is polled rather than
        // waited on because portable-pty's `wait()` blocks forever here: its
        // WaitForSingleObject on the ConPTY process handle never signals, while
        // `try_wait()` reports the exit correctly. A sleeping thread costs
        // nothing and keeps the event loop itself free of polling.
        let exit = Arc::new(Mutex::new(None));
        let slot = Arc::clone(&exit);
        std::thread::spawn(move || {
            loop {
                match child.try_wait() {
                    Ok(Some(status)) => {
                        *slot.lock().unwrap() = Some(status);
                        if let Some(w) = &waker {
                            w();
                        }
                        break;
                    }
                    Ok(None) => std::thread::sleep(std::time::Duration::from_millis(50)),
                    Err(_) => break,
                }
            }
        });

        Ok(Self {
            master: Some(pair.master),
            writer,
            rx,
            exit,
            pid,
        })
    }

    pub fn detached(writer: Box<dyn Write + Send>) -> (Self, Sender<PtyEvent>) {
        Self::detached_as(None, writer)
    }

    pub fn detached_as(
        pid: Option<u32>,
        writer: Box<dyn Write + Send>,
    ) -> (Self, Sender<PtyEvent>) {
        let (tx, rx) = channel();
        let pty = Self {
            master: None,
            writer,
            rx,
            exit: Arc::new(Mutex::new(None)),
            pid,
        };
        (pty, tx)
    }

    pub fn write(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        self.writer.write_all(bytes)?;
        self.writer.flush()
    }

    pub fn resize(&self, size: TermSize) -> anyhow::Result<()> {
        if let Some(master) = self.master.as_ref() {
            master.resize(pty_size(size))?;
        }
        Ok(())
    }

    /// Bounded per turn (docs/02 §3 rule 7): one noisy pane must not starve the
    /// others. `more` says the cap was hit with data still queued, and the caller
    /// must come back: the waker only fires for *new* bytes, so whatever is left
    /// would otherwise sit unread until the child happens to write again.
    pub fn drain(&self, max_reads: usize) -> Drained {
        drain_from(&self.rx, max_reads)
    }

    pub fn child_exited(&self) -> Option<portable_pty::ExitStatus> {
        self.exit.lock().unwrap().clone()
    }

    pub fn process_id(&self) -> Option<u32> {
        self.pid
    }
}

impl Write for Pty {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.writer.write(bytes)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.writer.flush()
    }
}

impl Drop for Pty {
    fn drop(&mut self) {
        // ClosePseudoConsole blocks until the reader unblocks, and under ConPTY
        // that can be never. Closing off-thread keeps the caller responsive: a
        // UI thread that drops a Pty inline would freeze the window.
        if let Some(master) = self.master.take() {
            std::thread::spawn(move || drop(master));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Terminal;
    use std::time::{Duration, Instant};

    /// ConPTY blocks the child on its startup DSR query until the terminal
    /// answers, so a test that does not pump the replies never lets the child
    /// run at all, let alone exit.
    fn run_until_exit(mut pty: Pty, size: TermSize) -> Option<portable_pty::ExitStatus> {
        let mut term = Terminal::new(size);
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            let bytes = pty.drain(10).bytes;
            if !bytes.is_empty() {
                term.feed(&bytes);
                let replies = term.take_pty_replies();
                if !replies.is_empty() {
                    let _ = pty.write(&replies);
                }
            }
            if let Some(status) = pty.child_exited() {
                return Some(status);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        None
    }

    #[test]
    fn a_capped_drain_says_there_is_more_and_loses_nothing() {
        let (tx, rx) = channel();
        for _ in 0..5 {
            tx.send(PtyEvent::Output(vec![b'x'])).unwrap();
        }

        let mut collected = Vec::new();
        let mut rounds = 0;
        loop {
            let read = drain_from(&rx, 2);
            collected.extend_from_slice(&read.bytes);
            rounds += 1;
            assert!(rounds < 10, "should not spin forever");
            if !read.more {
                break;
            }
        }
        assert_eq!(collected.len(), 5, "capping a read must not drop bytes");
        assert!(rounds >= 3, "5 items with a cap of 2 needs several rounds");
    }

    #[test]
    fn an_uncapped_drain_reports_nothing_left() {
        let (tx, rx) = channel();
        tx.send(PtyEvent::Output(vec![b'a', b'b'])).unwrap();
        let read = drain_from(&rx, 10);
        assert_eq!(read.bytes, b"ab");
        assert!(!read.more);
        assert!(!read.eof);
    }

    #[test]
    fn eof_stops_the_drain() {
        let (tx, rx) = channel();
        tx.send(PtyEvent::Output(vec![b'a'])).unwrap();
        tx.send(PtyEvent::Eof).unwrap();
        tx.send(PtyEvent::Output(vec![b'z'])).unwrap();
        let read = drain_from(&rx, 10);
        assert_eq!(read.bytes, b"a");
        assert!(read.eof);
        assert!(!read.more);
    }

    #[derive(Clone, Default)]
    struct Shared(Arc<Mutex<Vec<u8>>>);

    impl Write for Shared {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_detached_pty_reads_its_sender_and_writes_to_its_writer() {
        let sink = Shared::default();
        let (mut pty, tx) = Pty::detached(Box::new(sink.clone()));
        assert_eq!(pty.process_id(), None);
        assert!(pty.child_exited().is_none());
        let (named, _named_tx) = Pty::detached_as(Some(7), Box::new(sink.clone()));
        assert_eq!(named.process_id(), Some(7));

        tx.send(PtyEvent::Output(b"in".to_vec())).unwrap();
        let read = pty.drain(10);
        assert_eq!(read.bytes, b"in");
        assert!(!read.eof, "the sender is still alive");

        pty.write(b"one,").unwrap();
        Write::write_all(&mut pty, b"two").unwrap();
        assert_eq!(*sink.0.lock().unwrap(), b"one,two");

        drop(tx);
        assert!(pty.drain(10).eof);
    }

    #[test]
    fn child_exit_is_reported() {
        let size = TermSize::new(40, 10);
        let mut cmd = CommandBuilder::new("cmd.exe");
        cmd.args(["/c", "exit"]);
        let pty = Pty::spawn(cmd, size).expect("spawn");
        assert!(
            run_until_exit(pty, size).is_some(),
            "the child exited but child_exited() never reported it"
        );
    }

    #[test]
    fn the_pid_is_the_one_the_child_reports_for_itself() {
        let size = TermSize::new(40, 10);
        let mut cmd = CommandBuilder::new("powershell.exe");
        cmd.args([
            "-NoLogo",
            "-NoProfile",
            "-Command",
            "Write-Output \"pid=$PID.\"; Start-Sleep -Seconds 30",
        ]);
        let mut pty = Pty::spawn(cmd, size).expect("spawn");
        let pid = pty.process_id().expect("a spawned child has a pid");

        let mut term = Terminal::new(size);
        let wanted = format!("pid={pid}.");
        let deadline = Instant::now() + Duration::from_secs(20);
        while !term.screen_text().contains(&wanted) && Instant::now() < deadline {
            let bytes = pty.drain(10).bytes;
            if !bytes.is_empty() {
                term.feed(&bytes);
                let replies = term.take_pty_replies();
                if !replies.is_empty() {
                    let _ = pty.write(&replies);
                }
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let screen = term.screen_text();
        assert!(
            screen.contains(&wanted),
            "process_id() said {pid}, the child printed: {screen:?}"
        );
    }

    #[test]
    fn exit_wakes_the_event_loop() {
        use std::sync::atomic::{AtomicBool, Ordering};

        let size = TermSize::new(40, 10);
        let woke = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&woke);
        let mut cmd = CommandBuilder::new("cmd.exe");
        cmd.args(["/c", "exit"]);
        let pty = Pty::spawn_with_waker(
            cmd,
            size,
            Some(Arc::new(move || flag.store(true, Ordering::SeqCst))),
        )
        .expect("spawn");

        assert!(
            run_until_exit(pty, size).is_some(),
            "the exit went unreported"
        );
        assert!(
            woke.load(Ordering::SeqCst),
            "the exit did not wake the event loop"
        );
    }
}
