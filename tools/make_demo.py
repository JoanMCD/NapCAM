"""Create (or refresh) the demo folder  target/demo  next to the normal program folder:
a second copy of NapCam with its own settings file (English, 24 public live webcams from
all over the world) - used for the pictures in the GitHub documentation.

    python tools/make_demo.py                    refresh the program files, keep napcam.xml
    python tools/make_demo.py --reset            also rewrite napcam.xml (and CAMERAS.md):
                                                 24 public-domain webcams of US national parks (default)
    python tools/make_demo.py --reset --world    the same with 24 webcams from all over the world
                                                 (16 with live video, needs ffmpeg; pictures belong to the operators)

Only official public webcams (national parks, volcano observatories, weather services, road
authorities, space agencies, observatories, panorama-camera operators) that publish a
refreshing still picture. NapCam polls them (snapshot mode).
"""
import os, re, shutil, sys
from xml.sax.saxutils import escape

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SRC = os.path.join(ROOT, 'target', 'debug')
DEMO = os.path.join(ROOT, 'target', 'demo')

PANO = 'https://live-image.panomax.com/cams/{}/recent_reduced.jpg'
HVO = 'https://volcanoes.usgs.gov/observatories/hvo/cams/{}/images/M.jpg'
HKO = 'https://www.hko.gov.hk/wxinfo/aws/hko_mica/{0}/latest_{1}.jpg'
CAL = 'https://wzmedia.dot.ca.gov/{}.stream/playlist.m3u8'
TFL = 'https://s3-eu-west-1.amazonaws.com/jamcams.tfl.gov.uk/{}.mp4'
CALTRANS = 'California Department of Transportation (Caltrans), live video (HLS)'
CALWEB = 'https://cwwp2.dot.ca.gov/vm/iframemap.htm'
TFLSRC = 'Transport for London JamCams, 10 s video clips (loop)'
TFLWEB = 'https://www.tfl.gov.uk/traffic/status/'

# name, continent, url, interval seconds (stills), fit override, web page, source
# Streams (.m3u8 / .mp4) are read through ffmpeg ("Stream via ffmpeg" source); the rest are refreshing stills.
WORLD = [
    ('Bay Bridge, San Francisco', 'North America', CAL.format('D4/W80_at_SFOBB_Incline'), 0, '', CALWEB, CALTRANS),
    ('Oakland, California', 'North America', CAL.format('D4/E580_at_High_St'), 0, '', CALWEB, CALTRANS),
    ('Downtown Los Angeles', 'North America', CAL.format('D7/CCTV-188'), 0, '', CALWEB, CALTRANS),
    ('Financial District, LA', 'North America', CAL.format('D7/CCTV-186'), 0, '', CALWEB, CALTRANS),
    ('Hollywood Boulevard, LA', 'North America', CAL.format('D7/CCTV-607'), 0, '', CALWEB, CALTRANS),
    ('Santa Monica, California', 'North America', CAL.format('D7/CCTV-101'), 0, '', CALWEB, CALTRANS),
    ('LAX Airport area', 'North America', CAL.format('D7/CCTV-862'), 0, '', CALWEB, CALTRANS),
    ('Long Beach Pier', 'North America', CAL.format('D7/CCTV-959'), 0, '', CALWEB, CALTRANS),
    ('Pasadena, California', 'North America', CAL.format('D7/CCTV-449'), 0, '', CALWEB, CALTRANS),
    ('Disneyland Drive, Anaheim', 'North America', CAL.format('D12/NB5DisneylandDr'), 0, '', CALWEB, CALTRANS),
    ('Piccadilly Circus, London', 'Europe', TFL.format('00001.07450'), 0, '', TFLWEB, TFLSRC),
    ('Trafalgar Square, London', 'Europe', TFL.format('00001.06502'), 0, '', TFLWEB, TFLSRC),
    ('Parliament Square, London', 'Europe', TFL.format('00001.06501'), 0, '', TFLWEB, TFLSRC),
    ('Tower Bridge, London', 'Europe', TFL.format('00001.03500'), 0, '', TFLWEB, TFLSRC),
    ('Marble Arch, London', 'Europe', TFL.format('00001.08850'), 0, '', TFLWEB, TFLSRC),
    ('Hyde Park Corner, London', 'Europe', TFL.format('00001.06515'), 0, '', TFLWEB, TFLSRC),
    ('Hong Kong Harbour 1', 'Asia', HKO.format('ic1', 'IC1'), 30, '', 'https://www.hko.gov.hk/en/wxinfo/ts/index_webcam.htm', 'Hong Kong Observatory'),
    ('Hong Kong Harbour 2', 'Asia', HKO.format('cp1', 'CP1'), 30, '', 'https://www.hko.gov.hk/en/wxinfo/ts/index_webcam.htm', 'Hong Kong Observatory'),
    ('Maizuru, Japan', 'Asia', PANO.format(7092), 30, '', 'https://goroskytower.panomax.com/', 'Panomax'),
    ('North Cape, Norway', 'Europe', PANO.format(5067), 30, '', 'https://nordkapp.panomax.com/', 'Panomax'),
    ('Azores, Portugal', 'Europe', PANO.format(6845), 30, '', 'https://angradoheroismo.panomax.com/', 'Panomax'),
    ('Table Mountain, S. Africa', 'Africa', PANO.format(5058), 30, '', 'https://tablemountain.panomax.com/', 'Panomax'),
    ('Cerro Tololo, Chile', 'South America', 'https://www.ctio.noirlab.edu/~seecam/CTIO_webcam.jpg', 30, '', 'https://noirlab.edu/science/observing-noirlab/weather-webcams/cerro-tololo/tololo-webcams', 'NSF NOIRLab / CTIO'),
    ('Kilauea, Hawaii', 'North America', HVO.format('K2cam'), 30, '', 'https://www.nps.gov/havo/learn/photosmultimedia/webcams.htm', 'USGS Hawaiian Volcano Observatory'),
]


