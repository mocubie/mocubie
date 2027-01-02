# Manifest v1

[Reference index](README.md) · [Editor schema](../../schemas/v1/manifest.schema.json) · [Runnable example](../developer/README.md)

The package root contains `manifest.yaml`. Use UTF-8 text and unique mapping keys. Quote version strings and IDs that YAML might interpret as numbers, booleans or null. Use `true` and `false` for booleans. The loader rejects unknown attributes. Package-relative file references always start at the package root, including those in nested source files. Use forward slashes and existing files. Absolute paths, drive prefixes, parent traversal and resources resolving outside the root fail validation.

## Identity and versioning

| Required root key | Value |
| --- | --- |
| `manifest` | Integer `1` |
| `hostApi` | Supported Host API range. Use `"^0.1.0"` for 0.1.x |
| `id` | Stable reverse-domain package ID, for example `org.example.words` |
| `name` | Nonblank display name |
| `version` | Semantic version of this package, for example `"0.1.0"` |
| `runtime` | Object with `type` (`python` or `nodejs`) and a `version` range |
| `apps` | Nonempty map of app IDs to [entries](#entries) or source references |

A package ID has at least two dot-separated parts. Each starts with a lowercase ASCII letter and continues with lowercase ASCII letters, digits or hyphens. Short IDs for apps, fields, definitions, dependency groups, commands, choices, filters and documents match `[A-Za-z][A-Za-z0-9_]*`. They are case-sensitive. A full app ID is `packageId/appId`.

Version ranges accept a full exact version, a caret range or whitespace-separated comparisons interpreted together. For example `">=3.11 <3.14"` includes 3.11.0 through 3.13.x. Partial comparator operands fill missing components with zeros. Use a full version for an exact match. `^0.1.0` excludes 0.2.0 and 1.0.0. Do not use wildcards or `||`.

## Optional package sections

| Key | Meaning |
| --- | --- |
| `description`, `author`, `category`, `icon` | Description, author, category and package-relative icon file |
| `tags` | Ordered array of unique strings |
| `platforms` | List of supported platforms. Each record declares `os` as `windows`, `macos` or `linux` and optionally a nonempty `arch` list such as `[x64, arm64]`. Omit to leave platform selection unrestricted |
| `dependencies` | Map of dependency groups. Each requires `file` and can set `name`, `optional`, `exclusive` and `estimatedDownloadBytes` |
| `programs` | [External programs](../developer/runtime.md#external-programs) keyed by executable name. Each supports `label`, `setting`, `siblingOf` and `optional`. The optional, nonblank `label` defaults to the program ID in the UI |
| `settings` | Shared `fields` and maintenance `commands` |
| `definitions` | Map of reusable typed field declarations |
| `defaultLocale`, `locales` | Original language tag and mapping of language tags to entry files. Each file can [split translations by app or section](../developer/localization.md#split-a-language-file). Declaring `locales` requires `defaultLocale` |
| `docs` | Ordered array of local Markdown documents. Each requires `title` and `path` and may include `id` and `locale` |

See [runtime and configuration](../developer/runtime.md) for dependency selection rules and [language resources](../developer/localization.md) for localized document lookup.

### Split large manifests

```yaml
definitions: { source: fields.yaml }
settings: { source: settings.yaml }
apps:
  count: { source: apps/count.yaml }
  compare: { source: apps/compare.yaml }
```

Each referenced file contains the value of that section without its enclosing key. For example `apps/count.yaml` starts with `name` and `entry`. A source reference contains only `source`. Forwarding one such file to another is invalid. A static `options.source` file contains a bare list. Files ending in `.json` must also be valid JSON.

A field may declare `ref: definitionId`. The host copies the definition, then replaces each attribute supplied at the use site in full. Nested attributes such as `help`, `options` or `properties` are replaced as a unit. Definitions require `type` and cannot reference other definitions.

## Entries

Apps live under `apps.<id>`. Maintenance commands live under `settings.commands.<id>`. Both require `name` and `entry`. The entry is a package-relative script exporting [`main(ctx)`](app-api.md). Use `.py` for Python and `.mjs`, `.cjs` or `.js` for Node.js.

| Attribute | Meaning |
| --- | --- |
| `description` | Explanatory text |
| `inputs`, `params` | Maps of request fields. IDs must be distinct across these two maps |
| `outputs` | Map of typed results. Top-level output keys are required by default |
| `summary` | Map of scalar display hints. Each has `label` and optionally `warnIfPositive`, plus either `unit` or `format` (`bytes` or `durationMs`). Host counters are reserved |
| `usesSettings`, `usesPrograms` | Arrays of IDs available to this entry |
| `requires` | List of group IDs or objects with `group` and optional `when` |
| `resources.gpu` | `true` or a static condition. Omit for a normal slot |
| `validate` | Package-relative custom validation script |
| `timeoutSeconds` | Nonnegative integer. Zero or omission disables the entry timeout |
| `formLayout` (apps only) | `split` (default) puts inputs and save destinations on the right and other parameters on the left. `sidebar` puts all fields on the left to give results the full height of the right pane |
| App only | `icon`, `tags`, `runLabel`, `help` and [`batch`](#batch-processing) |
| Command only | `group` for display grouping, `confirm: true` for a confirmation before execution |

For apps that display a large table or long text results, set `formLayout: sidebar` alongside `entry` in the app declaration. Keep each field in its original `inputs` or `params` map. Layout has no effect on the request or on which values are saved in presets.

## Batch processing

Declare the contract for **one file**. Add `batch` to let Mocubie call the same entry for each file in a selection or folder.

```yaml
apps:
  inspect:
    name: Inspect files
    entry: inspect.py
    batch: { input: inputs.source, outputDir: params.destination }
    inputs:
      source: { type: file, required: true, extensions: [txt, md] }
      dictionary: { type: file }
    params:
      destination: { type: directory, mode: save, required: true }
      skipExisting: { type: boolean, label: Skip existing reports, default: true, remember: false }
    outputs:
      report: { type: file }
      length: { type: integer }
```

- `batch.input` names exactly one unconditional, required, non-nullable, single file input. The input accepts extension filters. It cannot use `mode: save`, `const`, `options` or `derive`. Every other input and parameter is shared. A list of input IDs is invalid.
- Optional `batch.outputDir` names a single `params` directory with `mode: save`. When supplied, Mocubie maps it to the item's relative parent folder. It excludes this output tree during scanning. Choosing the source folder itself as destination uses its `converted` subfolder. The app creates directories and writes files. Use `ctx.batch.stem` for disambiguated names.
- `outputs` describes one call. A single input can produce any number of files, tables or other values subject to those declarations. See [lifecycle and item results](app-api.md#batch-items).
- Omit `batch` for a whole collection processed together, such as several videos joined into one. Declare that input with `multiple: true` or `type: directory` and process it once.

The resolved form and CLI description expand the designated input to a multi-select file/folder picker. A single file runs normally. Multiple files or one folder activate batch processing. Use `kind: batch` for batch-only options and `kind: file` for single-file controls such as a track provider. Helpers see the submitted path or file list before enumeration. Validate file-specific content inside `main`.

The following field IDs are reserved on batch apps. Mocubie adds the parameters and their translations automatically.

| Parameter | Meaning |
| --- | --- |
| `fileFilter` | Optional filename globs separated by spaces, commas or semicolons. They narrow extension filters. |
| `recursive` | Scan subfolders, off by default. Available for folder input only. |
| `onError` | `continue` by default. With `stop`, later files are marked skipped after the first item failure. |

The example declares `params.skipExisting` as an ordinary application option. It works for one file or many, even without a `batch` declaration. The app controls its label, translations, visibility, default and persistence. Omit it if collisions are irrelevant. In [main](app-api.md#skipping-a-call), check the expected results and decide whether to skip, choose another name or replace a file with the user's consent.

To migrate an app, remove the boolean batch flag, the retry declaration and any duplicate host controls. Declare any desired collision policy in the app. Replace the old folder loop with a single-file entry and move shared initialization into `setup`. The schema rejects the old declarations.

## Fields

A field needs a `type` or a `ref`. Use `label`, `description`, `placeholder`, `group` and `advanced` to present it. The following rules describe validated values. The desktop chooses a control from the type and hints.

| Type | Value and constraints |
| --- | --- |
| `string` | Text, with optional `minLength`, `maxLength` in Unicode scalar values and a Rust regex `pattern`. Use anchors to match the entire string |
| `integer`, `number` | Integer or finite number. Bounds `min` and `max` are inclusive. `unit` adds display text |
| `boolean` | `true` or `false` |
| `url` | HTTP or HTTPS URL with a host |
| `file`, `directory`, `[file, directory]` | A path of the declared kind. The two-element array in this order accepts either kind |
| `json` | Any JSON value, including null |
| `object` | Object with fields in `properties`. Extra keys are allowed unless `additionalProperties: false` |
| `array` | JSON array. Use `items` for its element declaration |
| `table` | Array of objects with a nonempty `columns` map. Rows reject undeclared keys. Each column is required unless marked `required: false` |

- `required: true` requires presence. Use `minLength` or `minItems` to prohibit an empty value. `nullable: true` permits an explicit null. Omitted optional fields without a default can be absent from the context.
- `default` provides a fallback value. `const` checks equality when a value is present. It does not supply a missing value.
- `multiple: true` collects a list of values of the stated type. Table columns reject `multiple: true`, including values inherited through `ref`. To list several files, use a standalone file output with `multiple: true` or return one table row/column per file. `minItems`, `maxItems` and `uniqueItems` apply to repeated fields, arrays and tables. Repeated option selections must be unique.
- `secret: true` requires a single string and forbids `default`, `const`, `options` and `derive`. Never put secrets in outputs. `remember: false` excludes an app parameter from presets and desktop memory.
- **Save input and output paths** lets users include populated file and directory fields from `inputs` and `params` in a named preset, including mixed and multiple selections and `mode: save` destinations. Fields with `remember: false` or `secret: true` are excluded. Automatic desktop memory only saves non-path parameters.
- `control` accepts `multiline` for a single string, `radio` for a single choice, [`autocomplete`](#options-and-providers) for a single string with options, `tags` for repeated strings or a string array without options, and `json` for structured data.
- `mode: save` permits a new path for a single file or directory in a form. Output paths must already exist when published. Use either `extensions: [txt, md]` or `filters: [{id: notes, name: Notes, extensions: [txt, md]}]` for files. Omit leading dots, wildcards and separators. Matching ignores case.
- `help: {doc: guide, anchor: section}` is available to top-level form fields. Use a document ID without an anchor to open the start.

### File and directory links in results

Use `clickAction` on a top-level output or an output table column of type `file`, `directory` or `[file, directory]`. For a standalone output with `multiple: true`, the action applies to each link separately. Return an absolute path to an existing item outside the run's temporary storage.

| `clickAction` | Desktop behavior |
| --- | --- |
| `reveal` (default) | Opens the parent directory in the system file manager and selects the file or folder. A drive root opens directly |
| `open` | Opens the file in the system's default app or opens the folder in the file manager |

Hover over a link to see its full path. Right-click it to open the item, reveal it in the file manager or copy its full path. `clickAction` controls only the primary click. The **Open** button and context menu action always use the system default, as do the file buttons in **Items**.

Table searches match the full path. Copying rows and exporting to CSV preserve it. Use `string` for plain text.

In this example, clicking the output folder or a source locates it in the file manager. Clicking a note or a report opens it.

```yaml
outputs:
  folder: { type: directory, label: Output folder }
  notes: { type: file, label: Notes, multiple: true, clickAction: open }
  reports:
    type: table
    columns:
      source: { type: [file, directory], label: Source }
      report: { type: file, label: Report, clickAction: open }
```

### Options and providers

Static `options` is an ordered list of `{id, value, label?}` records, inline or read from `options: {source: choices.yaml}`. IDs and typed values must each be unique. An omitted label displays the value as text. Scripts receive the value.

In `inputs` and `params`, dynamic `options` has `provider` and optionally `dependsOn`. For single choices it also supports `autoSelect: first` and `hideIfSingle: true`. A dynamic provider returns ordered `{value, label}` records. Both keys are required and no ID is accepted. Use static choices in `settings.fields`. A `derive` helper takes `provider` and optional `dependsOn` and returns a subset of `visible`, `min`, `max` and `default`. See [forms and helpers](../developer/forms.md).

Hosts that list `autocomplete` in `mocubie info --json` support these field attributes alongside `options`.

| Attribute | Behavior |
| --- | --- |
| `searchable` | Show (`true`) or hide (`false`) the search box in an ordinary dropdown. By default it appears for all multi-select dropdowns and for single-select dropdowns with more than six choices. Omit this attribute with `radio` or `autocomplete` |
| `control: autocomplete` | For a single `string` with static or dynamic options. Typing filters the suggestions locally by label or value. Selecting a suggestion submits its `value`. By default, the submitted value must match an option |
| `allowCustom` | Only for `autocomplete`. Set to `true` to accept strings outside the list, even when it is empty. All other constraints still apply. Custom values and `hideIfSingle: true` are incompatible |

With `allowCustom: true`, the host skips the options provider during submission unless it needs `autoSelect: first` to supply a missing value. An explicit `mocubie options` query still runs the provider and checks its result. The provider receives its declared dependencies. Typing in the autocomplete field does not send it a search query.

## Conditions

Use one operator with one scoped `field`, for example `{field: params.format, equals: plain}`. Compose tests with `all: [...]`, `any: [...]` or `not: {...}`. Both lists must be nonempty.

| Operator | Behavior |
| --- | --- |
| `equals`, `notEquals`, `in` | Typed equality, inequality or membership in a list. List equality preserves order |
| `gt`, `gte`, `lt`, `lte` | Numeric comparisons |
| `exists` | Whether the key is present, including an explicit null |
| `isNull` | Whether the key is missing or null |
| `empty` | Whether missing, null, an empty string or an empty array |
| `contains`, `containsAny`, `containsAll` | Membership tests on array values |
| `kind` | Match an existing `file`, an existing `directory`, or `batch` for a directory or multiple files |
| `extension` | Case-insensitive extension of an existing file |
| `anyExtension` | Whether any path in a multiple-file value has an extension in the specified list |

Other than `exists`, `isNull` and `empty`, tests on an absent field return false. The host resolves `when` and helper dependencies before consuming a field. Reference `inputs.<id>`, `params.<id>` or an available `settings.<id>`. A settings field can depend only on other settings. Secret references, unknown IDs and cycles are errors. Conditional group selection and GPU reservations must be resolvable without calling any provider.
