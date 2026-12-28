# scripts

`verify.ps1` runs repeatable static and opt-in runtime checks for `horizon/rust` on Windows PowerShell 5.1 and PowerShell 7+.

```powershell
.\scripts\verify.ps1            # default -Static: compile and shader checks only
.\scripts\verify.ps1 -Static -WasmExamples all
.\scripts\verify.ps1 -Check -Test -Wasm -KeepGoing   # opt-in runtime phase (runs tests)
.\scripts\verify.ps1 -Gpu -Backends vulkan           # requires a GPU adapter
.\scripts\verify.ps1 -All
```

- `-Static` (the default) performs compile and shader validation only, running no tests, GPU workloads, samples, benchmarks, browser checks, or servers.
- Cargo static checks cover native workspace crates and examples with `--all-features --keep-going`, the root crate with `--no-default-features`, Wasm32 library crates with `--all-features`, and browser examples from `web/examples.csv` with their matrix features.
- Shader static checks run `tools/wgsl-check` for Naga WGSL parsing and validation.
- Every static step runs even after an earlier failure.
- A step reports `PASS` only when it executes and exits `0` (skipped steps report `SKIP`, never `PASS`).
- Exit codes: `0` all passed, `1` step failed, `2` usage or setup error, and `3` no failures with at least one skipped step.
- UTF-8 logs are written to `target/verify`: one log per step, deduplicated errors in `static-diagnostics.txt` by owner and `path:line:col`, and `summary.txt`.
