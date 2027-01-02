# Desktop GUI tests

The test host launches the real `mocubie-desktop` crate. GPUI Kit sends events
directly to its windows, queries the rendered controls and saves PNGs with
`render_to_image`. The runner uses a private stdin connection. It leaves the
system pointer alone. On Windows the test window may briefly take focus.

## Run the suite

Run from the repository root with the
[desktop build prerequisites](../../docs/contributing/README.md#build-the-desktop-and-cli)
and a graphical session. The first build needs access to Cargo dependencies.
The bundled cases require no Python or Node.js installation.

On macOS use zsh or Bash.

```sh
./scripts/Test-MocubieUI.sh
./scripts/Test-MocubieUI.sh --case FilePicker --theme Both
./scripts/Test-MocubieUI.sh --case Library --theme Dark --width 680 --height 520 --offline --verbose
```

On Windows use PowerShell 7.

```powershell
./scripts/Test-MocubieUI.ps1
./scripts/Test-MocubieUI.ps1 -Case FilePicker -Theme Both
./scripts/Test-MocubieUI.ps1 -Case Library -Theme Dark -Width 680 -Height 520 -Offline -Verbose
```

Both scripts build and launch the same [Rust runner](src/bin/suite.rs).
The default runs every applicable case in English with the light theme at 930 × 680
logical pixels. Choose Light, Dark or Both. Offline mode uses cached Cargo
dependencies and verbose mode prints each driver command. The runner stops
on a failed build, driver error, timeout, failed assertion or abnormal exit.

| Case | Interaction |
| --- | --- |
| [Library](cases/Library.json) | Open package management in an empty library, review leftover files from the package list header, dismiss the result and return to the library. |
| [Development](cases/Development.json) | Check app visibility and package filters, inspect the development environment, and verify that Manage package selects the correct package under All. |
| [DevelopmentOnly](cases/DevelopmentOnly.json) | Check that a library with only hidden development packages offers only Add package on its empty home page. |
| [HiddenApps](cases/HiddenApps.json) | Check an empty search, hide the last app, then restore it from package management. |
| [Guide](cases/Guide.json) | Search the built-in guide and move between matches. |
| [History](cases/History.json) | Check names and ID tooltips for an installation, two development copies and a missing source. Check skipped status, durations and artifact counts, then verify file actions appear only in the dialog. |
| [Results](cases/Results.json) | Render a synthetic result, inspect file links and batch actions, and check that no file preview controls appear. |
| [Batch](cases/Batch.json) | Check per-file reports, tables, summary and retry inputs. Remove one file and verify the list collapses to a single path. Hover and click the path to inspect the tooltip and picker, then clear it without opening the menu. |
| [BatchFolder](cases/BatchFolder.json) | Check a single folder's inline path and tooltip, enable recursion and the app's skip option, then clear the folder to hide only the host's batch controls. |
| [Skipped](cases/Skipped.json) | Check the single file path, the app's skip option and a skipped run's reason without outputs or errors. |
| [Progress](cases/Progress.json) | Check the remaining time after the running clock and its removal on cancellation using a simulated task. |
| [ModelDownload](cases/ModelDownload.json) | Check that a model transfer shows readable sizes without a task progress bar. |
| [Recognition](cases/Recognition.json) | Check that single-track recognition shows a percentage without a fractional item count. |
| [Settings](cases/Settings.json) | Toggle parameter memory, revisit settings, and check the language menu and switch labels in English and Simplified Chinese. |
| [FilePicker](cases/FilePicker.json) | Open the mixed source menu, hover over the folder option, dismiss with Escape and check that the items disappear. |
| [FileIcons](cases/FileIcons.json) | Check a mixed list of subtitles, video, an image and a folder named like a video. Reorder two rows and inspect the full paths on hover. |
| [PathConditions](cases/PathConditions.json) | Switch a mixed input between a file, a directory and a missing path. Check type, extension and dependent fields after rapid edits. |
| [Autocomplete](cases/Autocomplete.json) | Reject an unknown language, complete a label by keyboard, enter a custom model and search a two-item dropdown. Check the fields revealed by each value. |
| [Presets](cases/Presets.json) | Preserve a single folder path or restore the ordered file and folder list and output directory from a preset. Replace a preset and reset parameters. |
| [Shortcuts](cases/macos/Shortcuts.json) | On macOS open Settings with `⌘,`, go back with ⌘[, open Task center with ⌘Y and close its window with ⌘W. |
| [MenuBar](cases/macos/MenuBar.json) | Check the macOS menu titles, window list, Help, Services and shortcuts in English, switch to Simplified Chinese and switch back. Test library search and About. |
| [MenuCommand](cases/macos/MenuCommand.json) | Cancel, install and remove the command in an isolated profile. Check repeated actions and cross-window exclusion. The test host never requests administrator privileges or writes to the system command directory. |
| [MenuRun](cases/macos/MenuRun.json) | Open presets, console, package settings and Task center from an app. Reach a maintenance command's confirmation by shortcut and menu, then dismiss it without executing the command. |
| [MenuReload](cases/macos/MenuReload.json) | Reload an edited development manifest from package settings and the app window. Check that ⌘R respects unsaved settings and only updates the active window. |
| [MenuBusy](cases/macos/MenuBusy.json) | Check that ⌘↩ cannot cancel a simulated running task and that Cancel task becomes unavailable after use. |
| [Materials](cases/macos/Materials.json) | Switch between opaque and frosted window backgrounds on macOS, reopen settings and check the English and Chinese menus. |
| [LiquidGlass](cases/macos/LiquidGlass.json) | On macOS 26+ with Reduce transparency off, check native glass attachment and removal across open windows, plus search and toolbar interactions. |
| [LongTitle](cases/macos/LongTitle.json) | Check the centered macOS app title with a long name, a development mark and all four toolbar buttons. Use `--width 560 --height 440` to inspect truncation. |

## Inspect a run

The script prints a new `target/gui-tests/run-<id>/` directory. Each case and
theme gets its own process and subdirectory, such as `FilePicker-Dark/`.

- `home/` is a new `MOCUBIE_HOME`. The test host refuses an existing directory.
- `driver.jsonl` records each command and its JSON reply, including element
  bounds, screenshot dimensions and display scale.
- On an assertion or interaction failure, the runner asks GPUI for a
  `failure.png` frame before closing the test host.
- Open the PNGs to review layout, colors and interaction states. The runner
  checks capture success and dimensions. It does not compare pixels against
  baselines. Native dialogs and OS effects such as acrylic and window blur
  can be absent from the GPUI frame. Liquid Glass renders beneath GPUI, so
  its regions can appear black or transparent in the PNG. The glass case
  checks that GPUI attached the native views, left 4 pt on all sides for
  the rim and shadow, and kept the search field and toolbar buttons usable.

## Add a case

Create a JSON file in [cases](cases/) and pass its base name to `--case` or
`-Case`. Platform-specific cases live under `cases/macos/` or `cases/windows/`.
Use unique case names. The host reads a synthetic development manifest directly.
Omit `fixture` and `app` to open an empty library. Supply a [fixture](fixtures/)
directory name to register it and an optional app ID to open its form. Set
`sample_package`, `sample_history` or `sample_inputs` to `true` for the relevant
test data. On macOS, `sample_reload` opens a private development copy with a
newer manifest on disk and a stub for the local Python version check.
Avoid installing dependencies or submitting jobs.

```json
{
  "fixture": "picker",
  "app": "inspect",
  "steps": [
    "click label:\"Select sources\"",
    {"find": "role:menuitem", "count": 2},
    "move role:menuitem label:\"Choose files\"",
    "screenshot files.png",
    "key escape",
    {"find": "role:menuitem", "count": 0}
  ]
}
```

Each string is one GPUI Kit driver command. Use `key secondary-a` for
Command+A on macOS and Ctrl+A on Windows. Prefer stable IDs or role and label
selectors. A `find` string expects one visible match. An object can set `count`
and optionally check `value` for equality or `label_pattern` against a regular
expression. Use `{"target_window": 2}` to wait for and select the second window.
Use `frame 2` for deferred rendering or `wait 200` for time-dependent behavior.
Keep screenshot names relative to the case directory. Closing stdin after the
last step exits the test host.

The macOS test host reserves a few named keys for menu tests. `key bar:en`
and `key bar:zh` check the native menu objects on the GPUI main thread.
`key enabled:RunApp` and `key disabled:RunApp` check whether the target
window can dispatch the installed action. `key menu:RunApp` dispatches it
through GPUI. Use an ordinary key command to test a real shortcut. These
checks do not open the system menu bar or send system input.

## Maintain the test host

`tests/gui/Cargo.toml` defines a separate workspace with its own `Cargo.lock`.
Only this debug host enables `gpui-kit/driver`. Keep its GPUI Kit version
aligned with `crates/desktop/Cargo.toml`. When dependencies change, review
the test lockfile alongside the application lockfile. The runner builds with
`--locked` and stores build artifacts under `target/gui-tests/build/`.

```powershell
cargo fmt --manifest-path tests/gui/Cargo.toml --check
cargo clippy --manifest-path tests/gui/Cargo.toml --target-dir target/gui-tests/build --locked --no-deps -- -D warnings
```
