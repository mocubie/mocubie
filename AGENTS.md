# Mocubie GUI testing

When a task requires GUI testing, use GPUI's own UI automation and screenshot
capabilities. Do not use Computer Use (`computer-use`), desktop input injection,
or OS screen capture for GUI tests.

- Run [the GPUI test suite](tests/gui/README.md) from the repository root with
  PowerShell 7. Use `./scripts/Test-MocubieUI.ps1` for the full smoke suite or
  `./scripts/Test-MocubieUI.ps1 -Case FilePicker -Theme Both` for a focused run.
- For UI changes, exercise the affected interaction and inspect the resulting
  GPUI PNGs. Check both themes for color changes and a narrow window for layout
  changes. Extend the relevant case when the current steps miss the behavior.
- Use the runner's fresh `MOCUBIE_HOME` and synthetic fixtures. Leave running
  user sessions, installed packages, preferences and real files untouched.
- Keep the driver, test dependencies and lockfile in the independent
  `tests/gui` workspace. Keep generated profiles, logs and screenshots under
  `target/gui-tests/` and out of version control.
- Report which cases passed and any coverage gaps. GPUI frame capture cannot
  establish how the OS composites acrylic or renders native dialogs. If GPUI
  cannot verify a detail, describe that limitation without switching tools.
