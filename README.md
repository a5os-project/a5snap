<h1 align="center">
  <img src="https://raw.githubusercontent.com/a5os-project/.github/main/profile/assets/banners/a5snap.webp" width="100%" alt="a5snap">
</h1>

<p align="center">
  <a href="#annotate-a-capture">Annotate</a> ·
  <a href="#scrolling-capture">Scrolling capture</a> ·
  <a href="#desktop-integration">Desktop integration</a> ·
  <a href="#development">Development</a>
</p>

Press **Print Screen** or search for **a5snap**. The display under the pointer freezes before the selection controls appear. Drag to capture a region, click a window to capture its visible rectangle, or click empty desktop space for the whole display. A window capture includes anything covering that window.

| In the picker | Action |
| --- | --- |
| Tab or Shift+Tab, then Enter | Cycle through windows and capture the highlighted one |
| Ctrl+A | Capture the whole display, even with a maximized window |
| Ctrl+Shift+A | Edit the whole display before exporting |
| Hold Shift when releasing the mouse or pressing Enter | Edit before saving or copying |
| S, then drag | Select a scrolling area |
| Esc or Print Screen again | Cancel the selection |

The outline sits just outside the pixels you capture, including at fractional display scales. The size badge shows the capture dimensions in pixels and moves outside the selection when space allows. Shortcut hints disappear while you drag.

By default the result goes to the clipboard and a private PNG in the **Screenshots** folder under Pictures. The notification offers **Open** and **Edit**. Editing from the notification saves a new file and leaves the original intact.

**For sensitive material, hold Shift during selection** and use the solid black Redact tool before exporting. This keeps the original off disk and out of the clipboard.

## Annotate a capture

![The a5snap editor with an arrow and a rectangle marking the accent colors in Settings](https://raw.githubusercontent.com/a5os-project/a5os/main/artwork/previews/screen-capture.png)

Choose a tool in the toolbar or press its letter. The status bar shows how to use it and the size of the exported image. Hover over a tool or color to see its shortcut.

| In the editor | Action |
| --- | --- |
| A, L, R, E | Draw an arrow, line, rectangle or ellipse |
| P, H | Draw freehand or highlight |
| N | Click to place numbered steps |
| T | Type a label, then click the image to place it. Enter leaves the text field |
| X | Drag to cover an area in solid black |
| C | Drag to crop. The shaded area will be removed |
| 1 through 6 | Choose red, yellow, green, blue, white or black |
| Ctrl+Z, Ctrl+Shift+Z | Undo or redo, including crops |
| Enter, Ctrl+C, Ctrl+S | Save and copy, copy only or save only from the canvas |
| Esc | Cancel the current drag, or discard the edit when idle |

## Scrolling capture

For a long page, select just the scrolling content. Leave space above or below for the controls. Scroll down slowly with plenty of overlap, then select **Done** or press Print Screen to review the result. Choose **Cancel** to discard it. Sticky headers, animation, repeated patterns or large jumps can prevent a match. Check the preview before exporting. Capture stops after two minutes and stitching is limited to 32,000 rows or 192 MiB of pixels.

## Desktop integration

The interaction follows [Omarchy’s screenshot tool](https://github.com/omacom/omasnap). The A5OS implementation uses Rust, GTK 4 and Cairo for selection, editing, stitching and PNG output. A GNOME Shell 51 extension obtains Wayland frames, supplies window coordinates, presents notifications and keeps the clipboard available after the picker exits. Its D-Bus method requests a visible picker. Image data travels through private pipes.

The A5OS session enables `screen-capture@a5os` by default. GNOME still handles screen recording, application portal prompts and the separate screenshot shortcuts for windows and displays. The picker follows the GNOME screenshot shortcut if you reassign it. Disable **a5snap** in Extensions to restore GNOME’s standard picker. You can enable it again there.

For scripts and custom shortcuts, use `a5snap [smart|region|windows|scroll] [--copy|--save|--edit]`. Each invocation asks for an interactive selection. Scrolling always opens the editor for review. Set `A5OS_SCREENSHOT_DIR` in the desktop session environment before signing in to override the destination.

## Development

Build with Rust, Cargo, pkg-config and GTK 4 development headers on Debian 14.

```sh
cargo fmt --check
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
cargo run --locked -- --version
```

For the packaged Wayland checks, run `./a5os build` and then `bash tests/screen-capture-default.sh` from the [A5OS checkout](https://github.com/a5os-project/a5os). A5OS retains the `a5os-screen-capture` package, desktop ID, extension UUID and old command alias for upgrades.

The a5snap package builds a small Rust library against Mutter 51 and
compiles its GObject Introspection metadata with `gi-compile-repository`.
The extension uses the same cursor-free stage readback as GNOME Shell.
The private pipe carries native ARGB32 frames to the picker and scrolling
worker. PNG compression happens at export. After upgrading from a running
session that still sends PNGs, sign out and back in to load the new extension.

To measure selection drags, use the packaged release build and a private
virtual monitor. The test reports time from Print Screen to the first picker
frame, followed by the number and spacing of updates GNOME Shell receives
during each one-second drag. The first run includes session startup costs
for the picker. These software-rendered results depend on CPU load and
do not measure physical display latency.

```sh
A5OS_CAPTURE_DRAG_TEST=1920x1080@240 bash tests/screen-capture-default.sh
A5OS_CAPTURE_DRAG_TEST=3840x2160@240 bash tests/screen-capture-default.sh
```

---

Part of [A5OS](https://github.com/a5os-project/a5os), a keyboard-first GNOME desktop on Debian 14. [Report a bug](https://github.com/a5os-project/a5os/issues/new/choose) or read [how to contribute](https://github.com/a5os-project/.github/blob/main/CONTRIBUTING.md).
