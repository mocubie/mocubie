# Runtime and configuration

[Developer guide](README.md) · [Manifest reference](../reference/manifest.md) · [CLI](../reference/cli.md)

A package selects one runtime. Its apps and maintenance commands share the environment, configuration and package data. Each invocation receives its own scratch directory. Keep work files there and store lasting package data under `ctx.paths.data`. Protect shared state against concurrent runs.

## Choose a development environment

Use a dedicated `MOCUBIE_HOME` as in the [tutorial](README.md). A development copy is identified by package ID and canonical source path. It has separate settings, presets, remembered values and data from installed copies of the same ID.

| Change | Next action |
| --- | --- |
| Entry or helper script edited | Run again |
| Manifest, external options or language resource edited | Validate and reload the manifest in the desktop. Reopen other drafts that need the new definition |
| Python requirement or npm dependency input edited | Inspect status and update dependencies |
| Managed environment damaged | Rebuild |
| Debug using a trusted existing environment | Switch to local mode. Switch back to managed mode before release testing |

```powershell
mocubie dev $src --status --json
mocubie dev $src --managed --json
mocubie dev $src --update --json
mocubie dev $src --rebuild --json
```

Choose the relevant command. Updates and rebuilds can run dependency installers. Preparation builds a candidate before replacing the active environment. Closing a development folder stops restoration on desktop startup. Reopening the same source can reuse its data. Use **Settings → Storage → Closed development folders** only when ready to discard that copy's stored data and managed environment.

### Python

For managed execution, install uv or select its executable in **Settings → Environment**. Mocubie uses uv to provision a compatible managed Python and a separate virtual environment. With no `dependencies` key, a root `requirements.txt` is discovered automatically. Local requirements and constraint includes are tracked recursively. Keep these files inside the package. Remote references and environment substitutions are handled at install time.

For local development, `mocubie dev "$src" --local --json` selects the folder's `.venv`. To choose an existing interpreter, pass `--python "$HOME/work/env/bin/python"` on macOS or `--python C:\work\env\Scripts\python.exe` on Windows. The running interpreter must match the package's declared version and the host architecture. Manage local dependencies yourself.

### Node.js

Use a compatible Node.js installation with synchronous module hooks. The minimum is 22.15.0 on the 22.x line and 23.5.0 on the 23.x line. Use `.mjs` for explicit ESM or `.cjs` for explicit CommonJS. A root `package.json` is discovered automatically when `dependencies` is absent. Supply `package-lock.json` for a reproducible `npm ci` install. Without that lockfile the managed installer uses `npm install`. If declaring a group explicitly, use one required group pointing to the root `package.json`, without `exclusive`.

Managed mode resolves third-party modules from an isolated `node_modules`. Relative imports still load the working source. The host clears `NODE_PATH` and `NODE_OPTIONS`, and handles static imports, dynamic imports and CommonJS loads with module hooks. Prefer normal imports. For ESM resolution use `import.meta.resolve()`. A standalone CommonJS `require.resolve()` query can disagree with managed loading.

Local mode uses the source's existing `node_modules`, including explicitly linked dependencies. Missing local environments do not fall back to other copies. Module isolation does not restrict what code can do with the user's account.

### Runtime discovery on macOS

Check `mocubie doctor --json` in a terminal and **Settings → Environment** in the app. A configured path takes precedence over PATH. Finder launches do not load your shell profile. Mocubie also checks the default nvm alias under `$NVM_DIR` or `~/.nvm` for Node.js, then searches `~/.local/bin`, `/opt/homebrew/bin` and `/usr/local/bin`. For example, `nvm alias default 22` selects the highest installed 22.x version for this fallback. The host never runs nvm or activates a shell. Use an explicit executable path for a custom installation. Changing nvm's default leaves existing working package bindings intact.

## Python dependency groups

Explicit groups replace automatic discovery. Declare every requirements file you need, including the base file. This example keeps a report writer available by default and adds a spreadsheet engine only when requested.

```yaml
dependencies:
  base:
    file: requirements.txt
    name: Report writer
  sheets:
    file: requirements-sheets.txt
    name: Spreadsheet support
    optional: true
apps:
  export:
    name: Export report
    entry: export.py
    params:
      spreadsheet: { type: boolean, default: false }
    requires:
      - group: sheets
        when: { field: params.spreadsheet, equals: true }
```

