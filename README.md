<p align="center"><img src="logo.png" alt="Yandex Music Radio" width="152"></p>

# Yandex Music Radio for GTA VI (VODKA RDNA)

An unofficial GTA VI (GTA 6) radio mod that adds Yandex Music as a separate station on the native radio wheel. Play the music from your existing Windows Yandex Music desktop session while driving. Track titles, artists and album covers update live, including Cyrillic text.

![Yandex Music selected on the GTA VI radio wheel, playing МИФ by Сирень](screenshot.png)

## Download and install

1. Download `yandex-music-radio-v0.1.0.zip` from the [latest release](https://github.com/decadencefromheaven/gta-vi-yandex-music-radio/releases/latest) and extract it.
2. Copy `yandex-radio.dll` into your VODKA loader's `mods` directory. If you use `LARP_MODS_DIR`, copy the DLL there instead. The included `ym_radio.toml` is optional and goes alongside the DLL.
3. Launch the Microsoft Store Yandex Music desktop app, sign in and play any track. Keep the application running.
4. Launch GTA VI, enter a vehicle and select **Yandex Music** on the radio wheel.

## Features and controls

- Native radio station with game audio mixing, dynamic track info and live album artwork.
- Hold D-pad Left and press Circle (B on Xbox) for the next track, or Square (X) for the previous one.
- Switching away pauses Yandex Music by default. Switching back resumes it. `continuous_playback = true` keeps the playlist advancing off-station.
- Optional loudness normalization and album artwork, configurable in `ym_radio.toml`.
- Optional desktop companion `YandexRadioTray.exe` hides the Yandex Music window while keeping the player running. Double-click the companion's tray icon to restore the window, or use its context menu. A pinned Yandex Music icon may remain on the taskbar. The companion is experimental.

## How it works

The mod uses Windows Global System Media Transport Controls (GSMTC) for metadata, artwork and playback commands. WASAPI process loopback captures the audio of the existing Yandex Music desktop session and feeds the native radio audio path. Game audio settings control the station's playback, while direct desktop playback is attenuated to avoid duplicate audio. The player's volume is restored on normal game exit. If a crash leaves the desktop app quiet, restore its volume in the Windows Volume Mixer or restart the mod for recovery.

Yandex Music must remain running. The mod uses the local desktop session and requires no API token, separate streaming account integration, or bundled music. It has no automatic updater.

## Compatibility

Tested on Windows 11 with VODKA RDNA 1.5.0-pre.2 and Xbox Series game build 1.0.2.1 using the Microsoft Store Yandex Music app. Confirmed in-game audio, Cyrillic track info, album artwork, controller track switching, switching between stations, and desktop-volume recovery on game exit. The build passed 64 unit tests and all 18 game-image signature checks.

Other game revisions, loaders, standalone Yandex Music distributions and co-loading with other radio mods have not been tested. Use only one variant of the upstream Spotify Radio engine at a time.

## Build from source

Install Rust and the Visual Studio C++ build tools for the x64 MSVC target. Run `cargo build --release --locked` from the `asi` directory. The resulting `asi/target/release/vi_radio.dll` is the radio DLL; rename it to `yandex-radio.dll`. The optional tray companion can be compiled with the .NET Framework C# compiler from `YandexRadioTray.cs` with references to `System.Windows.Forms.dll` and `System.Drawing.dll`.

## Credits and license

This is a derivative of [GTA-VI-Spotify-Radio](https://github.com/c4k3ss/GTA-VI-Spotify-Radio) by **c4k3ss**, based on [v0.3.4-rc.1](https://github.com/c4k3ss/GTA-VI-Spotify-Radio/tree/712d1a505db100e343dfb46f10c58ebb8612fd23). The original native radio engine and its VI-Patch research credit belong to their respective authors. This adaptation replaces the Spotify integration with Yandex Music and adds a Windows tray companion. Original MIT license and copyright are preserved in [LICENSE](LICENSE).

Unofficial community project, independent of Yandex Music and Rockstar Games. No game files or music are distributed.
