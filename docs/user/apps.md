# Using apps {#apps}

## Find and pin an app {#library-search}

Press **Ctrl+K** in the library to search by name or tag. Combine the search with the package and category filters. Press **Esc** to clear the filters and search. Switch to **List view** to read app descriptions.

- Hover over an installed app and click the pin to keep it at the top. Drag one pinned app onto another to reorder them.
- Apps from development folders show a hammer in the pin’s position on hover. If apps share a name, the folder shown below the title identifies each development copy. Development copies cannot be pinned.
- Sorting by name or recent use leaves pinned apps in place. Clearing run history also clears the recent-use ranking.
- Right-click an app and choose **Manage package** to open its package details. **Package settings** appears when the package provides settings or commands.
- Right-click an app to hide it. Restore it under **Manage packages → Included apps**.
- Click an app or select it with the arrow keys and press **Enter**. To compare two sets of parameters, **Shift+click** the app or press **Shift+Enter** to open a separate window. Give each run a different output path.

On macOS, the app icon and name appear together in the center of the title bar. A hammer beside the name identifies a development copy.

## Choose files and options {#form-inputs}

Use the file or folder button beside an input, or drop files onto the input itself. A dashed outline marks the target. A red outline warns that you are dropping several files onto a single-file input.

For fields that accept multiple files or folders, click the input to choose more items. With one item selected, the input shows its path. Click **×** to clear it. With two or more items, the input shows the count and a list appears below it. The list shows names and type icons in selection order and skips duplicates. You can move items up or down or remove them. Hover over a path or name to see the full path.

For apps that can process files independently, choose one file, several files or one folder. Choosing a folder replaces a file selection and vice versa. Multiple files run in list order. For a folder, turn on **Include subfolders** to scan recursively. Use **File name filter** to narrow the selection, for example `photo*.jpg, scan*.png`. **On error** lets you continue with other files or stop at the first failure.

Some apps offer **Skip existing results** for both single files and batches. Each app defines a complete result. Read the option description before turning it off. Some apps keep a numbered copy and others replace existing files.

Some fields appear only after you select a source or change an option. Wait for the available choices and limits to refresh. Expand **Advanced settings** for additional controls. If a warning appears beside a field title, hover over it to see what to fix.

If a dropdown has a search box, type there to narrow the list. In an autocomplete field, type directly in the field or press **↓** to see suggestions. Choose a suggestion or, if the app accepts custom values, enter your own text.

By default, inputs and save destinations appear on the right and other parameters on the left. During a run, expand **Inputs and destination** to check the paths you submitted. Some apps group all fields on the left to give results more room on the right. In either layout, drag the right edge of the parameter panel to change its width.

By default, Mocubie remembers eligible parameters once a run passes validation and restores them in new windows. Automatic saving excludes input and output paths. Closing the form without submitting a run leaves the remembered values unchanged.

Turn off **Settings → General → Remember parameters between runs** to open new windows with the app defaults and pause automatic saving. Turning it back on restores the values saved before you switched it off. You can still save and apply named presets at any time.

## Save a parameter preset {#parameter-presets}

Use a preset when you often choose the same options for different inputs.

1. Set the parameters, then open **Parameter presets** using the document and pen icon in the app title bar.
2. Choose **Add preset** and enter a name. To reuse the selected files, folders and output destinations, check **Save input and output paths**. This option appears only for apps with eligible path fields and starts unchecked.
3. Choose **Save**. Reusing a name asks you to confirm the replacement. Leaving **Save input and output paths** unchecked when replacing a preset removes any paths it previously stored.
4. Select the preset by name to restore its parameters and saved paths. Input and output paths missing from the preset keep their current values. Review the form before starting the run.

**Reset parameters** restores the app's defaults and keeps the inputs. **Manage presets** lets you reorder, rename or delete entries. Changes are saved immediately. Drafts in other windows stay as they were.

## Configure shared settings {#shared-settings}

The gear opens **Package settings** when the package provides settings or maintenance commands. Apps in the same package share these settings. Use **Ctrl+F** to find a field or command and **Ctrl+S** to save changes. **Revert** discards unsaved changes.

Leave a configured secret field blank to keep its saved value. Enter a new value to replace it on save. **Delete saved secret** takes effect as soon as you confirm it.

Under **Maintenance commands**, open a command to check its options and the saved settings it uses. Save any changes first. The command starts when you choose **Run** in its window.

## Inspect and export results {#result-files}

Open **Items** and choose the eye icon **View item results** to inspect the files, text or tables for one source. Choose **Items** to return to the list. **Results** shows the run summary. In **Items**, click a file extension or choose **Open** from the file actions menu to open the file in your system's default app. Choose **Show in folder** to locate it.

- Use **Copy** beside a result to copy the complete value, including any text that does not fit on screen. Double-click a text cell in a table to read its contents in a separate window.
- In a **table**, search with **Ctrl+F** or click a column heading to sort. File, folder and text columns share extra space. Drag a divider to set a column's width. It keeps that width when you resize the results pane. Scroll horizontally if the columns no longer fit.
- Copy selected table rows with **Ctrl+C**. **Export visible table as CSV** saves the filtered rows in their current order to a new file.

File and folder links work the same way in individual results, lists and tables. Hover over a name to see its full path. By default, clicking the name selects the item in your file manager. A drive root opens directly. An app can also set the link to open the file or folder directly.

Right-click a link to choose **Open**, **Show in File Explorer** or **Copy full path**. **Open** always uses your system's default app for files and the file manager for folders. These actions apply to that link, even when several rows are selected. Copying rows and exporting to CSV also preserve the full paths.