# Public-domain set (default): webcams of US federal agencies (National Park Service, USGS).
# Works of the US federal government are in the public domain (17 U.S.C. 105), so pictures
# of this set may be used in the GitHub documentation.
NPS = 'https://www.nps.gov/'
ARD = 'https://home.nps.gov/featurecontent/ard/webcams/images/{}large.jpg'
NPSSRC = 'US National Park Service (public domain)'
USGSSRC = 'US Geological Survey (public domain)'


def nps(park):
    return f'https://www.nps.gov/{park}/learn/photosmultimedia/webcams.htm'


PARKS = [
    ('Grand Canyon, Arizona', 'North America', ARD.format('grca'), 60, '', nps('grca'), NPSSRC),
    ('Washington Monument, DC', 'North America', ARD.format('wash'), 60, '', nps('nama'), NPSSRC),
    ('Crater Lake, Oregon', 'North America', NPS + 'webcams-crla/camerasinnott.jpg', 60, '', nps('crla'), NPSSRC),
    ('Longs Peak, Colorado', 'North America', NPS + 'webcams-romo/longs_peak.jpg', 60, '', nps('romo'), NPSSRC),
    ('Kilauea, Hawaii', 'North America', 'https://volcanoes.usgs.gov/observatories/hvo/cams/K2cam/images/M.jpg', 60, '', 'https://www.usgs.gov/volcanoes/kilauea/webcams', USGSSRC),
    ('Bryce Canyon, Utah', 'North America', ARD.format('brda'), 60, '', nps('brca'), NPSSRC),
    ('Lake Powell, Arizona', 'North America', NPS + 'webcams-glca/ww2.jpg', 60, '', nps('glca'), NPSSRC),
    ('Yosemite, Merced River', 'North America', 'https://usgs-nims-images.s3.amazonaws.com/overlay/CA_Merced_River_at_Happy_Isles_Bridge_Yosemite/CA_Merced_River_at_Happy_Isles_Bridge_Yosemite_newest.jpg', 60, '', 'https://apps.usgs.gov/hivis/', USGSSRC),
    ('Two Medicine, Glacier NP', 'North America', NPS + 'webcams-glac/TwoMedicine.jpg', 60, '', nps('glac'), NPSSRC),
    ('Dinosaur, Utah', 'North America', NPS + 'webcams-dino/quarrycamera.jpg', 60, '', nps('dino'), NPSSRC),
    ('Black Canyon, Colorado', 'North America', NPS + 'webcams-blca/sr2.jpg', 60, '', nps('blca'), NPSSRC),
    ('El Capitan, Texas', 'North America', NPS + 'webcams-gumo/gumo2.jpg', 60, '', nps('gumo'), NPSSRC),
    ('Big Bend, Texas', 'North America', ARD.format('bibe'), 60, '', nps('bibe'), NPSSRC),
    ('Mount Rainier, Washington', 'North America', NPS + 'webcams-mora/mountain.jpg', 60, '', nps('mora'), NPSSRC),
    ('Sequoia, California', 'North America', ARD.format('seki'), 60, '', nps('seki'), NPSSRC),
    ('Mauna Loa, Hawaii', 'North America', 'https://volcanoes.usgs.gov/observatories/hvo/cams/MLcam/images/M.jpg', 60, '', 'https://www.usgs.gov/volcanoes/mauna-loa/webcams', USGSSRC),
    ('Painted Canyon, N. Dakota', 'North America', ARD.format('thro'), 60, '', nps('thro'), NPSSRC),
    ('Great Smoky Mountains', 'North America', ARD.format('grsm'), 60, '', nps('grsm'), NPSSRC),
    ('Shenandoah, Virginia', 'North America', ARD.format('shen'), 60, '', nps('shen'), NPSSRC),
    ('New River Gorge, W. Va.', 'North America', NPS + 'webcams-neri/image.jpg', 60, '', nps('neri'), NPSSRC),
    ('Glacier Bay, Alaska', 'North America', NPS + 'webcams-glba/TlingitTrail.jpg', 60, '', nps('glba'), NPSSRC),
    ('Denali, Alaska', 'North America', ARD.format('dena'), 60, '', nps('dena'), NPSSRC),
    ('Roosevelt Arch, Yellowstone', 'North America', NPS + 'webcams-yell/mammoth_arch.jpg', 60, '', nps('yell'), NPSSRC),
    ('Acadia, Maine', 'North America', ARD.format('acad'), 60, '', nps('acad'), NPSSRC),
]

