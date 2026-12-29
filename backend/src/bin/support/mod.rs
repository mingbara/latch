//! Application-only tracing with a bounded queue and a dedicated output thread.

use std::{
    io::{self, Write},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TrySendError},
    },
    thread,
    time::Duration,
};

use tracing_subscriber::{
    EnvFilter, Layer, filter::filter_fn, fmt::MakeWriter, layer::SubscriberExt,
    util::SubscriberInitExt,
};

/// Maximum number of formatted events that may wait for output.
const QUEUE_CAPACITY: usize = 1024;
/// Poll interval for an idle worker to observe shutdown.
const STOP_POLL_INTERVAL: Duration = Duration::from_millis(10);
/// Time the caller allows to drain the queue and flush output at exit.
const SHUTDOWN_TIMEOUT: Duration = Duration::from_millis(250);

/// Signals shutdown and waits briefly for queued events to be written.
pub(super) struct LogGuard {
    /// Stop flag observed by the output thread.
    closing: Arc<AtomicBool>,
    /// Notification sent after the output thread finishes.
    finished: Receiver<()>,
    /// Reserved slot for the command's plain success line.
    command_output: SyncSender<&'static str>,
}

/// Send final command output through the same bounded shutdown path as tracing.
impl LogGuard {
    /// Reserve an optional plain output line and then allow the worker to finish.
    ///
    /// This consumes the guard so the command can supply at most one line.
    pub(super) fn finish(self, message: Option<&'static str>) {
        if let Some(message) = message {
            let _ = self.command_output.try_send(message);
        }
    }
}

/// Keep a stalled destination from preventing process exit.
impl Drop for LogGuard {
    /// Allow bounded draining and flushing on the synchronous command thread.
    fn drop(&mut self) {
        self.closing.store(true, Ordering::Release);
        let _ = self.finished.recv_timeout(SHUTDOWN_TIMEOUT);
    }
}

/// Sends complete formatted events to the output thread without waiting for capacity.
#[derive(Clone)]
struct QueueWriter {
    /// Destination for formatted tracing events.
    events: SyncSender<Vec<u8>>,
    /// Number of events discarded because the queue was full or output failed.
    dropped: Arc<AtomicUsize>,
}

/// Supply a queue writer for each formatted tracing event.
impl MakeWriter<'_> for QueueWriter {
    /// Formatted event destination backed by the queue.
    type Writer = Self;

    /// Share the queue and discarded-event counter.
    fn make_writer(&self) -> Self::Writer {
        self.clone()
    }
}

/// Enqueue formatted events without performing output on the tracing caller.
impl Write for QueueWriter {
    /// Discard a formatted event when the queue is full and record the loss.
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if let Err(TrySendError::Full(_)) = self.events.try_send(bytes.to_vec()) {
            self.dropped.fetch_add(1, Ordering::Relaxed);
        }
        Ok(bytes.len())
    }

    /// Leave output flushing to the background worker.
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Configure tracing for application targets using the asynchronous stdout writer.
///
/// The returned guard must outlive the command and be dropped on its synchronous
/// entry point after the Tokio runtime has stopped.
///
/// # Errors
///
/// Returns an I/O error if the output thread cannot be started.
pub(super) fn init_logging() -> io::Result<LogGuard> {
    let (writer, guard) = start_writer(io::stdout())?;
    let level = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    // Dependencies can attach configuration values and request data to their events.
    let application_targets = filter_fn(|metadata| {
        matches!(
            metadata.target().split("::").next(),
            Some("latch" | "server" | "bootstrap_admin")
        )
    });
    tracing_subscriber::registry()
        .with(
            tracing_subscriber::fmt::layer()
                .with_writer(writer)
                .with_filter(application_targets),
        )
        .with(level)
        .init();
    Ok(guard)
}

/// Create the queue and start its sole consumer for this command.
fn start_writer(destination: impl Write + Send + 'static) -> io::Result<(QueueWriter, LogGuard)> {
    let (sender, events) = mpsc::sync_channel(QUEUE_CAPACITY);
    let (done, finished) = mpsc::channel();
    let (command_output, final_message) = mpsc::sync_channel(1);
    let closing = Arc::new(AtomicBool::new(false));
    let dropped = Arc::new(AtomicUsize::new(0));
    let worker_closing = Arc::clone(&closing);
    let worker_dropped = Arc::clone(&dropped);
    thread::Builder::new()
        .name("latch-log-output".into())
        .spawn(move || {
            write_events(
                destination,
                &events,
                &final_message,
                &worker_closing,
                &worker_dropped,
            );
            let _ = done.send(());
        })?;
    Ok((
        QueueWriter {
            events: sender,
            dropped,
        },
        LogGuard {
            closing,
            finished,
            command_output,
        },
    ))
}

