<p align="center"><img src="icon/red.png" width="128" alt="Red logo"></p>
<h1 align="center">Red</h1>
<p align="center">A small desktop app for Claude Code, written in Rust. No Electron and no built-in browser.</p>

> Red is unofficial. It is not made, endorsed or supported by Anthropic. Claude is a trademark of Anthropic, PBC.

## What it does

- **Chats:** search, resume and start Claude Code chats.
- **Access:** choose how much Claude may do: Off, Ask first (with Allow and Deny buttons) or Full control. Full control runs most steps without asking, so use it with care.
- **Activity:** see Claude's thinking summaries, steps and pictures live.
- **Console:** see every command Claude runs and what it printed.
- **Usage:** daily graphs, pie charts and tables of the tokens you used.
- **Web:** a 3D map of your chats and projects. Left drag turns it, right drag moves it, scroll zooms. Click a ball to see what it is.

## Install

You need [Claude Code](https://code.claude.com/docs) installed and signed in. Red uses it for everything and never asks for your password.

Download the latest version from [Releases](https://github.com/Poler2334567/red/releases/latest). The apps have no paid signing certificate, so your computer warns you the first time. If you would rather not trust a download, build Red yourself, as described below.

### Mac (Intel and Apple Silicon)

1. Unzip `Red-macos-universal.zip` and move `Red.app` to Applications.
2. Open it once and let macOS block it.
3. Open the Privacy & Security settings (on macOS 12: Security & Privacy, General) and choose **Open Anyway**.

Tested by hand on macOS 12 on an Intel Mac.

### Windows (experimental)

1. Unzip `Red-windows-x64.zip` and put `red.exe` in a folder where it can stay.
2. Open it. If SmartScreen appears, choose **More info**, then **Run anyway**.

The Windows version is built and tested automatically, but nobody has tried its window or a real chat by hand yet. Pressing Stop ends Claude at once there, so the last reply may be cut off. Please [report problems](https://github.com/Poler2334567/red/issues).

## Add your normal Claude chats (optional)

Claude Code chats show up by themselves. Chats from claude.ai can be added to the Web view in two ways. Red keeps only the names of chats and projects, never the messages.

- **Red Sync,** a Chrome extension:
  1. Download and unzip `red-sync-extension.zip` from Releases, or use the `extension` folder of this repo.
  2. Open Red once, so Chrome can find it. Do this again if you move Red.
  3. In `chrome://extensions`, turn on Developer mode, choose **Load unpacked** and pick the folder.

  It syncs while claude.ai is open, at most every 10 minutes, or when you click its button. It uses undocumented claude.ai addresses, so a change to the site can break it.
- **Export:** on claude.ai, open Settings, Privacy, Export data. Drop the .zip you get on Red's window.

## Privacy

Red has no tracking and makes no network requests of its own. Your messages go to Anthropic through Claude Code, as they do in a terminal. Red reads the chats Claude Code saves in `~/.claude/projects`, and does not change them.

Red writes these files:

| | Mac | Windows |
|---|---|---|
| Chat names from claude.ai | `~/Library/Application Support/Red` | `%APPDATA%\Red` |
| Red Sync connection | `local.red.json` in Chrome's `NativeMessagingHosts` folder | `%APPDATA%\Red\local.red.json` and the registry key `HKCU\Software\Google\Chrome\NativeMessagingHosts\local.red` |

To uninstall Red, delete the app and the items above.

## Build it yourself

You need [Git](https://git-scm.com) and [Rust](https://rustup.rs) 1.95 or newer.

### Mac

Install Apple's Command Line Tools with `xcode-select --install`, then:

```sh
git clone https://github.com/Poler2334567/red.git
cd red
./install.sh
```

This puts `Red.app` in `~/Applications`. Build files go to `~/Library/Caches/red-build` and are safe to delete.

### Windows

Install the [Visual Studio Build Tools](https://visualstudio.microsoft.com/visual-cpp-build-tools/) with **Desktop development with C++**, then:

```powershell
git clone https://github.com/Poler2334567/red.git
cd red
cargo build --release
```

The app is `target\release\red.exe`.

### Linux

Not supported yet.

## Development

- `cargo test` runs the offline tests.
- `ANTHROPIC_MODEL=sonnet cargo test live -- --ignored` also tests against real Claude, which uses tokens. These tests expect a Mac.
- `python3 -I icon/draw.py` redraws the logo.
- Code that differs between Mac and Windows is in `src/os.rs`.

## License

[MIT](LICENSE)
