# Host API 0.1.0

[Reference index](README.md) · [Manifest v1](manifest.md) · [Python and Node.js examples](../developer/README.md)

An entry exports `main(ctx)`. Python accepts a regular function or an async function. Node.js awaits the result of the named export `main`, including a CommonJS `exports.main`. Each run starts one process with the package root as the working directory. One batch shares that process, queue slot, GPU reservation, scratch directory and timeout. Optional `setup(ctx)` and `teardown(ctx)` hooks can be synchronous or asynchronous in either language. Mocubie supplies `ctx`. No SDK import is required. Use JSON-compatible values and finite numbers.

## Process environment

Read environment variables with `os.environ` in Python or `process.env` in Node.js. [App environment variables](../user/settings.md#app-environment) override inherited values for package entries, commands, providers and validators. They are separate from `ctx`. A request keeps its snapshot through validation, queueing and execution. These overrides do not configure runtime detection, uv or npm installation.

Values are literal single-line strings. Windows compares names without regard to case. Mocubie reserves `MOCUBIE_HOME`, `NODE_OPTIONS`, `NODE_PATH`, `PYTHONHOME` and `PYTHONPATH`. Never dump the process environment to logs or results.

## Context

Treat each invocation as a snapshot. In Python the context and `ctx.paths` have attributes. Inputs, parameters, settings and programs are dictionaries. In JavaScript these maps are objects. For example, read `ctx.params["limit"]` in Python or `ctx.params.limit` in JavaScript.

| Property | Meaning |
| --- | --- |
| `apiVersion` | Host API version that the script is running against |
| `packageId`, `packageVersion` | Package identity and version from its manifest |
| `appId` | Full `packageId/appId` for an app, null for a maintenance command |
| `commandId` | Short ID for a maintenance command, null for an app |
| `sessionId` | Optional desktop session identity. CLI runs have no session |
| `runId` | Run identity assigned after validation. Helpers see null |
| `locale` | Requested language. Individual strings can fall back independently |
| `inputs`, `params` | Active values after resolution. Absent optional values can be missing keys |
| `settings` | Saved or default settings selected by `usesSettings` |
| `programs` | Resolved executable paths selected by `usesPrograms`. Missing optional programs are omitted |
| `paths.package` | Source or installed code root. Treat it as read-only |
| `paths.data` | Persistent data for this package or development copy. Concurrent runs can share it |
| `paths.temp` | Private scratch directory removed after use. Helpers get separate scratch directories |
| `state` | The return value of `setup(ctx)`, kept in memory. It can hold native objects such as a model or connection. Defaults to null or Python `None` |
| `batch` | [Batch context](#batch-items) on a folder or multi-file run. Null or Python `None` on single-file and ordinary runs |
| `cancelled` | Live boolean property. Read it repeatedly during long work |

A call normally resolves settings and static selectors, checks the runtime, resolves external programs, evaluates providers and validates the request. A successful submission then receives a run ID and waits for capacity. `timeoutSeconds` covers the whole execution after admission, including folder discovery and all calls in a batch. Helpers can run many times before a user submits a form.

## Providers and validators

Each helper has its own `main(ctx)`. Keep helpers fast, repeatable and free of user-visible side effects. Return data directly. The host allows log messages but discards them from normal helper results. Emitting progress, items or app outputs from a helper fails the query.

| Manifest location | Context and return value |
| --- | --- |
| `options.provider` | Only the declared `dependsOn` values are copied into the three field maps. Return an ordered array of records with exactly `value` and a nonblank `label`. Values must be unique and match the field's scalar type |
| `derive.provider` | Same dependency rules. Return an object containing any of `visible`, `default`, `min` and `max`. Bounds may tighten a static range. A hidden field is omitted |
| `validate` | Receives resolved entry fields. Return `[]` when valid or an array of field errors. Each error should include a scoped `field`, stable `code` and explanatory `message`. The first error supplies the main diagnostic |

A missing required dependency can prevent a provider call. An optional dependency can be absent. Use `ctx.inputs.get("source")` or `ctx.inputs.source` accordingly. See [forms and helpers](../developer/forms.md) for working patterns.

## Reporting from an entry

Apps and maintenance commands share these methods. Only ordinary apps can report their own item events. The host generates item events for automatic batches.

| Method | Arguments and effect |
| --- | --- |
| `ctx.t(key, …)` | Format a declared message. Use named keyword arguments in Python or an object in Node.js. See [language resources](../developer/localization.md) |
| `ctx.log(message, level)` | Text and optional `debug`, `info` (default), `warning` or `error`. A log by itself never changes run status |
| `ctx.progress(data)` | A nonempty `message`. Add both `value` and `total` for known progress, with `0 ≤ value ≤ total` and `total > 0` |
| `ctx.details(data)` | Send `id`, `title` and `text`. Reusing an ID appends text to the same panel. Supply your own line breaks |
| `ctx.summary(values)` | Merge scalar metrics by key. Use [summary metadata](../summary.md) for labels, units and warning colors |
| `ctx.output(key, value)` | Replace one declared output immediately |
| `ctx.append(key, part)` | Append a string fragment or an array chunk for a list, array or table output |
| `ctx.item(data)` | Report an internal step in an ordinary app without a batch declaration |
| `ctx.skip(message)` | End the current `main` call as [skipped](#skipping-a-call). The reason is an optional string |
| `ctx.abort(error)` | Fail the whole run, including when called from an individual item |
| `ctx.fail(error)` | Fail the current batch item or, outside a batch item, the run. Supply a structured error containing nonempty string `code` and `message`. Optional `details` can provide safe diagnostics |

Use `ctx.progress({"message": "Reading"})` until you know the total. Then report real units, for example `ctx.progress({"message": "Reading", "value": 8, "total": 15})`. Keep status text separate from measurements. Normal stdout and stderr are diagnostic streams. Do not serialize host events to them or read a request from stdin yourself.

Use the progress bar for overall task progress. For preparation steps such as downloading a model, report the transfer size in a message without numeric progress. Fractional values can include work within the current item. Set `"format": "percent"` to show only the percentage calculated from `value / total` in the desktop app. Omit it for ordinary item counts. Send both numbers on every update that should keep the progress bar visible.

## Skipping a call

Call `ctx.skip(message)` from the app or command's `main` when no work is needed. It stops the call immediately. Let the signal propagate, including through async code. Setup, teardown, providers and validators cannot skip.

- For a single run, including apps without `batch`, the result has `status: "skipped"` and an optional top-level `message`. There is no error and the CLI exits with code 0.
- For a batch, only the current item is marked `skipped`. Processing continues even with `onError: stop`. A batch in which every item was skipped finishes with `status: "success"` and a skipped count.
- A skipped call can omit required outputs. The host retains valid completed outputs already published. Check for existing results before expensive work or writes. Skipping does not undo writes. Teardown still runs after successful setup and cleanup failures can fail the run.

The app decides what counts as complete. For example, a transcription app can require each requested format before skipping a file. An app that exposes a switch must declare it in its own [parameters](manifest.md#batch-processing).

## Output lifetime

Return a mapping from declared output IDs to values. Returning null, Python `None` or JavaScript `undefined` is valid when all required outputs were already published or there are none. A returned key replaces its previously streamed value. Combined chunks are checked against the final field constraints. A successful or partial result needs every top-level output unless it has `required: false`.

File and directory results must use existing absolute paths outside invocation scratch storage, including paths nested in tables and objects. Write the content first. Record files only after closing them. Use a destination chosen by the user for lasting deliverables. Respect collisions and avoid overwriting existing files without a clear policy.

For example, these output declarations accept table chunks and a final text value.

```yaml
outputs:
  counts:
    type: table
    columns:
      word: { type: string, label: Word }
      count: { type: integer, label: Count, min: 1 }
  note: { type: string }
```

```python
from collections import Counter

def main(ctx):
    counts = Counter(ctx.inputs["text"].split())
    ctx.output("counts", [])
    for word, count in counts.most_common():
        ctx.append("counts", [{"word": word, "count": count}])
    return {"note": f"{len(counts)} distinct words"}
```

A failed or cancelled run can retain valid published outputs. Incomplete appended text is discarded. Cleanup of user-selected destinations is the responsibility of the package. A cancelled run does not roll back filesystem changes.

## Batch items

For a [batch declaration](manifest.md#batch-processing), write `main(ctx)` for one file. Here is the entry for the inspection example. A single file still returns the usual top-level output object.

```python
from pathlib import Path

def main(ctx):
    source = Path(ctx.inputs["source"])
    folder = Path(ctx.params["destination"])
    folder.mkdir(parents=True, exist_ok=True)
    stem = ctx.batch.stem if ctx.batch else source.stem
    report = folder / (stem + ".length.txt")
    if ctx.params["skipExisting"] and report.is_file():
        ctx.skip("Report already exists")
    size = source.stat().st_size
    # Keep the existing report if the user wants a fresh copy.
    n = 1
    while report.exists():
        report = folder / f"{stem}.length ({n}).txt"
        n += 1
    with report.open("x", encoding="utf-8") as output:
        output.write(str(size))
    return {"report": str(report), "length": size}
```

### Lifecycle and selection

1. The host resolves and validates the form once. Providers and validators run separately with only their own `main`. A folder scan skips links, reparse points and Finder metadata (`.DS_Store`, `._*`, `__MACOSX`), applies extension and filename filters and sorts by natural filename order. Explicit files keep their submitted order. No matching files fails before setup.
2. After admission the host imports the entry once and calls optional `setup(ctx)`. During batch setup the enumerated input is absent from `ctx.inputs`. Other inputs and the original destination are available. `ctx.batch.files` contains absolute path strings. `ctx.batch.root` is the selected folder or null for explicit files.
3. During setup only, call `ctx.batch.select(paths)` at most once to pick a subset or change order. Use distinct original path strings. An empty selection makes zero calls. The default is all candidates. The host plans names after selection, then applies any [retry filter](../summary.md#retry-only-failed-items).
4. The host calls `main` sequentially with fresh input and parameter maps, the selected file and the shared `ctx.state`. During each call, `ctx.batch.index` is zero-based, `total` is the final number of calls, `relativePath` is relative to the input root or the explicit filename, and `stem` is a suggested base name. Equal stems in the same destination may retain their extensions or receive a numeric suffix. Check for existing files at write time.
5. After successful setup, optional `teardown(ctx)` runs once with the shared state and run-level context on completion, failure or cooperative cancellation. Forced process termination can prevent cleanup. Clean up partially initialized resources inside setup if it fails. Single runs use the same hooks around one call.

For example, selecting both companion files should recognize the subtitle once. A SUB selected alone remains eligible. The app can keep the pair mapping in state to avoid another lookup.

```python
from pathlib import Path

def setup(ctx):
    pairs = {}
    if ctx.batch:
        files = ctx.batch.files
        indices = {Path(f).with_suffix(""): f for f in files if Path(f).suffix.lower() == ".idx"}
        selected = []
        for f in files:
            path = Path(f)
            idx = indices.get(path.with_suffix(""))
            if idx and path.suffix.lower() == ".sub":
                pairs[idx] = f
            else:
                selected.append(f)
        ctx.batch.select(selected)
    return {"pairs": pairs, "model": load_model(ctx.params)}

def teardown(ctx):
    ctx.state["model"].close()
```

In Node.js export the hooks alongside `main`. Here a client is shared by all files.

```js
export async function setup(ctx) { return createClient(ctx.settings); }
export async function main(ctx) { return { text: await ctx.state.read(ctx.inputs.source) }; }
export async function teardown(ctx) { await ctx.state.close(); }
```

### Results and failures

Report progress within the current file. The host converts it to overall progress. Use message-only progress for setup. Each call has independent `output`, `append`, `details` and return values. Required outputs are checked on each success. Read batch results in `items[].outputs`. The top-level output map is empty. The host collects unique file and directory links in the item's `artifacts`, excluding the source path. Each item retains its final metrics. Numeric metrics add across items and other scalar values use the latest value.

A raised application exception or `ctx.fail` in `main` fails that file. The host applies `onError`. Use `ctx.abort` for shared failures such as an unusable model. Invalid protocol events, timeouts and setup failures can end the run. The host owns `total`, `succeeded`, `skipped` and `failed`. Successes mixed with failures give `partial`. Failures without success give `batch_failed`. All skipped is a success.

### Reporting steps in ordinary apps

An app that combines many inputs into one output can still call `ctx.item` without declaring a batch. Provide a nonempty string `id` and `status`. Start with `pending` or `running` or send a terminal status directly. Finish each item with `success`, `skipped` or `failed`. Omitted `source`, `label` and persistent absolute `artifacts` are retained on updates. Include a `message` for diagnostics. The host reserves item outputs and retry keys for automatic batches. Reports affect counters and final status but do not enable selective retries.

## Errors and cancellation

Check `ctx.cancelled` between units of work and during loops that wait on subprocesses. On cancellation release resources promptly. The host can terminate an unresponsive process tree. Use short-lived scratch files and publish only complete results.

For a known problem use `ctx.fail({"code": "no_space", "message": "Choose a destination with more free space."})`. Avoid swallowing the resulting exception. Unhandled script exceptions, invalid events and timeouts can also fail a run. Never include secrets, request bodies or private content in logs or errors. Review the [logging policy](../logging.md) when troubleshooting.

The [CLI](cli.md) returns a final `status` of `success`, `skipped`, `partial`, `failed` or `cancelled`. Read `error.code` and `error.message` when present. A missing dependency, bad request or failed validation can return a failure with a null `runId` before a run log exists.
