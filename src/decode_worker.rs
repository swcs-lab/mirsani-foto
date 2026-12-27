//! Subprocess-isolated decoder worker protocol.
//!
//! Every production image decode runs in a short-lived child process of the viewer
//! executable (`--decode-worker`). A third-party decoder panic, abort, or allocator
//! OOM in the child cannot kill the UI process; the parent receives a clean error
//! and can continue/retry. Frames are sent as a small binary response on stdout:
//! magic "PVDW", version, kind, status, then metadata + premultiplied BGRA8 bytes.

use crate::image::{self, PreviewImage};
use crate::model::ImageBuffer;
use std::ffi::OsString;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const MAGIC: &[u8; 4] = b"PVDW";
const VERSION: u8 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkerKind {
    Preview,
    Full,
    Thumbnail,
}

impl WorkerKind {
    pub fn as_str(self) -> &'static str {
        match self {
            WorkerKind::Preview => "preview",
            WorkerKind::Full => "full",
            WorkerKind::Thumbnail => "thumbnail",
        }
    }
    fn code(self) -> u8 {
        match self {
            WorkerKind::Preview => 0,
            WorkerKind::Full => 1,
            WorkerKind::Thumbnail => 2,
        }
    }
    fn from_code(code: u8) -> Option<Self> {
        match code {
            0 => Some(WorkerKind::Preview),
            1 => Some(WorkerKind::Full),
            2 => Some(WorkerKind::Thumbnail),
            _ => None,
        }
    }
    fn from_str(s: &str) -> Option<Self> {
        match s {
            "preview" => Some(WorkerKind::Preview),
            "full" => Some(WorkerKind::Full),
            "thumbnail" => Some(WorkerKind::Thumbnail),
            _ => None,
        }
    }
}

pub enum WorkerResponse {
    /// Preview decode: None means "use full decode" (non-JPEG/small/unsupported).
    Preview(Option<PreviewImage>),
    Full(ImageBuffer),
    Thumbnail(ImageBuffer),
}

pub fn encode_ok(kind: WorkerKind, response: &WorkerResponse) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(MAGIC);
    out.push(VERSION);
    out.push(kind.code());
    let status = match response {
        WorkerResponse::Preview(None) => 1u8,
        WorkerResponse::Preview(Some(_)) | WorkerResponse::Full(_) | WorkerResponse::Thumbnail(_) => 0u8,
    };
    out.push(status);
    match response {
        WorkerResponse::Preview(None) => {}
        WorkerResponse::Preview(Some(p)) => {
            out.extend_from_slice(&p.image.width.to_le_bytes());
            out.extend_from_slice(&p.image.height.to_le_bytes());
            out.extend_from_slice(&p.display_width.to_le_bytes());
            out.extend_from_slice(&p.display_height.to_le_bytes());
            out.extend_from_slice(&(p.image.data.len() as u64).to_le_bytes());
            out.extend_from_slice(&p.image.data);
        }
        WorkerResponse::Full(img) | WorkerResponse::Thumbnail(img) => {
            out.extend_from_slice(&img.width.to_le_bytes());
            out.extend_from_slice(&img.height.to_le_bytes());
            out.extend_from_slice(&(img.data.len() as u64).to_le_bytes());
            out.extend_from_slice(&img.data);
        }
    }
    out
}

pub fn encode_err(kind: WorkerKind, message: &str) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(MAGIC);
    out.push(VERSION);
    out.push(kind.code());
    out.push(2u8); // error
    out.extend_from_slice(&(message.len() as u32).to_le_bytes());
    out.extend_from_slice(message.as_bytes());
    out
}

fn read_u32(bytes: &[u8], pos: &mut usize) -> Result<u32, String> {
    if *pos + 4 > bytes.len() {
        return Err("truncated worker response (u32)".into());
    }
    let v = u32::from_le_bytes(bytes[*pos..*pos + 4].try_into().unwrap());
    *pos += 4;
    Ok(v)
}

fn read_u64(bytes: &[u8], pos: &mut usize) -> Result<u64, String> {
    if *pos + 8 > bytes.len() {
        return Err("truncated worker response (u64)".into());
    }
    let v = u64::from_le_bytes(bytes[*pos..*pos + 8].try_into().unwrap());
    *pos += 8;
    Ok(v)
}

fn read_bytes<'a>(bytes: &'a [u8], pos: &mut usize, len: usize) -> Result<&'a [u8], String> {
    if *pos + len > bytes.len() {
        return Err("truncated worker response (bytes)".into());
    }
    let slice = &bytes[*pos..*pos + len];
    *pos += len;
    Ok(slice)
}

