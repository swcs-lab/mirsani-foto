//! Background image decoding pipeline.
//!
//! Decodes full-resolution images, reduced JPEG previews for fast first display,
//! and small thumbnails for the hover filmstrip on a shared worker pool. Jobs for
//! the current image carry a generation number; stale results are discarded by the
//! caller and stale queued jobs are skipped by workers.

use crate::decode_worker::{self, WorkerKind, WorkerResponse};
use crate::image::{self, PreviewImage};
use crate::model::ImageBuffer;
use std::path::{Path, PathBuf};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

fn guarded_preview(path: &Path) -> Result<Option<PreviewImage>, String> {
    match catch_unwind(AssertUnwindSafe(|| image::decode_preview_file(path))) {
        Ok(result) => result,
        Err(_) => Err("image preview decoder panicked".to_string()),
    }
}

fn guarded_full(path: &Path) -> Result<ImageBuffer, String> {
    match catch_unwind(AssertUnwindSafe(|| image::decode_file(path))) {
        Ok(result) => result,
        Err(_) => Err("image decoder panicked".to_string()),
    }
}

/// Decode a job inside the viewer process. Used only by library unit tests, whose
/// test-harness executable cannot serve as `--decode-worker`; production always
/// decodes in an isolated child process via [`decode_job_via_worker`].
fn decode_job_in_process(kind: JobKind, path: &Path) -> Option<Result<JobPayload, String>> {
    match kind {
        JobKind::Preview => match guarded_preview(path) {
            Ok(Some(preview)) => Some(Ok(JobPayload::Preview(preview))),
            // Preview unavailable (small/non-JPEG) or failed/panicked: the
            // full decode job will report errors / display the image.
            _ => None,
        },
        JobKind::Full => Some(guarded_full(path).map(JobPayload::Full)),
        JobKind::Thumbnail => {
            let res = match guarded_preview(path) {
                Ok(Some(preview)) => Ok(preview.image),
                _ => guarded_full(path),
            };
            Some(res.map(JobPayload::Thumbnail))
        }
    }
}

