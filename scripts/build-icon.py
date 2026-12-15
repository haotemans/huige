"""Export the approved app artwork as a multi-size Windows icon."""
from pathlib import Path

from PIL import Image

ROOT = Path(__file__).resolve().parents[1]
SOURCE = ROOT / "assets/huige-app-icon.png"
DEST = ROOT / "assets/huige.ico"
SIZES = {(n, n) for n in (16, 24, 32, 48, 64, 128, 256)}


def main():
    with Image.open(SOURCE) as source:
        if source.mode != "RGBA" or source.width != source.height or source.width < 256:
            raise ValueError("Expected square RGBA app artwork at least 256 pixels wide")
        corners = [(0, 0), (source.width - 1, 0), (0, source.height - 1),
                   (source.width - 1, source.height - 1)]
        if any(source.getpixel(point)[3] != 0 for point in corners):
            raise ValueError("App artwork must have transparent corners")
        source.save(DEST, format="ICO", sizes=sorted(SIZES))
    with Image.open(DEST) as icon:
        if icon.ico.sizes() != SIZES:
            raise ValueError("Generated ICO does not contain every required size")
        for size in SIZES:
            icon.ico.getimage(size).load()


if __name__ == "__main__":
    main()
