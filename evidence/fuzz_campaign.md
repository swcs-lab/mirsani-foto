# Decoder Fuzz & Test Audit Campaign

Date: 2026-12-27
Project: `D:\Documents\Projects\picasa\mirsani-foto`
Binary: `target\release\fuzz_decoder.exe` (release profile: `panic = "abort"`)

## Summary

- **92,600 deterministic mutation cases** across the default fixture suite, large seeds, and ICC-focused seeds.
- **All fuzz runs exited 0** with a completed JSON summary line (`panic_aborted:false`); no panic/abort observed.
- **5,448 JPEG preview cases** exercised (`decode_preview_file` reduced-IDCT/downsample path).
- Aggregate decode outcomes counted from JSON: **16,604 decoded_ok**, **75,996 decoded_err** (expected for mutated inputs).
- `cargo test --release --lib`: **84 passed, 0 failed, 1 ignored** (GPU smoke, requires interactive desktop/D3D11), exit 0.
- Temp artifact: `D:\tmp\opencode\mirsani_foto_fuzz\fuzz_input.bin` (11,842,193 bytes, overwritten each case). No crash dumps or large temp growth observed.
- Memory sample during `big_noisy_12mp.jpg --iters 60`: peak working set **110.1 MB**, peak private **116.8 MB**.
- Disk after campaign: `D:` free **310,229,454,848 bytes** (~289 GiB), ample headroom.

Note: the harness's `panic_aborted:false` field is printed only after the loop completes; an abort would terminate before printing and return a non-zero exit code. Exit code 0 plus a JSON line is the actual no-abort signal.

## Fuzz Campaign Runs

All commands were run from `D:\Documents\Projects\picasa\mirsani-foto`.

| # | Command | JSON summary | Exit | Wall |
|---|---|---|---|---|
| 1 | `.\target\release\fuzz_decoder.exe --iters 1000` | `{"seeds":38,"iters_per_seed":1000,"cases":38000,"decoded_ok":3986,"decoded_err":34014,"preview_cases":2229,"elapsed_ms":26067,"panic_aborted":false}` | 0 | 26094 ms |
| 2 | `.\target\release\fuzz_decoder.exe --iters 60 --seed .\testdata\big_12mp.jpg` | `{"seeds":1,"iters_per_seed":60,"cases":60,"decoded_ok":2,"decoded_err":58,"preview_cases":4,"elapsed_ms":1097,"panic_aborted":false}` | 0 | 1124 ms |
| 3 | `.\target\release\fuzz_decoder.exe --iters 60 --seed .\testdata\big_noisy_12mp.jpg` | `{"seeds":1,"iters_per_seed":60,"cases":60,"decoded_ok":15,"decoded_err":45,"preview_cases":4,"elapsed_ms":3772,"panic_aborted":false}` | 0 | 3798 ms |
| 4 | `.\target\release\fuzz_decoder.exe --iters 3000 --seed .\tests\fixtures\jpeg_large.jpg` | `{"seeds":1,"iters_per_seed":3000,"cases":3000,"decoded_ok":455,"decoded_err":2545,"preview_cases":177,"elapsed_ms":33751,"panic_aborted":false}` | 0 | 33776 ms |
| 5 | `.\target\release\fuzz_decoder.exe --iters 3000 --seed .\tests\fixtures\jpeg_icc_multichunk.jpg` | `{"seeds":1,"iters_per_seed":3000,"cases":3000,"decoded_ok":982,"decoded_err":2018,"preview_cases":177,"elapsed_ms":1226,"panic_aborted":false}` | 0 | 1253 ms |
| 6 | `.\target\release\fuzz_decoder.exe --iters 3000 --seed .\tests\fixtures\jpeg_large_orient6.jpg` | `{"seeds":1,"iters_per_seed":3000,"cases":3000,"decoded_ok":446,"decoded_err":2554,"preview_cases":177,"elapsed_ms":11609,"panic_aborted":false}` | 0 | 11635 ms |
| 7 | `.\target\release\fuzz_decoder.exe --iters 10000 --seed .\tests\fixtures\jpeg_icc_multichunk.jpg` | `{"seeds":1,"iters_per_seed":10000,"cases":10000,"decoded_ok":3322,"decoded_err":6678,"preview_cases":589,"elapsed_ms":3947,"panic_aborted":false}` | 0 | 3972 ms |
| 8 | `.\target\release\fuzz_decoder.exe --iters 5000 --seed .\tests\fixtures\jpeg_linear_icc.jpg --seed .\tests\fixtures\jpeg_invalid_icc.jpg --seed .\tests\fixtures\jpeg_icc_multichunk.jpg --seed .\tests\fixtures\png_linear_icc.png --seed .\tests\fixtures\png_invalid_icc.png --seed .\tests\fixtures\tiff_linear_icc.tiff --seed .\tests\fixtures\tiff_invalid_icc.tiff` | `{"seeds":7,"iters_per_seed":5000,"cases":35000,"decoded_ok":7331,"decoded_err":27669,"preview_cases":2061,"elapsed_ms":9581,"panic_aborted":false}` | 0 | 9607 ms |
| 9 | `.\target\release\fuzz_decoder.exe --iters 240 --seed .\testdata\big_12mp.jpg --seed .\testdata\big_noisy_12mp.jpg` | `{"seeds":2,"iters_per_seed":240,"cases":480,"decoded_ok":65,"decoded_err":415,"preview_cases":30,"elapsed_ms":21233,"panic_aborted":false}` | 0 | 21260 ms |