pub fn decode_response(bytes: &[u8]) -> Result<WorkerResponse, String> {
    if bytes.len() < 7 || &bytes[0..4] != MAGIC {
        return Err("invalid decoder worker response magic".into());
    }
    if bytes[4] != VERSION {
        return Err(format!("unsupported decoder worker version {}", bytes[4]));
    }
    let kind = WorkerKind::from_code(bytes[5]).ok_or("unknown worker response kind")?;
    let status = bytes[6];
    let mut pos = 7;
    match status {
        0 => match kind {
            WorkerKind::Preview => {
                let pw = read_u32(bytes, &mut pos)?;
                let ph = read_u32(bytes, &mut pos)?;
                let dw = read_u32(bytes, &mut pos)?;
                let dh = read_u32(bytes, &mut pos)?;
                let len = read_u64(bytes, &mut pos)? as usize;
                let expected = (pw as usize)
                    .checked_mul(ph as usize)
                    .and_then(|n| n.checked_mul(4))
                    .ok_or("worker preview dimensions overflow")?;
                if len != expected {
                    return Err(format!("worker preview byte length mismatch {len} != {expected}"));
                }
                if pw > 20_000 || ph > 20_000 || dw > 100_000 || dh > 100_000 || pw == 0 || ph == 0 {
                    return Err("worker preview dimensions out of range".into());
                }
                let data = read_bytes(bytes, &mut pos, len)?.to_vec();
                if pos != bytes.len() {
                    return Err("trailing bytes in worker preview response".into());
                }
                let image = ImageBuffer::new(pw, ph, data);
                Ok(WorkerResponse::Preview(Some(PreviewImage {
                    image,
                    display_width: dw,
                    display_height: dh,
                })))
            }
            WorkerKind::Full | WorkerKind::Thumbnail => {
                let w = read_u32(bytes, &mut pos)?;
                let h = read_u32(bytes, &mut pos)?;
                let len = read_u64(bytes, &mut pos)? as usize;
                let expected = (w as usize)
                    .checked_mul(h as usize)
                    .and_then(|n| n.checked_mul(4))
                    .ok_or("worker image dimensions overflow")?;
                if len != expected {
                    return Err(format!("worker image byte length mismatch {len} != {expected}"));
                }
                if w > 100_000 || h > 100_000 || w == 0 || h == 0 || expected > 800_000_000 {
                    return Err("worker image dimensions out of range".into());
                }
                let data = read_bytes(bytes, &mut pos, len)?.to_vec();
                if pos != bytes.len() {
                    return Err("trailing bytes in worker image response".into());
                }
                let image = ImageBuffer::new(w, h, data);
                Ok(if kind == WorkerKind::Full {
                    WorkerResponse::Full(image)
                } else {
                    WorkerResponse::Thumbnail(image)
                })
            }
        },
        1 if kind == WorkerKind::Preview => {
            if pos != bytes.len() {
                return Err("trailing bytes in preview-none response".into());
            }
            Ok(WorkerResponse::Preview(None))
        }
        2 => {
            let len = read_u32(bytes, &mut pos)? as usize;
            let msg = read_bytes(bytes, &mut pos, len)?;
            if pos != bytes.len() {
                return Err("trailing bytes in worker error response".into());
            }
            Err(String::from_utf8_lossy(msg).into_owned())
        }
        other => Err(format!("unknown worker response status {other}")),
    }
}

fn guarded_preview(path: &Path) -> Result<Option<PreviewImage>, String> {
    use std::panic::{catch_unwind, AssertUnwindSafe};
    match catch_unwind(AssertUnwindSafe(|| image::decode_preview_file(path))) {
        Ok(r) => r,
        Err(_) => Err("decoder panic: preview".to_string()),
    }
}

fn guarded_full(path: &Path) -> Result<ImageBuffer, String> {
    use std::panic::{catch_unwind, AssertUnwindSafe};
    match catch_unwind(AssertUnwindSafe(|| image::decode_file(path))) {
        Ok(r) => r,
        Err(_) => Err("decoder panic: full image".to_string()),
    }
}

fn try_decode_kind(kind: WorkerKind, path: &Path) -> Result<WorkerResponse, String> {
    match kind {
        WorkerKind::Preview => match guarded_preview(path) {
            Ok(Some(p)) => Ok(WorkerResponse::Preview(Some(p))),
            Ok(None) => Ok(WorkerResponse::Preview(None)),
            Err(e) => Err(e),
        },
        WorkerKind::Full => guarded_full(path).map(WorkerResponse::Full),
        WorkerKind::Thumbnail => match guarded_preview(path) {
            Ok(Some(p)) => Ok(WorkerResponse::Thumbnail(p.image)),
            _ => guarded_full(path).map(WorkerResponse::Thumbnail),
        },
    }
}

