# Mocubie

Mocubie is a desktop app library and command-line tool for running local tasks. Install a trusted ZIP, open an app, fill in its form and review its results. Developers can build apps in Python or Node.js and use the same package from the desktop and the CLI.

## Installation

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
