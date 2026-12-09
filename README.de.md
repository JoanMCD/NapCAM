<p align="center">
  <img src="assets/icon_128.png" width="96" alt="NapCam-Symbol">
</p>

<h1 align="center">NapCam</h1>

<p align="center">
  <b>Die Kameras halten ein Nickerchen. Sie verpassen trotzdem nichts.</b><br>
  Schlanker Multi-Kamera-Viewer für Windows mit Systray und Home-Assistant-Anbindung (MQTT).
</p>

<p align="center">
  <a href="README.md">English</a> ·
  <a href="https://github.com/JoanMCD/napcam/releases/latest">Download</a> ·
  <a href="docs/ANLEITUNG.md">Anleitung</a>
</p>

<p align="center">
  <img src="docs/images/demo.gif" alt="NapCam: Doppelklick auf eine Kamera zeigt sie groß, Mausrad zoomt" width="640">
</p>

## Warum „NapCam“?

Kameras, die gerade nicht zu sehen sind, bleiben verbunden, machen aber ein **Nickerchen** (engl. *nap*):
Sie werden nicht dekodiert und kosten fast keine Rechenleistung. Sobald Sie hinschauen oder es klingelt,
sind sie hellwach – ohne Wartezeit, bis der Stream läuft.

## Funktionen

* bis zu **24 Kameras**: Raster und Layouts mit großen und kleinen Kacheln, eigene Layouts, Reihenfolge per Ziehen & Ablegen
* **Doppelklick** auf eine Kamera = Vollansicht mit dem HD-Hauptstream, nochmal Doppelklick = zurück
* **Mausrad** zoomt an der Stelle des Mauszeigers
* jede Kamera kann einen **Substream** (Übersicht) und einen **Hauptstream** (Vollansicht, Aufnahme) haben
* unsichtbare Kameras werden **geparkt** – verbunden, aber nicht dekodiert – und erscheinen sofort
* RTSP (H.264 / H.265 / MJPEG), HTTP-MJPEG, JPEG-Standbilder, HLS und andere Streams über ffmpeg, ONVIF-Suche
* Aufnahme als normale MP4-Dateien (absturzsicher), Schnappschüsse
* wohnt im **Systray**: Das X versteckt das Fenster; kaum Leisten; alles im Rechtsklick-Menü
* **Home Assistant**: Die Klingel holt das Fenster mit der passenden Kamera nach vorn, bis zu drei Tasten
  auf dem Bild melden an Home Assistant zurück (z. B. „Tür öffnen“), Befehle, MQTT-Discovery
* optionale Passwörter fürs Ansehen und für die Einstellungen; Kamera-Passwörter verschlüsselt (Windows DPAPI)
* Kameras aus anderen Kamera-Programmen übernehmen
* Deutsch und Englisch; weitere Sprachen über einfache Textdateien ([docs/TRANSLATING.md](docs/TRANSLATING.md))

## Bedienung

<p align="center"><img src="docs/images/usage_de.jpg" alt="Doppelklick, Mausrad, Ziehen und Ablegen, Rechtsklick" width="900"></p>

| Maus | Was passiert |
|---|---|
| Doppelklick auf eine Kamera | Vollansicht (HD-Stream); nochmal Doppelklick = zurück zum Raster |
| Mausrad | zoomt an der Stelle des Mauszeigers; Ziehen verschiebt das gezoomte Bild (im Raster: mittlere Maustaste) |
| Kamera ziehen & ablegen | an einen anderen Platz im Raster schieben |
| Rechtsklick | Menü: Aufnahme, Schnappschuss, Layout, Einstellungen, Anleitung, Systray |
| X-Knopf des Fensters | versteckt NapCam im Systray (Beenden steht im Menü) |

## Bilder

| | |
|---|---|
| ![24 Kameras](docs/images/grid.jpg) | ![1 groß + 7 klein](docs/images/layout_big.jpg) |
| 24 Kameras (6 × 4) | Layout „1 groß + 7“ |
| ![Vollansicht mit Home-Assistant-Tasten](docs/images/single_buttons.jpg) | ![Layout wählen](docs/images/dlg_layout_de.jpg) |
| Vollansicht mit Home-Assistant-Tasten | Layout wählen |
| ![Kamera-Einstellungen](docs/images/dlg_camera.jpg) | ![Bildleiste](docs/images/grid_de_strip.jpg) |
| Kamera-Einstellungen | Bildleiste für Kameras, die nicht ins Raster passen |

## Herunterladen und starten

