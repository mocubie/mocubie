# Forms and helpers

[Developer guide](README.md) · [Field reference](../reference/manifest.md#fields) · [Helper API](../reference/app-api.md#providers-and-validators)

An app declares the information it needs. The host chooses controls and resolves the request for both desktop and CLI use. Keep the script responsible for the work and the host responsible for presenting the form.

- Put per-run sources and destinations in `inputs`. Put reusable choices in `params`. Use `remember: false` for parameters that should reset between runs.
- Put shared configuration in `settings.fields` and list the fields each entry needs in `usesSettings`. See [runtime and configuration](runtime.md).
- Put deliverables in `outputs`. For a user-selected filename, declare a save-mode input and a separate file output. Return the actual path after writing it.
- Keep IDs stable. Labels, groups and descriptions are display text. Use `advanced: true` for rarely changed options and a short `description` to explain consequences.

## Conditional choices

In this example a layout selector controls a second field. Insert the snippet into an app entry and read `ctx.params.get("width")` in Python. Only the wrapped mode receives a width.

```yaml
params:
  layout:
    type: string
    label: Layout
    default: original
    options:
      - { id: keep, value: original, label: Keep original lines }
      - { id: wrap, value: wrapped, label: Wrap text }
  width:
    type: integer
    label: Line width
    unit: characters
    min: 10
    max: 240
    default: 80
    when: { field: params.layout, equals: wrapped }
```

A request passes `wrapped`, the actual value. The ID `wrap` identifies its translation. An integer choice such as `{id: compact, value: 40}` displays `40` when the label is omitted. Its value remains a number. To share a long list, use `options: {source: data/widths.json}` with an array at the root of the file. Use `multiple: true` to receive an array of selected values.

Omit inactive fields in CLI requests. Explicitly submitting `width` when `layout` is `original` fails validation. More complex conditions can combine `all`, `any` and `not`. See [condition operators](../reference/manifest.md#conditions).

## Search and autocomplete

For a dropdown with a fixed set of valid choices, add `searchable: true` beside `options` to show a search box even for a short list. Use `searchable: false` to hide it. Neither setting changes which values the app accepts.

Use `control: autocomplete` when users should type directly into a single string field. For example, a model selector can suggest common models and accept a local model ID.

```yaml
params:
  model:
    type: string
    label: Model
    control: autocomplete
    allowCustom: true
    required: true
    minLength: 1
    options:
      - { id: fast, value: text-small, label: Fast }
      - { id: detailed, value: text-large, label: Detailed }
```

Selecting **Fast** gives the script `ctx.params["model"] == "text-small"`. Typing `local-v2` passes that string unchanged. Use `--model text-small` or `--model local-v2` on the CLI. Omit `allowCustom` to require a listed value.

For a list that changes with another field, replace the inline choices with `options: {provider: src/list_models.py, dependsOn: [params.service]}` and declare `params.service`. The desktop refreshes the list when the service changes and filters the loaded suggestions locally as the user types. See [options and providers](../reference/manifest.md#options-and-providers) for compatibility and validation rules.

## Files and folders

```yaml
inputs:
  sources:
    type: file
    multiple: true
    required: true
    minItems: 1
    maxItems: 20
    extensions: [md, txt]
  destination:
    type: file
    required: true
    mode: save
    filters:
      - { id: plain, name: Plain text, extensions: [txt] }
      - { id: markdown, name: Markdown, extensions: [md] }
outputs:
  report: { type: file, label: Saved report, clickAction: open }
```

Mocubie resolves top-level file fields to absolute paths. With no extension on a save filename, the CLI and macOS desktop supply the first declared extension. The macOS picker uses the system panel and the form validates extensions. The Windows picker uses the selected filter group. Save mode permits a new path. The script still needs to check writability, handle existing files and avoid replacing an input. Return `{"report": destination}` only after writing the file. For a single source that can be either a file or a folder, use `type: [file, directory]` and branch on its actual kind.

## Add a dynamic preview length

These files form a second app in the Python [word counter](README.md). Add `preview: {source: apps/preview.yaml}` under `apps`. Keep `count`. Create the `apps` directory and place the following declaration in `apps/preview.yaml`. All four script paths are relative to the package root.

```yaml
name: Preview words
entry: preview.py
validate: check.py
inputs:
  text: { type: string, label: Source text, required: true, minLength: 1 }
params:
  start:
    type: integer
    label: Start at
    required: true
    options:
      provider: starts.py
      dependsOn: [inputs.text]
      autoSelect: first
      hideIfSingle: true
  length:
    type: integer
    label: Number of words
    min: 1
    max: 10
    derive:
      provider: limits.py
      dependsOn: [inputs.text, params.start]
outputs:
  excerpt: { type: string, label: Preview }
```

`starts.py` returns typed, unique choices in display order. Use a stable numeric value for each position. This example limits the list to ten positions and keeps one choice for whitespace-only input so the validator can give a specific explanation.

```python
def main(ctx):
    count = min(10, max(1, len(ctx.inputs["text"].split())))
    return [{"value": i, "label": f"Word {i + 1}"} for i in range(count)]
```

`limits.py` narrows the allowed length after a starting position is selected. A derived upper bound cannot exceed the declared maximum. A derived lower bound cannot reduce the declared minimum. A helper can also return `{"visible": False}` in Python to make the field inactive.

```python
def main(ctx):
    remaining = len(ctx.inputs["text"].split()) - ctx.params["start"]
    limit = min(10, max(1, remaining))
    return {"max": limit, "default": limit}
```

`check.py` checks a rule that spans the content of a field. A validator returns errors to the host before work is queued. Return an empty list for valid requests.

```python
def main(ctx):
    if not ctx.inputs["text"].strip():
        return [{"field": "inputs.text", "code": "empty_text",
                 "message": "Enter at least one word."}]
    return []
```

`preview.py` receives the resolved values. It can use them directly.

```python
def main(ctx):
    start = ctx.params["start"]
    words = ctx.inputs["text"].split()
    return {"excerpt": " ".join(words[start:start + ctx.params["length"]])}
```

Revalidate the source and inspect the choices. Run from the same shell as the tutorial with `$src` pointing to the updated package.

```powershell
$app = 'org.example.words/preview'
mocubie validate $src --strict --json
mocubie dev $src --managed --json
mocubie options $app start --dev $src --text 'alpha beta gamma' --json
mocubie run $app --dev $src --text 'alpha beta gamma' --start 1 --json
```

Expect positions 0, 1 and 2, then `outputs.excerpt` equal to `beta gamma`. Adding `--length 3` must fail because only two words remain. A whitespace-only input should return the validator message.

## Design for repeated queries

The host resolves dependencies in order. An option or derivation helper receives only declared field dependencies in its field maps. A helper can be queried before unrelated required fields have been entered. Avoid side effects, network charges and writing output files from queries. Recheck important assumptions in the entry when a source can change between form editing and execution.

For single-choice providers, `autoSelect: first` supplies the first option when no stronger value is present. `hideIfSingle` controls display. An empty list cannot satisfy a required selection unless the field accepts custom values. In a workflow where a selector only applies to some files, use `when` or derived visibility to omit that field for other files. Neither automatic selection nor hiding a single choice applies to multiple selections.
