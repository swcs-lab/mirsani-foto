# Decoder fuzz re-run after panic-unwind hardening

Date: 2026-12-27
Binary: `target\release\fuzz_decoder.exe` rebuilt with release `panic = "unwind"` and
guarded worker decode (`catch_unwind` around full/preview/thumbnail decoders).

Commands run after the final UI/renderer integration:

```powershell
.\target\release\fuzz_decoder.exe --iters 500
.\target\release\fuzz_decoder.exe --seed 'testdata\big_noisy_12mp.jpg' --iters 40
.\target\release\fuzz_decoder.exe --seed 'testdata\big_12mp.jpg' --iters 40
.\target\release\fuzz_decoder.exe --seed 'tests\fixtures\jpeg_icc_multichunk.jpg' --iters 2000
```

Observed JSON summaries (all exit 0, no panic/abort, each time `panic_aborted:false`):

```json
{"seeds":38,"iters_per_seed":500,"cases":19000,"decoded_ok":2084,"decoded_err":16916,"preview_cases":1130,"elapsed_ms":14405,"panic_aborted":false}
{"seeds":1,"iters_per_seed":40,"cases":40,"decoded_ok":10,"decoded_err":30,"preview_cases":3,"elapsed_ms":2708,"panic_aborted":false}
{"seeds":1,"iters_per_seed":40,"cases":40,"decoded_ok":2,"decoded_err":38,"preview_cases":3,"elapsed_ms":909,"panic_aborted":false}
{"seeds":1,"iters_per_seed":2000,"cases":2000,"decoded_ok":660,"decoded_err":1340,"preview_cases":118,"elapsed_ms":965,"panic_aborted":false}
```

Total post-fix re-run: **21,080 mutation cases + 1,254 preview cases, 0 aborts**.
Together with the earlier broader campaign (`fuzz_campaign.md`, 92,600 cases + 5,448
previews) this gives 113,680 deterministic mutation cases exercised across loops.

Final limit-completion re-run (after DComp/async upload/child decoder isolation, same binary):
default 19,000 cases/1,130 preview (14.7 s), big noisy 40/3, big 12MP 40/3, ICC multichunk
2,000/118 — all `panic_aborted:false`, 0 exit failures. Real allocator OOM / hard abort in
third-party decoders is now isolated by the production child-process decoder workers
(`--decode-worker`) and verified by fault-injected `std::process::abort()` integration tests
(full-decode error + recovery, preview-worker fallback); unit test release profile unwinds
panics and guards catch them. `cargo test --release --lib` at this point: **124 passed,
0 failed, 1 ignored** plus hidden GPU smoke passed; integration 76/0; visual 66/0.
