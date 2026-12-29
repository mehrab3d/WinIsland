# WinIsland

WinIsland puts media controls, focus timers, system indicators and a file tray at the top of your Windows desktop. Drag files onto the island to share them with nearby devices using the [LocalSend protocol](https://github.com/localsend/protocol).

**[Download WinIsland for Windows x64](https://github.com/mehrab3d/WinIsland/releases/latest/download/WinIsland-Setup.exe)** · [Release notes](https://github.com/mehrab3d/WinIsland/releases/latest)

## Install or upgrade

1. Finish any transfers. If WinIsland is running, right-click its tray icon and select **Quit WinIsland**.
2. Run `WinIsland-Setup.exe`. Setup installs for your Windows account and keeps your preferences.
3. Left-click the tray icon to open Settings. The current version appears below the app name.

If you received an older build directly from a friend, install v0.2.0 or later once to get update notifications. The download link above always points to the latest stable installer.

## Updates

WinIsland checks GitHub for a stable release about 30 seconds after launch and once a day while running. Click the Windows notification to review a new version. You can also right-click the tray icon and select **Check for updates…**. Turn off **Check automatically** there to use only manual checks.

WinIsland asks before downloading and again before closing the app and opening Setup. It compares the downloaded size and SHA-256 checksum with the release asset on GitHub. Choose **No** at the installation prompt to keep the verified installer in Downloads for later. If Windows notifications are muted, updates are still available from the tray menu.

Update checks contact GitHub over HTTPS and do not require a GitHub sign-in. The requests do not include your files, settings or nearby devices. The installer is unsigned. Only download it from this repository.

## Local file transfer

Put both devices on the same trusted network, open LocalSend on the receiving device, and drop a file on the island. Choose the destination and accept the transfer on the other device. Local file transfers and internet update checks work independently.

## Build on Windows

Use Rust and Cargo with the 2024 edition on Windows x64. The release builds with the GNU toolchain and MinGW-w64. If you use the MSVC toolchain, install the Visual Studio C++ build tools and Windows SDK. Packaging uses NSIS 3.

```powershell
cargo test --locked
cargo run --release --locked
```

To run tests and build the installer in the project root, put `makensis.exe` on PATH or pass its location using `-MakeNsis`.

```powershell
.\tools\release.ps1 -MakeNsis 'C:\Program Files (x86)\NSIS\makensis.exe'
```

## Publish an update

1. Increase the stable `x.y.z` package version in `Cargo.toml`. Run `cargo check` to update `Cargo.lock`.
2. Review the changes, commit both version files with the source, and push the release commit to `main`.
3. With GitHub CLI authenticated for this repository, run the following with the actual release notes. Use `-GitHubCommand` to specify a CLI wrapper if needed.

```powershell
.\tools\release.ps1 -Publish -Notes 'Describe the changes in this version.'
```

The script tests the code, builds the installer and publishes it as `WinIsland-Setup.exe` on a stable `vX.Y.Z` release. Keep this asset name so older installations can find it. To check the public release against the installer you just built, run `cargo test --locked live_release -- --ignored`.
