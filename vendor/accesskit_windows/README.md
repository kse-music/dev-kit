# AccessKit Windows adapter

This is the Windows adapter for [AccessKit](https://accesskit.dev/). It exposes an AccessKit accessibility tree through the UI Automation API.

## DevKit local patch

Based on crates.io `accesskit_windows` 0.34.0, upstream commit
`c88605b96d04431f9c3c792464a0f2f253480e94` (`platforms/windows`).
The original MIT/Apache-2.0 and Chromium notices are retained alongside this copy.

DevKit changes `ClientToScreen` failure handling to return
`UIA_E_ELEMENTNOTAVAILABLE`, propagating it through node, text and hit-test
providers. This covers an in-flight COM query whose context outlives the HWND;
returning fabricated coordinates or suppressing a panic would hide the failure.
`src/tests/window_lifetime.rs` retains a provider across real window destruction
and checks the error returned through COM.

The application keeps `gpui-kit` 0.9.1 and its dependency versions unchanged.
Remove the `[patch.crates-io]` override only after a compatible upstream version
handles destroyed-window coordinate queries, and rerun the regression:

```powershell
cargo test --manifest-path vendor/accesskit_windows/Cargo.toml --lib --target-dir target retained_provider_returns_element_not_available_after_window_destruction
```
