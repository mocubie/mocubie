# Desktop GUI tests

The test host launches the real `mocubie-desktop` crate. GPUI Kit sends events
directly to its windows, queries the rendered controls and saves PNGs with
`render_to_image`. The runner uses a private stdin connection. It leaves the
system pointer alone. On Windows the test window may briefly take focus.

## Run the suite

Use PowerShell 7 from the repository root with the
[desktop build prerequisites](../../docs/contributing/README.md#build-the-desktop-and-cli)
and a graphical session. The first build needs access to Cargo dependencies.
The bundled cases require no Python or Node.js installation.

```powershell
./scripts/Test-MocubieUI.ps1
./scripts/Test-MocubieUI.ps1 -Case FilePicker -Theme Both
./scripts/Test-MocubieUI.ps1 -Case Library -Theme Dark -Width 680 -Height 520 -Offline -Verbose
```

The default runs every case in English with the light theme at 930 × 680
logical pixels. Use `-Theme Light`, `Dark` or `Both`. Pass `-Offline` to use
cached Cargo dependencies and `-Verbose` to see each command. The runner stops
on a failed build, driver error, timeout, failed assertion or abnormal exit.

| Case | Interaction |
| --- | --- |
| [Library](cases/Library.psd1) | Open package management in an empty library, review leftover files from the package list header, dismiss the result and return to the library. |
| [Development](cases/Development.psd1) | Check app visibility and package filters, inspect the development environment, and verify that Manage package selects the correct package under All. |
| [DevelopmentOnly](cases/DevelopmentOnly.psd1) | Check that a library with only hidden development packages offers only Add package on its empty home page. |
| [HiddenApps](cases/HiddenApps.psd1) | Check an empty search, hide the last app, then restore it from package management. |
| [Guide](cases/Guide.psd1) | Search the built-in guide and move between matches. |
| [History](cases/History.psd1) | Check names and ID tooltips for an installation, two development copies and a missing source. Check skipped status, durations and artifact counts, then verify file actions appear only in the dialog. |
| [Results](cases/Results.psd1) | Render a synthetic result, inspect file links and batch actions, and check that no file preview controls appear. |
| [Batch](cases/Batch.psd1) | Check per-file reports, tables, summary and retry inputs. Remove one file and verify the list collapses to a single path. Hover and click the path to inspect the tooltip and picker, then clear it without opening the menu. |
| [BatchFolder](cases/BatchFolder.psd1) | Check a single folder's inline path and tooltip, enable recursion and the app's skip option, then clear the folder to hide only the host's batch controls. |
| [Skipped](cases/Skipped.psd1) | Check the single file path, the app's skip option and a skipped run's reason without outputs or errors. |
| [Progress](cases/Progress.psd1) | Check the remaining time after the running clock and its removal on cancellation using a simulated task. |
| [ModelDownload](cases/ModelDownload.psd1) | Check that a model transfer shows readable sizes without a task progress bar. |
| [Recognition](cases/Recognition.psd1) | Check that single-track recognition shows a percentage without a fractional item count. |
| [Settings](cases/Settings.psd1) | Toggle parameter memory, revisit settings, and check the language menu and switch labels in English and Simplified Chinese. |
| [FilePicker](cases/FilePicker.psd1) | Open the mixed source menu, hover over the folder option, dismiss with Escape and check that the items disappear. |
| [FileIcons](cases/FileIcons.psd1) | Check a mixed list of subtitles, video, an image and a folder named like a video. Reorder two rows and inspect the full paths on hover. |
| [PathConditions](cases/PathConditions.psd1) | Switch a mixed input between a file, a directory and a missing path. Check type, extension and dependent fields after rapid edits. |
| [Presets](cases/Presets.psd1) | Preserve a single folder path or restore the ordered file and folder list and output directory from a preset. Replace a preset and reset parameters. |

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
  baselines. Native dialogs and OS effects such as acrylic can be absent from
  the GPUI frame.

## Add a case

Create a PowerShell data file in [cases](cases/) and pass its base name to
`-Case`. Omit `Fixture` and `App` to open an empty library. Set only `Fixture`
to register a Python development package with a placeholder interpreter in
the test profile. Add `SamplePackage = $true` to include a sample installed
package for display-only checks. To open a form, set
`Fixture` to a directory name under [fixtures](fixtures/) and `App` to a
manifest app ID. For the picker fixture, `SampleInputs = $true` preselects a file and a folder created in the test profile. The host reads the development manifest directly. Keep
fixtures synthetic and avoid installing dependencies or submitting jobs.

```powershell
@{
    Fixture = 'picker'
    App = 'inspect'
    Steps = @(
        'click label:"Select sources"'
        @{ Find = 'role:menuitem'; Count = 2 }
        'move role:menuitem label:"Choose files"'
        'screenshot files.png'
        'key escape'
        @{ Find = 'role:menuitem'; Count = 0 }
    )
}
```

Each string is one GPUI Kit driver command. Use stable IDs or role and label
selectors. A `find` string expects exactly one visible match. Use a data
table with `Find` and `Count` for other counts. Add `Value` to check the exact value of a single visible control or `LabelPattern` to match a changing label against a regular expression. Use `@{ TargetWindow = 2 }`
to wait for and select the second GPUI window. Use `frame 2` for deferred
rendering or `wait 200` for a time-dependent interaction. Keep screenshot
names relative to the case directory. The runner closes stdin after the last
step to exit the test host.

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
