# Troubleshooting {#troubleshooting}

## An app is missing {#missing-app}

1. Press **Esc** in the library to clear the search and filters.
2. Press **Ctrl+2** and select the package. Under **Included apps**, click a crossed-out eye to show the app again.
3. If the whole library looks empty after changing storage, check the selected paths in **Settings → Storage**. Reconnect any unavailable drive before switching back.
4. If the package appears as unavailable, check its integrity. For an unavailable development folder, check that the source and its `manifest.yaml` are accessible, then choose **Retry**. If the package ID changed, load the folder again.

## Installation fails {#install-failure}

Open **Manage packages** with **Ctrl+2**. Select the package, expand **Environment preparation log** for installer output and choose **Details** for the error. If the ZIP could not be read, look for its file name. If the package shows **Environment missing**, fix the issue and choose **Prepare environment** or **Retry**.

Check the runtime and version on the installation screen against **Settings → Environment**. Select the correct executable, save and retry. If a package requires a different Host API, compare its requirements with **Settings → About** and obtain a compatible build from a trusted source.

Check free space on the package and temporary drives. Dependency downloads can take time even when the status text stays the same. On Windows, if an installer reports a path length error, choose a shorter package storage path under **Settings → Storage → Advanced settings**. Review the storage changes before applying them.

If the package is busy, close its app and settings windows. Check **Task center → Active tasks** and wait for the package’s desktop and command-line tasks to finish.

## A field or run is blocked {#blocked-run}

- **A warning appears beside a field.** Hover over the warning. Check required values, file types, path availability and numeric limits. Reset a field if a remembered value is no longer valid.
- **A choice list is empty.** Check the source and related fields. Wait for options to load, then use **Retry** if offered. If components are missing, install them and review the refreshed choices.
- **A required program cannot be found.** In **Package settings**, set the program path if the package provides a field for it. Otherwise check that the program is available on the system search path. Save your settings and retry.
- **The run is queued.** Check the task and GPU limits in **Settings → Environment**. Other tasks in the same library may be using the available slots.

## A result or log is missing {#missing-results}

History records the location of output files. If a file has moved or a drive is disconnected, its action may be disabled. Check the original destination or reconnect the drive. Copy any temporary on-screen result you need before closing the app.

If **View run log** opens an empty or unavailable log, check **Settings → Logs**. Logging may have been off, no messages may have reached the selected level, or the file may have expired. A higher level of detail only helps with future runs. If it is safe to repeat the task, try one small input and watch the console with **Ctrl+J**.

## Repair an installation {#repair-package}

1. In **Manage packages**, select the installed package and choose **Verify integrity**. This compares distributed files with their installation record. It cannot confirm the publisher's identity or check external programs.
2. If files are missing, changed or unreadable, copy the report. Preserve any intentional changes and finish the package's tasks. Close its windows.
3. Choose **Repair from original ZIP**. Select the exact trusted archive used for installation. Its ID, version and SHA-256 checksum must match. A newly made ZIP of the same files can have a different checksum.
4. Review the dependency groups and confirm. If the previous selection is unavailable, install any optional components you need after repair. Verify the package again. The previous copy stays on disk.

Repair restores the same version. If the package requires a different Host API or you no longer have the original ZIP, use the trash icon beside its ID and choose **Standard uninstall** to keep your data. Then install a compatible ZIP. If the installation record is damaged, back up your data and seek help before deleting any files manually.

## Clean up interrupted work {#interrupted-cleanup}

After an interrupted installation or environment update, use the brush in the **Manage packages** title bar to **Review leftover package files**. Check the eligible folder count and size before confirming. Active packages and app data are kept. Anything Mocubie cannot verify is skipped.

For an interrupted storage migration, use **Settings → Storage → Migration copies**. For a task interrupted while processing files, see **Recover after an interruption** in Tasks and logs.

## Report a problem {#report-problem}

Include the Mocubie and Host API versions from **Settings → About**, the package name and version, the steps you took and the exact error. If available, add the run ID and a short log excerpt. Remove credentials, private paths and sensitive content before sharing.
