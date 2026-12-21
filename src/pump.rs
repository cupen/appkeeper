//! Log pumps: one thread per child output stream. Each line is pushed into
//! an in-memory ring buffer (for `log --tail/--follow` and the web console),
//! broadcast to bounded subscribers, and appended to the on-disk log file
//! with size-based rotation.
//!
//! Backpressure boundary (log-management capability, 输出排空零反压): the
//! pump thread is the only thing draining the child's pipe. Nothing below it
//! — file writes, rotation, ring contention, slow or stalled subscribers —
//! may stop it for longer than one bounded flush. File work is batched
//! (≥[`FLUSH_BYTES`] or a drained pipe), and subscriber delivery is
//! non-blocking: a slow viewer only loses its own copy (surfaced as a Gap),
//! never the child's throughput.

use std::collections::VecDeque;
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use log::{debug, warn};

use crate::metrics::RateCounter;

/// Upper bound for one pending batch (an oversized single line carried in
/// the leftover still triggers a flush once it completes).
const FLUSH_BYTES: usize = 256 * 1024;
/// Subscriber queue depth in batches. Depth × batch ≈ 16 MiB in flight per
/// subscriber — a normally-consuming client never triggers a Gap.
pub(crate) const SUB_CHANNEL_BATCHES: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Stream {
    Out,
    Err,
}

impl Stream {
    pub fn suffix(self) -> &'static str {
        match self {
            Stream::Out => "out",
            Stream::Err => "err",
        }
    }
}

/// One delivery unit for a live subscriber: a batch of complete lines, or a
/// loss marker telling the consumer that N earlier lines will never arrive
/// on this channel (they remain intact in the ring and on disk).
#[derive(Debug, Clone, PartialEq)]
pub enum SubItem {
    Lines(Vec<String>),
    Gap(u64),
}

struct Subscriber {
    tx: SyncSender<SubItem>,
    /// Lines dropped because this subscriber's queue was full; delivered as
    /// a Gap before the next successful batch.
    dropped: u64,
}

impl Subscriber {
    /// Non-blocking delivery (零反压: the pump never waits on a viewer). A
    /// full or disconnected queue only drops THIS subscriber's copy.
    fn deliver(&mut self, lines: &[String]) -> bool {
        if self.dropped > 0 {
            let n = std::mem::replace(&mut self.dropped, 0);
            match self.tx.try_send(SubItem::Gap(n)) {
                Ok(()) => {}
                Err(TrySendError::Full(_)) => {
                    self.dropped = n + lines.len() as u64;
                    return true;
                }
                Err(TrySendError::Disconnected(_)) => return false,
            }
        }
        match self.tx.try_send(SubItem::Lines(lines.to_vec())) {
            Ok(()) => true,
            Err(TrySendError::Full(_)) => {
                self.dropped += lines.len() as u64;
                true
            }
            Err(TrySendError::Disconnected(_)) => false,
        }
    }
}

/// One program's shared log buffer: stdout and stderr entries in one arrival
/// queue under a single byte budget. [`Ring`] handles expose the per-stream
/// tail/subscribe/rate API on top of it.
struct Entry {
    stream: Stream,
    text: String,
}

struct BufferInner {
    /// Arrival order across both streams; eviction always pops the front.
    entries: VecDeque<Entry>,
    /// Sum of `text.len()` (UTF-8 bytes, no newline) of every entry.
    bytes: u64,
    /// Program-wide budget in UTF-8 text bytes (out+err combined).
    budget: u64,
    subs_out: Vec<Subscriber>,
    subs_err: Vec<Subscriber>,
}

impl BufferInner {
    fn subs_mut(&mut self, stream: Stream) -> &mut Vec<Subscriber> {
        match stream {
            Stream::Out => &mut self.subs_out,
            Stream::Err => &mut self.subs_err,
        }
    }
}