1. `napcam-<version>-windows-x64.zip` unter [Releases](https://github.com/JoanMCD/napcam/releases/latest) laden
   und in einen beliebigen Ordner entpacken (kein Installer; die Einstellungen liegen in diesem Ordner).
2. `napcam.exe` starten. Windows SmartScreen warnt eventuell, weil das Programm nicht signiert ist:
   „Weitere Informationen“ → „Trotzdem ausführen“.
3. Beim ersten Bedarf fragt NapCam, ob der **H.264-Decoder von Cisco** geladen werden soll (siehe unten) – ein Klick.
4. Rechtsklick → Einstellungen → Kameras: Kameras eintragen (oder „Kameras übernehmen“ / „ONVIF-Suche“).

Voraussetzung: Windows 10 oder 11, 64 Bit.

### Ohne eigene Kameras ausprobieren

Im Download liegt eine Demo mit 24 öffentlichen Webcams aus US-Nationalparks und Vulkan-Observatorien
(Grand Canyon, Washington Monument, Crater Lake, Kilauea …): `demo/napcam.xml` **vor dem ersten Start** neben
`napcam.exe` kopieren (oder Ihre `napcam.xml` damit ersetzen) und NapCam starten.
Die Kameras stehen in [demo/CAMERAS.md](demo/CAMERAS.md).

### Decoder (nicht enthalten)

* **H.264** dekodiert **Ciscos OpenH264**. Die Datei ist *nicht* Teil dieses Repositorys oder des Downloads:
  NapCam fragt und lädt die offizielle Datei (`openh264-2.7.0-win64.dll`) von `ciscobinary.openh264.org`,
  prüft sie gegen Ciscos veröffentlichte SHA-256-Prüfsumme und legt sie neben `napcam.exe`
  (`napcam --fetch-decoder` macht dasselbe auf der Kommandozeile).
  Cisco übernimmt die H.264-Patentgebühren nur für Dateien, die Cisco selbst verteilt – deshalb gibt NapCam
  die Datei nicht weiter.
* **ffmpeg** ist optional und *nicht* enthalten. NapCam startet es als eigenes Programm für H.265, HLS/andere Streams,
  Hardware-Dekodierung und als Ersatz. `ffmpeg.exe` in einen Ordner `ffmpeg` neben `napcam.exe` legen,
  den Pfad in den Einstellungen angeben oder über den `PATH` bereitstellen.

## Home Assistant (MQTT)

Einstellungen → Home Assistant: Broker-Adresse, Benutzer, Passwort. Basis-Topic `napcam` (änderbar).

```yaml
# Klingel gedrückt -> NapCam kommt nach vorn und zeigt 60 s die Haustür-Kamera
automation:
  - alias: "Klingel zeigt Kamera"
    trigger:
      - platform: state
        entity_id: binary_sensor.klingel
        to: "on"
    action:
      - action: mqtt.publish
        data:
          topic: napcam/show
          payload: '{"camera": "haustuer", "timeout": 60,
                     "buttons": [{"id": "auf", "label": "Tür öffnen", "color": "#2e7d32"}]}'
```

Ein Tastendruck kommt als `napcam/event/haustuer` mit dem Inhalt `auf` zurück.
Weitere Topics: `napcam/command` (`grid`, `show`, `hide`, `record_start <Kamera>`, `snapshot <Kamera>` …),
`napcam/status`, `napcam/state`. Vollständige Liste und Beispiele: [Anleitung, Kapitel „Home Assistant“](docs/ANLEITUNG.md#home-assistant-mqtt)
(auch in den Einstellungen, dort mit Ihren eigenen Kameranamen).

## Selbst bauen

Windows 10/11 und [Rust](https://rustup.rs) (MSVC-Toolchain, also Visual Studio Build Tools).

```
cargo build --release
cargo test
```

Das Programm liegt dann in `target\release\napcam.exe`. Ist das Windows SDK installiert, bettet `build.rs` das
Programmsymbol ein (über `rc.exe`); ohne SDK klappt der Build trotzdem.

Kommandozeile: `--tray` (versteckt starten), `--probe-all`, `--probe <url>`, `--check-recording <datei.mp4>`,
`--repair-recordings [ordner]`, `--fetch-decoder`.

## Datenschutz

NapCam hat keine Telemetrie, kein Konto und keine Cloud. Es verbindet sich nur mit Ihren Kameras, Ihrem MQTT-Broker
(falls eingerichtet) und – einmal, auf Ihren Klick – mit Cisco für den H.264-Decoder. Die Einstellungen stehen in
`napcam.xml` neben dem Programm.

## Hinweise

* Getestet mit Kameras vom Typ Hikvision, Axis und Reolink im LAN. Rückmeldungen und Pull Requests sind willkommen.
* NapCam wurde mit Hilfe von KI-Programmierwerkzeugen (Anthropic Claude) entwickelt; getestet wurde es vom Autor
  mit echten Kameras.
* Die Webcam-Bilder in den Screenshots stammen von öffentlichen Webcams des **US National Park Service** und des
  **US Geological Survey**. Werke der US-Bundesregierung sind gemeinfrei.
* Markennamen von Kameraherstellern und anderen Programmen dienen nur der Beschreibung der Kompatibilität.

## Lizenz

MIT, siehe [LICENSE](LICENSE). Verwendete Komponenten und ihre Lizenzen: [docs/LIZENZEN.txt](docs/LIZENZEN.txt).
