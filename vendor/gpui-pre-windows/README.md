# DevKit Windows lifetime patch

This copy comes from crates.io `gpui-pre-windows` 0.3.12, with its Apache-2.0
license retained. The package records Zed revision
`d2a4fb6ded7c470be25d1541281da3882495b65b` as its snapshot base.

The patch changes `src/window.rs`, `src/events.rs`, `src/platform.rs` and
`src/direct_manipulation.rs`:

- Release the accessibility adapter, gesture manager and registered drop target
  while HWND is valid, for both native and programmatic closure.
- Clear focus and visibility callbacks before teardown so queued notifications
  cannot target a removed GPUI window.
- Track native destruction and skip a second hide/destroy operation from Drop.
- Make gesture shutdown idempotent, including its later Rust destructor.
- Synchronize VSync invalidation with window teardown. Stop drawing before HWND
  destruction, including the interval before the queued platform close message.
  Keep logging unexpected invalidation failures while the window is alive.

`cargo test -p gpui-pre-windows --lib --locked frame_invalidation_skips_destroyed_window`
checks a real HWND destroyed before a queued worker invalidation; an unguarded
Win32 invalidation fails while the lifecycle-aware path completes without calling it.

The application retains its existing close guard, including native confirmation
for unsubmitted database edits. Errors from actual native cleanup still propagate
through the framework's logger.

Keep this override and the companion AccessKit override until compatible upstream
versions cover both resource teardown and in-flight accessibility queries. Recheck
Release closure through Alt+F4, the title-bar close button and confirmed database
discard using `examples/native_dialog_qa.rs` with an isolated workspace.
