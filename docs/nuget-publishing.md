# Publishing Horizon Packages to NuGet

Horizon ships as **9 NuGet packages** (8 libraries and 1 .NET CLI tool) locked to a single version in `Directory.Build.props`. Packages are built locally with `scripts/pack.ps1` and published via `.github/workflows/nuget.yml`.

## Package Topology

| Package | Project | Dependencies |
|---|---|---|
| `bogzxo.Horizon.HIDL` | `Horizon.HIDL/Horizon.HIDL.csproj` | None |
| `bogzxo.Horizon.Engine` | `Horizon/Horizon.csproj` | `bogzxo.Horizon.HIDL` |
| `bogzxo.Horizon.Platform.Desktop` | `Horizon.Platform.Desktop/Horizon.Platform.Desktop.csproj` | `bogzxo.Horizon.Engine` |
| `bogzxo.Horizon.Platform.Android` | `Horizon.Platform.Android/Horizon.Platform.Android.csproj` | `bogzxo.Horizon.Engine` |
| `bogzxo.Horizon.Platform.iOS` | `Horizon.Platform.iOS/Horizon.Platform.iOS.csproj` | `bogzxo.Horizon.Engine` |
| `bogzxo.Horizon.UI` | `Horizon.UI/Horizon.UI.csproj` | `bogzxo.Horizon.Engine`, `bogzxo.Horizon.HIDL` |
| `bogzxo.Horizon.Terminal` | `Horizon.Terminal/Horizon.Terminal.csproj` | `bogzxo.Horizon.Engine`, `bogzxo.Horizon.UI` |
| `bogzxo.Horizon.Tooling` | `Horizon.Tooling/Horizon.Tooling.csproj` | `bogzxo.Horizon.Engine`, `bogzxo.Horizon.UI` |
| `bogzxo.Horizon.Shaders.Build` | `Horizon.Shaders.Build/Horizon.Shaders.Build.csproj` | .NET tool (`horizon-shaders`) |

> **Why the `bogzxo.` prefix?** The `Horizon` prefix is already reserved on nuget.org. Assembly names remain `Horizon.dll`, `Horizon.UI.dll`, etc. Inter-package references are pinned to the exact `[Version]` by `Directory.Build.targets` because companion assemblies rely on `InternalsVisibleTo`.

## One-Time Setup

### 1. Configure NuGet Trusted Publishing

At [nuget.org/account/trustedpublishing](https://www.nuget.org/account/trustedpublishing), create a GitHub Actions policy:

| Field | Value |
|---|---|
| Policy name | `horizon-github-actions` |
| Package owner | Your nuget.org account |
| Repository owner | `bogzxo` |
| Repository | `horizon` |
| Workflow file | `nuget.yml` (filename only, no `.github/workflows/`) |
| Environment | *(leave empty)* |

If the repository is private, the policy starts as a 7-day temporary policy and becomes permanent on first publish.

### 2. Set the `NUGET_USER` Secret

Store your nuget.org profile username (not your email) as a repository secret:

```powershell
gh secret set NUGET_USER --repo bogzxo/horizon
```

Trusted Publishing issues short-lived 1-hour tokens per workflow run, so no API key needs to be stored.

## Publishing a Release

1. Update `<Version>` in `Directory.Build.props` (currently `2.1.0`) and sync the version in `docs/nuget-readme.md`. Commit and push.
2. Create and push an annotated tag matching `v<Version>`:

```powershell
git tag -a v2.1.0 -m "Horizon 2.1.0"
git push origin v2.1.0
```

The workflow verifies the tag matches `<Version>`, packs the packages, and pushes them to nuget.org. Published versions are immutable; to ship a fix, bump `<Version>` and tag again.

## Packing Locally Without Publishing

```powershell
pwsh scripts/pack.ps1
```

Packages are written to `artifacts/nuget/`. You can also trigger the GitHub Actions workflow manually with **"Publish to nuget.org as well"** unchecked to produce a downloadable `nuget-packages` artifact.

## Open Items

- **License metadata:** Add `<PackageLicenseExpression>` or a license file to `Directory.Build.props` when finalized.
- **Package icon:** Add a NuGet package icon when ready.
