"""Draws the Mosaic icon. Run from this folder: python make_icon.py (needs Pillow)."""

from PIL import Image, ImageDraw

SIZES = [16, 20, 24, 32, 40, 48, 64, 128, 256]
BACK = (17, 22, 29, 255)
# (left, top, right, bottom) on a 64 unit grid, then colour.
TILES = [
    ((8, 8, 35, 40), (46, 125, 209)),
    ((38, 8, 56, 27), (201, 82, 72)),
    ((38, 30, 56, 40), (204, 160, 92)),
    ((8, 43, 25, 56), (200, 102, 160)),
    ((28, 43, 56, 56), (38, 158, 128)),
]


def draw(size):
    # Drawn large and shrunk, which smooths the corners.
    big = 1024
    unit = big / 64
    image = Image.new("RGBA", (big, big), (0, 0, 0, 0))
    pen = ImageDraw.Draw(image)
    pen.rounded_rectangle((0, 0, big - 1, big - 1), radius=12 * unit, fill=BACK)
    for box, colour in TILES:
        pen.rounded_rectangle([v * unit for v in box], radius=2.5 * unit, fill=colour)
    return image.resize((size, size), Image.LANCZOS)


images = [draw(s) for s in SIZES]
images[-1].save("icon.ico", sizes=[(s, s) for s in SIZES], append_images=images[:-1])
images[-1].save("icon.png")
# Raw pixels for the window icon, so the app needs no image decoder.
with open("icon.rgba", "wb") as out:
    out.write(images[-1].tobytes())