fn maybe_abort_for_test(kind: WorkerKind) {
    let Ok(target) = std::env::var("PHOTOVIEWER_DECODER_ABORT_KIND") else {
        return;
    };
    if target != "any" && target != kind.as_str() {
        return;
    }
    let Some(marker) = std::env::var_os("PHOTOVIEWER_DECODER_ABORT_MARKER") else {
        return;
    };
    let marker = PathBuf::from(marker);
    if marker.exists() {
        let _ = std::fs::remove_file(&marker);
        // Simulates a third-party allocator abort / OOM / hard crash inside the decoder.
        std::process::abort();
    }
}

/// Entry point used by `mirsani_foto.exe --decode-worker ...`.
pub fn run_decode_worker(args: &[OsString]) -> i32 {
    let mut kind: Option<WorkerKind> = None;
    let mut path: Option<PathBuf> = None;
    let mut iter = args.iter().skip(1);
    while let Some(arg) = iter.next() {
        let text = arg.to_string_lossy();
        if text == "--decode-worker" {
            continue;
        }
        if text == "--decode-kind" {
            if let Some(v) = iter.next() {
                kind = WorkerKind::from_str(&v.to_string_lossy());
            }
        } else if text == "--decode-path" {
            if let Some(v) = iter.next() {
                path = Some(PathBuf::from(v));
            }
        }
    }
    let (Some(kind), Some(path)) = (kind, path) else {
        return 2;
    };
    maybe_abort_for_test(kind);
    let bytes = match try_decode_kind(kind, &path) {
        Ok(response) => encode_ok(kind, &response),
        Err(message) => encode_err(kind, &message),
    };
    let mut stdout = std::io::stdout().lock();
    if stdout.write_all(&bytes).is_err() || stdout.flush().is_err() {
        return 3;
    }
    0
}

pub fn maybe_run_from_args() -> Option<i32> {
    let args: Vec<OsString> = std::env::args_os().collect();
    if args.iter().any(|a| a == "--decode-worker") {
        Some(run_decode_worker(&args))
    } else {
        None
    }
}

/// Spawn a child decoder process for one job and parse its framed response.
pub fn invoke_worker(exe: &Path, kind: WorkerKind, path: &Path) -> Result<WorkerResponse, String> {
    let mut cmd = Command::new(exe);
    cmd.arg("--decode-worker")
        .arg("--decode-kind")
        .arg(kind.as_str())
        .arg("--decode-path")
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let output = cmd
        .output()
        .map_err(|e| format!("failed to spawn decoder worker: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let tail: String = stderr.chars().rev().take(200).collect::<Vec<_>>().into_iter().rev().collect();
        return Err(format!(
            "decoder worker aborted/failed (status {:?}) {}",
            output.status.code(),
            tail.trim()
        ));
    }
    decode_response(&output.stdout)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protocol_roundtrip_image_and_preview() {
        let img = ImageBuffer::new(2, 1, vec![1, 2, 3, 255, 4, 5, 6, 255]);
        let bytes = encode_ok(WorkerKind::Full, &WorkerResponse::Full(img.clone()));
        match decode_response(&bytes).unwrap() {
            WorkerResponse::Full(got) => assert_eq!(got, img),
            _ => panic!("wrong kind"),
        }
        let prev = PreviewImage {
            image: img.clone(),
            display_width: 8,
            display_height: 4,
        };
        let bytes = encode_ok(WorkerKind::Preview, &WorkerResponse::Preview(Some(prev)));
        match decode_response(&bytes).unwrap() {
            WorkerResponse::Preview(Some(got)) => {
                assert_eq!(got.image, img);
                assert_eq!((got.display_width, got.display_height), (8, 4));
            }
            _ => panic!("wrong kind"),
        }
        let none_bytes = encode_ok(WorkerKind::Preview, &WorkerResponse::Preview(None));
        assert!(matches!(decode_response(&none_bytes).unwrap(), WorkerResponse::Preview(None)));
    }

    #[test]
    fn protocol_error_and_malformed() {
        let bytes = encode_err(WorkerKind::Full, "bad image");
        assert_eq!(decode_response(&bytes).err().as_deref(), Some("bad image"));
        assert!(decode_response(b"garbage").is_err());
        assert!(decode_response(b"PVDW\x01\x01\x00\x10\x00\x00\x00").is_err());
    }
}
