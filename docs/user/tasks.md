# Tasks and logs {#tasks}

## Follow a task {#task-center}

In the main window, press **Ctrl+H** or click the clock with a circular arrow. Its badge counts all queued and running tasks in the same library, plus desktop tasks that are preparing. **Task center** opens on **Active tasks** when work is in progress and on **History** otherwise.

In **History**, hover over an app name to see its full `package ID/app ID`. A hammer marks development apps. Their names come from the current manifest in the folder used for that run. If Mocubie cannot find the app, the list shows the full ID.

Click the number in the **Artifacts** column to see the files for a run. Choose **Open** or **Show in folder** beside a file. The column is blank for runs with no recorded files.

**Skipped** means the app decided no work was needed. Check the result panel or run log for a reason if the app supplied one. A skipped batch item lets the next item run. A batch with all items skipped counts as successful.

Once the progress bar advances, the lower-right corner of the app window shows **Est. remaining** after the elapsed time. The estimate uses the average speed for the current stage and excludes queue time. Only the elapsed time appears when the total is unknown or there is too little progress to estimate the speed.

If you close the app window during a task, choose **Wait in background** for a queued task or **Continue in background** for a running one. In **Active tasks**, use the arrow beside the task to return to its window. The square button cancels the task.

Command-line tasks appear with a **CLI** badge once they join the queue. You can check their queue position, GPU slot use and run ID. To cancel one, copy its run ID and run `mocubie cancel RUN_ID` in a terminal, replacing `RUN_ID` with the copied ID.

Cancelling a queued task prevents the app from starting its work. Stopping a running task can leave partial output files. Check the destination before starting again. **Ctrl+Q** asks for confirmation if desktop tasks are still active. Command-line tasks continue after you quit the desktop.

## Understand the queue {#task-queue}

The default limits allow three tasks at once, including one GPU task. Desktop and command-line runs in the same library share these limits.

The oldest task that can use the available slots starts next. A CPU task may start while an earlier GPU task is waiting. Some apps reserve a GPU slot when set to automatic device selection, even if they end up using the CPU.

To change the limits, open **Settings → Environment → Task queue**. Set **Concurrent tasks** and **Concurrent GPU tasks**, then choose **Save settings**. Lowering a limit lets active tasks finish. If your device runs out of memory, reduce concurrency before trying again.

## Handle partial results {#task-retry}

A batch can finish with some successful items and some failures. Retrying runs one call per failed input file, even if that file produces several outputs. If the selected files or their planned names have changed, review the selection before starting a new run. Open **Items** in the app window and search for the file name. Right-click an item to copy its source or message.

1. Check which outputs already exist and correct the cause of the failure.
2. If **Retry failed items** is available, use it to open a separate draft. Keep the original inputs and parameters so Mocubie can identify the failed items. Check the destination before starting.
3. If the app cannot separate failed work safely, choose **Copy failed items and reasons**. Use the list to plan a new run. An app that combines inputs into one output may need the full set again.

## Recover after an interruption {#task-recovery}

With history enabled, Mocubie checks for unfinished runs when it starts and when you open history. An interrupted row shows whether the task was waiting or executing. Work does not resume automatically.

For an installed app, choose **Reopen app** when available. Review the current parameters, reselect the inputs and inspect any partial files. If you want to keep those files for comparison, choose a new output location. For a development copy, reopen it from the library or load the source folder again.

## Find and share a log {#task-logs}

- Press **Ctrl+J** in the app window to show or hide the live console. Drag its top edge to resize it. **Pause auto-scroll** lets you read earlier lines while the task continues.
- In **Task center → History**, choose **View run log** on a row to inspect the most recent 10,000 saved lines. Search the messages or filter by severity, then copy or export the visible lines. The viewer shows local times. Exports use UTC.
- For startup, installation or migration issues, choose **Settings → Logs → Open log folder**. Look in `host`, `operations` or `crashes` near the time of the problem. Files under `runs` use the run ID.

At the default log level, the run log includes the app name, run parameters and app messages. The host records successes, failures, skips, reasons and output paths as the app reports them. It ignores duplicate results and appends corrections if a result changes. Progress updates are excluded.

At completion the host checks for missing results and adds summary metrics. The last line's `elapsed` includes execution and queue time. A sudden exit can lose recent records. With history and warning logs enabled, Mocubie appends a warning to the existing log when it detects an interruption. The timestamp shows when the interruption was detected.

Mocubie masks secrets and parameters marked to prevent remembering their values. Review logs before sharing them, as they can contain private paths, other parameter values and app messages.

## Clear the right records {#task-retention}

**Clear display** affects only the live console. **Clear history** in the task center removes history rows and their links to outputs and logs. **Clear logs** in settings deletes inactive log files. All three actions keep your output files.

By default, **Settings → General** keeps 30 days of history. Disk logging has separate controls under **Settings → Logs**. Turning off history alone still allows logs to be saved.

The default log level is **Info**. Run logs are kept for 30 days. Host, crash and operation logs are kept for 14 days. The combined limit is 256 MiB. Saving a policy can remove expired files and the oldest inactive files over the limit. A new log level applies to the host immediately and to runs and operations started afterwards.
