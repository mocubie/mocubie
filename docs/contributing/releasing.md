# Release the desktop installers

[Host development](README.md) · [Release workflow](../../.github/workflows/release.yml) · [GitHub Releases](https://github.com/mocubie/mocubie/releases)

Pushing a stable tag such as `v0.1.0` to the host repository automatically publishes a single GitHub Release after all checks pass. Branch pushes and prerelease tags such as `v0.1.0-rc.1` do not start this workflow. Push a release tag only when the commit is ready for users.

| Platform | Example release asset |
| --- | --- |
| Windows x64 | `Mocubie-0.1.0-windows-x64.msi` |
| macOS on Apple silicon | `Mocubie-0.1.0-macos-arm64.dmg` |
| macOS on Intel | `Mocubie-0.1.0-macos-x86_64.dmg` |

## 1. Set the host version

For the first release, keep the existing `0.1.0` and use `v0.1.0`. For a subsequent release, edit **only the version under `[workspace.package]`** in the root [Cargo.toml](../../Cargo.toml). For example, a patch release might use this value.

```toml
[workspace.package]
version = "0.1.1"
```

The root package and all four internal crates inherit this version. It drives **About**, `mocubie --version`, `mocubie info`, Windows file properties, the MSI product version, the macOS bundle version and all three asset names. Use three decimal components without leading zeros, suffixes or build metadata. The [Windows Installer version limits](https://learn.microsoft.com/windows/win32/msi/productversion) are 255, 255 and 65535 respectively.

The Host API has its own version in [crates/manifest/src/lib.rs](../../crates/manifest/src/lib.rs). Keep it unchanged for a routine desktop release. Treat API changes as a separate compatibility decision and review the contract, schemas, scaffolding, tests and [API reference](../reference/app-api.md) together. Manifest format and app package versions also have separate lifecycles.

Run PowerShell 7 at the repository root. Refresh the workspace entries in `Cargo.lock` with the first command. Review the diff and check that unrelated dependencies stayed pinned.

```powershell
cargo check --workspace
git diff -- Cargo.toml Cargo.lock
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked --no-deps -- -D warnings
cargo test --workspace --all-targets --locked
```

Check **Code checks** on the reviewed commit and run **Full tests** manually before tagging. Both workflows can run without creating a release. See [continuous integration](README.md#continuous-integration) for triggers and [repeatable checks](README.md#repeatable-checks) for the local runtime and stress suites.

## 2. Build and verify locally

### macOS

Use the [macOS prerequisites](README.md#macos) and Xcode 26 or later. Run these commands on a Mac of the target architecture, substituting the actual release tag.

```sh
tag=v0.1.1
./scripts/Build-MacOSApp.sh --dmg --tag "$tag"
./scripts/Test-MacOSApp.sh --dmg
shasum -a 256 "target/installer/release/Mocubie-${tag#v}-macos-$(uname -m).dmg"
```

The [build script](../../scripts/Build-MacOSApp.sh) compares the tag with the compiled CLI version before creating the disk image. The [smoke test](../../scripts/Test-MacOSApp.sh) verifies the DMG, mounts it read-only and checks the Applications link. It copies the app to a temporary folder and unmounts the image before checking the signature, architecture, icon, version and CLI. The workflow uploads the DMG and leaves the ZIP and app on the runner.

### Windows

Use the pinned Rust toolchain, the x64 MSVC build tools, the Windows SDK and PowerShell 7. The [build script](../../scripts/Build-WindowsInstaller.ps1) reads the version with Cargo, checks the tag and builds the desktop binary and console launcher. The following example assumes the patch version above. Use the matching tag throughout.

```powershell
$tag = 'v0.1.1'
$msi = .\scripts\Build-WindowsInstaller.ps1 -Tag $tag -FetchWix
Get-FileHash -LiteralPath $msi.FullName -Algorithm SHA256
.\scripts\Test-WindowsInstaller.ps1 -Tag $tag
```

`-FetchWix` downloads the [WiX 3.14.1 binaries](https://github.com/wixtoolset/wix3/releases/tag/wix3141rtm) under `target/installer` and checks the archive's SHA-256 before extraction. To use a local copy, replace `-FetchWix` with `-WixBin 'C:\tools\wix3141'`, pointing to the folder containing `candle.exe`, `light.exe` and `WixUIExtension.dll`. The output is `target/installer/Mocubie-<version>-windows-x64.msi`.

The [smoke test](../../scripts/Test-WindowsInstaller.ps1) extracts an administrative image by default. It checks both executables, calls the installed launcher with `info --json` and creates and strictly validates a small app in a disposable directory. Run the following additional check on a **clean Windows test account**. It installs the MSI, verifies the desktop and Start menu shortcuts and user PATH, exercises the launcher and uninstalls the product.

```powershell
.\scripts\Test-WindowsInstaller.ps1 -Tag $tag -Install
```

For an upgrade check, start with a previous release in a test account, create a library, close Mocubie and install the new MSI. Check that the same library opens, F1 shows the manual and a new terminal reports the expected version. Keep the stable `UpgradeCode` and component GUIDs in [Mocubie.wxs](../../installer/windows/Mocubie.wxs). The package installs per user and supports replacing a build of the same version. WiX can report ICE91 for per-user paths and ICE61 for same-version replacement. Review any other diagnostics before tagging.

## 3. Publish a reviewed commit

Before the first release, commit the complete host source, lockfile, embedded manuals, installer assets, scripts and workflow. For a version bump, include both `Cargo.toml` and `Cargo.lock` in the release commit. Push the branch and finish any required review. Check out the exact commit to publish and confirm the working tree is clean.

```powershell
git status --short
git log -1 --oneline
git tag -a $tag -m "Mocubie $tag"
git push origin "refs/tags/$tag"
```

Follow **Actions → Release desktop installers**. Restrict creation and changes of release tags to trusted maintainers. The workflow calls [Full tests](../../.github/workflows/tests.yml) on the tagged commit. A separate Windows runner checks the tag, builds the MSI and performs a real install and uninstall. Two [native macOS runners](https://docs.github.com/en/actions/reference/runners/github-hosted-runners) build and test the Apple silicon and Intel DMGs independently. All these jobs have read-only access and must succeed before publication.

Only the publishing job has `contents: write`. It verifies all three SHA-256 checksums after transfer and checks that the tag still points to the reviewed commit. It then [creates one release](https://cli.github.com/manual/gh_release_create) with generated notes, installation guidance and the checksums.

Download each asset from the release page and compare its SHA-256 with the published value. Rebuilding the same version can produce different checksums. The MSI ships without Authenticode signing. The macOS app uses an ad hoc signature and has no Developer ID signature or Apple notarization. [Gatekeeper may block downloaded apps](https://support.apple.com/en-us/102445). The workflow requires no signing secrets or personal access token.

## Recover from a failed release

- **Version mismatch or stale lockfile.** Check the tagged commit, the workspace version and the lockfile. Commit corrections and choose a fresh version and tag.
- **Temporary runner or network failure.** Re-run the failed jobs from Actions if the tag still points to the same reviewed commit. Check for a draft or published release before retrying a failed publish step.
- **Existing release.** The workflow will not overwrite a published release. Inspect any incomplete draft before deciding how to recover it. Ship corrections to a published build under a new version.
