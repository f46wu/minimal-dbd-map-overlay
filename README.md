# minimal-dbd-map-overlay

A simple Rust program for Windows that displays a Hens333 map in a click-through overlay while you play Dead by Daylight. Choose a map from the picker or use a hotkey to read the map title at the start of a trial or from the in-game Tab screen.

Based on [LucaFontanot's original DBD Map Overlay repository](https://github.com/LucaFontanot/dbd-map-overlay). The map artwork is by Hens333. See [Credits](CREDITS.md) for attribution.

## Windows support

The release executable is Windows-only and targets 64-bit Intel and AMD PCs (x86-64).

- **Windows 10 22H2:** Tested.
- **Windows 11:** Expected to work with the same executable. It has yet to be tested on Windows 11.

## Build and run

Install stable Rust with the Windows MSVC toolchain and Visual Studio Build Tools with the **Desktop development with C++** workload and Windows SDK. From the repository root, run:

```powershell
cargo run --locked --release
```

The executable is `target/release/dbd-map-overlay.exe`. It includes the Hens333 map pack, so you can run it by itself. To override or add Hens333 maps, set `DBD_MAPS_DIR` to your pack or place it beside the executable as `maps/Hens333`.

## Use the overlay

- **Status** shows whether OCR is ready and lets you choose the model folder.
- **Hotkeys** lets you click a shortcut and press the key or combination you want. **Detect map** defaults to **F8**. **Hide/show overlay** starts unassigned and brings the last map back without another scan.
- **Overlay Settings** lets you preview the overlay before launching the game and adjust width, opacity, and position.
- **Map search** is at the bottom. Click a result to show that map.

Enable **Close to tray** under **Status** to hide the picker in the Windows notification area when you close its window. The overlay and hotkeys keep running. Click the tray icon to reopen the picker, or right-click it and choose **Quit** to exit the app. The **Minimize** button minimizes to the taskbar.

For OCR, run Dead by Daylight in borderless windowed mode. With the game focused, press your detection hotkey as the map title appears. You can also open the Tab screen during the trial and press the same hotkey while the map name is visible. The overlay displays **Detecting map…** until it finds a match or the scan ends. English game titles are recommended.

## Updates

In **Status**, click **Check for updates**, then **Update and restart** when a newer version is available. Keep the executable in a folder you can write to. The app verifies the download against the SHA-256 digest from GitHub Releases before replacing the executable.

To publish an update, bump the package version and build with `cargo build --locked --release`. Publish a stable release on this repository with the matching `vMAJOR.MINOR.PATCH` tag and attach the executable as `dbd-map-overlay.exe`.

## OCR models

The app downloads the [Ocrs models](https://github.com/robertknight/ocrs-models) at startup into `%LOCALAPPDATA%\dbd-map-overlay-rust\ocr-models`. Capture and recognition run locally when you press the detection hotkey.

To change the cache, enter an absolute path under **Status** and click **Save folder**. `DBD_OCR_CACHE_DIR` can supply a default before you save a folder in the picker. For offline use, set `DBD_OCR_MODELS_DIR` to a directory containing `text-detection.onnx` and `text-recognition.onnx`. The offline override takes precedence over the saved folder.

## Tests

```powershell
cargo test --locked --release
```

Set `DBD_OCR_MODELS_DIR` to a populated model folder and add `-- --include-ignored` to run the OCR fixture and model startup tests.
