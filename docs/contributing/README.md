# Build and contribute to Mocubie

For creating an app, start with the [package developer handbook](../developer/README.md). This page covers building and testing the host. Windows is the primary test platform. Verify platform-specific integrations on their target OS before shipping.

To ship a new version, follow [Release the Windows installer](releasing.md). The desktop client and CLI share the version in the root `[workspace.package]` section.

## Project layout

| Location | Responsibility |
| --- | --- |
| `src` | CLI, argument mapping and desktop dispatch |
| `crates/core` | Package lifecycle, environments, execution, queue, state, logs and history |
| `crates/manifest` | Manifest loading, references, typed values, conditions and localization |
| `crates/runner` | Child processes, language adapters, events and results |
| `crates/desktop` | Native GPUI windows, forms, results, settings, task center and help |
| [Windows installer](../../installer/windows/) | WiX definition, Windows resources and console launcher |
| [Schemas](../../schemas/v1/) | Schemas for YAML editors and validation |
| [User guide](../user/) | English and Simplified Chinese manual embedded in the desktop binary |

## Build the desktop and CLI

Run commands from the repository root in PowerShell 7. Use the pinned Rust 1.101.0 toolchain, MSVC build tools and Windows SDK. Use a separate target directory for the headless build so both executables stay available. A new `MOCUBIE_HOME` keeps runs, settings, credentials, queue tickets and logs away from the desktop library.

```powershell
cargo build --locked
cargo build --locked --no-default-features --target-dir target/headless
$cli = (Resolve-Path .\target\headless\debug\mocubie.exe).Path
$env:MOCUBIE_HOME = Join-Path $PWD "target/lab-$([guid]::NewGuid())"
& $cli info --json
& .\target\debug\mocubie.exe
```

The console build avoids opening a window and supports scripts that need to wait for a process exit code on Windows. Use the desktop build for commands that open a native window. An isolated home separates application data and settings. External caches and paths explicitly chosen by an app can still be shared.

Windows desktop builds embed [Mocubie.ico](../../installer/windows/Mocubie.ico) and the workspace version using [Mocubie.rc](../../installer/windows/Mocubie.rc). Keep icon resource ID `1` for GPUI's taskbar icon. Run `cargo test --locked --test windows_entry` to verify that Windows can load the icon from the built executable.

## Maintain the built-in manual

Edit matching `docs/user/<chapter>.md` and `docs/user/<chapter>.zh-CN.md` files. Use unique, stable ASCII anchor IDs in both languages. Add new chapters to the book in `crates/desktop/src/help/builtin.rs` and the [documentation index](../README.md). Rebuild the desktop application and press F1 from the main window. Check the outline, search, language switching and English fallback. Application help uses separately declared documents.

## Continuous integration

All three workflows use Windows x64 and the Rust version in [rust-toolchain.toml](../../rust-toolchain.toml). Choose **Run workflow** in GitHub Actions to check a branch or run the full suite before tagging.

| Workflow | Runs on | Scope |
| --- | --- | --- |
| [Code checks](../../.github/workflows/checks.yml) | Pull requests, pushes to `main`, manual runs | Formatting, Clippy for all workspace targets and a separate check of the headless CLI |
| [Full tests](../../.github/workflows/tests.yml) | Daily at 02:17 UTC, manual runs, release workflow | Release-mode workspace tests including opt-in runtime and stress cases, documentation tests and the headless Windows entry point |
| [Release Windows installer](../../.github/workflows/release.yml) | Stable `vMAJOR.MINOR.PATCH` tags | MSI build, installation and removal on a clean runner, then publication after both the installer checks and full tests pass |

Checks and tests have read-only repository access. Full tests provision Node.js 22, uv and managed CPython 3.12 before running the suite with offline dependencies. The suite uses one test thread per binary so the stress cases run serially.

## Repeatable checks

Use Node.js 22.15.0 or later with synchronous module hooks and a uv-managed CPython 3.12. Set `MOCUBIE_TEST_NODE` to test a specific Node.js executable in the runner. Set `MOCUBIE_TEST_PYTHON` and `MOCUBIE_TEST_UV` to absolute executable paths. For the opt-in Node and uv tests, make the supported Node.js and Python available before disabling network access. The stress suite deliberately interrupts its own isolated child processes. Its small quota exercises cleanup without filling the disk.

```powershell
$env:UV_OFFLINE = '1'
$env:UV_PYTHON_DOWNLOADS = 'never'
$env:npm_config_offline = 'true'
$env:HF_HUB_OFFLINE = '1'
cargo fmt --all -- --check
cargo clippy --locked --offline --workspace --all-targets --no-deps -- -D warnings
cargo test --locked --offline --workspace --all-targets -- --include-ignored --test-threads=1
cargo test --locked --offline --workspace --doc
cargo test --locked --offline -p mocubie --no-default-features --target-dir target/headless --test windows_entry
```

To rerun only the stress cases with diagnostic output, use the following command.

```powershell
cargo test --locked --offline --test stress -- --ignored --nocapture --test-threads=1
```

### Storage migration

To test migration, use a trusted Python archive, any selected optional group IDs and a populated local uv cache with `UV_OFFLINE=1`. The example rebuilds the environment, verifies the package and reopens the migrated library. It leaves both copies under a unique `target/migration-check-*` folder for inspection. Ensure sufficient disk space first.

```powershell
$archive = '.\org.example.words-0.1.0.zip'
cargo run --locked --offline -p mocubie-core --example check_migration -- $archive $env:UV_CACHE_DIR
```

On Windows, deep managed environments use a shorter staging path when uv supports relocatable environments. The Python runner can use a temporary directory junction for the managed `site-packages` tree. It retries a ctypes load through that junction only for Windows error 206 inside the same environment. This does not affect local dependency mode. Prefer short package and temporary paths on filesystems without junction support or when a native library has its own path limits.

### Desktop

Run `./scripts/Test-MocubieUI.ps1` for automated desktop checks. The [GPUI test guide](../../tests/gui/README.md) covers individual cases, themes, window sizes, screenshots and isolated test libraries.

For manual checks across restarts, launch a test copy using the fixed executable name. Use a new profile for an empty library. The profile persists across restarts. Close its previous process before launching another profile.

```powershell
$prep = .\scripts\Start-MocubieTest.ps1 -ProfileName logcheck -PrepareOnly
$env:MOCUBIE_HOME = $prep.MocubieHome
# Use the CLI here to seed a test run in this profile.
.\scripts\Start-MocubieTest.ps1 -ProfileName logcheck
```

## Manual acceptance

- Check first startup and reopening on clean Windows profiles with and without installed runtimes. Try missing, unsupported and offline environments. Verify the settings page remains reachable.
- Inspect the library, manager, settings, task center and app forms at the smallest supported window size. Move windows across monitors with different scale factors. Check IME editing, file drops, keyboard navigation, light and dark appearance and the optional acrylic background.
- Examine failure, cancellation, queue contention, interrupted runs and disabled history. Compare local times in history with saved UTC timestamps. Try export, console clear and log cleanup independently in a disposable profile.
- Test service integrations with synthetic input and a loopback fixture first. Real provider checks require network access and an authorized account. Confirm possible charges before using live credentials.
- Test storage moves with enough space for two copies. Check active and cancelled runs and verify the migrated library after restarting the app.
