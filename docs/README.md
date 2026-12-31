# Mocubie documentation

## User guide

Press **F1** in the desktop library, package manager or settings to open the offline manual. Use **Ctrl+F** to search across all six chapters. The viewer follows the desktop language and uses English when a translation is unavailable. In an app, **F1** opens its own help when provided.

On macOS, use **⌘** for the **Ctrl** shortcuts in these files. **⌘Y** opens Task center, **⌘H** hides the application and **⌘[** goes back. The built-in manual shows the shortcuts for your platform.

| Chapter | English | Simplified Chinese |
| --- | --- | --- |
| 1 | [Getting started](user/getting-started.md) | [Getting started](user/getting-started.zh-CN.md) |
| 2 | [Using apps](user/apps.md) | [Using apps](user/apps.zh-CN.md) |
| 3 | [Tasks and logs](user/tasks.md) | [Tasks and logs](user/tasks.zh-CN.md) |
| 4 | [Managing packages](user/packages.md) | [Managing packages](user/packages.zh-CN.md) |
| 5 | [Settings and storage](user/settings.md) | [Settings and storage](user/settings.zh-CN.md) |
| 6 | [Troubleshooting](user/troubleshooting.md) | [Troubleshooting](user/troubleshooting.zh-CN.md) |

## Package development

Start with the [developer handbook](developer/README.md). The walkthrough takes a small app from a source folder to a verified ZIP. See the [reference index](reference/README.md) for the [Manifest](reference/manifest.md), [App API](reference/app-api.md) and [CLI](reference/cli.md).

The optional [mocubie-dev skill](https://github.com/mocubie/mocubie-skills) gives coding agents a package development workflow. The CLI and handbook also work on their own.

## Operations and maintenance

- [Results and failed-item retries](summary.md) covers formatting, streaming and repeatable batch work.
- [Local diagnostics](logging.md) explains log locations, privacy, rotation and retention.
- [Package recovery](recovery.md) covers integrity checks, repair and interrupted transactions.
- [Build and contribute](contributing/README.md) explains the project layout, toolchain and verification steps.
- [macOS](contributing/README.md#macos) covers building, running and checking a local app bundle.
- [Release the desktop installers](contributing/releasing.md) covers host version changes, MSI and DMG verification and publishing from a Git tag.
