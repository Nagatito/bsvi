from pathlib import Path
import math
import sys
from PIL import Image, ImageDraw, ImageFont

W, H = 512, 1024
BG, WHITE, LAVENDER = "#191a20", "#f7f7f8", "#ceadff"
fonts = Path("C:/Windows/Fonts")
out = Path(sys.argv[1])
version = sys.argv[2].removesuffix("-dev")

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

def home_icon(draw, x, y, entry, color):
    if entry == "home":
        draw.rounded_rectangle((x-14, y-11, x+14, y+11), 3, outline=color, width=2)
        draw.ellipse((x+4, y-6, x+8, y-2), fill=color)
        draw.line([(x-11, y+7), (x-4, y), (x+1, y+4), (x+6, y+1), (x+11, y+7)], fill=color, width=2)
    elif entry == "home-ringtones":
        draw.arc((x-9, y-12, x+9, y+7), 180, 360, fill=color, width=3)
        draw.line([(x-9, y-2), (x-9, y+5), (x-12, y+8), (x+12, y+8), (x+9, y+5), (x+9, y-2)], fill=color, width=3)
        draw.arc((x-4, y+7, x+4, y+14), 0, 180, fill=color, width=2)
    else:
        points = []
        for index in range(32):
            angle = math.tau * index / 32
            radius = 13 if index % 4 in (1, 2) else 10
            points.append((x + radius * math.cos(angle), y + radius * math.sin(angle)))
        draw.line(points + points[:1], fill=color, width=2, joint="curve")
        draw.ellipse((x-4, y-4, x+4, y+4), outline=color, width=2)

for pt in (False, True):
    suffix = "-pt" if pt else ""
    custom = "Pap\u00e9is de parede" if pt else "Custom wallpapers"
    settings = "Configura\u00e7\u00f5es" if pt else "Settings"
    ringtones = "Toques" if pt else "Ringtones"
    canvas,d = screen("BetterSettings")
    d.line((23,91,489,91), fill="#413a4a", width=2)
    label(d,(25,123),"Personaliza\u00e7\u00e3o" if pt else "Personalization",22,"#bdb9c8",anchor="lm")
    label(d,(25,359),"Aplicativo" if pt else "App",22,"#bdb9c8",anchor="lm")
    label(d,(256,975),f"v{version}",19,"#bdb9c8",anchor="mm")
    header = canvas
    home_entries = [(150, "home"), (241, "home-ringtones"), (386, "home-settings")]
    for _, selected in home_entries:
        canvas = header.copy()
        d = ImageDraw.Draw(canvas)
        for top, entry in home_entries:
            focused = selected == entry
            ink = "#c79df7" if focused else "#beb5ce"
            d.rounded_rectangle((23,top,488,top+82),12,fill="#332b43" if focused else "#23242d",
                                outline=ink if focused else "#3c3848",width=2 if focused else 1)
            home_icon(d,55,top+41,entry,ink)
            d.line([(460,top+33),(468,top+41),(460,top+49)],fill=ink,width=2)
        save(canvas,selected+suffix)

    canvas,d = screen(settings, centered=True)
    label(d,(25,115),"Papéis de parede" if pt else "Wallpapers",23,"#b8b3c3",anchor="lm")
    label(d,(25,582),ringtones,23,"#b8b3c3",anchor="lm")
    label(d,(25,707),"Geral" if pt else "General",23,"#b8b3c3",anchor="lm")
    for top,title in [
        (141,"Usar papéis personalizados" if pt else "Use custom wallpapers"),
        (224,"FPS da animação" if pt else "Animation FPS"),
        (307,"Qualidade de imagem" if pt else "Image quality"),
        (390,"Desfocar fundo" if pt else "Blur wallpaper"),
        (473,"Aleatório" if pt else "Random"),
        (733,"Idioma" if pt else "Language"),
    ]:
        d.rounded_rectangle((19,top,492,top+71),13,fill="#262630",outline="#3d3949",width=2)
        label(d,(38,top+36),title,22 if top in (224, 307) else 26,anchor="lm")
    save(canvas,"settings"+suffix)

    canvas,d = screen(custom if pt else "Wallpapers")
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
def indicator():
    badge = Image.new("RGBA", (160, 152))
    ImageDraw.Draw(badge).rounded_rectangle((3,7,156,148),radius=31,fill=(21,17,26,225))
    return badge

star_points = [(12,2),(15,9),(22,9),(17,14),(19,21),(12,17),(5,21),(7,14),(2,9),(9,9)]
for name, fill, outline in [
    ("crop-warning", "#ffcf40", "#ffe8a0"),
    ("animation-warning", "#ff5368", "#ffb2bc"),
]:
    badge = indicator()
    d = ImageDraw.Draw(badge)
    d.polygon(triangle,fill=fill)
    d.line(triangle+[triangle[0]],fill=outline,width=7,joint="curve")
    d.rounded_rectangle((75,58,85,88),radius=5,fill="#251824")
    d.ellipse((75,97,85,107),fill="#251824")
    save(badge.resize((40,38),Image.Resampling.LANCZOS), name)

for name in ("favorite", "active"):
    badge = indicator()
    d = ImageDraw.Draw(badge)
    if name == "favorite":
        d.polygon([(32 + x * 4, 30 + y * 4) for x, y in star_points], fill="#facc5f")
    else:
        d.line([(46,76),(68,96),(112,52)], fill=WHITE, width=12, joint="curve")
    save(badge.resize((40,38),Image.Resampling.LANCZOS), name + "-indicator")

# Matching line art for the action dock, independent of font metrics.
icons = Image.new("L", (24, 24 * 6))
for index in range(6):
    glyph = Image.new("L", (96, 96))
    d = ImageDraw.Draw(glyph)
    def stroke(points):
        d.line([(x * 4, y * 4) for x, y in points], fill=255, width=10, joint="curve")
    if index == 0:
        for x in (5,12,19):
            d.ellipse((x*4-5,43,x*4+5,53),fill=255)
    elif index == 1:
        stroke(star_points + star_points[:1])
    elif index == 2:
        stroke([(2,6),(22,6)])
        stroke([(8,6),(8,3),(16,3),(16,6)])
        stroke([(5,6),(7,21),(17,21),(19,6)])
        stroke([(10,10),(10,17)])
        stroke([(14,10),(14,17)])
    elif index == 3:
        stroke([(15,5),(8,12),(15,19)])
    elif index == 4:
        d.arc((12,12,84,84), 195, 350, fill=255, width=9)
        d.arc((12,12,84,84), 15, 170, fill=255, width=9)
        stroke([(20,4),(21,10),(16,9)])
        stroke([(4,20),(3,14),(8,15)])
    else:
        stroke([(3,20),(3,5),(10,5),(12,8),(21,8),(21,20),(3,20)])
    icons.paste(glyph.resize((24,24),Image.Resampling.LANCZOS),(0,index*24))
(out / "menu-icons.bin").write_bytes(icons.tobytes())

atlas = Image.new("L",(224*16,28))
d = ImageDraw.Draw(atlas)
font = ImageFont.truetype(str(fonts / "consola.ttf"),24)
for i in range(224):
    d.text((i*16+8,14),chr(i+32),font=font,fill=255,anchor="mm")
(out / "glyphs.bin").write_bytes(atlas.tobytes())
