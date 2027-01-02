# Command line

[Reference index](README.md) · [Developer guide](../developer/README.md) · [Host API](app-api.md)

Examples assume `mocubie` on PATH. On macOS, add the [app bundle's executable directory](../contributing/README.md#macos) or the Cargo build directory to PATH. Use `command -v mocubie` to check which executable will run. The desktop binary handles CLI requests directly.

The Windows installer adds a console launcher to your user PATH. Open a new terminal after installation. The launcher forwards arguments to the desktop host, waits for completion and returns its exit code. Use `Get-Command mocubie` to check the resolved path.

For a source build, use the [headless executable](../contributing/README.md) in scripts that need to wait for exit codes on Windows. Starting the library, opening a form or loading a development folder in a window requires the desktop build.

Set `MOCUBIE_HOME` in the calling shell to choose an isolated library. Use the same value across commands that share installations, settings, presets, queue limits, history or logs. Use a fresh directory for test work. The setting does not sandbox scripts or isolate external services.

## Inspect the host

| Command | Behavior |
| --- | --- |
| `mocubie` | Open the desktop library |
| `mocubie --help` | Print a command synopsis |
| `mocubie --version` | Print the program version |
| `mocubie info --json` | Read `version`, `hostApi`, numeric `manifest`, `desktop` and the `capabilities` list. Check for `batch` and `lifecycle` when developing file-based apps, `skip` for single-call skipping and `autocomplete` for [searchable dropdowns and autocomplete](manifest.md#options-and-providers) |
| `mocubie doctor --json` | Inspect runtime availability, language, log location, platform, architecture and storage configuration |
| `mocubie schema [NAME]` | Print a JSON Schema. Choose `manifest` (default), `app`, `definitions`, `settings`, `locale` or `options` |

Use `info` to select compatible features before generating a manifest. Read `uv.available` or `node.available` from the doctor result for the runtime you need. Each successful probe includes a version and path. A failed probe includes an error. A successful command exit alone does not mean both runtimes are available.

## Author a package

In zsh or Bash, run the following in an empty directory.

```sh
export MOCUBIE_HOME="$(mktemp -d)"
mocubie init ./echo --id org.example.echo --runtime python --json
mocubie validate ./echo --strict --json
mocubie describe org.example.echo/run --dev ./echo --json
mocubie run org.example.echo/run --dev ./echo --text 'Hello' --prepare --json
```

In PowerShell, use the following commands.

```powershell
$env:MOCUBIE_HOME = Join-Path $PWD "lab-$([guid]::NewGuid())"
mocubie init .\echo --id org.example.echo --runtime python --json
mocubie validate .\echo --strict --json
mocubie describe org.example.echo/run --dev .\echo --json
mocubie run org.example.echo/run --dev .\echo --text 'Hello' --prepare --json
```

- `init DIR --id PACKAGE --runtime python|nodejs` creates a small echo app with ID `PACKAGE/run`. Use a new directory inside an existing parent. The result includes `path`, `packageId`, `appId` and `runtime`.
- `validate DIR [--strict]` checks the entire declaration, its resources and languages without invoking app code. The report includes `valid`, `packageId`, `version`, `hostApi`, the `apps` count and `warnings`. Strict mode sets `valid` to false and exits 2 on warnings. Invalid source can instead produce an error result.
- `pack DIR --preview` lists `included` and `excluded` paths, warnings, total uncompressed size and destination. `pack DIR` writes `PACKAGE-VERSION.zip` in the current directory and reports `path`, `size`, `sha256` and `warnings`. Use a dedicated output directory to avoid replacing an artifact. See [testing and delivery](../developer/testing.md).

## Manage a development environment

| Command | Behavior |
| --- | --- |
| `mocubie dev DIR` | Prepare and open the development folder in the desktop |
| `mocubie dev DIR --status --json` | Inspect the current environment selection and dependency status |
| `mocubie dev DIR --managed --json` | Select a host-managed environment |
| `mocubie dev DIR --local [--python EXE] --json` | Select developer-managed dependencies. The optional executable is for Python |
| `mocubie dev DIR --update --json` | Refresh changed dependencies |
| `mocubie dev DIR --rebuild --json` | Recreate a managed environment |

Use `--json` on mode switches to avoid opening a window. Status and refresh operations are headless. Review [environment isolation](../developer/runtime.md) before switching modes.

## Target an app

`APP` is the full ID `package-id/app-id`. Use `--dev DIR` to select the source tree explicitly. The package ID must match its manifest. Omit the flag to select the installed copy. A directory path by itself cannot replace the full ID.

```text
mocubie list
mocubie describe APP [--dev DIR]
mocubie options APP FIELD [--dev DIR] [FIELDS] [--prepare]
mocubie open APP [--dev DIR] [FIELDS] [--preset NAME]
mocubie run APP [--dev DIR] [FIELDS] [--preset NAME] [--prepare | --dry-run] [--json | --jsonl]
```

`list --json` returns installed apps. Unavailable packages can be skipped with warnings on stderr. `describe --json` includes `appId`, `version`, `development`, the expanded `app` entry and `arguments` keyed by field ID. Inspect `arguments` before synthesizing flags.

`options` takes a short input or parameter ID. For dynamic choices, supply the relevant dependencies. The result is an ordered list. `open` pre-fills a form without submitting it. `run` submits a request. An explicitly selected preset supplies missing parameters and any paths saved with **Save input and output paths**. Values supplied in the request take precedence. The CLI does not restore desktop field memory.

- `--prepare` permits preparation of missing dependencies. Use it with `run` or `options` only when appropriate. Installation can download files and execute installer code.
- `--dry-run` checks the request, available dependencies, programs, providers and validation scripts. It skips the main entry, queue and run history. It can still execute package code. Success includes `dryRun: true`, `runId: null`, groups and the GPU decision. Do not combine with `--prepare` or `--jsonl`.

### Submit fields

For a choice, pass the option's `value`. The `id` identifies a translation and the `label` is display text. An autocomplete field with `allowCustom: true` also accepts a string outside the list returned by `options`.

Choose one of these approaches. File paths in requests resolve from the caller's working directory.

1. Use short flags from `describe`. For example `inputFile` becomes `--input-file`. Supply a boolean as `--distinct` or `--no-distinct`. Repeat a multiple-value flag or provide several values after it. Commas remain part of strings.
2. Use `--input id=<JSON>` or `--param id=<JSON>` for exact typed values, nested values, names colliding with host flags or ambiguous shorthand. Pass a whole array for a multiple field. Each ID can use only one spelling in a request.
3. Use `--request FILE` or `--request -` for a UTF-8 JSON object from disk or stdin. Do not mix a request document with field flags. Supply `inputs` and `params` objects. For a [selective batch retry](../summary.md), `run` also accepts a top-level `retryItems` array of distinct nonempty `retryKey` strings from failed rows. Resubmit the original inputs and parameters. The host applies the filter privately.

For a [batch app](manifest.md#batch-processing), pass a single file, several file paths in order, or one folder. A one-element list is equivalent to the path itself. Do not combine a folder with other paths. For example, in the inspection example these are valid `run` arguments.

```powershell
mocubie run org.example.inventory/inspect --source a.txt b.md --destination reports --json
mocubie run org.example.inventory/inspect --source notes --recursive --file-filter "*.md" --destination reports --json
```

The dry run checks the submitted form without scanning a folder or calling setup. During execution, each completed `item` event includes its own validated outputs and artifacts. Use `items[].outputs` in a batch result and `outputs` in a single-file result.

For the [word counter](../developer/README.md), the following installed-app requests are equivalent.

```powershell
mocubie run org.example.words/count --text 'a b a' --distinct --json
mocubie run org.example.words/count --input 'text="a b a"' --param distinct=true --json
'{"inputs":{"text":"a b a"},"params":{"distinct":true}}' |
    mocubie run org.example.words/count --request - --json
```

Use PowerShell 7.3 or later with standard native argument passing for literal embedded quotes. Prefer a UTF-8 request file when shell escaping is uncertain. Never place credentials on a command line.

### Read results

`--json` writes a single JSON result to stdout. `run --jsonl` writes one JSON object per line, numbered by `seq`. The terminal event has `type: "result"` and the result in `value`. Capture stderr separately for logs and diagnostics. A run can fail before it starts, so do not assume a `started` event or a non-null `runId`.

A [skipped call](app-api.md#skipping-a-call) exits with code 0. Check `status` to distinguish `skipped` from `success`. The optional `message` explains the skip and `outputs` can be empty. In a batch check `items[].status` and `summary.skipped`. Only apps declaring `params.skipExisting` expose `--skip-existing` and `--no-skip-existing`.

| Exit code | Meaning |
| --- | --- |
| 0 | Success or skipped run |
| 1 | Failed run or failed integrity check |
| 2 | Invalid request, field validation failure or warnings in strict validation |
| 3 | Package, environment or required program unavailable |
| 4 | Partial batch success. Inspect individual items |
| 130 | Cancellation |

## Queue, history and diagnostics

- `mocubie queue --json` reports running and waiting jobs, GPU use and limits. The `runs` list supplies `runId`, `state` and `gpu`. `queue --max-runs N --max-gpu N` changes limits for the library. Total capacity is 1–16, GPU capacity is 1–4 capped by the total.
- `mocubie cancel RUN_ID --json` requests cancellation of a waiting or running job. `requested: true` confirms the request. Check the owning process's final result for the outcome.
- `mocubie history [--limit N] --json` returns recent records, newest first. Specify a positive limit.
- `mocubie logs RUN_ID --json` returns `runId` and saved log `text`. Without `--json` it prints the text. Log and history retention are independent. See [diagnostics](../logging.md).

## Manage installed packages

Here `PACKAGE` is the package ID without an app suffix. `ZIP` is a local archive. Use trusted sources only.

```text
mocubie install ZIP [--group ID]...
mocubie verify PACKAGE
mocubie groups PACKAGE
mocubie groups PACKAGE enable|disable GROUP [--preview | --confirm TOKEN] [--switch]
mocubie upgrade ZIP [--preview | --confirm TOKEN]
mocubie repair PACKAGE ZIP --preview | --confirm TOKEN
mocubie cleanup --preview | --confirm TOKEN
mocubie uninstall PACKAGE
```

For automation use `--json`, inspect the preview, then rerun the command with `--confirm` followed by the reviewed `token`. A changed plan requires fresh review. Direct group changes and upgrades can apply immediately. A conflicting optional group replacement also requires `--switch` on enable, after reviewing the affected apps and commands.

Installation requires a new package ID. Upgrades require a higher version. Verification checks installed files against their recorded inventory. Repair requires the original ZIP and an intact registration. Cleanup removes only reviewed transaction remnants. Uninstall retains data. See [repair and cleanup](../recovery.md) for the recovery procedure.