/// The largest UTF-8 prefix of `text` whose byte length does not exceed
/// `budget`. An empty prefix is a legal result (a very small budget).
fn utf8_prefix(text: &str, budget: u64) -> &str {
    let max = text
        .len()
        .min(usize::try_from(budget).unwrap_or(usize::MAX));
    let mut end = max;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// A per-stream handle into a program's shared byte-budgeted log buffer.
/// Handles created by [`Ring::pair`] share the same entries/budget (out and
/// err participate in one global eviction order) while each keeps its own
/// subscriber list and line-rate counter.
pub struct Ring {
    shared: Arc<Mutex<BufferInner>>,
    stream: Stream,
    rate: RateCounter,
}

impl Ring {
    /// Create the two stream handles of one program sharing a single
    /// `budget_bytes` buffer (stdout + stderr combined).
    pub fn pair(budget_bytes: u64) -> (Arc<Ring>, Arc<Ring>) {
        let shared = Arc::new(Mutex::new(BufferInner {
            entries: VecDeque::new(),
            bytes: 0,
            budget: budget_bytes,
            subs_out: Vec::new(),
            subs_err: Vec::new(),
        }));
        let out = Arc::new(Ring {
            shared: Arc::clone(&shared),
            stream: Stream::Out,
            rate: RateCounter::new(),
        });
        let err = Arc::new(Ring {
            shared,
            stream: Stream::Err,
            rate: RateCounter::new(),
        });
        (out, err)
    }

    /// Append a batch of complete lines: one rate add, one lock, one
    /// delivery attempt per subscriber of this stream. Only the in-memory
    /// buffer and the subscribers see truncation; callers keep the original
    /// batch for the file sink and terminal echo.
    pub fn push_batch(&self, lines: &[String]) {
        if lines.is_empty() {
            return;
        }
        self.rate.bump_by(lines.len() as u64);
        let mut g = self.shared.lock().unwrap();
        let budget = g.budget;
        let mut delivered: Vec<String> = Vec::with_capacity(lines.len());
        for line in lines {
            let text = if line.len() as u64 > budget {
                // A single line larger than the whole budget: evict every
                // older entry of the program, then keep the longest valid
                // UTF-8 prefix that fits.
                g.entries.clear();
                g.bytes = 0;
                utf8_prefix(line, budget).to_string()
            } else {
                // Normal line: evict the oldest whole lines (out/err mixed)
                // until the new line fits; the newest line itself is never
                // truncated in this branch.
                while g.bytes + line.len() as u64 > budget {
                    let Some(old) = g.entries.pop_front() else {
                        break;
                    };
                    g.bytes -= old.text.len() as u64;
                }
                line.clone()
            };
            g.bytes += text.len() as u64;
            g.entries.push_back(Entry {
                stream: self.stream,
                text: text.clone(),
            });
            delivered.push(text);
        }
        g.subs_mut(self.stream)
            .retain_mut(|s| s.deliver(&delivered));
    }

    #[allow(dead_code)] // single-line convenience; hot path is push_batch
    pub fn push(&self, line: String) {
        self.push_batch(std::slice::from_ref(&line));
    }

    /// The most recent `n` lines of this stream, oldest first. Lines of the
    /// other stream are filtered out even though both share the budget.
    pub fn tail(&self, n: usize) -> Vec<String> {
        let g = self.shared.lock().unwrap();
        let mut out: Vec<String> = g
            .entries
            .iter()
            .rev()
            .filter(|e| e.stream == self.stream)
            .take(n)
            .map(|e| e.text.clone())
            .collect();
        out.reverse();
        out
    }

    /// Subscribe to live batches of this stream. The channel is bounded:
    /// consuming slower than the pump produces loses only this subscriber's
    /// undelivered batches (signalled via [`SubItem::Gap`]); it can never
    /// slow the child, the ring, or the log files.
    pub fn subscribe(&self) -> Receiver<SubItem> {
        let (tx, rx) = mpsc::sync_channel(SUB_CHANNEL_BATCHES);
        self.shared
            .lock()
            .unwrap()
            .subs_mut(self.stream)
            .push(Subscriber { tx, dropped: 0 });
        rx
    }

    /// The rate counter of this stream (rotation is driven by the metrics
    /// sampler; reading works at any time). Counts lines, not bytes.
    pub fn rate(&self) -> &RateCounter {
        &self.rate
    }

    /// Clear the rate window (program restart: the previous process's rates
    /// must not bleed into the new one).
    pub fn reset_rate(&self) {
        self.rate.reset();
    }
}

/// Optional on-disk sink for a pump. `None` means no log file exists at all:
/// the log directory is never resolved, created or rotated — only the
/// in-memory ring and its subscribers receive the output.
#[derive(Debug, Clone)]
pub enum FileSink {
    None,
    Disk {
        log_dir: PathBuf,
        max_size: Option<u64>,
        keep: u32,
    },
}

/// Optional terminal echo sink for a pump (the dev foreground shapes).
#[derive(Debug, Clone)]
pub enum EchoMode {
    None,
    /// Raw bytes, written and flushed as soon as they are read (half lines and
    /// output without a newline are immediately visible).
    Raw,
    /// Each complete line (and the trailing partial line at EOF) prefixed with
    /// `[<name>] `, written and flushed as soon as the line is parsed.
    Prefixed(String),
}

/// Where an echo sink writes. Production uses the process stdout/stderr;
/// tests inject a capture writer.
pub enum Echo {
    None,
    Raw(Box<dyn Write + Send>),
    Prefixed {
        name: String,
        writer: Box<dyn Write + Send>,
    },
}

impl Echo {
    /// Echo the raw bytes of one pipe read, immediately (dev single program).
    fn raw_bytes(&mut self, bytes: &[u8]) {
        if let Echo::Raw(writer) = self {
            let _ = writer.write_all(bytes);
            let _ = writer.flush();
        }
    }

    /// Echo one complete line with its `[<name>] ` prefix, immediately. The
    /// bytes are identical to `writeln!(out, "[{name}] {line}")`.
    fn complete_line(&mut self, line: &str) {
        if let Echo::Prefixed { name, writer } = self {
            let mut out = String::with_capacity(name.len() + line.len() + 4);
            out.push('[');
            out.push_str(name);
            out.push_str("] ");
            out.push_str(line);
            out.push('\n');
            let _ = writer.write_all(out.as_bytes());
            let _ = writer.flush();
        }
    }
}

/// One stream's resolved file destination.
#[derive(Debug, Clone)]
pub(crate) struct FileTarget {
    path: PathBuf,
    max_size: Option<u64>,
    keep: u32,
}

impl FileTarget {
    pub(crate) fn new(path: PathBuf, max_size: Option<u64>, keep: u32) -> Self {
        Self {
            path,
            max_size,
            keep,
        }
    }
}

impl FileSink {
    fn target(&self, name: &str, stream: Stream) -> Option<FileTarget> {
        match self {
            FileSink::None => None,
            FileSink::Disk {
                log_dir,
                max_size,
                keep,
            } => Some(FileTarget::new(
                log_path(log_dir, name, stream),
                *max_size,
                *keep,
            )),
        }
    }
}

pub struct PumpSet {
    handles: Vec<JoinHandle<()>>,
}

impl PumpSet {
    /// Wait for both pump threads. Only safe when the child's pipe writers
    /// are known dead (normal EOF); see [`Drop`][PumpSet::drop] for why the
    /// teardown path must NOT join.
    #[allow(dead_code)]
    pub fn join(&mut self) {
        for h in self.handles.drain(..) {
            let _ = h.join();
        }
    }

    /// Wait up to `timeout` for both pump threads to observe EOF and finish.
    /// Foreground dev shapes wait briefly so the last output reaches the
    /// terminal before `ak dev` exits; the wait is bounded and still never
    /// joins, so an escaped grandchild holding the pipe cannot hang the run
    /// (the handles stay detached by `Drop`).
    pub fn drain_for(&mut self, timeout: Duration) {
        let deadline = Instant::now() + timeout;
        while !self.handles.iter().all(|h| h.is_finished()) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(2));
        }
    }
}

impl Drop for PumpSet {
    fn drop(&mut self) {
        // DETACH, never join. Joining here hangs the supervisor when a
        // child's pipeline grandchildren escape the process-group kill
        // (e.g. `timeout` puts its command in a new group): they keep the
        // pipe open, the pump never sees EOF, and stop()/shutdown would
        // block forever (线上事故级). A detached pump simply exits on EOF —
        // or with process exit — and holds only bounded resources
        // (Arc<Ring> + the log file handle).
        for h in self.handles.drain(..) {
            let _ = h; // detached
        }
    }
}

pub fn log_path(log_dir: &Path, name: &str, stream: Stream) -> PathBuf {
    log_dir.join(format!("{}.{}.log", name, stream.suffix()))
}

/// Start one pump thread per stream. Called right after spawn with the
/// child's piped stdout/stderr. The rings outlive the child so tails and
/// followers keep working after restarts.
pub fn start(
    out: std::process::ChildStdout,
    err: std::process::ChildStderr,
    name: &str,
    out_ring: Arc<Ring>,
    err_ring: Arc<Ring>,
    file_sink: FileSink,
    echo: EchoMode,
) -> PumpSet {
    start_readers(
        Box::new(out),
        Box::new(err),
        name,
        out_ring,
        err_ring,
        file_sink,
        echo,
    )
}

/// Generic-reader form of [`start`] (a pty master stream and an empty err
/// reader for the single-program terminal shape).
pub fn start_readers(
    out: Box<dyn Read + Send>,
    err: Box<dyn Read + Send>,
    name: &str,
    out_ring: Arc<Ring>,
    err_ring: Arc<Ring>,
    file_sink: FileSink,
    echo: EchoMode,
) -> PumpSet {
    let out_target = file_sink.target(name, Stream::Out);
    let err_target = file_sink.target(name, Stream::Err);
    let out_echo = match &echo {
        EchoMode::None => Echo::None,
        EchoMode::Raw => Echo::Raw(Box::new(std::io::stdout())),
        EchoMode::Prefixed(n) => Echo::Prefixed {
            name: n.clone(),
            writer: Box::new(std::io::stdout()),
        },
    };
    let err_echo = match &echo {
        EchoMode::None => Echo::None,
        EchoMode::Raw => Echo::Raw(Box::new(std::io::stderr())),
        EchoMode::Prefixed(n) => Echo::Prefixed {
            name: n.clone(),
            writer: Box::new(std::io::stderr()),
        },
    };
    let h_out = std::thread::Builder::new()
        .name(format!("pump-{name}-out"))
        .spawn(move || pump(out, out_ring, out_target, out_echo))
        .expect("failed to spawn pump thread");
    let h_err = std::thread::Builder::new()
        .name(format!("pump-{name}-err"))
        .spawn(move || pump(err, err_ring, err_target, err_echo))
        .expect("failed to spawn pump thread");
    PumpSet {
        handles: vec![h_out, h_err],
    }
}

