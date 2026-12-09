# NapCam – Manual

[Deutsch](ANLEITUNG.md) · [README](../README.md)

Contents: [What NapCam does](#what-napcam-does) · [Usage](#usage) · [Setting up cameras](#setting-up-cameras) ·
[Layouts](#layouts) · [Recording](#recording-and-snapshots) · [Home Assistant](#home-assistant-mqtt) ·
[Passwords](#passwords) · [Files](#files-in-the-program-folder) · [Decoders](#decoders-h264-cisco-and-ffmpeg-external) ·
[Problems](#problems)

The same manual is written next to `napcam.exe` as `NapCam-Help.html` when the program starts.

## What NapCam does

NapCam shows up to 24 network cameras. The overview uses the small stream (sub stream), the full view and recordings
use the main stream. Cameras that are not visible stay connected but are not decoded – they cost almost no CPU and
appear instantly. The window lives in the notification area (tray): **✕ does not quit**, it hides NapCam there.
Quit via right-click → *Quit* or the tray menu.

## Usage

| Action | Effect |
|---|---|
| Double-click a camera | full view of that camera (main stream); double-click again: back to the overview |
| Mouse wheel over a picture | zoom at the mouse position. Move (pan) the zoomed picture: **drag with the middle mouse button (wheel pressed)**; in the full view the left button works too. A short click of the middle button resets the zoom. |
| Arrows at the left/right edge (full view) | previous / next camera (can be switched off in Settings → View) |
| Click a small tile (layout with big tiles) | moves the camera into a big tile; with several big tiles they are filled in turn |
| Drag a tile onto another (left button) | swaps them (the order is saved) – also when the picture is zoomed in |
| More cameras than places in the layout | "+N cameras" is shown at the edge. Move the mouse to the **lower edge**: a strip with live mini pictures of the other cameras slides up. Click = full view, drag onto a tile = swap. |
| Right-click | context menu: full view, recording, snapshot, edit camera, camera web page, layout, tour, picture fit, view, settings, help, lock, quit |
| Keys | `1`–`9` camera · `0`/`Backspace` overview · `←`/`→`, `PgUp`/`PgDn`, `Space` page · `Esc` back · `F11` window full screen · `Ctrl+R` record · `Ctrl+S` snapshot · `Ctrl+E` settings · `Ctrl+T` toolbar |
| Tour | shows the cameras one after another (seconds per camera in the settings); `Esc` stops |

## Setting up cameras

Right-click a camera → *Edit camera* (it is preselected) or Settings → *Cameras*.

* **Main stream** e.g. `rtsp://192.168.1.20:554/Streaming/Channels/101` (Hikvision), `rtsp://IP/axis-media/media.amp` (Axis),
  `rtsp://IP:554/h264Preview_01_main` (Reolink); **sub stream** e.g. `…/102`.
* User and password are stored encrypted; `user:password@` inside an address is moved there automatically.
* **Stream via ffmpeg** source: for anything ffmpeg can read, above all HLS addresses (`https://…/playlist.m3u8`,
  e.g. road cameras of transport authorities); "Automatic" recognises `.m3u8`, `rtmp://` etc. Needs ffmpeg (see Decoders).
  The picture runs only while the camera is visible (up to 960 px wide, 15 frames/s); parked streams are disconnected and
  restarted when shown (1–3 s). Short mp4 clips are looped. Recording is not possible with this source.
* Each camera can have its own picture fit (as in the settings / whole picture / fill / stretch).
* HTTP and HTTPS JPEG-snapshot and MJPEG cameras work too, e.g. public webcams of parks, weather services and road
  authorities (set the snapshot interval to suit).
* **Take over** reads cameras from other programs (iSpy/Agent DVR `objects.xml`, settings files, pasted text);
  **ONVIF search** finds cameras in the network.
* H.264 is decoded with Cisco's OpenH264 file (see [Decoders](#decoders-h264-cisco-and-ffmpeg-external)); H.265 needs
  **ffmpeg** (`ffmpeg.exe` in a folder `ffmpeg` next to NapCam, or installed system-wide).

## Layouts

Right-click → *Layout …*: grids (1 to 24), layouts with 1, 2 or 3 big tiles (big tiles show the main stream) and your own
layouts. Own layouts: Settings → *Own layouts* → *+ New*, choose columns/rows, drag over several cells to make a big tile;
click a big tile to remove it.

![Choose layout](images/dlg_layout.jpg)

Order: Settings → View → *Move cameras that have been offline for a while to the end* (off by default, time adjustable,
default 10 minutes without a picture): failed cameras move to the end (and into the mini picture strip), working ones
move up. The saved order is not changed.

## Recording and snapshots

The main stream is recorded without re-encoding: H.264/H.265 as MP4 (playable even after a crash, new file every
N minutes), MJPEG as `.mjpeg`. Snapshots are saved as PNG in the same folder.

## Home Assistant (MQTT)

Settings → *Home Assistant (MQTT)*: broker (usually the Home Assistant Mosquitto add-on), port 1883, user, password.
With discovery Home Assistant gets a button "… anzeigen" per camera plus "Overview", "Hide" and a sensor "View".

| Topic | Payload | Effect |
|---|---|---|
| `napcam/show` | `frontdoor` (id, name or number) | window to the front (also from the tray), camera large |
| `napcam/show` | `{"camera":"frontdoor","timeout":60}` | back to the overview after 60 s (and to the tray if it was there) |
| `napcam/show` | `{"cameras":["frontdoor","garden"]}` | several cameras large at once |
| `napcam/show` | `{"name":"Doorbell","url":"rtsp://…","username":"…","password":"…"}` | shows a camera that is not set up in NapCam |
| `napcam/buttons/<camera>` | `[{"id":"open","label":"Open door","color":"#2e7d32"}]`; empty = remove | up to 3 buttons on/below the picture |
| `napcam/command` | `grid`, `show`, `hide`, `toggle`, `record_start <cam>`, `record_stop <cam>`, `snapshot <cam>`, `settings`, `quit` | commands |
| `napcam/event`, `napcam/event/<camera>` | `{"camera":…,"button":…,"label":…}` / button id | **from NapCam**: a button was pressed |
| `napcam/status`, `napcam/state` | `online`/`offline`; `{"view":…,"visible":…,"recording":[…]}` | **from NapCam** |

Button fields: `id`, `label`, `color` (`#rrggbb` or red, green, blue, orange, yellow, grey, purple, black, white),
`text_color`, `hide_on_press`; `timeout` removes them after N seconds.

```yaml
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
          payload: >-
            {"camera": "frontdoor", "timeout": 60,
             "buttons": [{"id": "open", "label": "Open door", "color": "#2e7d32", "hide_on_press": true}]}
  - alias: "NapCam: open door"
    trigger:
      - platform: mqtt
        topic: napcam/event/frontdoor
        payload: open
    action:
      - action: lock.unlock
        target:
          entity_id: lock.frontdoor
```

## Passwords

Settings → *View & behaviour* → *Access protection*: a password for viewing (whole program) and/or for the settings;
only a salted hash is stored. Forgotten: quit NapCam and clear `<view_password>` / `<settings_password>` in `napcam.xml`.

## Files in the program folder

* `napcam.xml` – settings; camera passwords encrypted for your Windows account (`dpapi:…`); a plain password typed in
  is encrypted on the next save
* `lang\en.lang` – English texts; copy as template for more languages (see [TRANSLATING.md](TRANSLATING.md))
* `ffmpeg\ffmpeg.exe` – optional
* this manual, `LIZENZEN.txt`

Command line: `napcam --tray`, `napcam --repair-recordings [folder]`, `napcam --check-recording file.mp4 [picture.png]`,
`napcam --fetch-decoder`, `napcam --probe-all`, `napcam --probe <address> [picture.png]`.

## Decoders: H.264 (Cisco) and ffmpeg (external)

**H.264** (almost all cameras): for licensing reasons NapCam does not contain a decoder; it downloads **Cisco's official
OpenH264 file** (`openh264-2.7.0-win64.dll`, about 1 MB, BSD licence). When it is first needed NapCam asks; one click on
*Download from Cisco now* fetches the file from `ciscobinary.openh264.org`, checks it against Cisco's checksums and puts
it next to `napcam.exe`. Nothing is downloaded before that. Cisco pays the H.264 patent fees only for files downloaded
from Cisco itself – so every user downloads it there directly.
Alternatives: *Choose file myself* (a file obtained from Cisco), Settings → View → *H.264 decoder (Cisco)*, or
`napcam --fetch-decoder` on the command line. Offline PC: download `openh264-2.7.0-win64.dll.bz2` from the Cisco address
on another PC, unpack it and put it next to `napcam.exe`.

**ffmpeg** is **not included** and optional. It is started as a separate program for **H.265**, for hardware decoding
("Everything via ffmpeg") and as a fallback when the built-in decoder fails on a camera – or when the Cisco file is
missing. NapCam looks for ffmpeg in this order: 1. the path in Settings → View → *ffmpeg* (button *Choose …*),
2. `ffmpeg\ffmpeg.exe` or `ffmpeg.exe` next to `napcam.exe`, 3. the PATH. Get it from
[gyan.dev/ffmpeg/builds](https://www.gyan.dev/ffmpeg/builds/) or `winget install Gyan.FFmpeg`. NapCam only needs
`ffmpeg.exe` (not ffprobe); a small build with just H.264/H.265 is enough. ffmpeg is LGPL/GPL depending on the build.

## Problems

| Message | What to do |
|---|---|
| "Camera does not answer" | camera off / wrong IP |
| "Login refused" | check user/password |
| "Camera closed the connection" | too many simultaneous connections |
| "H.265 needs ffmpeg" | provide ffmpeg or set the camera's sub stream to H.264 |
| Picture errors | damaged packets from the camera are skipped; switching off "H.264+ / smart codec" in the camera often helps |
