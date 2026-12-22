# Task-owned helper (outside the repository): ink bounding box of a text region in a capture, and the Inter size that gives that width.
from PIL import Image, ImageFont, ImageChops
import sys
import os
FONT=os.path.normpath(os.path.join(os.path.dirname(os.path.abspath(__file__)),'..','..','..','..','Horizon','Assets','fonts','inter','inter.ttf'))
def width(t,px):
    ft=ImageFont.truetype(FONT,round(px*8)); return ft.getlength(t)/8
def ink(im,rect,thr=60):
    c=im.crop(rect).convert('RGB'); bg=c.getpixel((0,0))
    d=ImageChops.difference(c,Image.new('RGB',c.size,bg)).convert('L').point(lambda v:255 if v*1>thr/3 else 0)
    b=d.getbbox()
    if not b: return None
    x0,y0,x1,y1=b; return (rect[0]+x0,rect[1]+y0,x1-x0,y1-y0)
def measure(path,items):
    im=Image.open(path); out=[]
    for name,rect,txt,scale in items:
        r=ink(im,rect)
        if r is None: out.append((name,None)); continue
        best=min((abs(width(txt,p/10)-r[2]),p/10) for p in range(60,420))
        out.append((name,r,best[1],round(best[1]/scale,1) if scale else None))
    return out
