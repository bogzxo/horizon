# Native UI transport verification

Windows x86-64, 2026-12-20. Three distinct opt-in cases passed twice each. Both runs used fresh binaries from the workspace all-features test build with two build jobs and debug information disabled. The repeat followed a successful `--list` check of all seven terminal and nine tooling cases. Each exact invocation returned zero and reported one passed, zero failed and zero ignored. No skips, timeouts, source edits or adapter attachments occurred.

| Exact test | Evidence | Limits |
|---|---|---|
| `native_shell_reports_last_output_and_exit` | `TerminalWidget` launched `cmd.exe /D /Q /C "echo horizon-terminal-end"`. The final output reached the screen, exit status was zero and closure detached the process. | No interactive interrupt, profile startup or Unix PTY coverage. |
| `native_language_server_lifecycle` | Installed `csharp-ls` 0.30.0 reached readiness over stdio. The client opened the disposable Program.cs, recorded its version, requested completion and attempted cancellation, then closed and disposed the server. | (Historical, the first run of 2026-12-20.) The test then hardcoded `rust` as client name and language id. Only the rustup shim was present for rust-analyzer. This checks transport and local document state. It does not assert a completion response, cancellation acknowledgment or language-specific semantics. |
| `native_debug_adapter_lifecycle` | Installed netcoredbg 3.2.0-1 (9744e1f) with `--interpreter=vscode` accepted a CoreCLR launch workflow with the disposable Hello.dll. The session reached Running or Stopped, then Ended after stop and disposal. | No assertion on debuggee output, completion, breakpoints, stepping or variable inspection. |

### Real csharp-ls C# smoke (2026-12-20)

`native_language_server_lifecycle` no longer hardcodes `rust`. The client name and language id come from the extension of `HORIZON_LSP_FILE` (`.cs` is `csharp`), and `HORIZON_LSP_NEEDLE` (default `Greeter.Greet`) picks the place to ask about. The disposable `Program.cs` now also declares `Greeter.Greet` and `Entry.Run`. Against the same installed `csharp-ls`, the test checks the negotiated position encoding and the hover and completion capabilities, `open` then a `change` that raises the document version, a hover on `Greet` that is answered with content naming it, a completion after `Greeter.` that offers `Greet`, then `close` and `dispose`. It passed twice, 8.5 s each, with no server process left. The command is the same as step 4 for this test, with step 3's variables. The older log provenance above is unchanged. The test checks `hello` only, not user programs.

## Isolated reproduction


Run from `horizon/rust`. Use the current workspace build's exact test executables. This run used `target/debug/build/horizon-ui/c1a278afc8ed55ec/out/terminal_transport-c1a278afc8ed55ec.exe` and `target/debug/build/horizon-ui/06cb311f6f85a08e/out/tooling_transport-06cb311f6f85a08e.exe`. Hashes can change with the build. If necessary, prepare just these targets with `cargo test --workspace --all-features -j 2 --test terminal_transport --test tooling_transport --no-run`.

1. Create a fresh `target/transport-verification/hello` directory and use it as the working directory. Put `<Project/>` in both Directory.Build.props and Directory.Build.targets to stop ancestor imports. Pin SDK 10.0.402 in global.json. Put `<configuration><packageSources><clear/></packageSources></configuration>` in NuGet.Config.
2. Use the project below with only `System.Console.WriteLine("Horizon transport hello");` in Program.cs. Set `DOTNET_CLI_HOME` and `NUGET_PACKAGES` to absolute sibling directories named home and packages. Set `DOTNET_CLI_TELEMETRY_OPTOUT=1` and `DOTNET_GENERATE_ASPNET_CERTIFICATE=false`. Run `dotnet build Hello.csproj --disable-build-servers --configfile NuGet.Config -p:NuGetAudit=false` with a 60-second timeout. The SDK printed a workload verification notice and built successfully with zero warnings and errors.

```xml
<Project Sdk="Microsoft.NET.Sdk">
  <PropertyGroup>
    <TargetFramework>net10.0</TargetFramework>
    <OutputType>Exe</OutputType>
    <UseAppHost>false</UseAppHost>
  </PropertyGroup>
</Project>
```

3. Set the four environment variables to absolute paths. Use `HORIZON_LSP=%USERPROFILE%\.dotnet\tools\csharp-ls.exe` with the profile expanded, `HORIZON_LSP_FILE` pointing to Program.cs, `HORIZON_DAP=C:\Tools\netcoredbg\netcoredbg.exe` and `HORIZON_DEBUGGEE` pointing to bin/Debug/net10.0/Hello.dll.
4. Launch each binary with `--list` first. Run each named test separately with `--ignored --exact <test-name> --nocapture --test-threads=1`. Use the terminal executable only for the shell and the tooling executable for each protocol. The local Python runner used `subprocess.CREATE_NO_WINDOW`, closed stdin, captured combined logs, bounded listing to 10 seconds and each test to 40 seconds, and targeted only the launched process tree on timeout. The tests themselves bound shell exit to 10 seconds and each protocol startup to 20 seconds.

Local evidence under `target/transport-verification/` includes `build.log`, `adapter-version.log`, `terminal-list.log`, `tooling-list.log`, each test's `<test-name>.first.log` and `<test-name>.log`, and disposable `run.py`. These are local build artifacts and can disappear during cleanup.
