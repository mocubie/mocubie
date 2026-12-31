# Package reference

Use these pages to check a specific declaration, runtime call or command. For a complete first package, start with the [developer guide](../developer/README.md).

| Reference | Covers |
| --- | --- |
| [Manifest v1](manifest.md) | File structure, IDs, runtime selection, entries, fields, options and conditions |
| [Host API 0.1.0](app-api.md) | Invocation context, helper return values, progress and results, batch lifecycle, file selection, cancellation and errors |
| [Command line](cli.md) | Target selection, typed requests, automation, development, installation and diagnostics |
| [Summaries and retries](../summary.md) | Numeric presentation, streamed details and stable retry keys |
| [Logging](../logging.md) | Retention, rotation and privacy |
| [Recovery](../recovery.md) | Integrity checks, original ZIP repair and transaction cleanup |

## Editor schemas

Associate UTF-8 YAML or JSON source files with the following JSON Schemas in your editor. Keep the [schema directory](../../schemas/v1/) together so relative references resolve.

| File to edit | Schema |
| --- | --- |
| `manifest.yaml` | [manifest.schema.json](../../schemas/v1/manifest.schema.json) |
| A single app loaded via `apps.<id>.source` | [app.schema.json](../../schemas/v1/app.schema.json) |
| Shared field definitions | [definitions.schema.json](../../schemas/v1/definitions.schema.json) |
| Package settings and maintenance commands | [settings.schema.json](../../schemas/v1/settings.schema.json) |
| An ordered list of static options | [options.schema.json](../../schemas/v1/options.schema.json) |
| Language resource | [locale.schema.json](../../schemas/v1/locale.schema.json) |

Finish with `mocubie validate DIR --json`. The host also checks references across files, dependencies between fields, type constraints, option IDs and values, language keys and help links. Examine the `warnings` array even on a successful exit.
