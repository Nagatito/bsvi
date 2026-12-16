"""Export the approved PNG as tightly packed RGBA8 texture input."""

import argparse
from pathlib import Path

from PIL import Image


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path)
    parser.add_argument("destination", type=Path)
    args = parser.parse_args()

    with Image.open(args.source, formats=["PNG"]) as image:
        if image.size != (512, 512) or image.mode != "RGBA":
            parser.error("expected the 512 by 512 RGBA master export")
        pixels = image.tobytes("raw", "RGBA")

    args.destination.write_bytes(pixels)
    print(f"Wrote {args.destination} ({len(pixels)} bytes, 2048 bytes per row)")


if __name__ == "__main__":
    main()
