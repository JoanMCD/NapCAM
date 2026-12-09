# NapCam – Anleitung

[English](MANUAL.md) · [README](../README.de.md)

Inhalt: [Was NapCam macht](#was-napcam-macht) · [Bedienung](#bedienung) · [Kameras einrichten](#kameras-einrichten) ·
[Layouts](#layouts) · [Aufnahme](#aufnahme-und-schnappschuss) · [Home Assistant](#home-assistant-mqtt) ·
[Passwörter](#passwörter) · [Dateien](#dateien-im-programmordner) · [Decoder](#decoder-h264-cisco-und-ffmpeg-extern) ·
[Probleme](#probleme)

Dieselbe Anleitung legt das Programm beim Start als `NapCam-Hilfe.html` neben `napcam.exe`.

## Was NapCam macht

NapCam zeigt bis zu 24 Netzwerkkameras. In der Übersicht läuft der kleine Stream (Substream), in der Vollansicht und
bei der Aufnahme der große (Hauptstream). Kameras, die gerade nicht zu sehen sind, bleiben verbunden, werden aber nicht
dekodiert – sie kosten fast keine Rechenleistung und sind beim Umschalten sofort da.
Das Fenster sitzt im Infobereich (Systray): **✕ schließt nicht**, sondern legt NapCam dorthin. Beenden über
Rechtsklick → *Beenden* oder das Tray-Menü.

## Bedienung

| Aktion | Wirkung |
|---|---|
| Doppelklick auf eine Kamera | Vollansicht dieser Kamera (Hauptstream); erneuter Doppelklick: zurück zur Übersicht |
| Mausrad über dem Bild | Zoom an der Mausposition. Verschieben (Schwenken) des vergrößerten Bildes: **mittlere Maustaste (Mausrad gedrückt) ziehen**, in der Vollansicht geht auch die linke Taste. Ein kurzer Klick auf die mittlere Taste setzt den Zoom zurück. |
| Pfeile am linken/rechten Bildrand (Vollansicht) | vorige / nächste Kamera (abschaltbar unter Einstellungen → Ansicht) |
| Klick auf eine kleine Kachel (Layout mit großen Kacheln) | holt die Kamera in eine große Kachel; bei mehreren großen abwechselnd |
| Kachel auf eine andere ziehen (linke Taste) | tauscht die Plätze (Reihenfolge wird gespeichert) – auch bei vergrößertem Bild |
| Mehr Kameras als Plätze im Layout | Am Rand erscheint „+N Kameras“. Die Maus an den **unteren Rand** bewegen: eine Leiste mit Minibildern der übrigen Kameras (live) klappt auf. Klick = Vollansicht, auf eine Kachel ziehen = tauschen. |
| Rechtsklick | Kontextmenü: Vollbild, Aufnahme, Schnappschuss, Kamera bearbeiten, Webseite der Kamera, Layout, Rundgang, Bildanpassung, Ansicht, Einstellungen, Hilfe, Sperren, Beenden |
| Tasten | `1`–`9` Kamera · `0`/`Rücktaste` Übersicht · `←`/`→`, `Bild↑`/`Bild↓`, `Leertaste` blättern · `Esc` zurück · `F11` Fenster-Vollbild · `Strg+R` Aufnahme · `Strg+S` Schnappschuss · `Strg+E` Einstellungen · `Strg+T` Werkzeugleiste |
| Rundgang | zeigt die Kameras nacheinander groß (Dauer je Kamera in den Einstellungen); `Esc` beendet |

Werkzeug- und Statusleiste sind standardmäßig aus (Rechtsklick → Ansicht). Unter *Bildanpassung* wählen Sie getrennt für
Übersicht und Vollansicht: ganzes Bild mit schwarzen Rändern, Kachel füllen (Rand abgeschnitten) oder strecken.

## Kameras einrichten

Rechtsklick auf eine Kamera → *Kamera bearbeiten* (diese Kamera ist dann vorausgewählt) oder Einstellungen → *Kameras*.

| Feld | Bedeutung |
|---|---|
| Name / Kürzel | Anzeigename; das Kürzel (z. B. `haustuer`) wird von Home Assistant benutzt |
| Hauptstream (HD) | z. B. `rtsp://192.168.1.20:554/Streaming/Channels/101` (Hikvision), `rtsp://IP/axis-media/media.amp` (Axis), `rtsp://IP:554/h264Preview_01_main` (Reolink) |
| Substream | kleiner Stream für die Übersicht, z. B. `…/Channels/102`; „Passenden Substream eintragen“ schlägt ihn vor |
| Benutzer / Passwort | Zugangsdaten der Kamera (werden verschlüsselt gespeichert). Steht `benutzer:passwort@` in der Adresse, wird es automatisch hierher übernommen. |
| Quelle | Automatisch, RTSP (H.264/H.265/MJPEG), **Strom über ffmpeg** (HLS-Adressen `….m3u8`, RTMP, DASH, auch kurze mp4-Clips, die sich wiederholen), HTTP/HTTPS-MJPEG, JPEG-Einzelbilder (auch https – z. B. öffentliche Webcams von Parks, Wetterdiensten und Verkehrsbehörden; „Einzelbild-Takt“ passend einstellen) oder Testbild |
| HD verbunden halten | Vollansicht sofort scharf; aus = weniger Netzlast, Vollbild braucht 1–2 s |
| Bildanpassung | pro Kamera: wie in den Einstellungen, ganzes Bild, Kachel füllen oder strecken (z. B. Panorama-Kameras füllen) |
| Webseite | „Webseite öffnen“ öffnet die Kamera-Oberfläche im Browser |

**Übernehmen:** Einstellungen → *Kameras übernehmen* liest Kameras aus anderen Programmen (iSpy/Agent DVR `objects.xml`,
Einstellungsdateien, eingefügter Text). **ONVIF-Suche** findet Kameras im Netz und liest ihre Stream-Adressen.

**Codecs:** H.264 dekodiert NapCam mit Ciscos OpenH264-Datei (siehe [Decoder](#decoder-h264-cisco-und-ffmpeg-extern)).
H.265 (und auf Wunsch alles) über **ffmpeg**: `ffmpeg.exe` in einen Ordner `ffmpeg` neben NapCam legen oder systemweit
installieren (z. B. `winget install Gyan.FFmpeg`). Ohne ffmpeg nimmt die Übersicht bei H.265-Substreams automatisch den
Hauptstream.

**Quelle „Strom über ffmpeg“:** für alles, was ffmpeg lesen kann – vor allem HLS-Adressen (`https://…/playlist.m3u8`,
z. B. Straßenkameras von Verkehrsbehörden). Adressen mit `.m3u8`, `rtmp://` usw. erkennt „Automatisch“ selbst.
Das Bild läuft nur, solange die Kamera sichtbar ist (bis 960 Pixel Breite, 15 Bilder/s); geparkte Ströme werden getrennt
und beim Anzeigen neu gestartet (1–3 s). Aufnahme ist bei dieser Quelle nicht möglich.

## Layouts

Rechtsklick → *Layout …* öffnet die Auswahl mit Vorschaubildern: Raster (1 bis 24), Layouts mit 1, 2 oder 3 großen
Kacheln (große Kacheln zeigen den Hauptstream) und eigene Ansichten.
Eigene Ansichten: Einstellungen → *Eigene Ansichten* → *+ Neu*, Spalten/Zeilen wählen und im Raster mit der Maus über
mehrere Felder ziehen – daraus wird eine große Kachel. Klick auf eine große Kachel entfernt sie.

![Layout wählen](images/dlg_layout_de.jpg)

Reihenfolge: Einstellungen → Ansicht → *Kameras, die länger offline sind, nach hinten sortieren* (Standard aus, Zeit
einstellbar, Standard 10 Minuten ohne Bild): ausgefallene Kameras rücken ans Ende (und damit in die Minibild-Leiste),
laufende rücken vor. Die gespeicherte Reihenfolge bleibt dabei unverändert.

## Aufnahme und Schnappschuss

Aufgenommen wird der Hauptstream ohne Umrechnen: H.264/H.265 als MP4 (während der Aufnahme als `.mp4.part` in
absturzsicheren Stücken, beim Beenden wird daraus eine normale MP4; übrig gebliebene `.part`-Dateien wandelt NapCam beim
Start automatisch um; neue Datei alle N Minuten), MJPEG als `.mjpeg`. Ordner und Dateilänge unter Einstellungen →
*Aufnahme*. Schnappschüsse werden als PNG im selben Ordner gespeichert.

## Home Assistant (MQTT)

Einstellungen → *Home Assistant (MQTT)*: Server (meist der Mosquitto-Broker von Home Assistant), Port 1883, Benutzer,
Passwort einschalten. Mit „Geräte automatisch anlegen“ erscheinen in Home Assistant je Kamera eine Schaltfläche
„… anzeigen“, dazu „Übersicht“, „Ausblenden“ und ein Sensor „Ansicht“.

### Themen (Topics) – Basis `napcam`

| Topic | Inhalt | Wirkung |
|---|---|---|
| `napcam/show` | `haustuer` (Kürzel, Name oder Nummer) | Fenster nach vorn (auch aus dem Tray), Kamera groß |
| `napcam/show` | `{"camera":"haustuer","timeout":60}` | wie oben, nach 60 s zurück zur Übersicht (und in den Tray, falls es dort war) |
| `napcam/show` | `{"cameras":["haustuer","garten"]}` | mehrere Kameras gleichzeitig groß |
| `napcam/show` | `{"name":"Klingel","url":"rtsp://…","lores_url":"…","username":"…","password":"…"}` | zeigt eine Kamera, die in NapCam nicht eingerichtet ist (wird nicht gespeichert) |
| `napcam/show` | `{"camera":"haustuer","buttons":[…]}` | zusätzlich Tasten auf dem Bild |
| `napcam/show/<kamera>` | beliebig oder Sekunden | Kamera groß (Kurzform) |
| `napcam/buttons/<kamera>` | `[{"id":"tuer_auf","label":"Tür öffnen","color":"#2e7d32"}]` oder `{"buttons":[…],"timeout":60}`; leer = entfernen | bis zu 3 Tasten am unteren Bildrand oder unter dem Bild (Einstellung) |
| `napcam/command` | `grid`, `show`, `hide`, `toggle`, `record_start haustuer`, `record_stop haustuer`, `record_start alle`, `snapshot haustuer`, `settings`, `quit` | Befehle |
| `napcam/event` | `{"camera":"haustuer","button":"tuer_auf","label":"Tür öffnen"}` | **von NapCam**: Taste wurde gedrückt |
| `napcam/event/<kamera>` | `tuer_auf` | **von NapCam**: dieselbe Meldung, einfach auszuwerten |
| `napcam/status` | `online` / `offline` | **von NapCam**, gespeichert (retain), Last Will |
| `napcam/state` | `{"view":"grid","visible":true,"recording":[]}` | **von NapCam**, aktuelle Ansicht |

### Tasten (buttons)

Felder je Taste: `id` (wird zurückgemeldet), `label` (Beschriftung), `color` (Hintergrund: `#rrggbb` oder `red`,
`green`, `blue`, `orange`, `yellow`, `grey`, `purple`, `black`, `white`), `text_color` (optional), `hide_on_press`
(Tasten nach dem Drücken ausblenden). Mit `timeout` verschwinden die Tasten nach N Sekunden.

### Beispiele

```yaml
# Klingel: Haustür-Kamera groß, 60 s, mit zwei Tasten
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
          payload: >-
            {"camera": "haustuer", "timeout": 60,
             "buttons": [
               {"id": "tuer_auf", "label": "Tür öffnen", "color": "#2e7d32", "hide_on_press": true},
               {"id": "licht", "label": "Licht", "color": "orange"}]}

# Antwort auf die Taste "Tür öffnen"
  - alias: "NapCam: Tür öffnen"
    trigger:
      - platform: mqtt
        topic: napcam/event/haustuer
        payload: tuer_auf
    action:
      - action: lock.unlock
        target:
          entity_id: lock.haustuer

# Zwei Kameras bei Klingel am Tor
      - action: mqtt.publish
        data:
          topic: napcam/show
          payload: '{"cameras": ["tor", "einfahrt"], "timeout": 90}'

# Kamera mit Stream-Adresse aus Home Assistant
      - action: mqtt.publish
        data:
          topic: napcam/show
          payload: '{"name": "Klingel", "url": "rtsp://192.168.1.50:554/stream1", "username": "view", "password": "geheim", "timeout": 60}'

# Aufnahme starten, wenn Bewegung erkannt wird
      - action: mqtt.publish
        data:
          topic: napcam/command
          payload: record_start garten
```

Ist NapCam gesperrt (Passwort), zeigt ein Klingel-Ereignis die Kamera trotzdem, wenn „Klingel-Ereignis zeigt die Kamera
trotz Sperre“ an ist; zurück in der Übersicht ist es wieder gesperrt.

## Passwörter

Einstellungen → *Ansicht & Verhalten* → *Zugriffsschutz*: ein Passwort für die Kameraansicht (ganzes Programm) und/oder
für die Einstellungen. Gespeichert wird nur ein gesalzener Hash. Optional erneut fragen, wenn das Fenster aus dem Tray
kommt. Rechtsklick → *Sperren* sperrt sofort.
**Passwort vergessen:** NapCam beenden, in `napcam.xml` den Inhalt von `<view_password>` bzw. `<settings_password>` löschen.

## Dateien im Programmordner

| Datei | Inhalt |
|---|---|
| `napcam.exe` | das Programm |
| `napcam.xml` | alle Einstellungen. Kamera- und MQTT-Passwörter sind für Ihr Windows-Konto verschlüsselt (`dpapi:…`; ein Hash geht nicht, weil die Kamera das echte Passwort braucht). Ein Passwort darf hier auch im Klartext stehen – es wird beim nächsten Speichern verschlüsselt. Auf einem anderen PC/Konto müssen die Passwörter neu eingegeben werden. |
| `lang\en.lang` | englische Texte; als Vorlage für weitere Sprachen kopieren (z. B. `fr.lang`, erste Zeile `# name = Français`, Zeilen `Deutscher Text => Übersetzung`). Auswahl unter Ansicht → Sprache. Siehe [TRANSLATING.md](TRANSLATING.md). |
| `openh264-2.7.0-win64.dll` | H.264-Decoder von Cisco (wird auf Klick geladen) |
| `ffmpeg\ffmpeg.exe` | optional, für H.265 – nicht enthalten, selbst beschaffen |
| `NapCam-Hilfe.html`, `NapCam-Help.html`, `LIZENZEN.txt` | diese Anleitung und die Lizenzen |

Befehlszeile: `napcam --tray` (im Tray starten), `napcam --repair-recordings [ordner]` (Aufnahmen reparieren),
`napcam --check-recording datei.mp4 [bild.png]` (Aufnahme prüfen), `napcam --fetch-decoder` (Cisco-Decoder laden),
`napcam --probe-all` (alle Kameras testen, Ergebnis in der Konsole), `napcam --probe <adresse> [bild.png]` (eine Adresse testen).

## Decoder: H.264 (Cisco) und ffmpeg (extern)

**H.264** (fast alle Kameras): NapCam enthält aus Lizenzgründen keinen Decoder, sondern lädt **Ciscos offizielle
OpenH264-Datei** (`openh264-2.7.0-win64.dll`, ca. 1 MB, BSD-Lizenz). Beim ersten Bedarf fragt NapCam; ein Klick auf
*Jetzt von Cisco laden* holt die Datei von `ciscobinary.openh264.org`, prüft sie gegen Ciscos Prüfsummen und legt sie
neben `napcam.exe`. Vorher wird nichts geladen. Cisco übernimmt die H.264-Patentgebühren nur für Dateien, die von Cisco
selbst geladen werden – deshalb lädt jeder Nutzer sie direkt dort.
Auch möglich: *Datei selbst auswählen* (eine von Cisco bezogene Datei), Einstellungen → Ansicht → *H.264-Decoder (Cisco)*,
oder in der Eingabeaufforderung `napcam --fetch-decoder`. Offline-Rechner: die Datei `openh264-2.7.0-win64.dll.bz2` von
der Cisco-Adresse auf einem anderen PC laden, entpacken und neben `napcam.exe` legen.

**ffmpeg** ist **nicht enthalten** und optional. Es wird als eigenes Programm gestartet für **H.265**, für
Hardware-Dekodierung (Einstellung „Alles über ffmpeg“) und als Ersatz, wenn der eingebaute Decoder bei einer Kamera
versagt – oder wenn die Cisco-Datei fehlt. NapCam sucht ffmpeg in dieser Reihenfolge: 1. dem Pfad unter Einstellungen →
Ansicht → *ffmpeg* (Knopf *Wählen …*), 2. `ffmpeg\ffmpeg.exe` oder `ffmpeg.exe` neben `napcam.exe`, 3. dem Suchpfad
(PATH). Bezug: [gyan.dev/ffmpeg/builds](https://www.gyan.dev/ffmpeg/builds/) oder `winget install Gyan.FFmpeg`.
Für NapCam genügt `ffmpeg.exe` (ffprobe wird nicht gebraucht); eine kleine Ausgabe nur mit H.264/H.265 reicht.
ffmpeg steht unter der LGPL bzw. GPL, je nach Ausgabe.

## Probleme

| Meldung | Was tun |
|---|---|
| „Kamera antwortet nicht“ | Kamera aus, falsche IP, Port 554 gesperrt |
| „Anmeldung abgelehnt“ | Benutzer/Passwort prüfen |
| „Kamera hat die Verbindung getrennt“ | zu viele gleichzeitige Verbindungen zur Kamera (andere Programme, doppelte Einträge); „HD verbunden halten“ ausschalten hilft |
| „H.265 braucht ffmpeg“ | ffmpeg bereitstellen oder den Substream in der Kamera auf H.264 stellen |
| Bildfehler / Klötzchen | einzelne beschädigte Pakete der Kamera; NapCam überspringt sie. Häufig: Kamera-Einstellung „H.264+ / Smart Codec“ ausschalten, oder RTSP-Übertragung auf UDP stellen. |
