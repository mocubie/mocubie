# Application package developer guide

Build an app that runs in a desktop form and from a terminal. A package supplies a manifest, executable scripts and resources. Mocubie renders the form, prepares dependencies, schedules work and presents structured results. One package can expose several apps and share settings between them.

| Goal | Read |
| --- | --- |
| Run your first app | [Word counter tutorial](#build-a-word-counter) |
| Generate a starter package in a new directory | [CLI quick start](../reference/cli.md#author-a-package) |
| Add choices, dependencies between fields and validation | [Forms and helpers](forms.md) |
| Work with dependencies, settings, commands or GPUs | [Runtime and configuration](runtime.md) |
| Translate the interface and open help at a field | [Language resources and help](localization.md) |
| Check behavior, package a ZIP and diagnose failures | [Testing and delivery](testing.md) |
| Look up a key, method or command | [Reference](../reference/README.md) |

## Build a word counter

Start in an empty working directory. Put `mocubie` on PATH using the [build instructions](../contributing/README.md). On macOS use zsh or Bash. On Windows use PowerShell 7 and the console launcher. The Python example uses uv with managed Python 3.12. The Node.js alternative uses Node.js 22.15.0 or later on the 22.x line, 23.5.0 or later on the 23.x line, or a newer major. Neither example needs third-party libraries.

Create the source directory and a separate test library. Setting `MOCUBIE_HOME` affects commands started from this shell, including the desktop. Keep the library, inputs and build outputs outside the source tree. A separate library isolates registrations and preferences. Scripts still run with your account permissions.

```sh
export MOCUBIE_HOME="$(mktemp -d)"
mkdir word-counter
src="$PWD/word-counter"
app='org.example.words/count'
```

In PowerShell use the following setup.

```powershell
$env:MOCUBIE_HOME = Join-Path $PWD "lab-$([guid]::NewGuid())"
$src = (New-Item -ItemType Directory -Path .\word-counter).FullName
$app = 'org.example.words/count'
```

Save the following UTF-8 file as `word-counter/manifest.yaml`.

```yaml
manifest: 1
hostApi: "^0.1.0"
id: org.example.words
version: "0.1.0"
name: Text tools
runtime: { type: python, version: ">=3.12 <3.13" }
apps:
  count:
    name: Count words
    entry: count.py
    inputs:
      text:
        type: string
        label: Source text
        required: true
        minLength: 1
        control: multiline
    params:
      distinct:
        type: boolean
        label: Count each word once
        default: false
    outputs:
      words: { type: integer, label: Words, min: 0 }
```

`manifest` selects the file format. `hostApi` selects compatible host features. `version` belongs to your package. Use your own stable reverse-domain ID before sharing an app. The app ID consists of the package ID, a slash and the key under `apps`. Translated titles can change independently.

Save `word-counter/count.py` beside the manifest.

```python
def main(ctx):
    words = ctx.inputs["text"].split()
    if ctx.params["distinct"]:
        words = set(words)
    return {"words": len(words)}
```

The script counts whitespace-separated words. Capitalization and punctuation matter. The host calls `main(ctx)` in a fresh process. The returned keys match the declared outputs.

### Node.js alternative

To run the same exercise in JavaScript, change `runtime` to `{ type: nodejs, version: ">=22.15.0" }` and `entry` to `count.mjs` before validation. Save `word-counter/count.mjs` in place of the Python script.

```js
export function main(ctx) {
  const words = ctx.inputs.text.match(/\S+/gu) ?? []
  return { words: ctx.params.distinct ? new Set(words).size : words.length }
}
```

## Check the development copy

Run these commands in either shell from the parent of `word-counter`. Validation checks structure and file references without executing package code. The managed environment step can download a runtime or dependencies.

```sh
mocubie validate "$src" --strict --json
mocubie dev "$src" --managed --json
mocubie describe "$app" --dev "$src" --json
mocubie run "$app" --dev "$src" --text 'red blue red' --json
mocubie run "$app" --dev "$src" --text 'red blue red' --distinct --json
```

Expect `status` to be `success`, with `outputs.words` equal to 3 and then 2. Omit `--text` to check that validation rejects the request before execution. Change the script and run again. Use the [CLI reference](../reference/cli.md) to check argument names, options and exit codes.

To inspect the generated form, open **Manage packages → Load development folder** in the desktop and select `word-counter`. Change **Count each word once** and press Ctrl+Enter (⌘Return on macOS). Reload the manifest after changing metadata. On macOS, use **File → Reload manifest** (⌘R) in the app window. Script edits apply on the next run.

## Test the ZIP

Use a fresh test library for the installation. The package builder writes to the current directory. Review `included` and `excluded` before packing. The commands below expect the previous steps to have succeeded.

```sh
mocubie pack "$src" --preview --json
mocubie pack "$src" --json
export MOCUBIE_HOME="$(mktemp -d)"
mocubie install ./org.example.words-0.1.0.zip --json
mocubie verify org.example.words --json
mocubie run "$app" --text 'red blue red' --distinct --json
```

In PowerShell, read the ZIP path from the pack result.

```powershell
mocubie pack $src --preview --json
$zip = (mocubie pack $src --json | ConvertFrom-Json).path
$env:MOCUBIE_HOME = Join-Path $PWD "installed-$([guid]::NewGuid())"
mocubie install $zip --json
mocubie verify org.example.words --json
mocubie run $app --text 'red blue red' --distinct --json
```

Look for `valid: true` in the verification report and 2 in the installed app result. This time the host runs the extracted ZIP. If the source works and the ZIP fails, check for missing resources and undeclared imports. Keep the original ZIP for [repair](../recovery.md). Close the test shell to discard its temporary environment variable. Test libraries persist until removed.
