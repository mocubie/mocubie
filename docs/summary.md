# Results and failed-item retries

Use Manifest v1 and `hostApi: "^0.1.0"` for optional summary presentation and host-managed retries. Both Python and Node.js receive the same data.

## Summary presentation

An app or a settings command can describe the scalar values it sends through `ctx.summary`. Declare display text at the entry where the values originate. For example, an app manifest can include the following section.

```yaml
summary:
  dataSize: { label: Data processed, format: bytes }
  elapsed: { label: Processing time, format: durationMs }
  throughput: { label: Throughput, unit: lines/s }
  issues: { label: Issues, warnIfPositive: true }
```

The script keeps the original units and types.

```python
ctx.summary({"dataSize": 1536, "elapsed": 2100, "throughput": 62.5, "issues": 0})
```

For an app with ID `read`, the corresponding French locale could contain the following translations.

```yaml
apps:
  read:
    summary:
      dataSize: { label: Données traitées }
      elapsed: { label: Durée de traitement }
      throughput: { label: Débit, unit: lignes/s }
      issues: { label: Problèmes }
```

For a maintenance command, use `settings.commands.<id>.summary`. Language resources can replace declared `label` and `unit` values only. The label is required for each declared metric. A custom unit is a suffix for numeric values and cannot be combined with a format.

| Attribute | Desktop behavior |
| --- | --- |
| `format: bytes` | Shows a nonnegative integer as a readable binary size, such as 1.5 KiB. |
| `format: durationMs` | Shows nonnegative integer milliseconds below 1000 and seconds with two decimal places for 1000 or more. |
| `warnIfPositive: true` | Highlights a positive number in the warning color. |

Hover over a converted value to see its original amount. Unformatted or incompatible values keep their plain text. A declaration alone creates no result row. Repeated calls update a metric by key, and undeclared metrics display their raw keys. The result object and CLI keep each scalar unchanged.

A single call that uses [`ctx.skip()`](reference/app-api.md#skipping-a-call) has status `skipped` and an optional message. A single skip does not create any batch counters.

The host owns the four batch counters `total`, `succeeded`, `skipped` and `failed`. Their labels cannot be overridden. Once the app emits an item, the host computes those counters from the latest status of each item.

## Streaming detail panels

Send plain text through `ctx.details` for longer explanations or partial text. Each ID creates a collapsed panel in order of first appearance. Reusing the ID appends the exact text, preserves the first title and keeps the current expansion state. Include separators and line breaks in the text.

```javascript
ctx.details({ id: "note", title: "Review", text: "First line\n" });
ctx.details({ id: "note", title: "Review", text: "\nSecond paragraph" });
```

The copy action uses the accumulated text without the panel title. Detail panels belong to the current run. Use a declared output for content the caller needs to keep.

## Retry only failed items

The desktop opens a separate draft with the original selection and parameters. The previous result stays available. No work starts until submission.

For an [automatic batch](reference/manifest.md#batch-processing), each item represents one selected file. The host generates an opaque retry key for its source and planned destination. A draft contains only the failed keys, separate from presets and parameter memory. A retry of a retry cannot broaden the last selection. Ordinary apps reporting internal steps, including a PDF assembled from several images, have no automatic selective retry.

The host scans the original input again and repeats setup, including any `ctx.batch.select` call. It allocates collision-safe names across the selection before restricting the plan to the requested keys. A missing or ambiguous selection fails before the first `main` call. A newly discovered file cannot be added to the retry. Keys identify paths and planned names. File contents may change between attempts. Keep setup free of output writes and billable work. Check current inputs and existing outputs in `main`.

For example, if a subtitle file has three tracks, one failed track can make that file eligible for retry. The app can skip completed tracks in the file. Successful sibling files will not be invoked again. The [CLI](reference/cli.md#submit-fields) accepts the same selection in a request document.
