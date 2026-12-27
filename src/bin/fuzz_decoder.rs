//! Deterministic mutation fuzz campaign for the image decoders.
//!
//! Usage: fuzz_decoder [--iters N] [--seed PATH ...]
//! Defaults to all small supported fixtures under tests/fixtures. Any decoder panic
//! aborts the process (release profile uses panic=abort), so a zero exit is useful
//! evidence that no panic occurred across the campaign.

use mirsani_foto::image;
use std::path::{Path, PathBuf};
use std::time::Instant;

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
    fn below(&mut self, n: usize) -> usize {
        if n == 0 {
            0
        } else {
            (self.next() % n as u64) as usize
        }
    }
}

fn mutate(src: &[u8], rng: &mut Rng) -> Vec<u8> {
    let mut out = src.to_vec();
    if out.is_empty() {
        return out;
    }
    let ops = 1 + rng.below(6);
    for _ in 0..ops {
        if out.is_empty() {
            break;
        }
        match rng.below(10) {
            0 => {
                // truncate
                let n = rng.below(out.len());
                out.truncate(n);
            }
            1 => {
                // flip a byte
                let i = rng.below(out.len());
                out[i] ^= 1u8 << rng.below(8);
            }
            2 => {
                // zero a small block
                let i = rng.below(out.len());
                let len = rng.below(32).min(out.len() - i);
                for b in &mut out[i..i + len] {
                    *b = 0;
                }
            }
            3 => {
                // set random bytes in a small block
                let i = rng.below(out.len());
                let len = rng.below(24).min(out.len() - i);
                for b in &mut out[i..i + len] {
                    *b = rng.next() as u8;
                }
            }
            4 => {
                // set a 16/32-bit field to extreme values
                let i = rng.below(out.len().saturating_sub(4).max(1));
                let v = match rng.below(6) {
                    0 => 0xFFFF_FFFFu32,
                    1 => 0x7FFF_FFFF,
                    2 => 0x8000_0000,
                    3 => 0x0001_0000,
                    4 => 0,
                    _ => rng.next() as u32,
                };
                let bytes = v.to_le_bytes();
                if i + 4 <= out.len() {
                    out[i..i + 4].copy_from_slice(&bytes);
                }
            }
            5 => {
                // duplicate a small chunk near the front (header parser stress)
                let i = rng.below(out.len());
                let len = rng.below(64).min(out.len() - i);
                let chunk = out[i..i + len].to_vec();
                let at = rng.below(out.len() + 1);
                out.splice(at..at, chunk);
            }
            6 => {
                // delete region
                let i = rng.below(out.len());
                let len = rng.below(64).min(out.len() - i);
                out.drain(i..i + len);
            }
            7 => {
                // random byte at header-ish offsets
                let i = rng.below(out.len().min(128));
                out[i] = rng.next() as u8;
            }
            8 => {
                // insert one byte
                let i = rng.below(out.len() + 1);
                out.insert(i, rng.next() as u8);
            }
            _ => {
                // swap two bytes
                let a = rng.below(out.len());
                let b = rng.below(out.len());
                out.swap(a, b);
            }
        }
    }
    out
}

fn main() {
    let mut args = std::env::args_os().skip(1);
    let mut iters: usize = 200;
    let mut seeds: Vec<PathBuf> = Vec::new();
    while let Some(arg) = args.next() {
        let s = arg.to_string_lossy().to_string();
        if s == "--iters" {
            if let Some(v) = args.next() {
                iters = v.to_string_lossy().parse().unwrap_or(200);
            }
        } else if s == "--seed" {
            if let Some(v) = args.next() {
                seeds.push(PathBuf::from(v));
            }
        }
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    if seeds.is_empty() {
        let fixtures = root.join("tests").join("fixtures");
        if let Ok(rd) = std::fs::read_dir(&fixtures) {
            for e in rd.flatten() {
                let p = e.path();
                if p.is_file() && image::is_supported_extension(&p) {
                    if let Ok(meta) = p.metadata() {
                        // Keep fuzz seeds to reasonably small inputs for throughput.
                        if meta.len() <= 2 * 1024 * 1024 {
                            seeds.push(p);
                        }
                    }
                }
            }
        }
        seeds.sort();
    }
    if seeds.is_empty() {
        eprintln!("no seed files found");
        std::process::exit(2);
    }
    let tmp_dir = PathBuf::from(r"D:\tmp\opencode\mirsani_foto_fuzz");
    std::fs::create_dir_all(&tmp_dir).ok();
    let mut rng = Rng(0xC0FF_EE00_1234_5678);
    let start = Instant::now();
    let mut cases = 0usize;
    let mut ok = 0usize;
    let mut errs = 0usize;
    let mut preview_cases = 0usize;
    for seed in &seeds {
        let data = match std::fs::read(seed) {
            Ok(d) => d,
            Err(_) => continue,
        };
        for i in 0..iters {
            let mutated = mutate(&data, &mut rng);
            let res = image::decode_bytes(&mutated);
            if res.is_ok() {
                ok += 1;
            } else {
                errs += 1;
            }
            cases += 1;
            if i % 17 == 0 && !mutated.is_empty() {
                let tmp = tmp_dir.join("fuzz_input.bin");
                if std::fs::write(&tmp, &mutated).is_ok() {
                    let _ = image::decode_preview_file(&tmp);
                    preview_cases += 1;
                }
            }
        }
    }
    println!(
        "{{\"seeds\":{},\"iters_per_seed\":{},\"cases\":{},\"decoded_ok\":{},\"decoded_err\":{},\"preview_cases\":{},\"elapsed_ms\":{},\"panic_aborted\":false}}",
        seeds.len(),
        iters,
        cases,
        ok,
        errs,
        preview_cases,
        start.elapsed().as_millis()
    );
}
