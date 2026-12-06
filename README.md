# Sift

A small, fast, quiet web browser for Windows written in Rust (`tao` + `wry` + WebView2), designed for calm focus, low memory usage, and customizable layouts.

![Sift Browser](assets/screenshot.png)

## Highlights

- **Tiny native binary (~4.7 MB):** Uses Windows' built-in WebView2 runtime with zero bundled Chromium copy, zero telemetry, and instant startup.
- **4 Tab Layouts & Window Controls:** Switch anytime between **Left**, **Right**, **Top strip**, and **Icons-only** rails, with your choice of **Mac** traffic lights or classic **Windows** caption buttons over Windows 11 Mica glass.
- **Low Memory Footprint:** Lazy restored tabs, automatic tab sleeping, live concurrent tab capping, and working-set trimming keep idle memory low while preserving smooth 60 fps hardware-accelerated video (`GpuMode::Low` default).
- **Focus Tools Built In:**
  - **Command Bar (`Ctrl+K` / `Ctrl+T`):** Instant navigation with live search suggestions and real favicons.
  - **Link Peek (`Shift+Click`):** Preview links without leaving your current tab.
  - **Split View (`Alt+Click` / `Ctrl+Alt+N`):** Side-by-side browsing with a draggable divider.
  - **Reader Mode (`Ctrl+Shift+R`) & Dusk (`Ctrl+Shift+D`):** Distraction-free reading and per-site auto-darkening.
- **Pre-Network Shield & Curtain:** Native Rust ad/tracker blocking (including YouTube & SoundCloud ad filtering + custom filter rules), `Sec-GPC: 1`, click-ID stripping, and `Ctrl+Shift+H` persistent element hiding.
- **Inline 12-Section Settings (`Ctrl+,`):** Searchable, scroll-preserving workspace settings plus local-first DPAPI-encrypted password vault and JSON state in `%LOCALAPPDATA%\Sift\`.

## Download

Grab the latest standalone `sift.exe` from the [GitHub Releases](../../releases) page — no installer required.

## Build from Source

Requires Rust (`edition = "2024"`) and Microsoft Edge WebView2 Runtime on Windows 10/11:

```powershell
cargo test
cargo build --release
.\target\release\sift.exe
```

## License

MIT — inspired by [driceroland/Search](https://github.com/driceroland/Search).
