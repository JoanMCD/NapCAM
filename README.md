<p align="center">
  <img src="assets/icon_128.png" width="96" alt="NapCam icon">
</p>

<h1 align="center">NapCam</h1>

<p align="center">
  <b>Your cameras take a nap. You don't miss a thing.</b><br>
  Lightweight multi-camera viewer for Windows with system tray and Home Assistant (MQTT) link.
</p>

<p align="center">
  <a href="README.de.md">Deutsch</a> ·
  <a href="https://github.com/JoanMCD/napcam/releases/latest">Download</a> ·
  <a href="docs/MANUAL.md">Manual</a>
</p>

<p align="center">
  <img src="docs/images/demo.gif" alt="NapCam: double-click a camera for the full view, zoom with the mouse wheel" width="640">
</p>

## Why "NapCam"?

Cameras that are not on screen stay connected but **take a nap**: they are not decoded and cost almost no CPU.
The moment you look at them, or the doorbell rings, they are wide awake – no waiting for the stream to start.

## Features

* up to **24 cameras**: grids and layouts with large and small tiles, your own layouts, order by drag & drop
* **double-click** a camera = full view with the HD main stream, double-click again = back
* **mouse wheel** zooms in at the pointer
* every camera can have a **sub stream** (overview) and a **main stream** (full view, recording)
* hidden cameras are **parked** – connected, not decoded – and appear instantly
* RTSP (H.264 / H.265 / MJPEG), HTTP MJPEG, JPEG snapshots, HLS and other streams via ffmpeg, ONVIF discovery
* recording to regular MP4 files (crash safe), snapshots
* lives in the **system tray**: the X button hides the window; minimal bars; everything in the right-click menu
* **Home Assistant**: the doorbell brings the window to the front with the right camera(s), up to three buttons
  on the picture report back to Home Assistant (e.g. "Open door"), commands, MQTT discovery
* optional passwords for viewing and for the settings; camera passwords stored encrypted (Windows DPAPI)
* import cameras from other camera programs
* English and German; more languages via plain text files ([docs/TRANSLATING.md](docs/TRANSLATING.md))

## How to use

<p align="center"><img src="docs/images/usage_en.jpg" alt="Double-click, mouse wheel, drag and drop, right-click" width="900"></p>

| Mouse | What happens |
|---|---|
| Double-click a camera | full view (HD stream); double-click again = back to the grid |
| Mouse wheel | zoom in / out where the pointer is; drag to move the zoomed picture (in the grid: middle mouse button) |
| Drag & drop a camera | move it to another place in the grid |
| Right-click | menu: recording, snapshot, layout, settings, manual, tray |
| X button of the window | hides NapCam in the system tray (Quit is in the menu) |

## Screenshots

| | |
|---|---|
| ![24 cameras](docs/images/grid.jpg) | ![1 large + 7 small](docs/images/layout_big.jpg) |
| 24 cameras (6 × 4) | layout "1 large + 7" |
| ![Full view with Home Assistant buttons](docs/images/single_buttons.jpg) | ![Choose layout](docs/images/dlg_layout.jpg) |
| full view with Home Assistant buttons | choose a layout |
| ![Camera settings](docs/images/dlg_camera.jpg) | ![Thumbnail strip](docs/images/grid_strip.jpg) |
| camera settings | thumbnail strip for cameras that do not fit |

## Download and start

1. Download `napcam-<version>-windows-x64.zip` from [Releases](https://github.com/JoanMCD/napcam/releases/latest)
   and unpack it into a folder of your choice (no installer; the settings are kept in this folder).
2. Start `napcam.exe`. Windows SmartScreen may warn because the program is not signed:
   "More info" → "Run anyway".
3. On first use NapCam asks to download the **H.264 decoder from Cisco** (see below) – one click.
4. Right-click → Settings → Cameras: add your cameras (or "Import cameras" / "ONVIF search").

Requirements: Windows 10 or 11, 64 bit.

### Try it without your own cameras

The download contains a demo setup with 24 public webcams of US national parks and volcano observatories
(Grand Canyon, Washington Monument, Crater Lake, Kilauea …): copy `demo/napcam.xml` next to `napcam.exe`
**before the first start** (or replace your `napcam.xml` with it) and start NapCam.
The cameras are listed in [demo/CAMERAS.md](demo/CAMERAS.md).

### Decoders (not included)

* **H.264** is decoded by **Cisco's OpenH264**. It is *not* part of this repository or of the download:
  NapCam asks and downloads the official file (`openh264-2.7.0-win64.dll`) from `ciscobinary.openh264.org`,
  checks it against Cisco's published SHA-256 sum and puts it next to `napcam.exe`
  (`napcam --fetch-decoder` does the same on the command line).
  Cisco pays the H.264 patent royalties only for binaries it distributes itself – which is why NapCam does not
  redistribute the file.
* **ffmpeg** is optional and *not* included. NapCam starts it as a separate program for H.265, HLS/other streams,
  hardware decoding and as a fallback. Put `ffmpeg.exe` into a folder `ffmpeg` next to `napcam.exe`,
  set its path in the settings, or have it on the `PATH`.

## Home Assistant (MQTT)

Settings → Home Assistant: broker address, user, password. Base topic `napcam` (changeable).

```yaml
# doorbell pressed -> NapCam comes to the front and shows the front door camera for 60 s
automation:
  - alias: "Doorbell shows camera"
    trigger:
      - platform: state
        entity_id: binary_sensor.doorbell
        to: "on"
    action:
      - action: mqtt.publish
        data:
          topic: napcam/show
          payload: '{"camera": "frontdoor", "timeout": 60,
                     "buttons": [{"id": "open", "label": "Open door", "color": "#2e7d32"}]}'
```

A button press comes back as `napcam/event/frontdoor` with the payload `open`.
Further topics: `napcam/command` (`grid`, `show`, `hide`, `record_start <camera>`, `snapshot <camera>` …),
`napcam/status`, `napcam/state`. Full list and examples: [manual, chapter "Home Assistant"](docs/MANUAL.md#home-assistant-mqtt)
(also shown in the settings, with your own camera names filled in).

## Build from source

Windows 10/11 and [Rust](https://rustup.rs) (MSVC toolchain, i.e. Visual Studio Build Tools).

```
cargo build --release
cargo test
```

The program is `target\release\napcam.exe`. If the Windows SDK is installed, `build.rs` embeds the program icon
(it calls `rc.exe`); without it the build still works.

Command line: `--tray` (start hidden), `--probe-all`, `--probe <url>`, `--check-recording <file.mp4>`,
`--repair-recordings [folder]`, `--fetch-decoder`.

## Privacy

NapCam has no telemetry, no account and no cloud. It only connects to your cameras, to your MQTT broker
(if set up) and – once, on your click – to Cisco for the H.264 decoder. Settings are in `napcam.xml`
next to the program.

## Notes

* Tested with Hikvision-, Axis- and Reolink-type cameras on a LAN. Reports and pull requests are welcome.
* NapCam was developed with the help of AI coding tools (Anthropic Claude); it was tested by the author with real cameras.
* The webcam pictures in the screenshots come from public webcams of the **US National Park Service** and the
  **US Geological Survey**. Works of the US federal government are in the public domain.
* Brand names of camera makers and other programs are used only to describe compatibility.

## Licence

MIT, see [LICENSE](LICENSE). Components and their licences: [docs/LIZENZEN.txt](docs/LIZENZEN.txt).
