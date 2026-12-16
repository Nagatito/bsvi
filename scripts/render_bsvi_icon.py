"""Export the approved B/S monogram for the native phone icon."""
from pathlib import Path
from PIL import Image, ImageDraw
import math

ASSETS = Path(__file__).resolve().parent.parent / "assets" / "icons"
SIZE = 512
SCALE = 3

# Coordinates are shared by the vector master and the raster export.
B = [
    [("M",132,128),("Q",132,118,144,118),("L",257,118),
     ("C",302,118,337,143,337,182),("C",337,209,324,227,303,238),
     ("C",330,246,345,270,345,295),("C",345,338,308,368,257,368),
     ("L",144,368),("Q",132,368,132,356)],
    [("M",188,164),("L",248,164),("C",272,164,282,176,282,190),
     ("C",282,205,270,216,248,216),("L",188,216)],
    [("M",188,261),("L",251,261),("C",276,261,289,275,289,290),
     ("C",289,307,276,320,252,320),("L",188,320)],
]
S = [[("M",386,312),("C",401,312,414,319,421,330),("L",404,340),
      ("C",399,333,393,330,386,330),("C",378,330,374,333,374,337),
      ("C",374,343,381,344,391,347),("C",408,351,421,358,421,374),
      ("C",421,391,407,402,386,402),("C",368,402,354,394,347,381),
      ("L",364,371),("C",369,379,377,384,387,384),("C",395,384,401,381,401,376),
      ("C",401,370,393,368,382,366),("C",366,362,354,356,354,339),
      ("C",354,323,367,312,386,312)]]

def points(outline):
    previous = (0, 0)
    for command, *coords in outline:
        end = tuple(coords[-2:])
        if command in ("M", "L"):
            yield tuple(v * SCALE for v in end)
        else:
            controls = [previous, *zip(coords[::2], coords[1::2])]
            degree = len(controls) - 1
            for step in range(1, 33):
                t = step / 32
                yield tuple(SCALE * sum(math.comb(degree, i) * (1-t)**(degree-i) * t**i * point[d]
                                      for i, point in enumerate(controls)) for d in (0, 1))
        previous = end

def vector(paths):
    return " ".join(" ".join(f"{op} {' '.join(map(str, coords))}" for op, *coords in contour)
                    + " Z" for contour in paths)

def export():
    ASSETS.mkdir(parents=True, exist_ok=True)
    svg = f"""<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 512 512">
  <defs>
    <linearGradient id="brand" x2="100%" y2="100%">
      <stop stop-color="#A66AFB"/><stop offset="1" stop-color="#A20B76"/>
    </linearGradient>
  </defs>
  <circle cx="256" cy="256" r="248" fill="url(#brand)"/>
  <path fill="#fff" fill-rule="evenodd" d="{vector(B + S)}"/>
</svg>
"""
    (ASSETS / "bsvi.svg").write_text(svg, encoding="utf-8")
    side = SIZE * SCALE
    gradient = Image.new("RGB", (side, side))
    gradient.putdata([
        tuple(round(start + (end-start)*((x+y)/(2*(side-1))))
              for start,end in zip((166,106,251),(162,11,118)))
        for y in range(side) for x in range(side)
    ])
    alpha = Image.new("L", (side, side))
    ImageDraw.Draw(alpha).ellipse((8*SCALE, 8*SCALE, 504*SCALE, 504*SCALE), fill=255)
    white = Image.new("L", (side, side))
    draw = ImageDraw.Draw(white)
    for i, outline in enumerate(B):
        draw.polygon(list(points(outline)), fill=255 if i == 0 else 0)
    draw.polygon(list(points(S[0])), fill=255)
    gradient.paste((255,255,255), mask=white)
    gradient.putalpha(alpha)
    gradient.resize((SIZE, SIZE), Image.Resampling.LANCZOS).save(ASSETS / "bsvi.png")

if __name__ == "__main__":
    export()
