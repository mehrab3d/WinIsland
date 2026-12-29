"""Rebuild the WinIsland robot setup icon with Python and Pillow."""
from io import BytesIO
from pathlib import Path
from struct import pack

from PIL import Image, ImageDraw, ImageFilter


def icon(size):
    # Work in 256-unit coordinates and give the smallest icons a thicker rim.
    scale = 4
    side = 256 * scale
    small = size <= 32
    canvas = Image.new("RGBA", (side, side))
    ramp = Image.linear_gradient("L").resize(canvas.size)

    def rounded(box, radius):
        mask = Image.new("L", canvas.size)
        left, top, right, bottom = (v * scale for v in box)
        ImageDraw.Draw(mask).rounded_rectangle(
            (left, top, right - 1, bottom - 1), radius=radius * scale, fill=255
        )
        return mask

    def paint(mask, top, bottom, y1, y2):
        weight = ramp.point(lambda y: (y - y1) * 255 / (y2 - y1))
        fill = Image.composite(
            Image.new("RGB", canvas.size, bottom), Image.new("RGB", canvas.size, top), weight
        )
        canvas.paste(fill, mask=mask)

    # A rounded glass face with a cool edge that reads on both themes.
    inset = 9 if small else 4
    paint(rounded((4, 49, 252, 207), 79), "#C3E7EC", "#608593", 49, 207)
    paint(rounded((4 + inset, 49 + inset, 252 - inset, 207 - inset), 79 - inset),
          "#273642", "#06090F", 53, 180)
    if not small:
        paint(rounded((13, 58, 243, 198), 70), "#111A23", "#05090E", 58, 155)

    # Two softly lit Vector eyes. Pixel-sized highlights merge at taskbar scale.
    eyes = Image.new("L", canvas.size)
    rx, ry = (23, 33) if small else (21, 30)
    for x in (87, 169):
        eyes.paste(255, mask=rounded((x - rx, 128 - ry, x + rx, 128 + ry), rx * 0.78))
    glow = eyes.filter(ImageFilter.GaussianBlur(14 * scale)).point(lambda a: a * 0.35)
    canvas.paste("#17FBC6", mask=glow)
    paint(eyes, "#B5FFEA", "#42E7BD", 98, 158)

    return canvas.resize((size, size), Image.Resampling.LANCZOS)


def frame(image):
    if image.width >= 128:
        stream = BytesIO()
        image.save(stream, format="PNG")
        return stream.getvalue()
    # Smaller entries use Windows DIBs with a 32-bit XOR and padded AND mask.
    n = image.width
    data = image.transpose(Image.Transpose.FLIP_TOP_BOTTOM).tobytes("raw", "BGRA")
    mask = bytearray(((n + 31) // 32) * 4 * n)
    for i, alpha in enumerate(data[3::4]):
        if not alpha:
            mask[(i // n) * (len(mask) // n) + i % n // 8] |= 128 >> (i % 8)
    return pack("<IiiHHIIiiII", 40, n, n * 2, 1, 32, 0, len(data), 0, 0, 0, 0) + data + mask


if __name__ == "__main__":
    sizes = (16, 20, 24, 32, 40, 48, 64, 96, 128, 256)
    directory = bytearray(pack("<HHH", 0, 1, len(sizes)))
    payload = bytearray()
    for size in sizes:
        raw = frame(icon(size))
        offset = 6 + len(sizes) * 16 + len(payload)
        directory.extend(pack("<BBBBHHII", size % 256, size % 256, 0, 0, 1, 32, len(raw), offset))
        payload.extend(raw)
    target = Path(__file__).resolve().parents[1] / "assets" / "WinIsland-Setup.ico"
    target.parent.mkdir(exist_ok=True)
    target.write_bytes(directory + payload)