An additional sampled memory run repeated run #3 on `big_noisy_12mp.jpg` (same 60-case JSON counts, exit 0, wall 4056 ms); it is a duplicate measurement and is not included in the 92,600 total.

Default fixture run #1 covers all 38 supported-extension fixtures under `tests/fixtures` <= 2 MiB; the two large `testdata` seeds are excluded there and covered explicitly by runs #2, #3, #9. The ICC-focused run #8 adds 35,000 mutations on valid/multichunk/invalid RGB and gray ICC profiles across JPEG, PNG, and TIFF.

## Unit Tests

Command:

```powershell
cargo test --release --lib
```

Output summary:

```text
Finished `release` profile [optimized] target(s) in 0.05s
running 85 tests
...
test result: ok. 84 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.09s
EXIT_CODE=0
WALL_ELAPSED_MS=218
```

The single ignored test is `render::tests::hidden_window_gpu_smoke`, marked as requiring an interactive desktop window station and a D3D11 GPU. No GUI integration scripts were launched.

## Code Audit: Panic / Abort Hazards under `panic = "abort"`

Scope inspected: `src/image/{mod,bmp,exif,icc,jpeg,png,tiff}.rs`, `src/model.rs` (`ImageBuffer`), and the relevant `qcms 0.3.0` source.

No direct unchecked parser indexing or reachable `unwrap()` was found in project-owned parsing code that was not preceded by bounds checks. Bounds in `bmp.rs`, `exif.rs`, and `icc.rs` profile-description parsing are checked; `ImageBuffer::new`'s length assertion is upheld by all decoder output checks; `bmp`/`png` `.expect`/`unreachable!` sites are logically guarded. Remaining concrete risks:

