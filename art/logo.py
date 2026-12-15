"""Octane for Kick logo: derives the app icons from art/logo-source.jpg (the artwork on a white background).
White becomes transparent (alpha = darkness, so the rounded corners stay smooth); the webOS icons are
full-bleed squares like Octane for Twitch's (art/logo.py there). Run: python art/logo.py (needs Pillow)."""
import os
from PIL import Image

# The artwork's green (~#00FE00) darkened slightly so it is clearly not Kick's brand green (#53FC18):
# every channel scaled by the same factor keeps the hue and saturation and lowers the lightness by 13 %.
DARKEN = 0.87

here = os.path.dirname(os.path.abspath(__file__))
src = Image.open(os.path.join(here, "logo-source.jpg")).convert("RGB")

# White -> transparent. Over white, a pixel is c*a + 255*(1-a); the artwork is black/green, so its
# darkest channel is ~0 and a = 1 - min(r,g,b)/255. JPEG noise in the white margin is cut to 0.
px = src.load()
w, h = src.size
out = Image.new("RGBA", (w, h))
op = out.load()
for y in range(h):
    for x in range(w):
        r, g, b = px[x, y]
        m = min(r, g, b)
        a = 0 if m > 245 else 255 - m
        if a >= 180:  # JPEG noise inside the artwork (alpha down to ~200): opaque; only the edge stays soft
            a = 255
        if a == 0:
            op[x, y] = (0, 0, 0, 0)
        else:
            un = lambda c: max(0, min(255, round((c - (255 - a)) * 255 / a)))
            op[x, y] = (round(un(r) * DARKEN), round(un(g) * DARKEN), round(un(b) * DARKEN), a)

box = out.getchannel("A").point(lambda v: 255 if v > 128 else 0).getbbox()
mark = out.crop(box)
side = max(mark.size)
sq = Image.new("RGBA", (side, side), (0, 0, 0, 0))
sq.paste(mark, ((side - mark.size[0]) // 2, (side - mark.size[1]) // 2))

rounded = sq.resize((1024, 1024), Image.LANCZOS)
rounded.save(os.path.join(here, "octane-kick-1024.png"))       # rounded, transparent corners
rounded.resize((96, 96), Image.LANCZOS).save(os.path.join(here, "logo-menu.png"))  # the menu's brand mark

# webOS launcher icons: full-bleed square (the black fills the corners), as in Twitch's pkg/.
full = Image.new("RGBA", sq.size, (0, 0, 0, 255))
full.alpha_composite(sq)
for size, name in ((80, "icon.png"), (130, "largeIcon.png")):
    full.resize((size, size), Image.LANCZOS).save(os.path.join(here, name))
print("box", box, "->", side, "px square")
