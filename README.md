# Mocubie

Mocubie is a desktop app library and command-line tool for running local tasks. Install a trusted ZIP, open an app, fill in its form and review its results. Developers can build apps in Python or Node.js and use the same package from the desktop and the CLI.

## Installation

### macOS

1. On the [release page](https://github.com/mocubie/mocubie/releases/latest), choose the `macos-arm64.dmg` file for Apple silicon or `macos-x86_64.dmg` for Intel. Compare its SHA-256 with the release notes.
2. Quit Mocubie before updating. Open the DMG, drag **Mocubie** to **Applications** and eject the disk image.
3. Open **Mocubie** from **Applications**. The app has an ad hoc signature and is not notarized by Apple. macOS may block it. See [Apple's guidance on downloaded apps](https://support.apple.com/en-us/102445).

#### Install the terminal command

Open `/Applications/Mocubie.app` and choose **Mocubie → Install “mocubie” in PATH…**. Confirm the change and approve the macOS authorization prompt if it appears. Open a new terminal and check the command.

```sh
command -v mocubie
mocubie --version
mocubie doctor --json
```

The menu creates a system-wide symbolic link from `/usr/local/bin/mocubie` to `/Applications/Mocubie.app/Contents/MacOS/mocubie`. It leaves your shell configuration and any unrelated files intact. If your shell uses a custom `PATH`, make sure it includes `/usr/local/bin`. Updating the app in place keeps the link working.

Before moving or deleting the app, choose **Mocubie → Remove “mocubie” from PATH…** to remove the link. The app and your data stay in place. For a private installation, you can also run the executable directly or add its directory to your own `PATH`.

#### Build from source

With Xcode 26 or later and rustup installed, run the following from the repository root.

```sh
./scripts/Build-MacOSApp.sh
./scripts/Test-MacOSApp.sh
open target/installer/release/Mocubie.app
```

The locally signed app contains the CLI. For this terminal session, run `export PATH="$PWD/target/installer/release/Mocubie.app/Contents/MacOS:$PATH"` and check `mocubie doctor --json`. See the [macOS development guide](docs/contributing/README.md#macos) for debug builds and isolated test libraries.

### Windows

1. Download [Latest Releases](https://github.com/mocubie/mocubie/releases/latest).
2. If you're updating, quit Mocubie. Run the installer. On the **Destination Folder** page, choose which shortcuts to create. Both the desktop and Start menu shortcuts are selected by default.
3. Open **Mocubie** from either shortcut or run `mocubie.exe` in the installation folder. In the empty library, choose **Add package** and select a trusted package ZIP.

The installer also adds the CLI to your user `PATH`. Open a new terminal and run `mocubie --version` to check it.

## Documentation

- [User guide](docs/user/getting-started.md) · **F1** in the main window
- [Package developer handbook](docs/developer/README.md) · [Reference](docs/reference/README.md)
- [Build and contribute](docs/contributing/README.md) · [Documentation index](docs/README.md)
- [Mocubie Skills](https://github.com/mocubie/mocubie-skills) provides an optional package development skill for coding agents.

## App library

Pin your favorite apps above the grid for quick access. Mocubie starts with an empty library. Both screenshots use fictional apps and sample data.

![Mocubie library with six pinned apps and eighteen more in grid view](docs/screenshots/app-library.jpeg)

## App window

Adjust settings on the left and review results on the right. In this example, Photo Export compares file sizes before and after WebP compression.

![Photo Export showing WebP settings, a size summary and a table comparing original and exported file sizes](docs/screenshots/photo-export.jpeg)
