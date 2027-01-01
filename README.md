# WinIsland

WinIsland puts media controls, focus timers, system indicators and a file tray at the top of your Windows desktop. Pair the optional Android app to send files in either direction over Wi-Fi.

**[Windows x64 installer](https://github.com/mehrab3d/WinIsland/releases/latest/download/WinIsland-Setup.exe)** · **[Android 10+ APK](https://github.com/mehrab3d/WinIsland/releases/latest/download/WinIsland-Receiver.apk)** · [Release notes](https://github.com/mehrab3d/WinIsland/releases/latest)

## Install or upgrade

1. Finish any transfers and quit any running WinIsland or Companion from its system tray menu.
2. Run `WinIsland-Setup.exe`. It installs for your Windows account. Click the tray icon to open Settings.
3. Install `WinIsland-Receiver.apk` over your existing Android app to keep your pairing. Direct sharing from Android requires **v0.3.2 or later on both devices**.

Turn on **Launch at login** once to start the island automatically. Setup preserves that choice on upgrade. WinIsland uses a per-user sign-in task with no added delay and keeps a Windows startup entry as a fallback. Quitting from the system tray stops the app until you open it again or sign in again.

Setup prefers your existing Companion settings and PC identity. If you used the older LocalSend edition, your preferences carry over and you'll need to pair the phone before sending. You can still use Receive on Windows with a compatible [LocalSend](https://github.com/localsend/protocol) sender.

## Choose the idle display

In **Settings → Appearance**, choose **Top edge radius** to adjust the curves where the island meets the screen. Choose **0 px** for square corners or **10 px** for the original shape. The floating pill uses the separate **Corner radius** setting.

Under **Settings → Appearance → Idle display**, choose **Eyes**, **Clock & battery** or **Both**. Both centers the eyes between the clock on the left and the battery on the right. The island reserves enough width for the selected layout and hides the battery when Windows has no reading.

The eyes follow your cursor and return to their idle animation after five seconds without movement. With **Click or pull** selected, sweep the pointer back and forth across the eyes three times or move onto the island three times in quick succession. The eyes squint and bob as the cheeks turn pink. Reduced motion turns off these animations.

## Quick Folders

Expand the island and click the folder icon next to the timer. Use **+** at the right end of the lower pill to pin a folder. Click a shortcut to open it in File Explorer. Use the arrows or scroll over the pill to see more shortcuts.

Right-click a shortcut or press **Delete** while it has keyboard focus to unpin it. The files stay in place. Turning off **Settings → Features → Quick Folders** hides the shortcut and keeps your pins for later.

## Drag a download or shared file

On Windows, drag the filename on a completed download or transfer into File Explorer or another app to copy it. Dragging a group copies all the files together. The originals stay where they were saved.

Use **Open** for a single PDF, TXT, PNG, JPG or JPEG and **Show** to locate a file in Explorer. Drag the filename to copy it. For batches, drag all files together or use **Show**. Download alerts respect the **Show Open file action** setting.

Share a standalone HTTP or HTTPS link from Android to see **Open** and **Copy** on the PC. Links wait for your click. Other shared text is saved as a text file.

Click the island after a drop to reopen the horizontal tray. Use a mouse wheel or a two-finger touchpad scroll over the files to pan sideways. Drag one tile to copy it, or drag the **File tray** heading to copy all files, including those offscreen. Click **×** to remove a tile from the tray. **Send** stages the tray for phone transfer. Choose the phone to confirm.

Click the title or artist in the expanded media controls to bring the player window forward. For browsers, WinIsland prefers a matching window title. A background tab may need to be selected manually.

## Keep a browser image in the file tray

Drag the picture itself onto **File tray** on the right side of the island. When the browser provides image data, WinIsland keeps a temporary image file that you can drag into File Explorer. Copy it out before clearing the tray, letting the item expire or quitting. The tray accepts images up to 40 MiB. If the browser only shares a link, WinIsland keeps the link when text drops are enabled.

## Connect a phone

1. Connect both devices to the same trusted Wi-Fi network. On Windows open **Settings → Phone connection → Show QR**. You can also choose **Pair phone** in the tray menu or Start menu, or use `Pair phone.cmd` in the installation folder.
2. **Download APK** opens the latest GitHub download in your phone camera. Skip this code if you have the current app.
3. **Pair phone** works with **Scan QR code** inside the Android app. Compare the code on both screens, then tap **Pair and receive**. You can also enter the 16 characters manually and tap **Start receiving**.
4. Keep the QR window open until Windows asks for confirmation. Check that the **Island XXXXXX** name matches your phone, then confirm.

### Send files

- **Phone to PC** — Select one or more files in another Android app, choose **Share → WinIsland**, check the PC name and tap **Send**. You can also use **Send files to PC** inside WinIsland. LocalSend is optional.
- **PC to phone** — Drop files onto **Send** on the left and choose your paired phone.

Each device saves to **Downloads/WinIsland** by default. Choose a different folder on the device receiving the files.

- **Windows** — Open **Settings → Phone connection → Save received files to → Choose folder**. This applies to automatic phone shares and manual Receive sessions. The Downloads watch folder stays separate.
- **Android** — In the paired app, tap **Saves to → Choose folder**, select a writable folder and confirm access. Use **Open folder** to browse it. If Android no longer grants access, choose the folder again.

Use the restore option on either device to return to its default. Existing files stay in place and a transfer already in progress keeps its original folder.

Keep WinIsland running on the PC with File tray and Wi-Fi transfers enabled. **Settings → Phone connection → Auto-receive from paired phone** is on by default. Only the paired phone can send this way. The separate **Receive** action for LocalSend senders still asks for approval.

Tap the **WinIsland** Quick Settings tile to pause or resume receiving. **Off · Paused** means the receiver is stopped. **On · No Wi-Fi** means it will reconnect when Wi-Fi returns. Wait for **On · Ready** before sending. You can also pause from the notification or the app.

If transfers only arrive while the app is open, tap **Allow background use** in WinIsland and confirm the optional Android prompt. If you see **Open app settings**, check **Battery** and allow unrestricted background use. This can increase battery use. Turn on **Resume after restart** if you want receiving to resume after a reboot. Pausing still keeps it off.

To change PCs, use **Forget PC** on the phone. To remove the phone from Windows, use **Disconnect** in Phone connection.

Pairing uses local network discovery and certificate verification. The phone accepts one PC at a time. If it doesn't appear, check that it says **Ready to receive**, both devices are on the same private IPv4 subnet and the network allows multicast. Guest Wi-Fi may isolate devices. The Android receiver uses UDP 53317 for discovery and TCP 53318 for HTTPS. Direct shares to Windows use UDP and TCP 53319. Keep these ports local to your network.

## Updates

Both apps can check GitHub daily. Downloads and installation require your approval. Files and pairing details stay on your devices. Local transfers work without an internet connection.

- **Windows** — Starting with v0.3.3, a new release opens an **Update WinIsland?** window. It stays open until you choose **Later** or **Update**. The separate pill below the notch fades after 15 seconds. Clicking **×** dismisses only the pill. **Later** keeps the download in the system tray menu. **Update** downloads and verifies the installer, then asks before opening Setup. Setup is unsigned and Windows may show a warning.
- **Earlier Windows versions** — Click the update notification or right-click the WinIsland tray icon and choose **Check for updates** or **Download WinIsland**. The automatic window will appear for future releases once you have v0.3.3. Use **Check automatically** in the tray menu to turn background checks on or off.
- **Android** — Automatic checks run daily and when you open the app or use Share at least six hours after the last successful check. With notifications allowed, a new version triggers an **Update available** notification. Opening WinIsland also shows **Update** and **Later**. You can still tap **Review update** at the top after choosing **Later**. Scroll down for **Check for updates** or **Check automatically for updates**. Android may ask you to allow installations from WinIsland. You can turn this permission off after updating. The release APK has debugging disabled and retains the original development signing certificate for in-place upgrades.

Download only from this repository. Both updaters check the file size and SHA-256 digest published by GitHub. Android also checks the app ID, version and signer before offering installation.

To try the pill, keep the notch visible and run `WinIsland.exe --preview-update` from the installation folder. For a local release build, double-click `Preview update.cmd` in the repository. The pill says **Preview** in place of a version number. Clicking it opens the running app's normal update check. No test release is published.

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
