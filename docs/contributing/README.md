# Build and contribute to Mocubie

For creating an app, start with the [package developer handbook](../developer/README.md). This page covers building and testing the host on [macOS](#macos) and [Windows](#windows). Run commands from the repository root with the toolchain pinned in [rust-toolchain.toml](../../rust-toolchain.toml).

To ship a new version, follow [Release the desktop installers](releasing.md). The desktop client and CLI share the version in the root `[workspace.package]` section.

## Project layout

| Location | Responsibility |
| --- | --- |
| `src` | CLI, argument mapping and desktop dispatch |
| `crates/core` | Package lifecycle, environments, execution, queue, state, logs and history |
| `crates/manifest` | Manifest loading, references, typed values, conditions and localization |
| `crates/runner` | Child processes, language adapters, events and results |
| `crates/desktop` | Native GPUI windows, forms, results, settings, task center and help |
| [Windows installer](../../installer/windows/) | WiX definition, Windows resources and console launcher |
| [macOS bundle](../../installer/macos/) | Application metadata and Icon Composer artwork for the app and CLI |
| [Schemas](../../schemas/v1/) | Schemas for YAML editors and validation |
| [User guide](../user/) | English and Simplified Chinese manual embedded in the desktop binary |

## Build the desktop and CLI

### macOS

Use rustup, Xcode with the macOS SDK and the Metal compiler, and a graphical login for GUI tests. The shell scripts run with macOS Bash and can be invoked from zsh. Check the selected tools with `xcode-select -p`, `xcrun --show-sdk-path` and `xcrun -f metal`. The first Cargo build downloads the pinned dependencies.

```sh
cargo build --locked
export PATH="$PWD/target/debug:$PATH"
export MOCUBIE_HOME="$(mktemp -d "$PWD/target/lab.XXXXXXXX")"
mocubie info --json
mocubie doctor --json
mocubie
```

The same binary handles window and CLI commands. To build just the CLI, run `cargo build --locked --no-default-features --target-dir target/headless` and use `target/headless/debug/mocubie`. A separate target directory keeps the desktop binary available.

The default library is `~/Library/Application Support/Mocubie`. Setting `MOCUBIE_HOME` isolates library files for processes started from this shell. Keychain belongs to the macOS account. Unit tests use an in-memory key. Avoid real credentials in test profiles.

For a reusable manual profile, run `./scripts/Start-MocubieTest.sh --profile logcheck --prepare-only`. It stages a copy of the debug binary under `target/mocubie-test` and prints the library path. Set `MOCUBIE_HOME` to that path when seeding it from the CLI. Run the same command without `--prepare-only` to launch it in the foreground with uv and npm offline. Quit the test process before relaunching. Use a fresh name if a profile has storage overrides.

#### Local application bundle

Use Xcode 26 or later for packaging. The build uses the selected Xcode's `actool` to compile [Mocubie.icon](../../installer/macos/Mocubie.icon), then merges its icon metadata into `Info.plist` before signing. The bundle includes the layered icon in `Assets.car` and a multi-size `Mocubie.icns` for older systems. The test checks both resources in the extracted archive.

```sh
./scripts/Build-MacOSApp.sh
./scripts/Test-MacOSApp.sh
target/installer/release/Mocubie.app/Contents/MacOS/mocubie doctor --json
```

The build creates `Mocubie.app` and `Mocubie-<version>-macos-<arch>.zip` under `target/installer/release/`. Pass `--debug` to both scripts to use `target/installer/debug/`. The build accepts `--offline` after dependencies have been cached. The test extracts the ZIP to a temporary Unicode path with spaces, verifies the signature and metadata, probes a minimal PATH and exercises package authoring. Neither script installs the app or modifies your shell configuration.

Add `--dmg` to the build command to also create a compressed disk image for the build machine's architecture. Run `./scripts/Test-MacOSApp.sh --dmg` to verify it. The test mounts the image read-only, checks the Applications link, copies the app to a disposable directory and detaches the volume before testing the CLI. See [release checks](releasing.md) for the tag and signature details.

The [system command](../../README.md#install-the-terminal-command) requires the app at `/Applications/Mocubie.app`. The ZIP and DMG tests exercise a temporary CLI symlink. The GPUI test host redirects the menu to its isolated profile and disables administrator requests. The system authorization dialog requires separate manual verification on a test Mac.

To edit the macOS icon, open `installer/macos/Mocubie.icon` in Icon Composer. Its [SVG](../../installer/macos/Mocubie.icon/Assets/Mocubie.svg) uses the same path as the [desktop mark](../../crates/desktop/assets/m.svg), centered on a square canvas. Keep the green mark separate from the light and dark backgrounds. Preview the default, dark, clear and tinted appearances before rebuilding. The Windows installer uses its own icon.

### Windows

Use PowerShell 7, MSVC build tools and Windows SDK. Use a separate target directory for the headless build so both executables stay available. A new `MOCUBIE_HOME` keeps runs, settings, credentials, queue tickets and logs away from the desktop library.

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

Code checks run on Windows and macOS. Release builds target Windows x64 and both Apple silicon and Intel Macs. Choose **Run workflow** in GitHub Actions to check a branch or run the full suite before tagging.

| Workflow | Runs on | Scope |
| --- | --- | --- |
| [Code checks](../../.github/workflows/checks.yml) | Pull requests, pushes to `main`, manual runs | Formatting, Clippy for all workspace targets, a separate check of the headless CLI and macOS debug ZIP and DMG smoke tests |
| [Full tests](../../.github/workflows/tests.yml) | Manual runs, release workflow | Release-mode workspace tests including opt-in runtime and stress cases, documentation tests and the headless Windows entry point |
| [Release desktop installers](../../.github/workflows/release.yml) | Stable `vMAJOR.MINOR.PATCH` tags | Build and verify a Windows MSI and two native macOS DMGs. Publish all three together after the installer checks and full tests pass. |

Checks and tests have read-only repository access. Full tests provision Node.js 22, uv and managed CPython 3.12 before running the suite with offline dependencies. The suite uses one test thread per binary so the stress cases run serially.

## Repeatable checks

Use Node.js 22.15.0 or later with synchronous module hooks and a uv-managed CPython 3.12. Set `MOCUBIE_TEST_NODE` to test a specific Node.js executable in the runner. Set `MOCUBIE_TEST_PYTHON` and `MOCUBIE_TEST_UV` to absolute executable paths. For the opt-in Node and uv tests, make the supported Node.js and Python available before disabling network access. The stress suite deliberately interrupts its own isolated child processes. Its small quota exercises cleanup without filling the disk.

On macOS, select Node.js in this shell if using nvm. Run `uv python install 3.12` once if needed. To run only the default suite, omit `--include-ignored` and the variables for unavailable tools.

```sh
export MOCUBIE_TEST_NODE="$(command -v node)"
export MOCUBIE_TEST_UV="$(command -v uv)"
export MOCUBIE_TEST_PYTHON="$(uv python find --managed-python 3.12 --offline)"
export UV_OFFLINE=1 UV_PYTHON_DOWNLOADS=never npm_config_offline=true HF_HUB_OFFLINE=1
cargo fmt --all -- --check
cargo clippy --locked --offline --workspace --all-targets --no-deps -- -D warnings
cargo test --locked --offline --workspace --all-targets -- --include-ignored --test-threads=1
cargo test --locked --offline --workspace --doc
cargo check --locked --offline -p mocubie --no-default-features --all-targets
```

In PowerShell, set the test executable paths above and run the following checks.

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

Run `./scripts/Test-MocubieUI.sh` on macOS or `./scripts/Test-MocubieUI.ps1` on Windows for automated desktop checks. The [GPUI test guide](../../tests/gui/README.md) covers individual cases, themes, window sizes, screenshots and isolated test libraries.

For manual checks across restarts on Windows, launch a test copy using the fixed executable name. Use a new profile for an empty library. The profile persists across restarts. Close its previous process before launching another profile.

```powershell
$prep = .\scripts\Start-MocubieTest.ps1 -ProfileName logcheck -PrepareOnly
$env:MOCUBIE_HOME = $prep.MocubieHome
# Use the CLI here to seed a test run in this profile.
.\scripts\Start-MocubieTest.ps1 -ProfileName logcheck
```

## Manual acceptance

- Check first startup and reopening on clean Windows and macOS profiles with and without installed runtimes. On macOS compare Finder and terminal launches. Check the application menu, Dock reopening, native file dialogs and credential prompts using a disposable account. Try missing, unsupported and offline environments. Verify the settings page remains reachable.
- On macOS, switch between English and Simplified Chinese with two app windows open. Check the **Window** list as windows open and close, **Help** search, **Services** and **Mocubie → About Mocubie**. From an app window try **⌘1**, **⌘2**, **⌘Y** and **⌘,**. Check that package import, loading a development folder and **⌘K** are limited to the library and package manager.
- Switch focus between an idle app and one running a test task. On macOS, check that **Run**, **Cancel task** and **Toggle Console** follow the active window. Verify that **F1** opens the user guide in the library and the app’s own help when available.
- Inspect the library, manager, settings, task center and app forms at the smallest supported window size. Move windows across monitors with different scale factors. Check IME editing, file drops, keyboard navigation and both light and dark themes.
- On macOS, open an installed app and a development copy. Check that the icon, title and any hammer icon stay centered as a group when you resize the window.
- Check **Appearance → Background material** on macOS. A fresh profile should use **Opaque**. Try **Frosted glass** and, on macOS 26 or later, **Liquid Glass** on the top controls. Earlier versions should use **Frosted glass** for a saved **Liquid Glass** preference. On Windows, check the **Acrylic background** switch.
- Examine failure, cancellation, queue contention, interrupted runs and disabled history. Compare local times in history with saved UTC timestamps. Try export, console clear and log cleanup independently in a disposable profile.
- Test service integrations with synthetic input and a loopback fixture first. Real provider checks require network access and an authorized account. Confirm possible charges before using live credentials.
- Test storage moves with enough space for two copies. Check active and cancelled runs and verify the migrated library after restarting the app.
