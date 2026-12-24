# AGENTS.md

## Project

DBD Map Overlay is a Windows Rust app for the Hens333 Dead by Daylight map pack. The picker uses egui and the overlay is a non-activating Win32 layered popup. The original project is [LucaFontanot/dbd-map-overlay](https://github.com/LucaFontanot/dbd-map-overlay). Keep the repository credit in the README and maintain asset attribution in CREDITS.md.

## Layout and behavior

- `Cargo.toml` and `Cargo.lock` are at the repository root. `build.rs` embeds `assets/app.ico` through `app.rc`.
- `src/main.rs` wires the picker, overlay, and OCR worker. Keep Status, Hotkeys, and Overlay Settings above the search and map list.
- `build.rs` embeds the map images from `maps/Hens333/<Realm>/`. The catalog uses the bundled images when no local map matches. Midwich has a `.webp` filename and GIF data, so decode by signature. `DBD_MAPS_DIR` can point directly at an optional Hens333 override pack or its parent.
- `src/overlay.rs` keeps the popup topmost without activating it. Hiding cancels any scan and retains the last map image for the next toggle.
- `src/tray.rs` redirects native window close to the notification area when Close to tray is enabled. Tray Quit and updater restart use `Wake::request_exit` to exit from either window state.
- `src/hotkeys.rs` records and saves shortcuts. Detection defaults to F8 and Hide/show overlay starts unassigned. A registration failure leaves the working binding active.
- `src/capture.rs` captures the visible map title when the game is focused. `src/detection.rs` loads the Ocrs models in a worker at startup and scans only on the detection hotkey. Match the OCR result against the Hens333 catalog.
- OCR fixtures in `tests/fixtures/` store the cropped input image and feed it directly into recognition.
- `src/updater.rs` checks this repo's stable GitHub Releases for a newer version, verifies the `dbd-map-overlay.exe` asset digest, and replaces the executable through a temporary copy after exit.
- Before building a release asset, match the package version in `Cargo.toml` and `Cargo.lock` to the GitHub release tag. The updater compares the tag with the version embedded at build time.
- Name bundled map files after the title shown in-game and place them under their realm. The catalog derives the picker name and OCR title from the filename stem.
- `src/catalog.rs` merges local and bundled maps by case-insensitive realm/name and matches normalized OCR lines against the intro map title or the Tab screen's realm followed by map title, rejecting edit-distance ties between distinct titles.
- Saving the OCR model folder cancels the current scan and reloads the worker. The picker uses revision numbers to ignore stale model status events.
- `src/preferences.rs` stores small settings in `%LOCALAPPDATA%/dbd-map-overlay-rust`. Model folder precedence is `DBD_OCR_MODELS_DIR`, the picker's saved folder, `DBD_OCR_CACHE_DIR`, then the default `ocr-models` subfolder.
- Behaviour encrypts its live `DeadByDaylight.log`. The inspected plain configuration and dynamic content manifest lack a current-map field.

## Commands

- `cargo run --locked --release` builds and launches the Windows app.
- `cargo test --locked --release` runs the tests. For OCR tests, set `DBD_OCR_MODELS_DIR` explicitly, even when reusing the default cache, and add `-- --include-ignored`.
- `cargo fmt --check` checks Rust formatting.
- Windows builds use the MSVC Rust toolchain and the Windows SDK.

## Self-Updating Rule

**AGENTS.md is the source of truth for agentic onboarding.** Every time an agent (human or AI) discovers a pattern, convention, or architectural decision that is not documented here, or corrects an outdated entry, it MUST update this file.

1. **Before starting any task**: Read `AGENTS.md` to understand the project.
2. **After completing any task**: Add useful new project knowledge under the relevant section.
3. **On discovering stale information**: Correct it immediately.
4. **Keep it concise**: Prefer one-line notes.
5. **Never remove the self-updating rule**: This clause must survive all edits.
