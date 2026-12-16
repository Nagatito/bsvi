from pathlib import Path
import sys
from PIL import Image, ImageDraw, ImageFont

W, H = 512, 1024
BG, WHITE, LAVENDER = "#191a20", "#f7f7f8", "#ceadff"
fonts = Path("C:/Windows/Fonts")
icon = Image.open(sys.argv[1]).convert("RGBA")
out = Path(sys.argv[2])
version = sys.argv[3].removesuffix("-dev")

def label(draw, xy, value, size, color=WHITE, bold=False, anchor=None):
    font = ImageFont.truetype(str(fonts / ("segoeuib.ttf" if bold else "segoeui.ttf")), size)
    draw.text(xy, value, fill=color, font=font, anchor=anchor)

def screen(title, centered=False):
    canvas = Image.new("RGBA",(W,H),BG)
    d = ImageDraw.Draw(canvas)
    d.line([(45,30),(31,45),(45,60)],fill=LAVENDER,width=5)
    label(d,(256 if centered else 67,45),title,33 if centered else 36,bold=True,
          anchor="mm" if centered else "lm")
    if centered:
        d.line((20, 79, 492, 79), fill="#3d3949", width=2)
    return canvas,d

def save(canvas,name):
    (out / (name + ".rgba")).write_bytes(canvas.tobytes())

for pt in (False, True):
    suffix = "-pt" if pt else ""
    custom = "Pap\u00e9is de parede" if pt else "Custom wallpapers"
    settings = "Configura\u00e7\u00f5es" if pt else "Settings"
    ringtones = "Toques" if pt else "Ringtones"
    canvas,d = screen("BSVI")
    d.rectangle((0,82,W,197),fill="#2b2a36")
    canvas.alpha_composite(icon.resize((82,82),Image.Resampling.LANCZOS),(28,98))
    label(d,(128,118),"BetterSettings",28,bold=True,anchor="lm")
    label(d,(128,159),f"v{version}",23,LAVENDER,anchor="lm")
    header = canvas
    home_entries = [(222, custom, "home"), (309, ringtones, "home-ringtones"),
                    (396, settings, "home-settings")]
    for _, _, selected in home_entries:
        canvas = header.copy()
        d = ImageDraw.Draw(canvas)
        for top, text, entry in home_entries:
            focused = selected == entry
            d.rounded_rectangle((19,top,493,top+70),14,fill="#332b43" if focused else "#23242d",
                                outline=WHITE if focused else "#383944",width=3 if focused else 2)
            label(d,(37,top+35),text,29,WHITE,bold=True,anchor="lm")
            d.line([(456,top+23),(467,top+35),(456,top+47)],fill=LAVENDER,width=4)
        save(canvas,selected+suffix)

    canvas,d = screen(settings, centered=True)
    label(d,(25,115),"Papéis de parede" if pt else "Wallpapers",23,"#b8b3c3",anchor="lm")
    label(d,(25,416),"Geral" if pt else "General",23,"#b8b3c3",anchor="lm")
    for top,title in [
        (141,"Usar papéis personalizados" if pt else "Use custom wallpapers"),
        (224,"Desfocar fundo" if pt else "Blur wallpaper"),
        (307,"Pap\u00e9is de parede aleat\u00f3rios" if pt else "Random wallpapers"),
        (442,"Idioma" if pt else "Language"),
    ]:
        d.rounded_rectangle((19,top,492,top+71),13,fill="#262630",outline="#3d3949",width=2)
        label(d,(38,top+36),title,26,anchor="lm")
    save(canvas,"settings"+suffix)

    canvas,d = screen(custom)
    save(canvas,"gallery"+suffix)

    canvas,d = screen(ringtones, centered=True)
    d.line((20, 911, 492, 911), fill="#383944", width=2)
    save(canvas,"ringtones"+suffix)

symbols = Image.new("RGBA", (32, 24 * 3))
d = ImageDraw.Draw(symbols)
d.ellipse((4, 0, 27, 23), outline=LAVENDER, width=2)
d.ellipse((11, 0, 20, 23), outline=LAVENDER)
d.line((4, 12, 27, 12), fill=LAVENDER)
d.rounded_rectangle((0, 26, 31, 46), 2, fill="#009739")
d.polygon([(4, 36), (16, 28), (28, 36), (16, 44)], fill="#ffdf00")
d.ellipse((11, 31, 21, 41), fill="#002776")
d.line((12, 34, 20, 37), fill=WHITE)
for stripe in range(13):
    d.rectangle((0, 50 + stripe * 21 // 13, 31, 49 + (stripe + 1) * 21 // 13),
                fill="#b31942" if stripe % 2 == 0 else WHITE)
d.rectangle((0, 50, 13, 60), fill="#3c3b6e")
for star in range(12):
    d.point((2 + star % 4 * 3, 52 + star // 4 * 3), fill=WHITE)
save(symbols, "language-symbols")

# Supersample the warning badge so the outline stays readable on the phone.
triangle = [(80,25),(30,120),(130,120)]
for name, fill, outline in [
    ("crop-warning", "#ffcf40", "#ffe8a0"),
    ("animation-warning", "#ff5368", "#ffb2bc"),
]:
    badge = Image.new("RGBA", (160, 152))
    d = ImageDraw.Draw(badge)
    d.rounded_rectangle((3,7,156,148),radius=31,fill=(21,17,26,225))
    d.polygon(triangle,fill=fill)
    d.line(triangle+[triangle[0]],fill=outline,width=7,joint="curve")
    d.rounded_rectangle((75,58,85,88),radius=5,fill="#251824")
    d.ellipse((75,97,85,107),fill="#251824")
    save(badge.resize((40,38),Image.Resampling.LANCZOS), name)

atlas = Image.new("L",(224*16,28))
d = ImageDraw.Draw(atlas)
font = ImageFont.truetype(str(fonts / "consola.ttf"),24)
for i in range(224):
    d.text((i*16+8,14),chr(i+32),font=font,fill=255,anchor="mm")
(out / "glyphs.bin").write_bytes(atlas.tobytes())
