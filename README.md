<div align="center">

# XrayLens

**See through your windows. Hold two keys and whatever is behind shows up live, in a round lens around your cursor.**

[![Release](https://img.shields.io/github/v/release/Dszae/XrayLens)](https://github.com/Dszae/XrayLens/releases/latest)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue)](LICENSE)

[**Download XrayLens.exe**](https://github.com/Dszae/XrayLens/releases/latest/download/XrayLens.exe) (270 KB, Windows 11)

<img src="docs/demo.gif" width="820" alt="A round lens moves over a code editor and shows a video playing in the window behind it. Scrolling switches the lens to a spreadsheet one window further back.">

</div>

You're writing code and the tutorial is buried under your editor. Or you need one number from a spreadsheet two windows back. Hold the keys, look, let go. Nothing gets moved, resized or brought to the front.

## How to use it

| Do this | To |
|---|---|
| Hold **Ctrl + left Alt** | Open the lens at your cursor |
| Move the mouse | Look around |
| **Scroll down** | Go one window deeper, all the way to the desktop |
| **Scroll up** | Come back |
| Let go | Close the lens |

There's no installer and no account, and it never connects to the internet. Put the exe in a folder you'll keep and open it. A blue ring appears next to the clock (Windows may tuck it behind the **^** arrow).

XrayLens starts with Windows from then on. To stop that, right-click the ring and untick **Start with Windows**. **Quit** is in the same menu. To remove XrayLens, untick that option, quit and delete the exe.

The exe isn't code-signed, so Windows SmartScreen may warn you. Choose **More info**, then **Run anyway**, or [build it yourself](#build-it-yourself).

## How it works

The lens is in [`src/main.rs`](src/main.rs), under 300 lines of Rust, and the tray icon is in [`src/tray.rs`](src/tray.rs). Three parts took some digging:

- **The picture is live.** Windows already keeps an up-to-date image of every open window, and DWM thumbnails can show it. XrayLens places one for each window behind the front one, exactly where the real window is, so there are no screenshots involved.
- **The lens is round.** Normal thumbnails ignore `SetWindowRgn`, so you can't cut them to a circle. XrayLens gets them as DirectComposition visuals through an undocumented `dwmapi.dll` function (export 147) and puts a round clip on top.
- **Covered browsers wake up.** Chromium stops drawing a window that's completely covered, which would leave a frozen frame in the lens. It makes an exception while Windows shows its taskbar previews, so the lens window uses the same class name, `TaskListThumbnailWnd`. In Brave, a covered animation went from 0 to about 155 frames per second when the lens opened, and back to 0 when it closed.

## Known limits

This is an early version, tested on one Windows 11 PC with one screen.

- You can't click through the lens yet. Clicks go to the front window as usual.
- Several monitors, games and Firefox are untested. [Tell me how it goes](https://github.com/Dszae/XrayLens/issues).
- The shortcut and the lens size are fixed for now. Both are easy to change in `src/main.rs`.
- The round clip and the browser trick depend on how Windows and Chromium work today, so an update could break either one. If covered browsers freeze, start the browser with `--disable-features=CalculateNativeWinOcclusion`.

## Build it yourself

You need [Rust](https://rustup.rs).

```powershell
git clone https://github.com/Dszae/XrayLens
cd XrayLens
cargo build --release
```

The exe ends up in `target\release\XrayLens.exe`. `cargo test` checks the logic that picks which window to show.

## License

[MIT](LICENSE)