/// Split a raw pipe chunk into complete lines, carrying an incomplete tail
/// over to the next chunk. Appends to `batch`; `bytes` counts line bytes
/// (+ newline) for flush thresholds. Each complete line is echoed immediately
/// (the echo sink never waits for the batch flush).
fn collect_lines(
    chunk: &[u8],
    leftover: &mut Vec<u8>,
    batch: &mut Vec<String>,
    bytes: &mut usize,
    echo: &mut Echo,
) {
    let mut start = 0usize;
    for (i, b) in chunk.iter().enumerate() {
        if *b == b'\n' {
            leftover.extend_from_slice(&chunk[start..i]);
            start = i + 1;
            let mut s = String::from_utf8_lossy(leftover).into_owned();
            if s.ends_with('\r') {
                s.pop();
            }
            *bytes += s.len() + 1;
            echo.complete_line(&s);
            batch.push(s);
            leftover.clear();
        }
    }
    leftover.extend_from_slice(&chunk[start..]);
}

/// One stream's open log file plus its rotation state.
struct FileOut {
    file: File,
    size: u64,
    path: PathBuf,
    limit: Option<u64>,
    keep: u32,
    warned: bool,
}

impl FileOut {
    fn open(target: FileTarget) -> std::io::Result<Self> {
        let mut file = open_append(&target.path)?;
        let size = file.seek(SeekFrom::End(0)).unwrap_or(0);
        Ok(Self {
            file,
            size,
            path: target.path,
            limit: target.max_size,
            keep: target.keep,
            warned: false,
        })
    }
}

/// Commit one batch: rotate if needed, append to the ring (memory is the
/// source of truth for tails/followers), then one file write. A missing file
/// sink skips opening, rotation and writing entirely. Write failure degrades
/// to memory-only and never blocks the pipe drain.
fn flush_batch(ring: &Ring, batch: &mut Vec<String>, mut file: Option<&mut FileOut>) {
    if batch.is_empty() {
        return;
    }
    if let Some(f) = file.as_deref_mut()
        && let Some(l) = f.limit
        && f.size >= l
    {
        match rotate_now(&f.path, f.keep) {
            Ok(new_file) => {
                f.file = new_file;
                f.size = 0;
            }
            Err(e) => {
                if !f.warned {
                    warn!("log rotation failed for {}: {e}", f.path.display());
                    f.warned = true;
                }
            }
        }
    }
    ring.push_batch(batch);
    if let Some(f) = file.as_deref_mut() {
        let mut data = batch.join("\n");
        data.push('\n');
        match f.file.write_all(data.as_bytes()) {
            Ok(()) => f.size += data.len() as u64,
            Err(e) => {
                if !f.warned {
                    warn!("cannot write log file {}: {e}", f.path.display());
                    f.warned = true;
                }
            }
        }
    }
    batch.clear();
}

/// `pub(crate)` for integration tests that push synthetic bursts through the
/// real flush path.
pub(crate) fn pump(reader: impl Read, ring: Arc<Ring>, target: Option<FileTarget>, mut echo: Echo) {
    let mut file = match target {
        None => None,
        Some(target) => {
            let log_path = target.path.clone();
            match FileOut::open(target) {
                Ok(f) => Some(f),
                Err(e) => {
                    warn!(
                        "cannot open log file {}: {e}; output goes to memory only",
                        log_path.display()
                    );
                    None
                }
            }
        }
    };
    let mut reader = reader;
    let mut buf = vec![0u8; 64 * 1024];
    let mut leftover: Vec<u8> = Vec::new();
    let mut batch: Vec<String> = Vec::new();
    let mut batch_bytes = 0usize;
    loop {
        let n = match reader.read(&mut buf) {
            Ok(0) => break, // EOF
            Ok(n) => n,
            Err(e) => {
                debug!("log pump read error: {e}");
                break;
            }
        };
        // Terminal echo happens on the parsed bytes/lines themselves, before
        // any batch flush (a high-speed producer must stay visible live).
        echo.raw_bytes(&buf[..n]);
        collect_lines(
            &buf[..n],
            &mut leftover,
            &mut batch,
            &mut batch_bytes,
            &mut echo,
        );
        // Complete lines from THIS read are committed right away: when the
        // program goes idle after a fast final read, waiting for another
        // read/EOF would strand them in the batch (the terminal echo is
        // already visible, but the ring, subscribers and log file would not
        // see them). One read carries at most 64 KiB, so the batch stays
        // bounded (the FLUSH_BYTES guard still caps an oversized line that
        // accumulated in `leftover`).
        if batch_bytes >= FLUSH_BYTES {
            flush_batch(&ring, &mut batch, file.as_mut());
            batch_bytes = 0;
        }
        if !batch.is_empty() {
            flush_batch(&ring, &mut batch, file.as_mut());
            batch_bytes = 0;
        }
    }
    // EOF: the trailing partial line (no final newline) still counts, then
    // flush whatever is pending.
    if !leftover.is_empty() {
        let s = String::from_utf8_lossy(&leftover).into_owned();
        echo.complete_line(&s);
        batch.push(s);
    }
    flush_batch(&ring, &mut batch, file.as_mut());
}

fn open_append(path: &Path) -> std::io::Result<File> {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    OpenOptions::new().create(true).append(true).open(path)
}

/// Archive name for rotation slot `i` (`.1.gz`, `.2.gz`, …).
fn archive_path(path: &Path, i: u32) -> PathBuf {
    let os = path.as_os_str().to_string_lossy();
    PathBuf::from(format!("{os}.{i}.gz"))
}

/// The pre-upgrade (uncompressed) archive name, cleaned up on the next shift.
fn numbered(path: &Path, i: u32) -> PathBuf {
    let os = path.as_os_str().to_string_lossy();
    PathBuf::from(format!("{os}.{i}"))
}

// -- rotation + archive compression -----------------------------------------
//
// The pump thread only takes the full file out of the write path, reopens the
// current file and enqueues the archive; gzip and the archive shift run on a
// single worker (design D2), so `flush_batch` never blocks on compression
// (log-management spec: 压缩不阻塞排空). A full or disconnected queue degrades
// to an uncompressed `.1` — content is never dropped.

/// Bound on pending compression jobs; past this a rotation degrades in place.
const ROTATION_QUEUE: usize = 1024;

struct RotationJob {
    /// The renamed full file awaiting compression.
    tmp: PathBuf,
    /// The live log path the archive belongs to (`…out.log`).
    current: PathBuf,
    keep: u32,
}

/// Queue entries: compression work, or a barrier used at shutdown to prove
/// the backlog was applied (so no archive is left as a `.tmp` on exit).
enum RotationMessage {
    Compress(RotationJob),
    Barrier(mpsc::Sender<()>),
}

static ROTATION_TX: std::sync::OnceLock<SyncSender<RotationMessage>> = std::sync::OnceLock::new();

fn rotation_sender() -> &'static SyncSender<RotationMessage> {
    ROTATION_TX.get_or_init(|| {
        let (tx, rx) = mpsc::sync_channel::<RotationMessage>(ROTATION_QUEUE);
        std::thread::Builder::new()
            .name("ak-log-compress".to_string())
            .spawn(move || {
                for msg in rx {
                    match msg {
                        RotationMessage::Compress(job) => compress_archive(job),
                        RotationMessage::Barrier(ack) => {
                            let _ = ack.send(());
                        }
                    }
                }
            })
            .expect("failed to spawn the log compression worker");
        tx
    })
}