/// Drain queued events to the destination until shutdown or disconnection.
fn write_events(
    mut destination: impl Write,
    events: &Receiver<Vec<u8>>,
    final_message: &Receiver<&'static str>,
    closing: &AtomicBool,
    dropped: &AtomicUsize,
) {
    while !closing.load(Ordering::Acquire) {
        match events.recv_timeout(STOP_POLL_INTERVAL) {
            Ok(event) => {
                write_event(&mut destination, &event, dropped);
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    for event in events.try_iter().take(QUEUE_CAPACITY) {
        write_event(&mut destination, &event, dropped);
    }
    report_drops(&mut destination, dropped);
    if let Ok(message) = final_message.try_recv() {
        let _ = destination.write_all(message.as_bytes());
    }
    let _ = destination.flush();
}

/// Account for failed writes and summarize losses when output resumes.
fn write_event(destination: &mut impl Write, event: &[u8], dropped: &AtomicUsize) {
    if destination.write_all(event).is_ok() {
        report_drops(destination, dropped);
    } else {
        dropped.fetch_add(1, Ordering::Relaxed);
    }
}

/// Emit a summarized loss count directly to the destination after it becomes writable.
fn report_drops(destination: &mut impl Write, dropped: &AtomicUsize) {
    let count = dropped.swap(0, Ordering::Relaxed);
    if count > 0
        && writeln!(
            destination,
            "WARN latch: log events dropped operation=log_output dropped_events={count}"
        )
        .is_err()
    {
        dropped.fetch_add(count, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    //! Exercise the queue while holding the sink blocked.

    use std::sync::Mutex;

    use super::*;

    /// Blocks the first write until the test explicitly releases it.
    struct StalledWriter {
        /// Signals that the output thread has entered the first write.
        entered: mpsc::Sender<()>,
        /// First-write gate, consumed when the output thread waits.
        release: Option<Receiver<()>>,
        /// Buffer containing all completed writes.
        output: Arc<Mutex<Vec<u8>>>,
    }

    /// Record output only after the first-write gate is open.
    impl Write for StalledWriter {
        /// Wait on the gate for the first write and record the supplied bytes.
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if let Some(release) = self.release.take() {
                self.entered.send(()).expect("test observes stalled writer");
                release.recv().expect("test releases stalled writer");
            }
            self.output.lock().expect("output lock").write(bytes)
        }

        /// The in-memory sink has no buffered output to flush.
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn full_queue_discards_events_while_stalled_and_reports_loss_on_recovery() {
        let (entered, stalled) = mpsc::channel();
        let (resume, release) = mpsc::channel();
        let output = Arc::new(Mutex::new(Vec::new()));
        let (mut writer, guard) = start_writer(StalledWriter {
            entered,
            release: Some(release),
            output: Arc::clone(&output),
        })
        .expect("start output thread");
        writer.write_all(b"first\n").expect("enqueue first event");
        stalled
            .recv_timeout(Duration::from_secs(2))
            .expect("worker stalls while writing first event");

        let (submitted, submission) = mpsc::channel();
        let _connected = writer.clone();
        thread::spawn(move || {
            for _ in 0..QUEUE_CAPACITY {
                writer.write_all(b"queued\n").expect("enqueue event");
            }
            writer.write_all(b"discarded\n").expect("discard event");
            let _ = submitted.send(writer.dropped.load(Ordering::Relaxed));
        });
        let dropped = submission.recv_timeout(Duration::from_secs(2));
        resume.send(()).expect("resume output thread");
        assert_eq!(dropped.expect("producer finished while output stalled"), 1);
        guard.finish(Some("Command succeeded.\n"));

        let output = output.lock().expect("output lock");
        let output = std::str::from_utf8(&output).expect("UTF-8 log output");
        assert!(output.starts_with("first\n"));
        assert_eq!(
            output.lines().filter(|line| *line == "queued").count(),
            QUEUE_CAPACITY
        );
        assert!(output.contains("operation=log_output dropped_events=1"));
        assert!(!output.contains("discarded"));
        assert!(output.ends_with("Command succeeded.\n"));
    }

    /// Mimics a temporary output failure.
    struct FailedWriter;

    /// Fail every output attempt until the caller supplies a working destination.
    impl Write for FailedWriter {
        /// Simulate an event that could not be written.
        fn write(&mut self, _bytes: &[u8]) -> io::Result<usize> {
            Err(io::ErrorKind::BrokenPipe.into())
        }

        /// This test sink has no buffered output.
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn output_failure_and_failed_report_preserve_loss_count_until_recovery() {
        let dropped = AtomicUsize::new(0);
        write_event(&mut FailedWriter, b"failed\n", &dropped);
        report_drops(&mut FailedWriter, &dropped);
        assert_eq!(dropped.load(Ordering::Relaxed), 1);

        let mut output = Vec::new();
        write_event(&mut output, b"recovered\n", &dropped);
        assert_eq!(dropped.load(Ordering::Relaxed), 0);
        let output = std::str::from_utf8(&output).expect("UTF-8 log output");
        assert!(output.starts_with("recovered\n"));
        assert!(output.contains("operation=log_output dropped_events=1"));
    }
}
