# scripts

`verify.ps1` is the repeatable verification runner (Windows PowerShell 5.1 and PowerShell 7+).

```powershell
.\scripts\verify.ps1            # same as -Static: compile and shader checks only
.\scripts\verify.ps1 -Static -WasmExamples all
.\scripts\verify.ps1 -Check -Test -Wasm -KeepGoing   # opt-in runtime phase (RUNS tests)
.\scripts\verify.ps1 -Gpu -Backends vulkan           # needs an adapter
.\scripts\verify.ps1 -All
```

`-Static` (the default) runs no tests, GPU work, samples, benches, browser or server:
native `cargo check --workspace --lib --examples --all-features --keep-going`, the root crate with
`--no-default-features`, wasm32 libraries (all features) and the browser examples
listed in `web/examples.csv` with the per-example features used by both build scripts, then `tools/wgsl-check` (Naga parse and validate).
Every static step runs even after a failure. A step is PASS only when it ran and exited 0; a step
that could not run is SKIP, never PASS.

Exit codes: 0 all passed, 1 a step failed, 3 nothing failed but a step was skipped, 2 usage/setup.
Logs (UTF-8) go to `target/verify`: one log per step, `static-diagnostics.txt` (unique errors by
owner and `path:line:col`) and `summary.txt`.
</Content>