/// Best-effort drain of the compression backlog, for the shutdown path: waits
/// until every job queued *so far* is applied. Returns `false` on timeout or
/// when the worker is gone (the jobs then stay as `.tmp`, never lost silently).
/// Bounded by `timeout` in total, so a stuck worker cannot hang the daemon.
pub fn flush_rotations(timeout: Duration) -> bool {
    if ROTATION_TX.get().is_none() {
        return true; // nothing was ever rotated: no worker, no backlog
    }
    let deadline = Instant::now() + timeout;
    let (ack_tx, ack_rx) = mpsc::channel();
    // A full queue means the worker is behind; wait for room rather than
    // degrading (this is the exit path, not the pump's write path).
    let mut msg = RotationMessage::Barrier(ack_tx);
    loop {
        match rotation_sender().try_send(msg) {
            Ok(()) => break,
            Err(TrySendError::Full(returned)) => {
                if Instant::now() >= deadline {
                    return false;
                }
                msg = returned;
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(TrySendError::Disconnected(_)) => return false,
        }
    }
    let remaining = deadline.saturating_duration_since(Instant::now());
    ack_rx.recv_timeout(remaining).is_ok()
}

/// A unique name for the full file while the worker compresses it (never
/// collides with an archive, so the shift cannot see it).
fn rotation_tmp(path: &Path) -> PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let os = path.as_os_str().to_string_lossy();
    PathBuf::from(format!("{os}.{seq}.{}.tmp", std::process::id()))
}

/// Rotate one stream: `keep = 0` drops the full file (no archive); otherwise
/// the file is renamed out of the way, reopened, and the archive is queued.
fn rotate_now(path: &Path, keep: u32) -> std::io::Result<File> {
    if keep == 0 {
        // Explicit opt-out: delete and reopen, no archive is produced.
        let _ = std::fs::remove_file(path);
        return open_append(path);
    }
    let tmp = rotation_tmp(path);
    std::fs::rename(path, &tmp)?;
    let file = match open_append(path) {
        Ok(f) => f,
        Err(e) => {
            // Put the file back: nothing was rotated after all.
            let _ = std::fs::rename(&tmp, path);
            return Err(e);
        }
    };
    let rejected = match rotation_sender().try_send(RotationMessage::Compress(RotationJob {
        tmp,
        current: path.to_path_buf(),
        keep,
    })) {
        Ok(()) => None,
        Err(TrySendError::Full(RotationMessage::Compress(job)))
        | Err(TrySendError::Disconnected(RotationMessage::Compress(job))) => Some(job),
        // Unreachable: only `Compress` is ever sent on this path.
        Err(_) => None,
    };
    if let Some(job) = rejected {
        // Never block the pump: keep the newest archive uncompressed.
        warn!(
            "log compression queue is busy; keeping an uncompressed archive for {}",
            job.current.display()
        );
        keep_uncompressed(&job.tmp, &job.current, job.keep);
    }
    Ok(file)
}

/// Degraded rotation: park the archive as `.1` (no gzip). Best effort — a
/// failure here still leaves the current file writable.
fn keep_uncompressed(tmp: &Path, current: &Path, keep: u32) {
    if keep == 0 {
        let _ = std::fs::remove_file(tmp);
        return;
    }
    let target = numbered(current, 1);
    let _ = std::fs::remove_file(&target);
    if let Err(e) = std::fs::rename(tmp, &target) {
        warn!(
            "cannot keep the uncompressed log archive {}: {e}",
            tmp.display()
        );
    }
}

/// Worker: drop the oldest, shift `.N.gz` -> `.N+1.gz`, then compress the
/// newest archive into `.1.gz` (falling back to an uncompressed `.1`).
fn compress_archive(job: RotationJob) {
    let archive = |i: u32| archive_path(&job.current, i);
    let legacy = |i: u32| numbered(&job.current, i);

    // Oldest slot: both the compressed archive and a pre-upgrade `.N`.
    let _ = std::fs::remove_file(archive(job.keep));
    let _ = std::fs::remove_file(legacy(job.keep));
    for i in (1..job.keep).rev() {
        let to = archive(i + 1);
        let _ = std::fs::remove_file(&to);
        let _ = std::fs::remove_file(legacy(i + 1));
        let from = archive(i);
        if from.exists()
            && let Err(e) = std::fs::rename(&from, &to)
        {
            warn!("cannot shift log archive {}: {e}", from.display());
        }
    }
    // Newest slot: compress, then clean the pre-upgrade `.1`.
    let target = archive(1);
    let _ = std::fs::remove_file(&target);
    let _ = std::fs::remove_file(legacy(1));
    match gzip_file(&job.tmp, &target) {
        Ok(()) => {
            let _ = std::fs::remove_file(&job.tmp);
        }
        Err(e) => {
            warn!(
                "log compression failed for {}: {e}; keeping an uncompressed archive",
                job.tmp.display()
            );
            keep_uncompressed(&job.tmp, &job.current, job.keep);
        }
    }
}

/// gzip `from` into `to` through a temp file, so readers never observe a
/// partially written archive.
fn gzip_file(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut input = std::io::BufReader::new(File::open(from)?);
    let tmp = PathBuf::from(format!("{}.tmp", to.display()));
    {
        let out = File::create(&tmp)?;
        let mut encoder = flate2::write::GzEncoder::new(
            std::io::BufWriter::new(out),
            flate2::Compression::default(),
        );
        std::io::copy(&mut input, &mut encoder)?;
        let mut out = encoder.finish()?;
        out.flush()?;
    }
    std::fs::rename(&tmp, to)
}

/// Env var the detached launcher sets so the daemon rotates its own log
/// (log-management spec: 后台守护日志按大小轮转). Absent in foreground and
/// service modes, which keep writing to stderr.
pub const DAEMON_LOG_ENV: &str = "AK_DAEMON_LOG_FILE";

/// A `Write` sink that rotates by size and enqueues gzip compression on the
/// shared worker. Used as `env_logger`'s `Target::Pipe` for the daemon's own
/// log, reusing the exact same archive contract as the child-log pumps.
pub struct RotatingWriter {
    file: File,
    size: u64,
    path: PathBuf,
    limit: u64,
    keep: u32,
}

impl RotatingWriter {
    /// Open (or create) `path` for appending and start tracking its size.
    pub fn open(path: PathBuf, limit: u64, keep: u32) -> std::io::Result<Self> {
        let file = open_append(&path)?;
        let size = file.metadata().map(|m| m.len()).unwrap_or(0);
        Ok(Self {
            file,
            size,
            path,
            limit,
            keep,
        })
    }
}

