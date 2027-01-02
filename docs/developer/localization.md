# Language resources and help

[Developer guide](README.md) · [Locale schema](../../schemas/v1/locale.schema.json) · [Manifest reference](../reference/manifest.md)

Keep default display text in the manifest and its source files. Register one entry file per language. It can contain translations directly or [split them across files](#split-a-language-file). If scripts call `ctx.t`, supply a default language file containing only `messages`. A package with no script messages can omit that file.

## Declare languages

The following example adapts a US English form for British English. The same lookup works for other languages. Merge the relevant declarations into the root manifest.

```yaml
defaultLocale: en-US
locales:
  en-US: locales/en-US.yaml
  en-GB: locales/en-GB.yaml
programs:
  organize-cli: { label: Note organizer, optional: true }
definitions:
  color:
    type: string
    label: Color
    options:
      - { id: gray, value: "#808080", label: Gray }
      - { id: blue, value: "#0000FF", label: Blue }
apps:
  organize:
    name: Organize notes
    entry: organize.py
    usesPrograms: [organize-cli]
    help: { doc: guide, anchor: organize }
    inputs:
      source:
        type: file
        label: Notes
        filters:
          - { id: notes, name: Text files, extensions: [txt, md] }
    params:
      marker:
        ref: color
        help: { doc: guide, anchor: marker-color }
docs:
  - { id: guide, locale: en-US, title: User guide, path: guide.md }
  - { id: guide, locale: en-GB, title: User guide, path: guide.en-GB.md }
```

Create `locales/en-US.yaml` with the original script messages.

```yaml
messages:
  working: "Organizing {count} notes"
```

Create `locales/en-GB.yaml` with the changes for that locale.

```yaml
programs:
  organize-cli: { label: Note organiser }
definitions:
  color:
    label: Colour
    options: { gray: Grey }
apps:
  organize:
    name: Organise notes
    inputs:
      source:
        filters:
          notes: { name: Text documents }
docs:
  guide: { title: Guide to organising notes }
messages:
  working: "Organising {count} notes"
```

The user can see **Grey** while the script still receives `"#808080"`. A language file changes presentation only. Keep default values, resource paths, behavior, field IDs and submitted values in their original declarations.

## Split a language file

Keep `manifest.yaml` unchanged. You can replace any `apps.<id>` translation, the whole `definitions` section or the whole `settings` section with a `source` reference. Other apps can stay inline. This example moves just the `organize` translation out of `locales/en-GB.yaml`.

```yaml
apps:
  organize: { source: locales/en-GB/apps/organize.yaml }
```

Move the translated fields to `locales/en-GB/apps/organize.yaml`. The file starts directly with the app's translated attributes.

```yaml
name: Organise notes
inputs:
  source:
    filters:
      notes: { name: Text documents }
```

Paths start at the package root. A reference contains only `source`. A section file cannot forward to another file. Each language can use its own file layout. The host checks the same display paths and applies the same fallback rules after loading the files. Older hosts that lack `source` in `mocubie schema locale` require inline translations.

### Split script messages

For any language, including the default, you can replace the inline `messages` map with a nonempty list of files.

```yaml
messages:
  - { source: locales/en-GB/messages/common.yaml }
  - { source: locales/en-GB/messages/organize.yaml }
```

Each file contains a flat map of message IDs to strings. For example, `organize.yaml` can contain the following line.

```yaml
working: "Organising {count} notes"
```

Message IDs must be unique across files in the same language. Scripts still use `ctx.t("working", ...)`. In an inline map, `messages.source` is a message ID, so use the list form even for a single external file.

## Match the declaration

- Follow logical paths after loading external files. A field in `apps/organize.yaml` still lives under `apps.organize`.
- Declare a program's default `label` in the manifest before translating it at `programs.<id>.label`. Only the label is translatable. Keep the executable ID, `setting`, `siblingOf` and `optional` in the manifest.
- Translate inherited attributes at the definition. In this example `definitions.color.label` supplies the label to `marker`. If the manifest explicitly overrides `marker.label`, translate the override under `apps.organize.params.marker.label`.
- Map static option IDs directly to label strings. Map filter IDs to `{name: ...}` and document IDs to `{title: ...}`. Never use an array index or submitted value as the key. A filter without an ID retains its original name. Quote keys such as `"true"`.
- Translate dynamic choices in their provider via `ctx.t`. Translation resources cannot add dynamic option records.
- Translate an entire `tags` array together. Keep shared group labels consistent. The default declaration determines group membership.

Case-insensitive language matching tries the requested tag, its base language and the package default in that order. For Chinese system tags that include a script, Mocubie also tries the conventional spelling for the same region before the base language. For example, macOS `zh-Hans-CN` tries `zh-Hans-CN`, `zh-CN`, `zh`, then the default. A request for the default itself uses the original. Each text and message falls back independently. A region-specific language file does not automatically serve a different region. Add a base-language file if that is the desired fallback. The script keeps the requested `ctx.locale` and its language snapshot during a run.

## Format script messages

```python
ctx.progress({"message": ctx.t("working", count=3)})
```

```js
ctx.progress({ message: ctx.t("working", { count: 3 }) })
```

Message IDs and placeholders use short IDs. Use strings or finite numbers. Every translation must retain the same placeholder names. Missing and extra runtime arguments are errors. Use `{{` and `}}` for literal braces. Keep credentials and private content out of messages.

## Link the guide to a control

Provide actual Markdown files for the declared documents. Use the same document ID and stable heading markers across translations. A guide might contain the following sections.

```markdown
# Working with notes

## Organize notes {#organize}

Choose a text file, then select a marker color.

## Marker color {#marker-color}

The marker applies to newly created notes.
```

Keep the marker at the end of a single-line heading beginning with `#` characters. Separate it from the title with a space. Anchor IDs start with an ASCII letter and can contain letters, digits, underscores and hyphens. Write the ID without `#` in `help.anchor`. Omitting the anchor opens the start of the document.

An app, input, parameter or settings field can link to a declared document. Command inputs and parameters support the same links. A document without an ID can be browsed but cannot be a help target. Give each ID a default-language edition. The reader selects one edition for each ID in declaration order.

Run `mocubie validate DIR --strict --json`. Missing files, duplicate anchors and unknown document IDs fail validation. A missing target heading produces a warning that strict validation treats as a failure. Reload the development manifest, switch the interface language, press F1 in the app and try the field help. Verify fallback using a language with a deliberately omitted translation.
