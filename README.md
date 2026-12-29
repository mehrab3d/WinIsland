# WinIsland

WinIsland puts media controls, focus timers, system indicators and a file tray at the top of your Windows desktop. You can use the island without a phone. Pair the optional Android app to send files from the island to your phone.

**[Windows x64 installer](https://github.com/mehrab3d/WinIsland/releases/latest/download/WinIsland-Setup.exe)** · **[Android 10+ APK](https://github.com/mehrab3d/WinIsland/releases/latest/download/WinIsland-Receiver.apk)** · [Release notes](https://github.com/mehrab3d/WinIsland/releases/latest)

## Install or upgrade

1. Finish any transfers and quit any running WinIsland or Companion from its system tray menu.
2. Run `WinIsland-Setup.exe`. It installs for your Windows account. Click the tray icon to open Settings.
3. If you already have the original Android receiver, install `WinIsland-Receiver.apk` over it once to enable update checks. Keep the original app installed to preserve your pairing.

Setup prefers your existing Companion settings and PC identity. If you used the older LocalSend edition, your preferences carry over and you'll need to pair the phone before sending. You can still use Receive on Windows with a compatible [LocalSend](https://github.com/localsend/protocol) sender.

## Connect a phone

1. Connect both devices to the same trusted Wi-Fi network. On Windows open **Settings → Phone connection → Show QR**. You can also choose **Pair phone** in the tray menu or Start menu, or use `Pair phone.cmd` in the installation folder.
2. **Download APK** opens the latest GitHub download in your phone camera. Skip this code if you have the current app.
3. **Pair phone** works with **Scan QR code** inside the Android app. Compare the code on both screens, then tap **Pair and receive**. You can also enter the 16 characters manually and tap **Start receiving**.
4. Keep the QR window open until Windows asks for confirmation. Check that the **Island XXXXXX** name matches your phone, then confirm.
5. Drop files onto **Send** and choose your paired phone. Android saves files automatically to **Downloads/WinIsland**. Dropping onto **File tray** keeps items on your PC. If you try to send before pairing, click the prompt to open Phone connection.

Tap the **WinIsland** Quick Settings tile to pause or resume receiving. **Off · Paused** means the receiver is stopped. **On · No Wi-Fi** means it will reconnect when Wi-Fi returns. Wait for **On · Ready** before sending. You can also pause from the notification or the app.

If transfers only arrive while the app is open, tap **Allow background use** in WinIsland and confirm the optional Android prompt. If you see **Open app settings**, check **Battery** and allow unrestricted background use. This can increase battery use. Turn on **Resume after restart** if you want receiving to resume after a reboot. Pausing still keeps it off.

To change PCs, use **Forget PC** on the phone. To remove the phone from Windows, use **Disconnect** in Phone connection.

Pairing uses local network discovery and certificate verification. The phone accepts one PC at a time. If it doesn't appear, check that it says **Ready to receive**, both devices are on the same private IPv4 subnet and the network allows multicast. Guest Wi-Fi may isolate devices. Discovery uses UDP 53317 and the receiver uses HTTPS on TCP 53318. Keep these ports local to your network.

## Updates

Both apps can check GitHub daily. Downloads and installation require your approval. Files and pairing details stay on your devices. Local transfers work without an internet connection.

- **Windows** — click an update notification or choose **Check for updates** from the tray. Use **Check automatically** to turn background checks on or off. Setup is unsigned and Windows may show a warning.
- **Android** — scroll down to **Check for updates** or **Check daily for updates**. Android may ask you to allow installations from WinIsland. You can turn this permission off after updating. The release APK has debugging disabled and retains the original development signing certificate for in-place upgrades.

Download only from this repository. Both updaters check the file size and SHA-256 digest published by GitHub. Android also checks the app ID, version and signer before offering installation.

To preview a Windows update notification, keep WinIsland running and run `WinIsland.exe --preview-update` from the installation folder. For a local release build, double-click `Preview update.cmd` in the repository. The preview uses the running app's tray icon. Clicking it checks for real updates. Windows notification settings and Do Not Disturb still apply.

## Build

Use Rust 2024 on Windows x64, a matching native toolchain and NSIS 3. The Android project uses the Gradle wrapper, Android SDK 36 and Android Studio's Java runtime. You can set `ANDROID_HOME` and `JAVA_HOME` to use other installation paths.

```powershell
cargo test --locked
.\tools\release.ps1 -MakeNsis 'C:\Program Files (x86)\NSIS\makensis.exe'
Push-Location android
.\gradlew.bat testDebugUnitTest lintRelease assembleRelease
Pop-Location
```

Local Android builds use your machine's development signing key. Only builds signed with the original certificate can update the published app.

## Publish a release

1. Set the same stable `x.y.z` version in `Cargo.toml` and `android/app/build.gradle.kts`. Run `cargo check` to refresh `Cargo.lock`. Android versions use up to three digits each for the minor and patch numbers.
2. Run `.\tools\release.ps1 -WithAndroid` with NSIS on PATH to test and package both files. The script checks the APK's package ID, version, debugging status and original signing certificate. Keep all keys outside the repository.
3. Review and commit the changes, then push the release commit to `main`. Run `.\tools\release.ps1 -Publish -Notes 'Describe the changes in this version.'` with GitHub CLI authenticated for the repository. You can provide a CLI wrapper with `-GitHubCommand`.
4. Keep both asset names on every stable release so the QR code and updaters continue to work. Check the published installer with `cargo test --locked live_release -- --ignored`.
