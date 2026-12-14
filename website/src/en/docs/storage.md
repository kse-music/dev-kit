# Data and privacy

## What stays on your device

DevKit stores drafts, saved connections and queries, API requests and history, model settings and preferences in `workspace.sqlite3`. The file starts in your system's user configuration directory. You can change locations under **Settings → Preferences → Data and storage**.

**The workspace contains plaintext data.** This includes JWT drafts, saved database passwords, model API keys, API request definitions, saved responses and execution history. Protect the file and backups as you would your credentials. Database query results, API cookie sessions and private environment values are kept in memory for the current run.

## When the app connects

- Formatting and conversion run locally. Markdown and HTML previews can load remote images referenced by a document.
- Database operations connect to the servers you configure. Sending a request or importing a collection from a URL contacts that destination.
- Chat2DB sends your question, conversation and relevant database metadata to the selected model. Review the model settings and schema before using it.
- The installed Windows x64 app checks GitHub Releases at startup by default. You can disable automatic checks in **Settings → About**.

For more detail, see the Chinese guides to [workspace storage](/docs/storage.md), [Chat2DB](/docs/chat2db.md) and [API history](/docs/requests.md).