impl Write for RotatingWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if self.limit > 0 && self.size >= self.limit {
            match rotate_now(&self.path, self.keep) {
                Ok(file) => {
                    self.file = file;
                    self.size = 0;
                }
                Err(e) => {
                    // Keep logging: a failed rotation must not silence the
                    // daemon (and must not recurse into `log::`).
                    eprintln!(
                        "ak: warning: cannot rotate the daemon log {}: {e}",
                        self.path.display()
                    );
                }
            }
        }
        let written = self.file.write(buf)?;
        self.size += written as u64;
        Ok(written)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.file.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One out handle backed by its own shared per-program buffer.
    fn ring_out(budget_bytes: u64) -> Arc<Ring> {
        Ring::pair(budget_bytes).0
    }

    #[test]
    fn ring_tail_and_subscribe() {
        let r = ring_out(15);
        for i in 0..5 {
            r.push(format!("line{i}"));
        }
        assert_eq!(r.tail(10), vec!["line2", "line3", "line4"]);
        assert_eq!(r.tail(2), vec!["line3", "line4"]);
        let rx = r.subscribe();
        r.push("live".to_string());
        assert_eq!(
            rx.recv_timeout(std::time::Duration::from_millis(100))
                .unwrap(),
            SubItem::Lines(vec!["live".to_string()])
        );
    }

    #[test]
    fn rate_counts_without_viewers_and_resets() {
        let r = ring_out(10);
        for _ in 0..5 {
            r.push("x".to_string());
        }
        // Sampler normally rotates at 1 Hz; do it by hand here.
        r.rate().rotate();
        assert!(
            (r.rate().rate(1) - 5.0).abs() < 1e-9,
            "counts with no subscriber"
        );
        // Restart semantics: window clears, old lines don't count afterwards.
        r.reset_rate();
        assert_eq!(r.rate().rate(1), 0.0);
        r.push("after-restart".to_string());
        r.rate().rotate();
        assert!((r.rate().rate(1) - 1.0).abs() < 1e-9);
    }

    #[test]
    fn slow_subscriber_gets_gap_ring_and_disk_stay_complete() {
        let tmp = std::env::temp_dir().join(format!("ak-test-gap-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&tmp);
        let ring = ring_out(100_000);
        let path = tmp.join("g.log");
        let mut file = FileOut::open(FileTarget::new(path.clone(), None, 2)).unwrap();

        let rx = ring.subscribe();
        // Fill the subscriber's bounded queue, then overflow it.
        let total_batches = SUB_CHANNEL_BATCHES + 8;
        for b in 0..total_batches {
            let lines: Vec<String> = (0..10).map(|i| format!("b{b}l{i}")).collect();
            flush_batch(&ring, &mut lines.clone(), Some(&mut file));
        } // Ring has every line even though the subscriber queue overflowed.
        assert_eq!(ring.tail(10000).len(), total_batches * 10);
        // Drain the queue: batches only — no Gap ever made it in while the
        // queue was full; the loss is accounted on the subscriber.
        let mut seen_lines = 0usize;
        let mut seen_gaps = 0u64;
        while let Ok(item) = rx.try_recv() {
            match item {
                SubItem::Lines(v) => seen_lines += v.len(),
                SubItem::Gap(n) => seen_gaps += n,
            }
        }
        assert_eq!(seen_lines, SUB_CHANNEL_BATCHES * 10);
        assert_eq!(seen_gaps, 0);
        // One more batch: the pending loss is delivered as a Gap BEFORE it.
        let fresh = vec!["fresh".to_string()];
        flush_batch(&ring, &mut fresh.clone(), Some(&mut file));
        match rx
            .recv_timeout(std::time::Duration::from_millis(100))
            .unwrap()
        {
            SubItem::Gap(n) => assert_eq!(n, 8 * 10, "exactly the dropped lines"),
            SubItem::Lines(_) => panic!("gap must precede the next delivered batch"),
        }
        match rx
            .recv_timeout(std::time::Duration::from_millis(100))
            .unwrap()
        {
            SubItem::Lines(v) => assert_eq!(v, fresh),
            SubItem::Gap(_) => panic!("unexpected second gap"),
        }
        // Disk copy is complete: all 720 batch lines plus the fresh one.
        let content = std::fs::read_to_string(&path).unwrap();
        assert_eq!(content.lines().count(), total_batches * 10 + 1);
        let _ = std::fs::remove_dir_all(tmp);
    }

    #[test]
    fn gap_precedes_next_delivered_batch() {
        let r = ring_out(1000);
        let rx = r.subscribe();
        // Overflow the queue without draining it.
        for b in 0..(SUB_CHANNEL_BATCHES + 3) {
            let line = format!("overflow-{b}");
            r.push_batch(&[line]);
        }
        // Drain the queued batches; none of them is a Gap.
        while let Ok(item) = rx.try_recv() {
            assert!(
                matches!(item, SubItem::Lines(_)),
                "no gap while queue was full"
            );
        }
        // The next successful delivery starts with the accumulated Gap.
        r.push_batch(&["fresh".to_string()]);
        match rx
            .recv_timeout(std::time::Duration::from_millis(100))
            .unwrap()
        {
            SubItem::Gap(n) => assert_eq!(n, 3),
            SubItem::Lines(_) => panic!("gap must precede the next delivered batch"),
        }
        match rx
            .recv_timeout(std::time::Duration::from_millis(100))
            .unwrap()
        {
            SubItem::Lines(v) => assert_eq!(v, vec!["fresh"]),
            SubItem::Gap(_) => panic!("gap must not be re-delivered after catch-up"),
        }
    }

    #[test]
    fn dead_subscriber_is_dropped_silently() {
        let r = ring_out(100);
        let rx = r.subscribe();
        drop(rx);
        r.push("nobody listens".to_string());
        assert_eq!(r.tail(10).len(), 1, "ring unaffected by dead subscriber");
    }

    #[test]
    fn collect_lines_handles_split_chunks_and_crlf() {
        let mut leftover: Vec<u8> = Vec::new();
        let mut batch: Vec<String> = Vec::new();
        let mut bytes = 0usize;
        let mut echo = Echo::None;
        collect_lines(b"hel", &mut leftover, &mut batch, &mut bytes, &mut echo);
        assert!(batch.is_empty());
        collect_lines(
            b"lo\r\nwor",
            &mut leftover,
            &mut batch,
            &mut bytes,
            &mut echo,
        );
        assert_eq!(batch, vec!["hello"]);
        collect_lines(b"ld\n", &mut leftover, &mut batch, &mut bytes, &mut echo);
        assert_eq!(batch, vec!["hello", "world"]);
        assert_eq!(bytes, "hello\n".len() + "world\n".len());
    }

    #[test]
    fn pump_batches_lines_and_flushes_on_eof() {
        let tmp = std::env::temp_dir().join(format!("ak-test-pump-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&tmp);
        let data = "l1\nl2\nl3\n";
        let reader = std::io::Cursor::new(data.as_bytes().to_vec());
        let ring = ring_out(10);
        let path = tmp.join("p.log");
        pump(
            reader,
            ring.clone(),
            Some(FileTarget::new(path.clone(), Some(4), 2)),
            Echo::None,
        );
        let content = std::fs::read_to_string(&path).unwrap();
        assert!(content.contains("l"));
        assert_eq!(ring.tail(10), vec!["l1", "l2", "l3"]);
        let _ = std::fs::remove_dir_all(tmp);
    }

    #[test]
    fn pump_flushes_partial_line_at_eof() {
        let tmp = std::env::temp_dir().join(format!("ak-test-pump-eof-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&tmp);
        let reader = std::io::Cursor::new(b"complete\npartial-no-newline".to_vec());
        let ring = ring_out(100);
        let path = tmp.join("p.log");
        pump(
            reader,
            ring.clone(),
            Some(FileTarget::new(path.clone(), None, 2)),
            Echo::None,
        );
        assert_eq!(ring.tail(10), vec!["complete", "partial-no-newline"]);
        let _ = std::fs::remove_dir_all(tmp);
    }

    /// log-management 输出排空零反压: an unwritable log location must not
    /// stop the drain — output still reaches the ring (memory is the source
    /// of truth for tails/followers) and the pump keeps going. Unix-only:
    /// root bypasses permission bits, and Windows has no chmod.
    #[test]
    #[cfg(unix)]
    fn unwritable_log_dir_degrades_to_memory_only() {
        if unsafe { libc::geteuid() } == 0 {
            return; // root can write anywhere; the scenario cannot be built
        }
        let tmp = std::env::temp_dir().join(format!("ak-test-ro-{}", std::process::id()));
        let dir = tmp.join("readonly");
        std::fs::create_dir_all(&dir).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o500)).unwrap();
        }
        let path = dir.join("p.log");
        let ring = ring_out(100);
        let data = "line-1\nline-2\n";
        // open_append fails (read-only dir): output degrades to memory-only.
        pump(
            std::io::Cursor::new(data.as_bytes().to_vec()),
            ring.clone(),
            Some(FileTarget::new(path.clone(), None, 2)),
            Echo::None,
        );
        assert_eq!(
            ring.tail(10),
            vec!["line-1", "line-2"],
            "output reaches the ring"
        );
        assert!(!path.exists(), "no file may appear in the read-only dir");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
        }
        let _ = std::fs::remove_dir_all(tmp);
    }

    #[test]
    fn rotation_archives_as_gzip_and_shifts() {
        let tmp = std::env::temp_dir().join(format!("ak-test-rot-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&tmp);
        let p = tmp.join("t.log");
        std::fs::write(&p, "current").unwrap();
        // Pre-upgrade uncompressed archives: cleaned up on the next rotation.
        std::fs::write(numbered(&p, 1), "one").unwrap();
        std::fs::write(numbered(&p, 2), "two").unwrap();

        rotate_now(&p, 2).unwrap();
        assert!(p.exists(), "the current file is reopened immediately");
        let newest = archive_path(&p, 1);
        wait_for(|| newest.exists());
        assert_eq!(read_gzip(&newest), "current");
        assert!(!numbered(&p, 1).exists(), "legacy .1 is cleaned up");
        assert!(!numbered(&p, 2).exists(), "legacy .2 is cleaned up");

        // A second rotation shifts the previous archive to `.2.gz`.
        std::fs::write(&p, "second").unwrap();
        rotate_now(&p, 2).unwrap();
        let older = archive_path(&p, 2);
        wait_for(|| older.exists() && newest.exists());
        assert_eq!(read_gzip(&newest), "second");
        assert_eq!(read_gzip(&older), "current");

        // keep = 0 drops the full file without producing an archive.
        let _ = std::fs::remove_file(&older);
        let _ = std::fs::remove_file(&newest);
        rotate_now(&p, 0).unwrap();
        assert!(p.exists() && std::fs::metadata(&p).unwrap().len() == 0);
        assert!(!archive_path(&p, 1).exists());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    fn wait_for(mut done: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !done() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// 2.2/2.4: the shutdown barrier applies everything queued so far, so a
    /// graceful stop leaves archives (never `.tmp` files) on disk.
    #[test]
    fn flush_rotations_drains_the_backlog() {
        let tmp = std::env::temp_dir().join(format!("ak-test-rotflush-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let p = tmp.join("t.log");
        std::fs::write(&p, "first").unwrap();
        rotate_now(&p, 2).unwrap();
        std::fs::write(&p, "second").unwrap();
        rotate_now(&p, 2).unwrap();

        assert!(
            flush_rotations(Duration::from_secs(10)),
            "the worker must acknowledge the barrier"
        );
        assert_eq!(read_gzip(&archive_path(&p, 1)), "second");
        assert_eq!(read_gzip(&archive_path(&p, 2)), "first");
        let leftovers: Vec<String> = std::fs::read_dir(&tmp)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.ends_with(".tmp"))
            .collect();
        assert!(
            leftovers.is_empty(),
            "no .tmp left after the drain: {leftovers:?}"
        );
        let _ = std::fs::remove_dir_all(&tmp);
    }

    fn read_gzip(path: &Path) -> String {
        use std::io::Read;
        let mut text = String::new();
        flate2::read::GzDecoder::new(File::open(path).unwrap())
            .read_to_string(&mut text)
            .expect("archive must be valid gzip");
        text
    }

    /// 2.3: gzip failure degrades to an uncompressed `.1` — content survives,
    /// no `.1.gz` is left behind, and the pump keeps draining.
    #[test]
    fn compression_failure_keeps_an_uncompressed_archive() {
        let tmp = std::env::temp_dir().join(format!("ak-test-rotfail-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let current = tmp.join("t.log");
        let src = tmp.join("full.tmp");
        std::fs::write(&src, "payload").unwrap();
        // A directory where the gzip temp file would go makes compression fail.
        std::fs::create_dir(tmp.join("t.log.1.gz.tmp")).unwrap();

        compress_archive(RotationJob {
            tmp: src.clone(),
            current: current.clone(),
            keep: 2,
        });
        assert_eq!(
            std::fs::read_to_string(numbered(&current, 1)).unwrap(),
            "payload",
            "the archive is kept uncompressed"
        );
        assert!(
            !archive_path(&current, 1).exists(),
            "no partial .1.gz is exposed"
        );
        assert!(!src.exists(), "the temp file was consumed");
        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// 2.3: a full/disconnected queue takes the same degradation path, so the
    /// pump thread never blocks on compression.
    #[test]
    fn queue_full_degrades_to_an_uncompressed_archive() {
        let tmp = std::env::temp_dir().join(format!("ak-test-rotfull-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let current = tmp.join("t.log");
        let src = tmp.join("full.tmp");
        std::fs::write(&src, "payload").unwrap();
        keep_uncompressed(&src, &current, 2);
        assert_eq!(
            std::fs::read_to_string(numbered(&current, 1)).unwrap(),
            "payload"
        );
        assert!(!src.exists());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// 3.2/3.3: the daemon's own log rotates through the same writer —
    /// gzip archives, bounded retention, no legacy `.N` left behind.
    #[test]
    fn rotating_writer_rotates_and_bounds_archives() {
        let tmp = std::env::temp_dir().join(format!("ak-test-daemonlog-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let p = tmp.join("daemon.out.log");
        let mut w = RotatingWriter::open(p.clone(), 1024, 2).unwrap();
        let line = format!("daemon-event {}\n", "x".repeat(300));
        for _ in 0..30 {
            w.write_all(line.as_bytes()).unwrap();
        }
        w.flush().unwrap();

        let newest = archive_path(&p, 1);
        let older = archive_path(&p, 2);
        wait_for(|| newest.exists() && older.exists());
        assert!(read_gzip(&newest).contains("daemon-event"));
        assert!(read_gzip(&older).contains("daemon-event"));
        assert!(
            !archive_path(&p, 3).exists(),
            "retention is bounded by `keep`"
        );
        assert!(!numbered(&p, 1).exists(), "no legacy .1 archive");
        assert!(p.exists(), "the live file is recreated after rotation");
        let _ = std::fs::remove_dir_all(&tmp);
    }

    // -- optional file sink and terminal echo (dev-webui-program-logs 1.x) ----

    use std::sync::atomic::{AtomicUsize, Ordering};

    struct CaptureWriter {
        data: std::sync::Arc<std::sync::Mutex<Vec<u8>>>,
        flushes: std::sync::Arc<AtomicUsize>,
    }

    impl Write for CaptureWriter {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.data.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            self.flushes.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
    }

    struct FailingWriter;

    impl Write for FailingWriter {
        fn write(&mut self, _buf: &[u8]) -> std::io::Result<usize> {
            Err(std::io::Error::other("echo sink is broken"))
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Err(std::io::Error::other("echo sink is broken"))
        }
    }

    /// A reader that hands out one chunk per gate signal and then EOF, so a
    /// test can observe what the pump did before it asked for more input.
    struct StepReader {
        chunks: Vec<Vec<u8>>,
        gate: std::sync::mpsc::Receiver<()>,
        idx: usize,
    }

    impl Read for StepReader {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            if self.idx >= self.chunks.len() {
                return Ok(0);
            }
            if self.gate.recv().is_err() {
                return Ok(0);
            }
            let chunk = &self.chunks[self.idx];
            self.idx += 1;
            let n = chunk.len().min(buf.len());
            buf[..n].copy_from_slice(&chunk[..n]);
            Ok(n)
        }
    }

    fn wait_until(mut done: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !done() {
            assert!(Instant::now() < deadline, "condition not reached in time");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// 1.1: with no file sink the pump never opens/creates a log file: the
    /// child's output still reaches the ring and nothing appears on disk.
    #[cfg(unix)]
    #[test]
    fn sinkless_start_fills_ring_and_creates_no_files() {
        use std::process::{Command, Stdio};
        let tmp = std::env::temp_dir().join(format!("ak-test-sinkless-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let mut child = Command::new("sh")
            .args(["-c", "echo out-line; echo err-line >&2"])
            .current_dir(&tmp)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn the child");
        let out = child.stdout.take().unwrap();
        let err = child.stderr.take().unwrap();
        let (out_ring, err_ring) = Ring::pair(100);
        let mut pumps = start(
            out,
            err,
            "p",
            out_ring.clone(),
            err_ring.clone(),
            FileSink::None,
            EchoMode::None,
        );
        child.wait().unwrap();
        pumps.join();
        assert_eq!(out_ring.tail(10), vec!["out-line"]);
        assert_eq!(err_ring.tail(10), vec!["err-line"]);
        let entries: Vec<String> = std::fs::read_dir(&tmp)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert!(entries.is_empty(), "no file may be created: {entries:?}");
        let _ = std::fs::remove_dir_all(tmp);
    }

    /// Complete lines become visible to the ring, subscribers and the log
    /// file as soon as the read that produced them is parsed — even when the
    /// program then goes idle and no further read/EOF arrives for a long time.
    #[test]
    fn complete_lines_flush_before_the_next_read_returns() {
        let tmp = std::env::temp_dir().join(format!("ak-test-idleflush-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let path = tmp.join("idle.log");
        let (tx, rx) = std::sync::mpsc::channel();
        let reader = StepReader {
            chunks: vec![b"idle-line\n".to_vec(), b"never-read".to_vec()],
            gate: rx,
            idx: 0,
        };
        let ring = ring_out(10);
        let ring2 = ring.clone();
        let path2 = path.clone();
        let handle = std::thread::spawn(move || {
            pump(
                reader,
                ring2,
                Some(FileTarget::new(path2, None, 2)),
                Echo::None,
            );
        });
        let sub = ring.subscribe();
        tx.send(()).unwrap();
        // The pump is now blocked on its second read (no gate signal yet).
        let item = sub
            .recv_timeout(Duration::from_secs(5))
            .expect("the subscriber receives the line without another read");
        assert_eq!(
            item,
            SubItem::Lines(vec!["idle-line".to_string()]),
            "complete lines are pushed to subscribers immediately"
        );
        assert_eq!(ring.tail(10), vec!["idle-line"]);
        wait_until(|| {
            std::fs::read_to_string(&path)
                .map(|t| t == "idle-line\n")
                .unwrap_or(false)
        });
        drop(tx);
        handle.join().unwrap();
        let _ = std::fs::remove_dir_all(tmp);
    }

    /// 1.2: Raw echoes the bytes as soon as they are read (before the next
    /// pipe read and before any batch flush), and flushes the writer.
    #[test]
    fn raw_echo_is_immediate_and_flushed() {
        let data = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let flushes = std::sync::Arc::new(AtomicUsize::new(0));
        let writer = CaptureWriter {
            data: data.clone(),
            flushes: flushes.clone(),
        };
        let (tx, rx) = std::sync::mpsc::channel();
        let reader = StepReader {
            // A second chunk keeps the pump blocked on its next read until
            // the test has observed the first echo (dropping the gate then
            // ends the stream at EOF).
            chunks: vec![b"half".to_vec(), b"-more".to_vec()],
            gate: rx,
            idx: 0,
        };
        let ring = ring_out(10);
        let ring2 = ring.clone();
        let handle = std::thread::spawn(move || {
            pump(reader, ring2, None, Echo::Raw(Box::new(writer)));
        });
        tx.send(()).unwrap();
        wait_until(|| data.lock().unwrap().as_slice() == b"half");
        assert!(
            flushes.load(Ordering::SeqCst) >= 1,
            "the raw echo is flushed immediately"
        );
        assert!(
            ring.tail(10).is_empty(),
            "no complete line exists yet; the echo did not wait for a batch"
        );
        drop(tx);
        handle.join().unwrap();
        assert_eq!(
            ring.tail(10),
            vec!["half"],
            "the trailing partial line still enters the ring at EOF"
        );
    }

    /// 1.2: Prefixed echoes each complete line with `[<name>] ` at parse
    /// time, and flushes the trailing partial line at EOF.
    #[test]
    fn prefixed_echo_is_immediate_and_flushes_partial_line_at_eof() {
        let data = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let flushes = std::sync::Arc::new(AtomicUsize::new(0));
        let writer = CaptureWriter {
            data: data.clone(),
            flushes: flushes.clone(),
        };
        let (tx, rx) = std::sync::mpsc::channel();
        let reader = StepReader {
            chunks: vec![b"line1\n".to_vec(), b"partial".to_vec()],
            gate: rx,
            idx: 0,
        };
        let ring = ring_out(100);
        let ring2 = ring.clone();
        let handle = std::thread::spawn(move || {
            pump(
                reader,
                ring2,
                None,
                Echo::Prefixed {
                    name: "web".to_string(),
                    writer: Box::new(writer),
                },
            );
        });
        tx.send(()).unwrap();
        wait_until(|| data.lock().unwrap().as_slice() == b"[web] line1\n");
        tx.send(()).unwrap();
        handle.join().unwrap();
        assert_eq!(
            String::from_utf8(data.lock().unwrap().clone()).unwrap(),
            "[web] line1\n[web] partial\n",
            "the prefix matches the historical renderer byte for byte"
        );
        assert_eq!(ring.tail(10), vec!["line1", "partial"]);
        assert!(flushes.load(Ordering::SeqCst) >= 2);
    }

    /// 1.2: a failing echo writer never stops the ring (or the pump).
    #[test]
    fn echo_failure_does_not_block_the_ring() {
        let ring = ring_out(10);
        pump(
            std::io::Cursor::new(b"a\nb\n".to_vec()),
            ring.clone(),
            None,
            Echo::Raw(Box::new(FailingWriter)),
        );
        assert_eq!(ring.tail(10), vec!["a", "b"]);
        let ring = ring_out(10);
        pump(
            std::io::Cursor::new(b"c\nd\n".to_vec()),
            ring.clone(),
            None,
            Echo::Prefixed {
                name: "web".to_string(),
                writer: Box::new(FailingWriter),
            },
        );
        assert_eq!(ring.tail(10), vec!["c", "d"]);
    }

    /// 1.1/1.2: out and err share one budget and one arrival order; eviction
    /// removes the oldest whole line regardless of which stream produced it.
    #[test]
    fn shared_budget_evicts_oldest_line_across_streams() {
        let (out, err) = Ring::pair(8);
        out.push_batch(&["aaaa".to_string()]); // 4 bytes
        err.push_batch(&["bbbb".to_string()]); // 8 bytes total
        // The new out line overflows the shared budget and evicts the oldest
        // entry (out "aaaa"), even though the newest line arrived on out.
        out.push_batch(&["cc".to_string()]);
        assert_eq!(out.tail(10), vec!["cc"]);
        assert_eq!(err.tail(10), vec!["bbbb"], "err's older line survives");

        err.push_batch(&["dd".to_string()]); // fits exactly
        assert_eq!(err.tail(10), vec!["bbbb", "dd"], "err keeps both lines");

        // A later out line evicts the oldest remaining entry (err "bbbb"),
        // proving eviction order spans both streams.
        out.push_batch(&["e".to_string()]);
        assert_eq!(out.tail(10), vec!["cc", "e"]);
        assert_eq!(err.tail(10), vec!["dd"], "cross-stream oldest was evicted");
        // Total text bytes stay within the shared budget.
        let total: usize = out.tail(100).iter().map(String::len).sum::<usize>()
            + err.tail(100).iter().map(String::len).sum::<usize>();
        assert!(total <= 8, "{total} bytes retained");
    }

    /// 1.1: tail stays per stream and returns the most recent N lines,
    /// oldest first.
    #[test]
    fn tail_filters_by_stream_and_keeps_the_most_recent_n() {
        let (out, err) = Ring::pair(1000);
        for i in 0..5 {
            out.push(format!("out-{i}"));
            err.push(format!("err-{i}"));
        }
        assert_eq!(out.tail(2), vec!["out-3", "out-4"]);
        assert_eq!(err.tail(2), vec!["err-3", "err-4"]);
        assert_eq!(
            err.tail(100),
            vec!["err-0", "err-1", "err-2", "err-3", "err-4"]
        );
    }

    /// 1.1: subscribers are per stream; each receives only its stream's
    /// batches.
    #[test]
    fn subscribers_are_per_stream() {
        let (out, err) = Ring::pair(100);
        let out_rx = out.subscribe();
        let err_rx = err.subscribe();
        out.push_batch(&["o1".to_string(), "o2".to_string()]);
        err.push_batch(&["e1".to_string()]);
        assert_eq!(
            out_rx.recv_timeout(Duration::from_millis(100)).unwrap(),
            SubItem::Lines(vec!["o1".to_string(), "o2".to_string()])
        );
        assert_eq!(
            err_rx.recv_timeout(Duration::from_millis(100)).unwrap(),
            SubItem::Lines(vec!["e1".to_string()])
        );
        assert!(out_rx.try_recv().is_err(), "out saw no err line");
        assert!(err_rx.try_recv().is_err(), "err saw no out line");
    }

    /// 1.2: a single line over budget keeps only a valid UTF-8 prefix and
    /// clears every older line of the program; an empty prefix is legal at
    /// very small budgets.
    #[test]
    fn oversized_line_keeps_a_utf8_prefix_and_clears_older_lines() {
        let (out, err) = Ring::pair(4);
        out.push_batch(&["old".to_string()]);
        err.push_batch(&["older".to_string()]); // 5 > 4: clears, prefix "olde"
        assert_eq!(out.tail(10), Vec::<String>::new(), "older lines all gone");
        assert_eq!(err.tail(10), vec!["olde"]);

        out.push_batch(&["你好".to_string()]); // 6 bytes > 4: prefix "你" (3 bytes)
        assert_eq!(err.tail(10), Vec::<String>::new());
        assert_eq!(out.tail(10), vec!["你"]);

        // 3 is inside the next 3-byte char: the last valid boundary is 1.
        let (out, _err) = Ring::pair(3);
        out.push_batch(&["a你b".to_string()]); // 1 + 3 + 1 bytes
        assert_eq!(out.tail(10), vec!["a"]);

        // Budget 1 on a 3-byte char: the legal prefix is empty.
        let (out, _err) = Ring::pair(1);
        out.push_batch(&["你".to_string()]);
        assert_eq!(out.tail(10), vec![""]);

        // Exact budget keeps the whole line.
        let (out, _err) = Ring::pair(6);
        out.push_batch(&["你好".to_string()]);
        assert_eq!(out.tail(10), vec!["你好"]);
    }

    /// 1.1: rates count lines (not bytes) even when lines are truncated; each
    /// stream has its own window.
    #[test]
    fn rate_counts_truncated_lines_per_stream() {
        let (out, err) = Ring::pair(4);
        out.push_batch(&["longer-than-budget".to_string()]);
        err.push_batch(&["shrt".to_string()]);
        out.rate().rotate();
        err.rate().rotate();
        assert!((out.rate().rate(1) - 1.0).abs() < 1e-9);
        assert!((err.rate().rate(1) - 1.0).abs() < 1e-9);
        out.reset_rate();
        assert_eq!(out.rate().rate(1), 0.0);
        assert!((err.rate().rate(1) - 1.0).abs() < 1e-9);
    }

    /// 1.2: memory and subscribers see the truncated text while the log file
    /// and the terminal echo still receive the original complete lines.
    #[test]
    fn pump_truncates_memory_only_not_disk_or_echo() {
        let tmp = std::env::temp_dir().join(format!("ak-test-trunc-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let long = "x".repeat(20);
        let data = format!("你好世界\n{long}\n");
        let (out, _err) = Ring::pair(4);
        let rx = out.subscribe();
        let echo_data = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let writer = CaptureWriter {
            data: echo_data.clone(),
            flushes: std::sync::Arc::new(AtomicUsize::new(0)),
        };
        let path = tmp.join("p.log");
        pump(
            std::io::Cursor::new(data.clone().into_bytes()),
            out.clone(),
            Some(FileTarget::new(path.clone(), None, 2)),
            Echo::Prefixed {
                name: "web".to_string(),
                writer: Box::new(writer),
            },
        );
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            data,
            "disk keeps the original lines"
        );
        assert_eq!(
            String::from_utf8(echo_data.lock().unwrap().clone()).unwrap(),
            format!("[web] 你好世界\n[web] {long}\n"),
            "terminal echo keeps the original lines"
        );
        assert_eq!(
            out.tail(10),
            vec!["xxxx"],
            "the second oversized line cleared the first; memory holds its prefix"
        );
        assert_eq!(
            rx.recv_timeout(Duration::from_millis(100)).unwrap(),
            SubItem::Lines(vec!["你".to_string(), "xxxx".to_string()]),
            "subscribers receive the truncated batch"
        );
        let _ = std::fs::remove_dir_all(tmp);
    }
}