CAMS = WORLD if '--world' in sys.argv else PARKS


def is_stream(url):
    return '.m3u8' in url or url.endswith('.mp4')


def slug(s):
    s = s.lower()
    for a, b in (('ä', 'ae'), ('ö', 'oe'), ('ü', 'ue'), ('ß', 'ss')):
        s = s.replace(a, b)
    s = re.sub(r'\(.*?\)', '', s)
    return re.sub(r'[^a-z0-9]+', '_', s).strip('_')


def xml():
    out = ['<?xml version="1.0" encoding="UTF-8"?>',
           '<!-- NapCam demo settings: 24 public live webcams from all over the world (English). -->',
           '<napcam>']
    for name, cont, url, iv, fit, web, src in CAMS:
        out += ['  <cameras>',
                f'    <name>{escape(name)}</name>',
                f'    <id>{slug(name)}</id>',
                '    <enabled>true</enabled>',
                f'    <kind>{"stream" if is_stream(url) else "snapshot"}</kind>',
                f'    <hires_url>{escape(url)}</hires_url>',
                '    <lores_url></lores_url>',
                f'    <snapshot_interval_ms>{max(iv, 1) * 1000}</snapshot_interval_ms>',
                '    <keep_hires_connected>false</keep_hires_connected>',
                f'    <web_url>{escape(web)}</web_url>',
                f'    <fit>{fit}</fit>',
                '  </cameras>']
    out += ['  <view>',
            '    <layout>l6x4</layout>',
            '    <language>en</language>',
            '    <fit_grid>fill</fit_grid>',
            '    <fit_single>fit</fit_single>',
            '    <show_names>true</show_names>',
            '    <show_clock>true</show_clock>',
            '    <close_to_tray>true</close_to_tray>',
            '    <start_in_tray>false</start_in_tray>',
            '  </view>',
            '  <window>',
            '    <w>1600</w>',
            '    <h>900</h>',
            '  </window>',
            '</napcam>', '']
    return '\n'.join(out)


def credits():
    lines = ['# Demo cameras', '',
             *(['The demo folder shows 24 **public live webcams**. 16 of them are real **video** (California road cameras as HLS streams,',
               'London JamCams as 10-second clips that loop) read through ffmpeg ("Stream via ffmpeg" source, needs `ffmpeg\\ffmpeg.exe`);',
               'the others are refreshing still pictures (snapshot mode, every 30 s). Pictures belong to the operators named below - they are',
               'used here only to show the program; please check each operator\'s terms before reusing them.']
               if CAMS is WORLD else
              ['The demo folder shows 24 **public webcams of US national parks and volcano observatories** (refreshing still pictures).',
               'They are run by the US National Park Service and the US Geological Survey; works of the US federal government are',
               'in the public domain.']), '',
             '| # | Place | Continent | Source | Web page |', '|---|---|---|---|---|']
    for i, (name, cont, url, iv, fit, web, src) in enumerate(CAMS, 1):
        lines.append(f'| {i} | {name} | {cont} | {src} | {web} |')
    lines += ['', 'Image addresses (for the settings): see `napcam.xml` in this folder.', '']
    return '\n'.join(lines)


def main():
    reset = '--reset' in sys.argv
    os.makedirs(DEMO, exist_ok=True)
    exe = os.path.join(DEMO, 'napcam.exe')
    if os.path.exists(exe):
        try:
            os.remove(exe)
        except OSError:
            import time
            os.rename(exe, os.path.join(DEMO, f'napcam.old-{int(time.time())}.exe'))
    shutil.copy2(os.path.join(SRC, 'napcam.exe'), exe)
    for f in os.listdir(DEMO):
        if f.startswith('napcam.old-'):
            try:
                os.remove(os.path.join(DEMO, f))
            except OSError:
                pass
    ff = os.path.join(SRC, 'ffmpeg')
    if os.path.isdir(ff) and not os.path.exists(os.path.join(DEMO, 'ffmpeg', 'ffmpeg.exe')):
        os.makedirs(os.path.join(DEMO, 'ffmpeg'), exist_ok=True)
        for f in ('ffmpeg.exe', 'LICENSE', 'README.txt'):
            if os.path.exists(os.path.join(ff, f)):
                shutil.copy2(os.path.join(ff, f), os.path.join(DEMO, 'ffmpeg', f))
    # language template and manuals are written by the program on its first start
    xml_path = os.path.join(DEMO, 'napcam.xml')
    if reset or not os.path.exists(xml_path):
        open(xml_path, 'w', encoding='utf-8', newline='\n').write(xml())
        open(os.path.join(DEMO, 'CAMERAS.md'), 'w', encoding='utf-8', newline='\n').write(credits())
        print('settings written:', xml_path)
    print('demo folder:', DEMO, '| cameras:', len(CAMS))


if __name__ == '__main__':
    main()