A group without `optional: true` is prepared by default. An unconditional dependency on an optional group can use `requires: [sheets]`. Keep optional imports inside the branch that needs them. For download estimates, supply `estimatedDownloadBytes` as a nonnegative integer of compressed dependency bytes excluding interpreter and model downloads.

Groups with the same `exclusive` ID represent alternatives. Never require two alternatives at once. Review a switch before applying it. Disabling a group rebuilds the environment and can affect several apps. A CLI run that needs an unprepared group may return `missing_dependency`. Use `--prepare` only when installing the required dependencies is appropriate.

## Shared settings and maintenance commands

The following fragment supplies a profile name and optional secret. A maintenance command checks a saved profile. Use `confirm: true` when an action warrants explicit review.

```yaml
settings:
  fields:
    profile: { type: string, label: Profile, default: local }
    accessKey: { type: string, label: Access key, secret: true }
  commands:
    check:
      name: Check profile
      group: Diagnostics
      entry: check_profile.py
      usesSettings: [profile, accessKey]
      outputs:
        ready: { type: boolean, label: Ready }
```

```python
def main(ctx):
    local = ctx.settings["profile"] == "local"
    return {"ready": local or bool(ctx.settings.get("accessKey"))}
```

Apps and commands must list the settings they read. The host passes saved values or defaults. Save edits in **Package settings** before running a command. Commands can declare their own inputs, parameters, helpers, outputs, timeouts and dependency requirements. Commands run from package settings and have no library tile.

Keep credentials in secret settings. Never place them in defaults, arguments, templates, provider dependencies, error messages, logs or output data. Secret fields cannot drive conditions. Masking and log filters are additional safeguards. See [logging and privacy](../logging.md).

## External programs

Declare system tools separately from Python or npm dependencies. A configurable executable path must refer to a single file setting. Include the setting in `usesSettings` if the entry needs the override.

```yaml
settings:
  fields:
    compilerPath: { type: file, label: Compiler executable }
programs:
  toolc: { setting: compilerPath, label: Document compiler }
  toolinfo: { siblingOf: toolc, optional: true, label: Document inspector }
apps:
  build:
    name: Build document
    entry: build.py
    usesSettings: [compilerPath]
    usesPrograms: [toolc, toolinfo]
```

**Manage packages → External programs** lists declarations in manifest order. The display name comes from the [localized label](localization.md#match-the-declaration), then the manifest `label`, then the program ID. A file setting can have a separate label such as “Compiler executable”. Keep executable IDs stable in `usesPrograms`, `siblingOf` and `ctx.programs` across languages.

Use simple executable base names as IDs. The host checks a configured path, can look beside a sibling executable and can search system locations. A required missing executable produces `missing_program`. An unresolved optional program is absent from `ctx.programs`. Pass the resolved path and arguments separately to a subprocess. Check its exit status and avoid interpolating user text into shell commands.

## Share resources across files

When an app offers to skip existing files, declare its own `skipExisting` option and check for complete outputs in `main`. [Skip the call](../reference/app-api.md#skipping-a-call) before loading expensive resources or starting a request. This works with a single input or a batch.

Use a [batch declaration](../reference/manifest.md#batch-processing) for independent files. The [lifecycle hooks](../reference/app-api.md#lifecycle-and-selection) let one process own a model or client. Return it from `setup(ctx)`, access it as `ctx.state` and release it in `teardown(ctx)`. To avoid loading a model for a batch of existing outputs, initialize an empty holder in setup and fill it on the first file that needs processing. Keep per-file caches and temporary filenames separate.

## Queue and GPU use

An app or command requesting GPU capacity can specify `resources: {gpu: true}` or use a condition.

```yaml
params:
  device:
    type: string
    default: auto
    options:
      - { id: auto, value: auto, label: Automatic }
      - { id: cpu, value: cpu, label: CPU }
      - { id: gpu, value: gpu, label: GPU }
resources:
  gpu: { field: params.device, in: [auto, gpu] }
```

Reserve a slot when automatic selection might use a GPU. The host regulates concurrent jobs. The app still detects devices, selects a backend and implements fallback. GPU and group conditions must be decidable from static values, including their transitive dependencies. Keep costly work inside the entry so it starts only after admission. Queue limits are shared across processes using the same library.
