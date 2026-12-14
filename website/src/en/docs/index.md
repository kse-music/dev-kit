# Getting started

Open [GitHub Releases](https://github.com/kse-music/dev-kit/releases) and expand **Assets** for the version you want. Windows x64 is built by default. Linux and macOS packages are available on selected releases.

| Platform | Installation |
| --- | --- |
| Windows x64 | Run the `-setup.exe` installer or extract the portable ZIP and open `devkit.exe`. |
| macOS | Choose Apple Silicon or Intel. Open the DMG and drag DevKit into Applications, or extract the app ZIP. The app is ad hoc signed and has not been notarized by Apple. |
| Linux x64 | Choose the DEB, AppImage or `tar.gz` package. DevKit requires a desktop environment and Vulkan drivers. The build targets Ubuntu 24.04. |

To switch to English, open the gear icon and choose **偏好设置 → 界面与外观 → English**.

## Format a JSON document {#tools}

Choose **JSON Formatter** on the start page and paste the sample into the left pane. Change `true` to `false` to see the preview update. Press `Ctrl+Enter` to run immediately.

```json
{"tool":"DevKit","options":{"preview":true}}
```

The toolbox also handles JWT inspection without signature verification, Mermaid diagrams, configuration conversion, Base64, text comparison and Markdown previews.

## Browse a database {#database}

Open the database icon, right-click the empty connection list and create a connection. For a local trial, choose SQLite and open a disposable sample file. Expand the connection, select a table and inspect the rows. Review any staged edits before submitting them.

## Test an API {#api}

Choose the API icon and create a project. Use the project menu to add a request. Enter a test URL you control, choose the method and send the request. Inspect the response headers and body, then add a status or JSONPath assertion. Saving a request includes the current output.

## Updates and storage

The installed Windows x64 app checks for releases at startup by default. Use Settings to control update checks. Portable and other builds use manual downloads. If upgrading from v0.8.1 or earlier, download v0.9.0 or later manually from [this repository](https://github.com/kse-music/dev-kit/releases).

Read [Data and privacy](./storage.md) before saving sensitive data. The [complete user guide](/docs/) and [API reference](/docs/requests.md) are in Simplified Chinese.
