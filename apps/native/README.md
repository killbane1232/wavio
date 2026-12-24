# Rustio

Rustio is a native Rust music player for Android with a macOS preview. It shares translations and artwork with the [original Wavio client](../mobile), which remains the reference for features and design. See the [release guide](RELEASE.md) for the GitHub Actions workflows, signing credentials and publishing version tags.

## Releases and updates

Download `Rustio-<version>-android.apk` and, when included, `Rustio-<version>-macos-arm64.zip` from [GitHub Releases](https://github.com/killbane1232/wavio/releases). The Android app and the macOS preview display the installed version and release repository under **Settings → Updates**. Tagged builds use the release version. Local builds default to the version in [Cargo.toml](Cargo.toml).

Select **Check for updates** to check the latest stable release. Optional automatic checks run while Rustio is open, once a day after a successful check or after an hour if a request fails. Rustio verifies the release manifest signature and compares the published file size and SHA-256 digest with the manifest.

Starting with Rustio 1.6.4 on Android, select **Update** to download the APK in the app. Rustio checks the downloaded bytes against the signed manifest and opens the Android installer. If prompted, allow installs from Rustio, return to the app and confirm the update. Rustio deletes its cached APK after installation. Versions up to 1.6.3 still download through the browser. The macOS preview opens the ZIP in the browser.

## Run on macOS

Use a current stable Rust toolchain with the macOS command line developer tools. Run these commands from the repository root.

```sh
cargo test --locked --manifest-path apps/native/Cargo.toml
cargo run --locked --manifest-path apps/native/Cargo.toml
```

The desktop preview opens in a resizable phone-sized window and uses AVPlayer. Select **My library** and a folder, or sign in with a server you control. Playback of authenticated WebDAV files on macOS requires downloading them first. There is no audio engine for Linux or Windows.

On first launch, Rustio reuses the previous Rust preview's data directory if one exists. Saved accounts, preferences and downloaded files stay in place. New installs use the Rustio data directory.

With Bun installed the equivalent shortcuts are `bun run native:test`, `bun run native:preview` and `bun run native:lint`. The latter runs rustfmt and Clippy with warnings treated as errors.

## Android development build

Use the [Android Gradle Plugin 9.2 toolchain](https://developer.android.com/build/releases/agp-9-2-0-release-notes) with JDK 17, Gradle 9.4.1, Android SDK platform 37 and the Android NDK. Set `ANDROID_HOME` to the SDK and `ANDROID_NDK_HOME` to an installed NDK directory. Start with an arm64 device running Android 8 or later.

```sh
rustup target add aarch64-linux-android
cargo install cargo-ndk --locked
gradle -p apps/native/android :app:assembleDebug
```

Alternatively, after the root `bun install`, use `bun run native:android` for the last command. This reuses the repository's Gradle launcher. The Android project itself does not run Expo prebuild or Metro.

The Gradle variant task runs Cargo for the selected ABIs and packages `librustio.so`. For an x86-64 emulator install the `x86_64-linux-android` Rust target and pass `-PrustioAbis=x86_64` to Gradle. The expected debug artifact is `apps/native/android/app/build/outputs/apk/debug/app-debug.apk`.

```sh
adb install -r apps/native/android/app/build/outputs/apk/debug/app-debug.apk
adb shell am start -n io.github.killbane1232.rustio.dev/io.github.killbane1232.rustio.RustioActivity
```

| Variant | Android application ID | Signing |
| --- | --- | --- |
| Debug | `io.github.killbane1232.rustio.dev` | Gradle debug key |
| Release | `io.github.killbane1232.rustio` | Gradle produces an unsigned APK. The [release workflow](RELEASE.md) signs it separately. |

These application IDs allow Rustio to coexist with Wavio and earlier Android previews. Sign in again on your first Rustio install. Android keeps the old app's private data separate. Subsequent Rustio releases use the same release ID and signing key to update in place.

## Implementation

| Area | Current implementation |
| --- | --- |
| Interface | Rust with egui and eframe, drawing with OpenGL ES on Android. Home, search, library, album and artist pages, playlists, settings, mini player, full player and queue. The client shares Wavio's translation files and SVGs at compile time. |
| Sources | Navidrome and OpenSubsonic via Subsonic APIs, Jellyfin, a local folder and WebDAV. Scanning reads tags and covers. Catalog and file requests use worker threads. |
| Playback | Rust queue and transport state, shuffle per source, repeat, sleep timer, speed, bookmarks, lyrics and offline files. Android uses a Kotlin NativeActivity and Media3 service for platform playback, media controls, audio focus, permissions, text input and insets. |
| Library | Favorites, ratings, history, local and server playlists, individual and grouped manual downloads, folder browser and search. Pending favorites, ratings, scrobbles and supported playlist edits are stored per account and replayed on reconnect. |
| Radio and podcasts | Station URLs, server stations, Radio Browser, RSS, Taddy discovery with user-supplied credentials, progress and resume. Subsonic servers can store one bookmark per item. Extra markers live on the device. |

The Android source sets include the existing [ALAC renderer and prebuilt decoder](../mobile/modules/alac-decoder/native/README.md). Keep the Media3 version aligned with the renderer. Inter and Lucide licenses are in [assets](assets).

Preferences, per-account data and optional remembered credentials live in private application files. The saved JSON is unencrypted and may include session tokens, API keys, feed addresses and stream URLs. Keep it private. Sign out to remove the active session. Account data and downloaded files remain available for the next sign-in. Server edits, including deleting a playlist, affect the connected server. Use a disposable test account for development.

## Settings on the native client

- **Playback and sound** supports separate streaming formats and bitrate caps for Wi-Fi and cellular connections. The mobile cap cannot exceed the global limit. The current item stays attached when these settings change. ReplayGain applies track or album tags with a preamp. The Android button opens the system equalizer for the current session when available. macOS has five bands for compatible PCM streams. Queue synchronization uses Navidrome or OpenSubsonic and starts disabled.
- **Player controls** include two customizable mini-player actions, Android notification buttons, inline track ratings, endless playback and optional waveform seeking. Waveforms are derived from audio, saved as peaks per account and cleared separately. Network analysis uses Wi-Fi or Ethernet and skips radio, spoken content and tracks longer than 15 minutes. Lyrics default to the library or server. Enabling LRCLIB sends track metadata there when a local or server lookup misses. Karaoke needs timed cues.
- **Appearance** covers home shortcuts, ordering and hiding the supported home sections, swipe actions, haptics, playlist folder separators, feature visibility, and lyric layers, sizes and order. The first translation and pronunciation supplied with the track are available. Jellyfin books have basic playback and progress.
- **Downloads and offline** supports manual saves, automatic rules for favorites and playlists, library sync, exclusions, cache limits, network restrictions, format, bitrate and pending changes. Disabling a rule never removes manual saves. When other rules still apply, cleanup can wait for a fresh listing. A new folder receives future downloads while previous locations stay readable. Android uses private internal storage and app-specific directories on available volumes. macOS accepts a writable folder.
- **HTTP/3** uses a same-origin HTTPS advertisement for eligible Rust requests and falls back to regular HTTPS. Android also uses Cronet when available for streams without custom headers. The root Cargo configuration opts in to reqwest's HTTP/3 API. Keep the `reqwest_unstable` configuration if overriding Cargo rustflags.

Automatic transfers, queue synchronization and processing commands forwarded from the Android service depend on the Rust event loop. They can pause while the activity is suspended. There is no independent WorkManager job. The Android audio service handles playback of the prepared queue.

## Bringing downloads from Wavio

Sign in to the same server and account in Rustio. Open **Settings → Downloads and offline**.

- **Import from Wavio** reads a selected folder. Choose an accessible Wavio downloads directory, a copy of `offline/<scope>`, or the folder containing an export from Wavio. If the tree has multiple account folders, choose the one to import. Confirm the file count and size. Rustio copies tracks into the current download location without deleting the originals. Existing downloads are skipped. You can cancel between files or while copying and repeat the import later.
- **Restore from Wavio backup** is available for a server account. Use Wavio's built-in backup export and pick the original JSON file on Android. On desktop choose a folder with the `wavio-backup-*.json` file. Select the corresponding account and confirm downloading missing songs. The backup only supplies the list of tracks. Downloads follow Rustio's network and format preferences and require the tracks to remain on that server. No Wavio login, password or other settings are restored. To match an accessible folder to the original server IDs, put the backup alongside its files before selecting the folder.

Android isolates each app's private storage. A different signing certificate prevents updating an installed Wavio with a custom build. Keep the original app installed until you have verified your library. The source in `apps/mobile` also provides a dedicated **Transfer downloads to Rustio** action for Wavio builds that include it. For installations without that feature use the ordinary JSON backup or a shared folder.

## Remaining work

The client does not migrate MMKV or restore entire Wavio backups. It still needs iOS support, SMB, SSO, advanced connection and certificate settings, full casting and jukebox support, Android Auto, widgets and launcher shortcuts. The output button opens the system output chooser. File access on Android uses shared audio permissions and may omit sidecar files or locations that require a Storage Access Framework grant.

Other gaps include backup scheduling, complex playlist editing, some dynamic home recommendations, statistics, Last.fm, ListenBrainz, Audiobookshelf, gPodder, full AudioMuse integration and download managers. Layouts, gestures, accessibility and platform behavior still need comparison with the release app.

## Device verification

Host tests use synthetic metadata, isolated temporary directories and recorded response shapes. They exercise Rust state, requests, rendering and input. For release evaluation, also check the following on a device.

1. Compare login, tabs, search, an album, both player layouts, queue and settings with the release app using the same account, locale, font scale and viewport.
2. Verify keyboard input, Back, permission grant and denial, rotation and playback across backgrounding and process recreation.
3. Check direct streams, downloaded audio, ALAC, notification controls, headset disconnect, gapless transitions, sleep timer and podcast resume with your test files.
4. Disconnect the server, browse downloads, reconnect, then switch accounts and verify the queue, favorites, downloads and credentials stay separate.
5. With a disposable account, check Wi-Fi and cellular changes, transcoded seeks, queue sync policies, ReplayGain and equalizer availability. Verify notification and mini-player actions with music, spoken content and radio.
6. In a small test library, exercise rule overlap, manual saves, cache eviction and reconnect. Verify that changing the destination leaves existing downloads available.
7. Starting from a signed Android release (1.6.4 or newer), check for updates and select **Update**. Check progress and cancellation, deny and then grant permission, cancel the installer and retry. Confirm that the installer reopens without another download. Install the update and verify that the account, queue and downloads remain available and the cached APK is removed.
