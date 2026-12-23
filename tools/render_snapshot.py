#!/usr/bin/env python3
"""Render a `ndir --snapshot` cell dump to a PNG.

Usage:
    ndir --snapshot 116x30:/tmp/s.json --dir ~/somewhere
    python3 tools/render_snapshot.py /tmp/s.json out.png [scale]

Needs Pillow and a monospace font whose Hangul glyphs are exactly two cells
wide (D2Coding is used by default). Box-drawing characters are drawn as lines
so borders stay solid at any scale.
"""

import json, sys, unicodedata
from PIL import Image, ImageDraw, ImageFont

PAL = {
 'Black':(0,0,0),'Red':(170,0,0),'Green':(0,170,0),'Yellow':(170,85,0),
 'Blue':(0,0,170),'Magenta':(170,0,170),'Cyan':(0,170,170),'Gray':(170,170,170),
 'DarkGray':(85,85,85),'LightRed':(255,85,85),'LightGreen':(85,255,85),'LightYellow':(255,255,85),
 'LightBlue':(85,85,255),'LightMagenta':(255,85,255),'LightCyan':(85,255,255),'White':(255,255,255),
 'Reset':(0,0,0),
}
def col(s, d):
    if s in PAL: return PAL[s]
    if s.startswith('Indexed('):
        n=int(s[8:-1])
        if n < 16: return list(PAL.values())[n]
        if n > 231: return (8+(n-232)*10,)*3
        # xterm 6x6x6 color cube
        return tuple(0 if v == 0 else 55+v*40 for v in ((n-16)//36, (n-16)//6%6, (n-16)%6))
    if s.startswith('Rgb('):
        return tuple(int(v) for v in s[4:-1].split(','))
    return d

snap = json.load(open(sys.argv[1]))
out = sys.argv[2]
scale = int(sys.argv[3]) if len(sys.argv) > 3 else 2

W, H = snap['w'], snap['h']
FONT_SIZE = 16 * scale
CELL_H = 19 * scale
REG = '/usr/share/fonts/truetype/custom/D2Coding-Ver1.3.2-20180524-ligature.ttf'
BOLD = '/usr/share/fonts/truetype/custom/D2CodingBold-Ver1.3.2-20180524-ligature.ttf'
font = ImageFont.truetype(REG, FONT_SIZE)
bold = ImageFont.truetype(BOLD, FONT_SIZE)
CELL_W = int(round(font.getlength('M')))

img = Image.new('RGB', (W*CELL_W, H*CELL_H), (0,0,0))
d = ImageDraw.Draw(img)
cells = {(c['x'], c['y']): c for c in snap['cells']}
T = max(2, CELL_H // 10)
BOX = set('│─┌┐└┘├┤┬┴┼━┃')

def draw_box(ch, x, y, color):
    x0, y0 = x*CELL_W, y*CELL_H
    x1, y1 = x0 + CELL_W, y0 + CELL_H
    cy = y0 + CELL_H//2
    cx = x0 + CELL_W//2
    up = ch in '│└┘├┤┴┼'
    down = ch in '│┌┐├┤┬┼'
    left = ch in '─┐┘┤┬┴┼'
    right = ch in '─┌└├┬┴┼'
    if up:
        d.rectangle([cx - T//2, y0, cx + T//2, cy], fill=color)
    if down:
        d.rectangle([cx - T//2, cy, cx + T//2, y1], fill=color)
    if left:
        d.rectangle([x0, cy - T//2, cx, cy + T//2], fill=color)
    if right:
        d.rectangle([cx, cy - T//2, x1, cy + T//2], fill=color)

cont = set()
for y in range(H):
    for x in range(W):
        if (x, y) in cont: continue
        c = cells[(x, y)]
        bg = col(c['bg'], (0,0,0))
        d.rectangle([x*CELL_W, y*CELL_H, (x+1)*CELL_W-1, (y+1)*CELL_H-1], fill=bg)
        s0 = c['s']
        if s0 and unicodedata.east_asian_width(s0[0]) in ('W','F') and x+1 < W:
            d.rectangle([(x+1)*CELL_W, y*CELL_H, (x+2)*CELL_W-1, (y+1)*CELL_H-1], fill=bg)
            cont.add((x+1, y))

for y in range(H):
    for x in range(W):
        if (x, y) in cont: continue
        c = cells[(x, y)]
        t = c['s']
        if not t or t == ' ': continue
        fg = col(c['fg'], (170,170,170))
        if t in BOX:
            draw_box(t, x, y, fg)
            continue
        f = bold if c.get('b') else font
        d.text((x*CELL_W, y*CELL_H + (CELL_H-FONT_SIZE)//2 + scale), t, font=f, fill=fg)

img.save(out)
print('saved', out, img.size)
