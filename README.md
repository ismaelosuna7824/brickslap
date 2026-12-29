<p align="center"><img src="assets/icon.png" width="128" alt="Brickslap logo: an angry flying brick"></p>
<h1 align="center">Brickslap</h1>
<p align="center"><b>Slap the bloat out of Windows.</b><br>Swap the parts of Windows you don't like for apps you do, and turn off the rest.</p>
<p align="center"><a href="https://github.com/ismaelosuna7824/brickslap/releases/latest/download/Brickslap-Setup.exe"><b>Download for Windows</b></a> · <a href="https://github.com/ismaelosuna7824/brickslap/releases">All releases</a></p>

![Brickslap with Files replacing File Explorer](docs/file-manager.png)

## What it does

- **Replace File Explorer.** Pick the app that opens your folders, answers <kbd>Win</kbd> + <kbd>E</kbd> and sits on the taskbar. [Files](https://files.community) and [Explorer++](https://explorerplusplus.com) are built in; any other `.exe` works too.
- **Replace Task Manager** with [Argus](https://github.com/Ray-lea/Argus) or [Process Explorer](https://learn.microsoft.com/en-us/sysinternals/downloads/process-explorer), or replace any other Windows program with the `.exe` you pick. If the replacement is missing or Windows is in safe mode, the original opens.
- **Replace just the taskbar** and keep the Windows desktop. [Smooth](https://github.com/fursonek/smooth) is built in. If the taskbar is still showing, Brickslap tells you what to turn on.
- **Replace Windows Search** with [Everything](https://www.voidtools.com), and turn off the indexer.
- **Replace the whole desktop** with an alternative shell such as [Cairo Shell](https://cairodesktop.com). If that app goes missing, Windows falls back to `explorer.exe`.
- **Clean up.** Turn off Widgets, telemetry and its scheduled tasks, Update sharing, background Edge, Windows AI (Recall, Copilot, Click to Do and AI in Paint, Notepad and Edge), game recording, offline maps, ads and suggestions, and File Explorer extras with one permission prompt.
- **Startup apps.** Turn off the apps that start when you sign in, for your account, without an administrator prompt.
- **Turn off services** in bulk, sorted by the memory they use. Brickslap warns you about the ones Windows needs, and tells you if Windows turns one back on.

![The Cleanup page](docs/cleanup.png)

## Everything can be undone

Brickslap saves how things were before it changes them. **Back to Windows** restores a part, and **Restore all** puts every part and startup app back.

Before Windows asks for administrator permission, Brickslap shows the exact registry values, services and scheduled tasks it will change. If another program already replaced a program, or Smooth still shows the Windows taskbar, Brickslap says so instead of claiming it worked.

It also keeps a `restore.reg` file in `%LOCALAPPDATA%\Brickslap`. Open it to go back to Windows without Brickslap, then restart. It doesn't restore scheduled tasks or the pinned taskbar icon.

The app is one 11 MB file, and nothing of it runs in the background. Your changes stay when you close it, **and when you uninstall it**, so go back to Windows first if you want them undone.

## Install

1. Download [`Brickslap-Setup.exe`](https://github.com/ismaelosuna7824/brickslap/releases/latest/download/Brickslap-Setup.exe) and run it. It installs for your user only and doesn't ask for an administrator.
2. The app isn't code-signed yet, so SmartScreen may stop it. Choose **More info → Run anyway**.

It needs 64-bit Windows 10 (2004) or later. Overriding <kbd>Win</kbd> + <kbd>E</kbd> is aimed at Windows 11.

**Updates:** when there's a new version, an **Update** button appears in the sidebar. Brickslap verifies the Ed25519 signature of the release's `SHA256SUMS.txt` with the key in [`assets/release-key.txt`](assets/release-key.txt), checks the `.exe` against that signed hash, replaces itself and reopens. You don't run the installer again.

You can verify a release yourself: download `brickslap.exe`, `Brickslap-Setup.exe`, `SHA256SUMS.txt` and `SHA256SUMS.sig` into one folder and run `node scripts/verify-release.mjs assets/release-key.txt FOLDER`.

To find updates, Brickslap asks the GitHub API for the latest release when it opens and every six hours. It sends nothing else.

## Add your own parts and apps

Each part of Windows and each replacement is a small TOML file: see [`crates/core/parts`](crates/core/parts) and [`crates/core/connectors`](crates/core/connectors). Put yours in `%LOCALAPPDATA%\Brickslap\parts` or `%LOCALAPPDATA%\Brickslap\connectors`, or open a pull request to include it for everyone.

## Build

You need [Rust](https://rustup.rs) and the Visual Studio C++ build tools.

```sh
cargo run
cargo test
```

The app is written in Rust with [GPUI](https://www.gpui.rs). Names and comments in the code are in Spanish. Issues and pull requests are welcome in English or Spanish.

**Releasing:** change `version` in [`Cargo.toml`](Cargo.toml), run `cargo check` so `Cargo.lock` follows, and push to `main`. GitHub Actions builds the installer, signs `SHA256SUMS.txt` with the `RELEASE_SIGNING_KEY` secret and publishes the release. The public key is in [`assets/release-key.txt`](assets/release-key.txt).

## License

[MIT](LICENSE)

Brickslap isn't affiliated with Microsoft.
