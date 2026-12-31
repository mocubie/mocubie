# Managing packages {#packages}

Press **Ctrl+2** in the library to open **Manage packages**. Select a package on the left to inspect its version, runtime, included apps, dependencies and external programs. Press **Ctrl+1** to return to the library.

Choose **All**, **Installed** or **Development** above the list. **Installed** shows ZIP packages, including imports awaiting setup. **Development** shows development folders even when their apps are hidden from the library. Right-click an app in the library and choose **Manage package** to switch to **All** and select its package.

## View package details {#package-details}

Hover over the package name in the right pane to see its ID. Click the name to copy it. The info button opens **Package details**, including the source, languages, manifest version, Host API requirement and runtime. The package's required runtime range and the selected version appear separately.

For ZIP packages, **Added on** records the import date. Upgrading also sets **Last updated**. Repairing the same version preserves both dates. Older records may omit dates.

Hover over a dependency group or external program name to see which apps declare it. Some groups apply only to specific choices, such as splitting subtitles by language.

## Add a package and prepare its environment {#package-import}

Mocubie validates a ZIP or development folder before adding it to the list. If validation fails, a dialog explains why. Invalid metadata gets a brief message. Close the dialog and choose another ZIP or folder. The list stays unchanged.

**Prepare environment now** is on by default when importing a ZIP or loading a development folder. Turn it off to add the package only. Choose **Prepare environment** later in its panel. Added packages and folders remain in the list after a failure, cancellation or restart.

Mocubie keeps only the ZIP's SHA-256 checksum after import. It saves no archive path, filename or copy of the ZIP. You can move or rename the ZIP and select it again for repairs as long as its contents are byte-for-byte identical.

While the panel shows **Environment missing**, you can inspect the apps, guide and dependency groups, remove the import or close the folder. Package settings, dependency installation, visibility and launch controls are disabled. Once the environment is ready, you can open the apps from **Included apps**.

Expand **Environment preparation log** to follow, search, copy or export installer output. The panel retains the latest preparation log for this session. If preparation fails, choose **Details** to read the error. Fix the issue and choose **Retry**. The extracted files and selected dependency groups are kept, so you can retry without the original ZIP.

## Show or hide an app {#package-visibility}

Under **Included apps**, click the eye to hide an app from the library. Hidden apps appear dimmed. Click the crossed-out eye to show an app again. Its pinned position is kept.

Use the arrow at the end of a row to open an app, even when hidden. The gear above the list opens shared package settings and the book opens package documentation when available.

## Change optional components {#package-components}

Under **Dependencies**, required groups provide the base environment. Optional groups add features. If you need a feature later, you can install its group without reinstalling the package.

1. Finish the package's tasks and close its app and settings windows.
2. Click the download icon to install a group or the minus icon to disable it.
3. Check the apps and commands affected. Switching between mutually exclusive groups removes the previous selection. Confirm only after checking which groups will be removed.
4. Wait for the environment to rebuild before reopening the app. Disabling a group leaves downloaded models and user files in place.

Download estimates exclude models and the Python interpreter. Cached files can reduce the actual download.

## External programs {#package-programs}

If the package declares external programs, they appear after **Dependencies**. The list shows which programs the package uses. It does not check whether they are installed. An **Optional** program may still be needed for a specific feature.

Click the pencil beside a program to open **Package settings**. The pencil is disabled while the environment is pending or if the package has no settings.

## Upgrade from a ZIP {#package-upgrade}

Finish the package's tasks and close its windows. Choose **Add package** and select the new ZIP, or drop it onto the library. If its package ID is already installed, Mocubie offers an upgrade for a newer version.

Review the new version, source and dependency choices before confirming. Settings, presets, app data and history stay associated with the package. The existing installation remains active if preparation fails. To restore the same version, see **Repair an installation** in Troubleshooting.

## Uninstall a package {#package-uninstall}

Select the trash icon on the package and review the two options. Uninstalling affects all apps in that package.

If a package is incompatible or its manifest cannot load, look for the warning icon in the package list. Select the trash icon beside the package ID. You can uninstall without the original ZIP. If Mocubie cannot verify the installation record, the button is disabled.

- **Standard uninstall** removes the package and its environment. Choose this if you may reinstall it and want to keep settings, presets, models and app data.
- **Remove package and data** also permanently deletes the package's settings, credentials, presets, app data, models stored there and run history. Back up anything you need before confirming **Purge data**.

Both options keep external folders and shared caches. If Mocubie finds a registered development folder or a known output inside a directory it needs to delete, it stops before removal. Move the reported files outside managed storage and retry. Back up any other files you need before purging.

## Work with a development folder {#development-folders}

Use **Load development folder** only for trusted source code. Choose the folder containing `manifest.yaml`. The hammer icon identifies development folders in the package list. Each copy has separate settings, presets, data and dependencies.

Development apps are hidden from the library by default. To include them, turn on **Settings → General → Show development apps in the library**.

The hammer also appears beside the version and runtime. Choose **Open folder** in the package header to open the source directory.

In the development environment dialog, turning off **Prepare environment now** disables the environment options. Turn it back on to restore your selection or choose **Add only** to prepare the environment later. Cancelling the environment choice also keeps the registered folder. Choose **Prepare environment** or **Retry** to select the environment again.

- **Managed by Mocubie** prepares a separate environment. After dependency files change, use **Update dependencies**. **Rebuild environment** creates a fresh environment if the current one is damaged.
- **Local** uses the development folder's Python virtual environment (`.venv`) or Node.js dependencies (`node_modules`).
- **Custom** uses a Python interpreter you selected.

You maintain dependencies for local and custom environments. Use **Change environment** to switch modes. Hover over the mode to see its full name or the runtime version to see the interpreter path. Click the copy icon beside it to copy the full path.

Script edits take effect on the next run. Use **Reload manifest** after changing app definitions or language files. On macOS, choose **File → Reload manifest** (**⌘R**) in a development copy's app, maintenance command or package settings window. In package settings, save or revert any changes first. Other open windows keep their drafts until you reload them.

Mocubie restores the folder on startup. **Close development folder** stops automatic restoration and keeps the environment and data for reuse. To remove them, go to **Settings → Storage → Closed development folders**, verify the source path and choose **Clean up**. This permanently removes the managed environment and the copy's settings, credentials, presets and data. Source files, local environments and run history remain.
