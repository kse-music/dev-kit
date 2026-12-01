# DevKit

[English](README.md) | [简体中文](README.zh-CN.md)

DevKit is a local-first desktop workbench built with Rust and GPUI Kit. It brings developer utilities, format conversion, text editing, database management, and API testing into one application.

[Source repository](https://github.com/kse-music/dev-kit) · [Releases and downloads](https://github.com/kse-music/devkit-releases/releases)

## Features

| Module | Capabilities |
| --- | --- |
| Developer tools | JSON and HTML formatting, JWT structure inspection (parsing only), and 12 built-in Mermaid templates with SVG, PNG, JPEG, and PDF export |
| Converters | Conversion between YAML, TOML, Properties, JSON, and XML, plus Base64 and Base64URL encoding and decoding |
| Text tools | Text comparison, live Markdown preview, and PDF export |
| Databases | Connections and command execution for MySQL, MariaDB, PostgreSQL, local SQLite files, MongoDB, Redis, and Elasticsearch. Includes database object browsing, SQL table design and management, MongoDB collection and index management, JSON import and export for MongoDB, pagination, staged inserts, updates, and deletions in the UI, SQL transaction commits, and connection groups. |
| API | HTTP and HTTPS requests, environment variables, history, JSONPath and XPath assertions, project and service folders, and batch execution. Supports imports from Talend, Postman, OpenAPI, and HAR, plus Talend repository export. |
| Workbench | Home screen with tool search, dedicated workspaces, multiple tabs, draft retention and manual recovery, light and dark themes, and cancellable background tasks |
| Settings and models | Themes, Chinese and English interface options, adjustable sidebar and font size, OpenAI-compatible model registration, and local Codex and Claude Code setup |

See the [API guide (Simplified Chinese)](docs/API.md) for usage and supported import formats.

## Getting Started

The release workflow builds Windows x64 by default. Manual runs can also build Linux x64 and separate macOS packages for Intel and Apple Silicon. Windows is the primary platform for source builds and desktop testing. See the [release guide (Simplified Chinese)](docs/DEVELOPMENT.md#正式版本) for package details and publishing steps.

### Windows Prerequisites

- The Rust MSVC toolchain with Rust 2024 edition support.
- The Visual Studio Desktop development with C++ workload and Windows SDK.

DevKit builds and runs without Node.js, a browser, or a JavaScript runtime. `gpui-kit` is pinned to `0.9.1`, and `Cargo.lock` pins the resolved dependencies.

### Run from Source

```powershell
git clone https://github.com/kse-music/dev-kit.git
cd dev-kit
cargo run --release --locked
```

You can also build the executable and launch it directly.

```powershell
cargo build --release --locked
.\target\release\devkit.exe
```

To build a Windows setup executable and portable ZIP locally, see the [Windows packaging guide](docs/DEVELOPMENT.md#本地构建-windows-安装包).

Use release builds for everyday use and debug builds for development. DevKit uses system fonts. Install a Chinese font to display and export Chinese text.

## Data and Network Access

DevKit stores tool drafts, database connection settings and saved queries, API requests and history, model configurations, and workbench preferences in `workspace.sqlite3`. The database starts in the system's user configuration directory. Change its location under **Settings → Preferences → Data and storage**. Each save commits the changed records together. Saving an API request captures the current request and its output. DevKit encrypts sensitive request values and the full output at rest. On Windows, the current user's system key protects API snapshots and database connection passwords. JWT inputs and results, database query results, API cookie sessions, and private environment variable values are kept in memory for the current run.

Database operations connect to the servers you configure. API requests and URL imports contact the specified address when you initiate them. Markdown and HTML previews fetch remote images referenced in the content. The About page queries GitHub Releases when you check for updates. Other tool conversions and calculations run locally. See the [data and network access guide (Simplified Chinese)](docs/USAGE.md#数据与联网) for storage and network behavior.

## Repository Layout

```text
dev-kit/
├── assets/          # Icons, tool examples, and Mermaid templates
├── docs/            # Usage, architecture, development, and validation docs
├── examples/        # Reusable Rust validation programs
├── src/             # Application, native tools, database, and UI code
├── tests/           # Integration tests and checked-in synthetic fixtures
├── .work/           # Local scripts, logs, and validation artifacts (Git-ignored)
├── AGENTS.md        # Repository conventions for changes and temporary files
├── Cargo.toml
├── Cargo.lock
└── build.rs
```

## Development and Documentation

Run these checks during development.

```powershell
cargo fmt --check
cargo check --all-targets --locked
cargo test --all-targets --locked
```

The project guides are in Simplified Chinese.

- Tools, shortcuts, database operations, and data storage in the [User Guide](docs/USAGE.md)
- Setup, validation, database testing, temporary files, and what to commit in the [Development Guide](docs/DEVELOPMENT.md)
- Module responsibilities, dependencies, and extension boundaries in the [Architecture Guide](docs/ARCHITECTURE.md)
- Rules for changes and coding agent collaboration in the [Repository Conventions](AGENTS.md)
