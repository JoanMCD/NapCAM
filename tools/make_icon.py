"""Draw the NapCam program icon (own design): rounded square with a night-blue to teal
gradient, a 2x2 tile grid (multiview) whose top-left tile is a glowing lens.
Writes assets/napcam.ico (16-256 px) and assets/icon_{16,24,32,48,64,128,256}.png."""
from PIL import Image, ImageDraw, ImageFilter
import os

S = 1024
os.makedirs('assets', exist_ok=True)


def lerp(a, b, t):
    return tuple(int(a[i] + (b[i] - a[i]) * t) for i in range(len(a)))


def render():
    # Gradient background
    top, bottom = (24, 34, 72), (10, 140, 150)
    grad = Image.new('RGBA', (S, S))
    gp = grad.load()
    for y in range(S):
        for x in range(S):
            t = (x * 0.35 + y * 0.65) / S
            gp[x, y] = lerp(top, bottom, t) + (255,)
    mask = Image.new('L', (S, S), 0)
    ImageDraw.Draw(mask).rounded_rectangle([0, 0, S - 1, S - 1], radius=int(S * 0.22), fill=255)
    img = Image.new('RGBA', (S, S), (0, 0, 0, 0))
    img.paste(grad, (0, 0), mask)

    d = ImageDraw.Draw(img, 'RGBA')
    m = int(S * 0.17)          # outer margin of the grid
    g = int(S * 0.06)          # gap between tiles
    t = (S - 2 * m - g) // 2   # tile size
    r = int(t * 0.22)
    tiles = [(m, m), (m + t + g, m), (m, m + t + g), (m + t + g, m + t + g)]
    # three plain tiles
    layer = Image.new('RGBA', (S, S), (0, 0, 0, 0))
    ld = ImageDraw.Draw(layer)
    for k, (x, y) in enumerate(tiles[1:]):
        a = (85, 60, 105)[k]
        ld.rounded_rectangle([x, y, x + t, y + t], radius=r, fill=(255, 255, 255, a))
    img.alpha_composite(layer)
    d = ImageDraw.Draw(img, 'RGBA')
    # lens tile: soft glow + ring + iris + pupil + highlight
    x, y = tiles[0]
    cx, cy = x + t // 2, y + t // 2
    glow = Image.new('RGBA', (S, S), (0, 0, 0, 0))
    ImageDraw.Draw(glow).ellipse([cx - t * 0.62, cy - t * 0.62, cx + t * 0.62, cy + t * 0.62], fill=(90, 230, 255, 150))
    glow = glow.filter(ImageFilter.GaussianBlur(S * 0.03))
    img.alpha_composite(glow)
    d = ImageDraw.Draw(img, 'RGBA')
    R = t * 0.55
    d.ellipse([cx - R, cy - R, cx + R, cy + R], fill=(245, 250, 255, 255))
    R2 = t * 0.40
    d.ellipse([cx - R2, cy - R2, cx + R2, cy + R2], fill=(20, 150, 200, 255))
    R3 = t * 0.26
    d.ellipse([cx - R3, cy - R3, cx + R3, cy + R3], fill=(70, 215, 255, 255))
    R4 = t * 0.13
    d.ellipse([cx - R4, cy - R4, cx + R4, cy + R4], fill=(12, 28, 60, 255))
    h = t * 0.075
    hx, hy = cx - t * 0.15, cy - t * 0.15
    d.ellipse([hx - h, hy - h, hx + h, hy + h], fill=(255, 255, 255, 235))
    # small red recording dot bottom-right of the last tile
    x, y = tiles[3]
    rd = t * 0.16
    d.ellipse([x + t - rd * 2.4, y + t - rd * 2.4, x + t - rd * 0.4, y + t - rd * 0.4], fill=(240, 60, 60, 255))
    return img


big = render()
sizes = [16, 24, 32, 48, 64, 128, 256]
imgs = {}
for s in sizes:
    im = big.resize((s, s), Image.LANCZOS)
    if s <= 32:
        im = im.filter(ImageFilter.UnsharpMask(radius=0.6, percent=60, threshold=0))
    imgs[s] = im
    im.save(f'assets/icon_{s}.png')
imgs[256].save('assets/napcam.ico', sizes=[(s, s) for s in sizes], append_images=[imgs[s] for s in sizes[:-1]])
big.resize((512, 512), Image.LANCZOS).save('assets/icon_preview.png')
print('ok')
