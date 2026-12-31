# Settings and storage {#settings}

In the library, press **Ctrl+,** or click the gear to open **Settings**. Press **Esc** or **Alt+Left** to return to the previous page. For options shared by apps in one package, open that package's own gear instead.

## Change language and appearance {#desktop-preferences}

**General → Language** follows the system by default. This guide is available in English and Simplified Chinese. If the selected language is unavailable, the guide opens in English.

A language marked **Package text only** uses English for the desktop. Each package supplies its own translations. If a translation is missing, you may see its default text. Changing languages keeps open drafts and leaves messages from earlier runs as they appeared.

**General → Show development apps in the library** is off by default. Turn it on to include development apps in the library, search results and filters. Apps you hid individually stay hidden. You can always open ready apps from **Manage packages → Included apps**.

Under **General**, you can also turn task completion notifications and run history on or off. To change which messages are saved to disk, use **Logs**.

**Appearance → Theme** defaults to **Follow system**. Mocubie switches automatically when the system changes between light and dark modes. Choose **Light** or **Dark** to keep a fixed theme.

Under **Appearance**, you can also choose an accent color or reduce motion.

On macOS, choose **Appearance → Background material** to change the window background.

- **Opaque** gives the window a solid background. This is the default.
- **Frosted glass** blurs what you see through the window.
- **Liquid Glass** adds a glass effect to controls at the top of the window. It requires macOS 26 or later. If you open a library with this setting on an earlier version of macOS, Mocubie uses **Frosted glass**.

If you enable **Reduce transparency** in macOS Accessibility settings, Mocubie uses an opaque background and keeps your material preference.

On Windows, **Acrylic background** adds a translucent blur to the window. It is off by default.

## Set up local tools {#local-tools}

Open **Environment → Local tools** to check the detected versions. Hover over a version to see the full executable path.

- For Python apps, install **uv**. It obtains a compatible Python version and prepares a separate environment for each package.
- For Node.js apps, install **Node.js** 22.15.0 or later. On the 23.x line, use at least 23.5.0. Packages may have additional version requirements. Packages with npm dependencies also need npm.

On macOS, an app opened from Finder can see different tools from a terminal. Mocubie checks the standard Homebrew locations and the default Node.js version under `~/.nvm`. For other installations, use `command -v uv` or `command -v node` in a terminal to locate the executable.

If detection fails or finds the wrong copy, select the executable and choose **Save settings**. Clear the path and save to restore automatic detection. Expand **Package environments** to check which interpreter an installed package uses. Hover over its row to see the package ID and location.

## Set environment variables for apps {#app-environment}

Open **Settings → Environment → App environment variables**. Choose **+** and enter a name and value in separate boxes. For example, set `HTTP_PROXY` to `http://127.0.0.1:7890` if that is your proxy address, or set `HF_ENDPOINT` to the URL of your model service. Choose **Save settings**. Each app decides which variables it uses.

The values apply to new desktop and CLI requests in this library, including development apps and package commands. Running and queued tasks keep their previous values. Mocubie leaves system settings, its own environment and dependency installation unchanged.

Use letters, digits and underscores in names. Start with a letter or underscore. Enter values literally, without shell quotes or a leading `NAME=`. To restore the inherited value, remove the row and save. An empty value keeps the override in place.

**All apps can read these values.** Keep private credentials in the relevant package settings. Mocubie masks recognized credentials such as proxy URLs with a username and password. It encrypts them using Windows user protection or a key in your macOS Keychain. Other values are stored as text. On macOS, keep the Mocubie key in Keychain to retain access to saved credentials.

## Move a library {#move-library}

To move your existing library to a drive with more space, use **Migrate existing data**. Leave room for both copies until you have verified the new one.

1. Finish active tasks and installations, including command-line work. Close app and package settings windows.
2. Open **Storage**. Choose **Change location** next to **Storage root** and select an empty destination.
3. Choose **Review storage changes**. Check every source and destination. A folder with its own override stays in place when the root changes. Under **Advanced settings**, choose **Follow root** if you want it to move with the root.
4. Check the estimated copy size. Allow extra space for rebuilt environments and possible downloads. Choose **Migrate existing data** and confirm.
5. After migration, open your apps and check settings and saved data. The original files remain until you clean up verified copies.

**Use new location** switches to the library at the selected paths without copying or merging anything. An empty location opens an empty library. If you selected this by mistake, switch back to the previous paths.

## Manage space {#storage-cleanup}

**Logical size** counts the sizes of the files. **Estimated on disk** takes shared hard links into account. The amount you actually free can differ from **Estimated reclaimable**.

- **Clear cache** removes eligible private cache files. Shared caches, installed environments, models and outputs stay in place. You may need to download some dependencies again.
- Under **Advanced settings**, you can change individual folders for packages, app data, caches and temporary files. Changing only a cache or temporary path affects future operations. **Use local uv cache** selects the cache used by the configured uv.
- **Python dependency reuse** reports whether new installations can share cached files via hard links. Existing installations keep their current files.
- Under **Migration copies**, choose **Review cleanup** to see which old or incomplete copies can be removed. Check the paths and test the current library before confirming. Files that have changed or cannot be verified are kept.
