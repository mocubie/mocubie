# Testing and delivery

[Developer guide](README.md) · [CLI](../reference/cli.md) · [Logs](../logging.md) · [Repair](../recovery.md)

Use a new `MOCUBIE_HOME` for each independent test library. Keep test sources, destinations and archives outside the package. Run the following examples after the [word counter tutorial](README.md), with `$src` set to its absolute source directory.

On macOS, use zsh or Bash for the following checks. The tutorial includes [installation and verification](README.md#test-the-zip) with the same shell.

```sh
export MOCUBIE_HOME="$(mktemp -d)"
mocubie doctor --json
mocubie validate "$src" --strict --json
mocubie dev "$src" --managed --json
mocubie run org.example.words/count --dev "$src" --text 'one two one' --distinct --dry-run --json
mocubie run org.example.words/count --dev "$src" --text 'one two one' --distinct --json
mocubie pack "$src" --preview --json
```

Expect two distinct words. Test paths with spaces and non-ASCII names, including a case-only extension change on a case-insensitive volume. Check whether source and destination refer to the same file before writing. The remaining shell examples use PowerShell.

## Check the source

```powershell
mocubie info --json
mocubie doctor --json
mocubie validate $src --strict --json
mocubie dev $src --status --json
```

Check the runtime the package actually uses. Validation inspects configuration and resources without executing the entry. A supported schema cannot guarantee that all imports are present or that an executable works. Inspect the dependency files before preparing a managed environment.

Use a representative request and test both validation and actual execution. A dry run can execute helper code. Use trusted packages and mock any costly or external operations.

```powershell
$id = 'org.example.words/count'
mocubie dev $src --managed --json
mocubie run $id --dev $src --text 'one two one' --distinct --dry-run --json
$result = mocubie run $id --dev $src --text 'one two one' --distinct --json | ConvertFrom-Json
if ($LASTEXITCODE -ne 0 -or $result.outputs.words -ne 2) {
    throw 'Unexpected word count'
}
```

For larger apps, test pure business functions with the runtime's test runner, then use the real host for integration tests. Keep fixtures small and synthetic. Give network clients a local test endpoint where possible. Avoid paid calls during routine checks.

| Case | What to verify |
| --- | --- |
| Invalid input | Required, inactive, missing and out-of-range values fail before the entry starts |
| Dynamic fields | Changing the source refreshes the choices. Empty lists and provider failures have a clear recovery path |
| Autocomplete | Selecting a translated suggestion submits its value. Test an unlisted string with and without `allowCustom`, then check that length and pattern constraints still apply |
| Dependencies | Missing optional groups identify the required component. An app that does not need the group still works |
| Existing results | Repeat one file with a complete result and check `status: "skipped"`, exit code 0, cleanup and unchanged files. Test missing parts, disabled skipping and batch item counts. Confirm no extra service calls or writes on a skip. |
| Batch | One bad item among good items yields the intended result, counters and exit code. Test a single file, an ordered list, a recursive folder and stale retries. Check setup and teardown run once, outputs stay scoped to each item and skipped files cause no writes |
| Cancellation | The script exits promptly, cleans up temporary work and leaves existing files intact |
| Localization | Fallback text is readable, choices retain their typed values and field help opens the right heading |
| Privacy | Synthetic credentials and private content do not appear in results, logs or the archive |
| Delivery | A clean managed install produces the same outputs without relying on the development folder |

## Review the archive

The builder reads a root `.mocubieignore` file using case-insensitive gitignore-style patterns. Parent and global ignore files do not apply. For example, exclude tests and drafts, while keeping guides intended for users.

```gitignore
tests/
scratch/
*.draft.md
```

`dist/` and `target/` are excluded by default. Use explicit inclusion rules when build outputs are part of the app. System exclusions always take priority. These include virtual environments, `node_modules`, version-control metadata, bytecode, cache directories, Finder metadata (`.DS_Store`, `._*` and `__MACOSX`), `.env` and `.env.*` files, `.npmrc`, `.pypirc` and `.mocubieignore` itself. Check for other secrets manually.

```powershell
$plan = mocubie pack $src --preview --json | ConvertFrom-Json
$plan.included
$plan.excluded
$plan.warnings
```

Inspect every file your scripts load by convention. The packer detects excluded declared resources but cannot discover arbitrary runtime file reads. Use regular files with portable paths. Included links, special files and case-insensitive duplicate paths are rejected. Stay within 100,000 files and 4 GiB expanded size.

## Install and run the published bytes

Run from a new output directory so the generated name cannot collide with a previous build. Save the ZIP, its version and the SHA-256 reported by `pack`. The preview's `size` is the sum of included file sizes. The completed pack result reports archive size.

```powershell
$release = (New-Item -ItemType Directory -Path "release-$([guid]::NewGuid())").FullName
Push-Location $release
try {
    $build = mocubie pack $src --json | ConvertFrom-Json
    if ($LASTEXITCODE -ne 0) { throw 'Packing failed' }
    $build.path
    $build.sha256
    $env:MOCUBIE_HOME = Join-Path $release 'test-library'
    mocubie install $build.path --json
    if ($LASTEXITCODE -ne 0) { throw 'Installation failed' }
    mocubie verify org.example.words --json
    if ($LASTEXITCODE -ne 0) { throw 'Verification failed' }
    mocubie run org.example.words/count --text 'one two one' --distinct --json
} finally {
    Pop-Location
}
```

Share the reviewed ZIP only. Verification compares installed files with the installation inventory. It does not establish who published the archive. Keep the original bytes available for repair. For a later update increase semantic version precedence, pack again and inspect `upgrade ZIP --preview --json`. Test any carried settings and optional group changes before distributing an update.

## Diagnose an unexpected result

1. Check the exit code and the final JSON result, including `error.code`, `error.message`, `error.field` and `error.details` when available.
2. For a run with an ID, use `mocubie logs RUN_ID --json` or the log icon in **Task center → History**. A request rejected before admission may have no run ID. Disk logs can be disabled or expired.
3. For missing dependencies or imports, compare the development environment status with the packed declarations. Test in managed mode. After a manifest change reload the development copy. After a dependency edit use `dev DIR --update`.
4. If only the installed version fails, check `verify` and the pack preview, and compare package IDs and versions. A source file excluded from the ZIP can still be available during development.
