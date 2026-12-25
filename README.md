# XrayLens

Hold **Ctrl + left Alt** and a round lens shows what's behind the window under your cursor, live. Scroll down to go one window deeper, up to come back. Let go and it's gone.

This is a prototype for Windows 11. Build it with `cargo build --release`, run `target\release\XrayLens.exe`, and close its console window to quit.

## Covered browsers

Chromium browsers stop drawing when another window covers them completely, which would leave a frozen picture in the lens. They make an exception while Windows shows its taskbar previews, so the lens window uses the same class name (`TaskListThumbnailWnd`). Covered browsers wake up while you hold the keys and go back to sleep when you let go.

## Known limits

- **You can't click through the lens.** Clicks go to the front window as usual.
- **It uses an undocumented Windows call** (`dwmapi.dll` export 147) to clip live thumbnails to a circle. A Windows update could break it.
- **The browser trick depends on Chromium.** If Chromium changes that exception, covered browsers will freeze again. Starting the browser with `--disable-features=CalculateNativeWinOcclusion` is the fallback.