1. **`catch_unwind` is ineffective under `panic = "abort"` (highest concern).**
   - `src/image/icc.rs:42-57` wraps `Profile::new_from_slice` and `convert_to_srgb` in `catch_unwind`, but release `panic = "abort"` (`Cargo.toml:39`) means a panic in qcms will abort the process rather than unwind to the fallback.
   - `qcms 0.3.0` contains `panic!`, `assert_eq!`, `unwrap`, and `expect` sites on parsing/conversion paths (e.g. `transform.rs:1520-1556` pixel-multiple checks and `src.len()/dst.len()` assertion, `c_bindings.rs:380` function-pointer `expect`, `iccread.rs` tag/read paths) and calls an unchecked `transform_fn` pointer. Some panic branches may be unreachable from `Profile::new_from_slice` (e.g. CICP-only panic helpers), but the safety net assumed by `icc.rs` does not exist in release builds.
   - Fuzzing 35,000 ICC mutations produced no qcms abort, but this remains the primary crash/UB surface for malicious embedded ICC profiles. Safer options: isolate decoding/qcms in a subprocess, or remove `panic = "abort"`/use a decoder process with unwinding and validate/harden the qcms dependency.

2. **Infallible large allocation in EXIF orientation path.**
   - `src/image/mod.rs:231` allocates the rotated buffer with `vec![0u8; dst_w * dst_h * 4]`, which aborts on allocation failure, unlike `alloc_zeroed` elsewhere which uses `try_reserve_exact`.
   - `MAX_PIXELS = 200_000_000` permits an 800 MB packed output; `apply_orientation` holds both source (~800 MB) and destination (~800 MB) simultaneously, and earlier ICC/packing steps add another large copy, so peak memory for a crafted max-size oriented image can reach multiple GB. Allocation failure would abort the process.
   - Recommendation: allocate the orientation buffer with `alloc_zeroed` (fallible) and consider lower pixel/total-buffer caps or streaming orientation; also audit `ImageBuffer::filled` (`src/model.rs:23`) if it becomes reachable from decode.

3. **Decoder-crate internal allocations and header work occur before/outside our fallible-buffer policy.**
   - `zune-jpeg 0.5.19`, `png 0.18.1`, and `tiff 0.11.3` may allocate internally from header metadata before or during decode. In particular `tiff::Decoder::read_image()` returns owned `DecodingResult` buffers (potentially 2 bytes/sample; up to ~1.6 GB at max dimensions/channels), and ICC copies (`info.icc_profile.to_vec()`, `into_u8_vec()`) allocate from file-provided profile sizes. These crate allocations are not wrapped in `try_reserve`; OOM or an internal dependency panic aborts under `panic = "abort"`.
   - Fuzz campaigns exercised these crates heavily with no abort; residual risk is memory-exhaustion DoS on very large crafted inputs under a tight memory budget.

4. **Minor invariant dependency in `downsample_bgra_to_fit`.**
   - `src/image/mod.rs:272,278` compute `height - 1` / `width - 1`; a zero-sized `ImageBuffer` would underflow (debug) or wrap then panic on slice indexing (release). Current callers reach it only after `validate_dimensions` rejects zero dimensions, so it was not reachable from file input. A `if width == 0 || height == 0` guard would make it self-defending.

5. **No custom mutation seeds were needed for additional coverage**: the targeted ICC run #8 covered qcms/conversion fallbacks, and default + large-seed runs covered all four decoders and the preview path. Fuzz temp files were confined to `D:\tmp\opencode\mirsani_foto_fuzz`; no project files other than this report were modified.

## Residual Risks & Recommendations

- Treat embedded ICC profiles as untrusted input: current `catch_unwind` does **not** protect release builds with `panic = "abort"`. Run decoder tests/fuzzing against a subprocess boundary or unset abort-on-panic for the decoder worker if crash isolation is required.
- Memory consumption at the configured `200_000_000` pixel limit can be multi-GB during ICC conversion, packing, and orientation; tighten limits or use fallible allocations for every large buffer.
- Fuzzing is mutation-based and deterministic, not coverage-guided and not a formal proof; dependency crates (`zune-jpeg`, `png`, `tiff`, `qcms`) retain undiscovered malformed-input paths. Continuous coverage-guided fuzzing of the decode entry points would further reduce residual risk.
- The 1 ignored GPU smoke test requires an interactive desktop/D3D11 environment and was intentionally not run.
