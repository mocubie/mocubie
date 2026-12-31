# Getting started {#getting-started}

Mocubie opens in the **Library**. Each app performs a task in its own window. A **package** is a ZIP that installs one or more apps, along with their shared settings and dependencies.

On macOS, use **⌘1** for **Library**, **⌘2** for **Manage packages**, **⌘Y** for **Task center** and **⌘,** for **Settings** from any Mocubie window. The **Window** menu lists open windows. **Mocubie → About Mocubie** opens **Settings → About**.

To use the CLI on macOS, open `/Applications/Mocubie.app`, then choose **Mocubie → Install “mocubie” in PATH…**. macOS may ask for administrator approval. Open a new terminal and run `mocubie --version`. The command uses a shared link in `/usr/local/bin`. **Mocubie → Remove “mocubie” from PATH…** removes only that link.

## Add your first package {#first-package}

1. Get a Mocubie package ZIP from a source you trust. Keep it intact. Package scripts and installers run with your account permissions.
2. Choose **Add package** in the empty library or drop a single ZIP onto the library. To open the file picker later, press **Ctrl+2** and choose the package icon with a plus sign.
3. Check the package name, ID, version, required runtime and included apps. Select only the optional components you need. You can add more later.
4. Choose **Import**. Mocubie extracts and checks the package and lists it in **Manage packages**. **Prepare environment now** is on by default and may download a runtime or dependencies. Turn it off to add the package only.
5. Follow progress in the package panel. If it says **Environment missing**, choose **Prepare environment**. Once the environment is ready, press **Ctrl+1** to open the apps in the library. Preparation and retries work without the original ZIP. Keep it for future repairs.

If setup cannot find a runtime, open **Settings → Environment**. Python packages use **uv** to obtain and manage Python. Node.js packages need a compatible local **Node.js** installation. Only the runtime required by your package needs to be available.

On macOS, **File → Add package…**, **File → Load development folder…** and **View → Search apps** (**⌘K**) are available only in **Library** and **Manage packages**. Search returns you to the library and requires at least one visible app.

## Run a small test {#first-run}

1. Open an app. Try one small sample first. If the app writes files, choose a separate destination and check its overwrite options.
2. Fill in the fields marked with a red asterisk. If a gear appears in the app title bar, open **Package settings** to configure any required programs or services. Save your changes.
3. Check where your data will go. Some apps contact external services. Review their settings and possible charges before submitting private content.
4. Choose the main action button or press **Ctrl+Enter**. If it offers **Install components**, review the download and install the components. Start the run once setup finishes.
5. Check **Results** and open a sample output before processing the rest of your files. Press **Ctrl+J** for the live console.

On macOS, **Run** and **View → Toggle Console** apply to the active app window. Use the **Run** menu to start or cancel its task, open **Parameter presets** or change **Package settings**. Unavailable commands are dimmed.

## Find instructions {#find-help}

In the main window, select the question mark or press **F1** to open this guide. Choose a heading on the left. Press **Ctrl+F** to search, then **F3** or **Shift+F3** to move between matches.

In an app, **F1** opens the package's own guide when available. A question mark next to a field takes you to instructions for that field. Hover over an unfamiliar icon to see its action.

On macOS, choose **Help → User guide** from any window or **Help → Current App Help** in an app that provides help.
