# Local diagnostic logs

## Find a run

Open the task center with Ctrl+H (⌘Y on macOS) and select **History**. The log icon opens a read-only snapshot of a completed or interrupted run. Search by message, local time or UTC timestamp, choose a severity, and copy or export the filtered rows. Times in the viewer follow the local time zone. The original file and exports keep the full UTC timestamps. A missing file can mean logging was disabled, no event reached the saved level, the run predates logging, or the file was removed.

The live Ctrl+J console (⌘J on macOS) follows the active app. Clearing its display leaves saved logs intact. Clearing history removes the links in the task center but leaves log files intact. Clearing disk logs keeps history, exported copies and application output files. Turning off history leaves disk logging enabled until you change the log level. An active run can keep writing after a cleanup.

## Files and retention

Use **Settings → Logs** to inspect usage, open the folder, refresh the count, clear inactive logs or save a new policy. The defaults are `%LOCALAPPDATA%\Mocubie\logs` on Windows and `~/Library/Application Support/Mocubie/logs` on macOS. A portable library uses the `logs` directory under `MOCUBIE_HOME`. The log folder stays at this location across storage switches and migrations so startup failures can be diagnosed with the selected drive offline. The policy lives in `logging.json` beside `storage.json`.

| Path relative to the log folder | Contents | Default retention |
| --- | --- | --- |
| `host/mocubie-YYYY-MM-DD.log` | Desktop and CLI startup, window activity, queue transitions, operation and run IDs, shutdown | 14 days |
| `runs/YYYY-MM-DD/<runId>.log` | App name and ID, selected parameters, queue state, script diagnostics, final batch items, output paths, summary, status and timing | 30 days |
| `operations/<id>.log` | Installation, upgrade, repair, dependency preparation, removal, migration and cleanup stages | 14 days |
| `crashes/<time>-<id>.log` | Rust panic source location and available stack frames | 14 days |

The default threshold is **Info**. Choose Debug, Info, Warning, Error or Off. Saving applies the threshold to the current desktop and future runs and operations. Existing writers keep their threshold. Failed validation before a run ID is allocated only produces a host diagnostic. The desktop console and the CLI protocol are independent of disk thresholds.

Retention accepts 1–365 days per category. The default combined limit is 256 MiB, adjustable between 16 and 4096 MiB. A stream rotates at 4 MiB and retains one previous segment with the suffix `.1.log`. The viewer reads up to 10,000 recent lines. Large outputs belong in result files.

Saving the policy triggers cleanup. Automatic checks use last modification times, remove expired files first and then the oldest inactive files. Frequent scans are coalesced over a minute. Large individual writes trigger another check on completion. Occupied files and pending checks can temporarily take usage over the configured limit. Only recognized ordinary log files are eligible.

## What a run records

Desktop and CLI runs use the same log. Submission records the active parameters after validation, including resolved defaults. The app's log messages, standard output and standard error follow the configured threshold. Progress events, streamed text and intermediate item states are excluded at every level.

When a single call is skipped, its run log records the optional reason and the final `skipped` status at the informational level. History retains the status only.

As each batch item succeeds, fails or is skipped, the host logs its status and any label, source file and message the app supplied. It groups updates by item ID, ignores repeats and appends a correction when the reported result changes. Failures are errors, cancelled or incomplete items are warnings, and successes and skips are informational.

Each distinct file or directory path reported through item artifacts or declared outputs is logged when it first appears. At completion, the host checks the final result for additional items and paths. The summary includes batch counters, numeric and boolean metrics and declared scalar metrics. The last status includes execution time (`duration_ms`), queue time (`wait_ms`) and their sum (`elapsed`).

## Privacy and reliability

- The host excludes raw argument lists, request objects, input maps, settings, environment variables, retry keys, output contents, installer transcripts and panic payloads. Parameters marked `secret: true` or `remember: false` and common credential fields are masked. Multiline controls, JSON payloads and long values are omitted. Runtime messages pass through the registered secret filter. The disk writer also masks recognizable credential headers, URLs and JSON objects.
- Run logs can contain private file paths, parameter values, item labels and app messages. Review exports before sharing. Set the disk threshold to Off and clear previous logs when persistence is undesirable.
- The background writer reserves 2 MiB of its 8 MiB run queue for item results and output paths. It requests a disk sync every 100 lines or one second, whichever comes first, and immediately on writing errors and terminal messages. Normal completion drains the queue. A forced exit can still lose recent records. An overloaded writer reports skipped lines. If storage is unavailable, diagnostics are best effort and the operation can continue.
- With history enabled, startup and history reads check for interrupted runs. When the log level allows warnings, recovery appends one warning to the existing run log. Its timestamp is the detection time. Recovery cannot reconstruct a missing final summary or results the app never reported.
