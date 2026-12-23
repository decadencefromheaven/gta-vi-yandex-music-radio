<p align="center"><img src="logo.png" alt="Yandex Music Radio" width="152"></p>

# Yandex Music Radio for GTA VI (VODKA RDNA)

An unofficial GTA VI (GTA 6) radio mod that adds Yandex Music as a separate station on the native radio wheel. Play the music from your existing Windows Yandex Music desktop session while driving. Track titles, artists and album covers update live, including Cyrillic text. The 0.2.0 adds an optional music app to the in-game phone.

![Yandex Music selected on the GTA VI radio wheel, playing МИФ by Сирень](screenshot.png)

## Download and install

1. Download the [0.2.0](https://github.com/decadencefromheaven/gta-vi-yandex-music-radio/releases/tag/v0.2.0) or the [radio-only 0.1.0 release](https://github.com/decadencefromheaven/gta-vi-yandex-music-radio/releases/tag/v0.1.0), then extract the ZIP.
2. Copy `yandex-radio.dll` into your VODKA loader's `mods` directory. If you use `LARP_MODS_DIR`, copy the DLL there instead. The included `ym_radio.toml` is optional and goes alongside the DLL.
3. Launch the Microsoft Store Yandex Music desktop app, sign in and play any track. Keep the application running.
4. Launch GTA VI, enter a vehicle and select **Yandex Music** on the radio wheel.

## Features and controls

- Native radio station with game audio mixing, dynamic track info and live album artwork.
- Hold D-pad Left and press Circle (B on Xbox) for the next track, or Square (X) for the previous one.
- Switching away pauses Yandex Music by default. Switching back resumes it. `continuous_playback = true` keeps the playlist advancing off-station.
- Optional loudness normalization and album artwork, configurable in `ym_radio.toml`.
- Optional desktop companion `YandexRadioTray.exe` hides the Yandex Music window while keeping the player running. Double-click the companion's tray icon to restore the window, or use its context menu. A pinned Yandex Music icon may remain on the taskbar. The companion is experimental.

## In-game phone player (0.2.0)

<img src="phone-player.png" alt="Yandex Music in-game phone player playing Fine Again by Seether, with live album artwork, timeline and playback controls" width="360">

The optional phone app lets you open Yandex Music directly from the handset, view live artwork, track position and duration, and control playback. Playback can be activated from another radio station or with the radio off. The character must be in a vehicle or wearing headphones. The app displays an error if neither is available. The round icon, artwork-based theme and native player renderer help it fit the phone interface and respond faster.

1. Complete the radio installation above using the 0.2.0 archive.
2. Install [VISE 0.9.7](https://github.com/letilav0/VISE/releases/tag/v0.9.7) in the VODKA RDNA runner directory using its upstream instructions.
3. With the game closed, back up any existing PhoneKit installation. Copy the contents of the archive's `phone-addon` folder into the runner directory (merge the `plugins` and `scripts` folders).
4. Set `phone_app = true` in the `ym_radio.toml` alongside the radio DLL.
5. Start Yandex Music, launch the game, and open the Yandex Music phone app.

The add-on includes a modified PhoneKit 0.3.0 host. Existing apps continue through its WebView renderer. The bundled native renderer is for this Yandex Music player. To return to radio-only mode, set `phone_app = false` and remove the add-on files or restore your previous PhoneKit installation.
## How it works

The mod uses Windows Global System Media Transport Controls (GSMTC) for metadata, artwork and playback commands. WASAPI process loopback captures the audio of the existing Yandex Music desktop session and feeds the native radio audio path. Game audio settings control the station's playback, while direct desktop playback is attenuated to avoid duplicate audio. The player's volume is restored on normal game exit. If a crash leaves the desktop app quiet, restore its volume in the Windows Volume Mixer or restart the mod for recovery.

Yandex Music must remain running. The mod uses the local desktop session and requires no API token, separate streaming account integration, or bundled music. It has no automatic updater.

## Compatibility

Tested on Windows 11 with VODKA RDNA 1.5.0-pre.2 and Xbox Series game build 1.0.2.1 using the Microsoft Store Yandex Music app. Confirmed in-game audio, Cyrillic track info, album artwork, controller track switching, switching between stations, and desktop-volume recovery on game exit. The stable radio build passed 64 unit tests and all 18 game-image signature checks. The phone prototype was tested in the game with VISE 0.9.7, including direct playback, the equipment check, track time and responsiveness. Version 0.2.0 adds serialized asynchronous playback commands, bounded media-session waits and retry throttling to address intermittent control stalls. The updated radio code passed 67 unit tests (16 ignored); the latest stall fix was also confirmed working in live gameplay by the project tester.

Other game revisions, loaders, standalone Yandex Music distributions and co-loading with other radio mods have not been tested. Use only one variant of the upstream Spotify Radio engine at a time.

## Build from source

Install Rust and the Visual Studio C++ build tools for the x64 MSVC target. Run `cargo build --release --locked` from the `asi` directory. The resulting `asi/target/release/vi_radio.dll` is the radio DLL; rename it to `yandex-radio.dll`. The optional tray companion can be compiled with the .NET Framework C# compiler from `YandexRadioTray.cs` with references to `System.Windows.Forms.dll` and `System.Drawing.dll`.

To build the phone add-on, run `cargo build --release --locked` from `third-party/phone-kit/host`, run `third-party/phone-kit/plugin/build.cmd`, and run `phone/build.cmd` from an x64 Visual Studio developer command prompt. The source for the handset app is under `phone/scripts/phone_kit/apps/yandex-music`. Third-party notices and licenses are in `third-party/phone-kit`.

## Credits and license

This is a derivative of [GTA-VI-Spotify-Radio](https://github.com/c4k3ss/GTA-VI-Spotify-Radio) by **c4k3ss**, based on [v0.3.4-rc.1](https://github.com/c4k3ss/GTA-VI-Spotify-Radio/tree/712d1a505db100e343dfb46f10c58ebb8612fd23). The original native radio engine and its VI-Patch research credit belong to their respective authors. This adaptation replaces the Spotify integration with Yandex Music and adds a Windows tray companion. Original MIT license and copyright are preserved in [LICENSE](LICENSE). The phone framework is adapted from [phone-kit](https://github.com/dazacode/phone-kit) by **dazacode**, based on commit [68df9af](https://github.com/dazacode/phone-kit/tree/68df9af4c6cd1683506b50d72fdfa47049b6f77d), under MIT OR Apache-2.0. It uses [VISE](https://github.com/letilav0/VISE). The headphone identifiers come from the VISE wardrobe catalog derived from ACDevkit/Kerosene (MIT). PhoneKit licenses and notices are preserved in the vendored source.

Unofficial community project, independent of Yandex Music and Rockstar Games. No game files or music are distributed.