/// Decode a job in a short-lived child process of the same executable. A decoder
/// panic, abort, or allocator failure inside third-party decoding code terminates
/// only that child; the viewer receives a clean `Err` and stays alive.
fn decode_job_via_worker(exe: &Path, kind: JobKind, path: &Path) -> Option<Result<JobPayload, String>> {
    let worker_kind = match kind {
        JobKind::Preview => WorkerKind::Preview,
        JobKind::Full => WorkerKind::Full,
        JobKind::Thumbnail => WorkerKind::Thumbnail,
    };
    match decode_worker::invoke_worker(exe, worker_kind, path) {
        Ok(WorkerResponse::Preview(Some(preview))) => Some(Ok(JobPayload::Preview(preview))),
        // Preview unavailable: skip it and let the full decode job display/report.
        Ok(WorkerResponse::Preview(None)) => None,
        Ok(WorkerResponse::Full(image)) => Some(Ok(JobPayload::Full(image))),
        Ok(WorkerResponse::Thumbnail(image)) => Some(Ok(JobPayload::Thumbnail(image))),
        Err(err) => {
            if kind == JobKind::Preview {
                // A crashed preview worker must not hide the image: the full decode
                // still runs in its own isolated worker.
                None
            } else {
                Some(Err(err))
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JobKind {
    Preview,
    Full,
    Thumbnail,
}

pub struct DecodeJob {
    pub generation: u64,
    pub path: PathBuf,
    pub kind: JobKind,
}

pub enum JobPayload {
    Preview(PreviewImage),
    Full(ImageBuffer),
    Thumbnail(ImageBuffer),
}

pub struct DecodeOutcome {
    pub generation: u64,
    pub path: PathBuf,
    pub result: Result<JobPayload, String>,
}

pub struct ImagePipeline {
    jobs_tx: Option<mpsc::Sender<DecodeJob>>,
    results_rx: mpsc::Receiver<DecodeOutcome>,
    current_generation: Arc<AtomicU64>,
    worker_handles: Vec<thread::JoinHandle<()>>,
}

impl Drop for ImagePipeline {
    fn drop(&mut self) {
        // Close the job queue and let in-flight worker threads finish (and reap
        // their short-lived decoder children) before the process exits. Exiting
        // mid-spawn can leave a suspended child process holding the exe file.
        self.jobs_tx.take();
        let deadline = Instant::now() + Duration::from_millis(1500);
        while self.worker_handles.iter().any(|h| !h.is_finished())
            && Instant::now() < deadline
        {
            thread::sleep(Duration::from_millis(2));
        }
        for handle in self.worker_handles.drain(..) {
            if handle.is_finished() {
                let _ = handle.join();
            }
        }
    }
}

impl ImagePipeline {
    pub fn new(worker_count: usize) -> Self {
        let (jobs_tx, jobs_rx) = mpsc::channel::<DecodeJob>();
        let (results_tx, results_rx) = mpsc::channel::<DecodeOutcome>();
        let current_generation = Arc::new(AtomicU64::new(0));
        let shared_rx = Arc::new(Mutex::new(jobs_rx));
        let workers = worker_count.max(1);
        let mut worker_handles = Vec::with_capacity(workers);
        // Unit tests compile into a cargo test harness that cannot act as the
        // viewer's `--decode-worker`; they decode in-process. Every production,
        // integration, and release build spawns isolated decoder children.
        let worker_exe: Option<PathBuf> = if cfg!(test) {
            None
        } else {
            Some(
                std::env::current_exe()
                    .unwrap_or_else(|_| PathBuf::from("mirsani_foto.exe")),
            )
        };
        for i in 0..workers {
            let rx = Arc::clone(&shared_rx);
            let tx = results_tx.clone();
            let generation = Arc::clone(&current_generation);
            let worker_exe = worker_exe.clone();
            if let Ok(handle) = thread::Builder::new()
                .name(format!("decode-{i}"))
                .spawn(move || loop {
                    let job = {
                        let guard = match rx.lock() {
                            Ok(g) => g,
                            Err(_) => break,
                        };
                        match guard.recv() {
                            Ok(job) => job,
                            Err(_) => break,
                        }
                    };
                    if job.kind != JobKind::Thumbnail
                        && job.generation != generation.load(Ordering::SeqCst)
                    {
                        continue;
                    }
                    let outcome = match worker_exe.as_deref() {
                        Some(exe) => decode_job_via_worker(exe, job.kind, &job.path),
                        None => decode_job_in_process(job.kind, &job.path),
                    };
                    if let Some(result) = outcome {
                        if tx
                            .send(DecodeOutcome {
                                generation: job.generation,
                                path: job.path,
                                result,
                            })
                            .is_err()
                        {
                            break;
                        }
                    }
                })
            {
                worker_handles.push(handle);
            }
        }
        drop(results_tx);
        Self {
            jobs_tx: Some(jobs_tx),
            results_rx,
            current_generation,
            worker_handles,
        }
    }

    fn send_job(&self, job: DecodeJob) {
        if let Some(tx) = &self.jobs_tx {
            let _ = tx.send(job);
        }
    }

    /// Queue a preview and a full-resolution decode for a new current image.
    /// Returns the shared generation number. Previously queued/decoding jobs for
    /// older generations become stale.
    pub fn request_pair(&self, path: &Path) -> u64 {
        let generation = self.current_generation.fetch_add(1, Ordering::SeqCst) + 1;
        self.send_job(DecodeJob {
            generation,
            path: path.to_path_buf(),
            kind: JobKind::Preview,
        });
        self.send_job(DecodeJob {
            generation,
            path: path.to_path_buf(),
            kind: JobKind::Full,
        });
        generation
    }

    /// Queue a filmstrip thumbnail decode. Thumbnail jobs are not affected by
    /// current-image generation cancellation; callers bound the cache and queue.
    pub fn request_thumbnail(&self, path: &Path) {
        self.send_job(DecodeJob {
            generation: 0,
            path: path.to_path_buf(),
            kind: JobKind::Thumbnail,
        });
    }

    /// Mark all in-flight current-image work stale without starting a new job.
    pub fn cancel_pending(&self) {
        self.current_generation.fetch_add(1, Ordering::SeqCst);
    }

    pub fn try_recv(&self) -> Option<DecodeOutcome> {
        self.results_rx.try_recv().ok()
    }

    pub fn is_current(&self, generation: u64) -> bool {
        generation == self.current_generation.load(Ordering::SeqCst)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn wait_outcome(pipeline: &ImagePipeline) -> DecodeOutcome {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(outcome) = pipeline.try_recv() {
                return outcome;
            }
            assert!(Instant::now() < deadline, "decode worker timed out");
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn garbage_path_returns_error_and_generation() {
        let pipeline = ImagePipeline::new(2);
        let generation = pipeline.request_pair(Path::new(r"D:\definitely\missing\photo.jpg"));
        assert!(pipeline.is_current(generation));
        let outcome = wait_outcome(&pipeline);
        assert_eq!(outcome.generation, generation);
        assert!(matches!(outcome.result, Err(_)));
    }

    #[test]
    fn newer_request_marks_old_stale() {
        let pipeline = ImagePipeline::new(1);
        let a = pipeline.request_pair(Path::new("a.jpg"));
        let b = pipeline.request_pair(Path::new("b.jpg"));
        assert_ne!(a, b);
        assert!(!pipeline.is_current(a));
        assert!(pipeline.is_current(b));
    }

    #[test]
    fn panic_unwind_is_catchable_in_release_profile() {
        let caught = catch_unwind(AssertUnwindSafe(|| panic!("intentional test panic")));
        assert!(caught.is_err(), "release profile must unwind so worker guards can recover");
    }

    #[test]
    fn thumbnail_request_queues_result_without_generation() {
        let pipeline = ImagePipeline::new(1);
        pipeline.request_thumbnail(Path::new(r"D:\definitely\missing\thumb.jpg"));
        let outcome = wait_outcome(&pipeline);
        assert_eq!(outcome.generation, 0);
        assert!(matches!(outcome.result, Err(_)));
    }
}
