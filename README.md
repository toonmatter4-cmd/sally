# sally

Mirror an Android phone (Android 11+) live on Windows 11 in a floating overlay card **hidden in the screen-share setups we tested** (Google Meet entire-screen share verified).

No AI, no API keys, no audio, no recording. Public, free, **MIT** licence.

## Quick Start

1. Download the official **`scrcpy-win64-v5.2.zip`** from https://github.com/Genymobile/scrcpy/releases/tag/v5.2 and extract it.
   - Expected SHA-256 (`scrcpy-win64-v5.2.zip`): `f5f70ed1f7fa09577f1b6d79743623bfd52f325c5e4d3c37eec6771d8234e0fa`
   - Expected SHA-256 (`scrcpy-server`): `24c077cb675b72adfa759e9d46a561585201a999fba172e196de85c71aae7e56`
2. Download the latest **sally** Windows installer from https://github.com/toonmatter4-cmd/sally/releases/latest, install it, and launch **sally**.
3. Click **`⚙`** (or press `Ctrl+Alt+.`), paste the path to the extracted `scrcpy-v5.2` folder into **Folder path** (e.g. `C:\tools\scrcpy-win64-v5.2`), and click **Save folder**. sally remembers it on future launches.
4. On your phone: enable **Developer options** (tap *Build number* 7 times) → turn on **USB debugging** → plug in a data USB cable → tap **Allow**.
5. Click **Start** on the pill.

## Wi-Fi (Android 11+ Wireless Debugging)

1. Connect your laptop and phone to the same Wi-Fi network.
2. On your phone: **Developer options** → **Wireless debugging** → turn it on.
3. Tap **Pair device with pairing code**.
4. In sally **Settings** (`Ctrl+Alt+.`) under **Wi-Fi**, enter the **Pairing address** and 6-digit **Pairing code**, then click **Pair** (the code is cleared immediately and never logged).
5. Back on the Wireless debugging screen, copy the main IP:port into **Connect address** and click **Connect Wi-Fi**, then click **Start**.
6. If the port changes later, enter the new Connect address. Some mobile hotspots block peer-to-peer devices — use USB in that case.

## Phone Control

- **`Ctrl+Alt+D`** toggles full **Phone Control** (tap, swipe, and scroll wheel directly on the card).
- **`Ctrl+Shift+D`** only disables/restores click-through without forwarding touches to the phone.
- **Panic** (`Ctrl+Alt+B`) immediately clears both modes, hides the overlay, and disconnects.

## Default Hotkeys

| Action | Hotkey |
|---|---|
| Show / hide card | `Ctrl+Alt+V` |
| **Panic** (hide instantly, clear picture, disconnect) | `Ctrl+Alt+B` |
| Freeze / unfreeze | `Ctrl+Alt+F` |
| Flip Fast / Clear | `Ctrl+Alt+G` |
| Flip See-through / Solid | `Ctrl+Alt+T` |
| Scroll up / down | `Ctrl+Alt+I` / `Ctrl+Alt+K` |
| Disable / restore click-through | `Ctrl+Shift+D` |
| Toggle full **Phone Control** (tap, swipe, wheel) | `Ctrl+Alt+D` |
| Bigger / smaller | `Ctrl+Alt+=` / `Ctrl+Alt+-` |
| Open Settings | `Ctrl+Alt+.` |
| Quit | `Ctrl+Alt+Shift+Q` |

## Known Limits & Windows SmartScreen

- **SmartScreen warning:** sally's installer is not code-signed. Windows may show *"Windows protected your PC"* on first run. Verify the installer hash against the `SHA256SUMS.txt` attached to the [GitHub release](https://github.com/toonmatter4-cmd/sally/releases/latest) before clicking **More info → Run anyway**.
- **Capture hiding limits:** `WDA_EXCLUDEFROMCAPTURE` works only for supported capture APIs. Always say *"hidden in the screen-share setups we tested"*, never *"invisible to everyone"*. Do not rely on it for passwords or confidential material.
- **Displays:** If using a projector or second monitor, set Windows to **Extend** (never **Duplicate** — capture hiding does not work on mirrored displays).
- **Zoom:** Share Screen → Advanced → Screen capture mode → *"Advanced capture with window filtering"*.
- **Privacy:** Video stays in memory and is never saved. Pairing codes and screen content are never logged. Turn off USB/wireless debugging on your phone when you are done using sally.

## Development

```powershell
npm install
npm test
cd src-tauri
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

## Licence

MIT — see [LICENSE](LICENSE). `scrcpy-server` is Apache License 2.0 — see [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
