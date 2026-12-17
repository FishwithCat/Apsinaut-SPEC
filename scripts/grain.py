"""Bake a periodic 4 m linear material texture. No measured displacement."""
from pathlib import Path
import hashlib
import json
import numpy as np
from PIL import Image

N = 1024
rng = np.random.default_rng(15122026)
y,x = np.mgrid[:N,:N]/N


def noise(n):
    t = rng.standard_normal((n,n))
    i,j = (x*n).astype(int),(y*n).astype(int)
    u,v = x*n-i,y*n-j
    u,v = u*u*(3-2*u),v*v*(3-2*v)
    return ((1-u)*t[j,i]+u*t[j,(i+1)%n])*(1-v)+((1-u)*t[(j+1)%n,i]+u*t[(j+1)%n,(i+1)%n])*v


def build():
    # Blade strokes, grouped into tufts with a wind-biased lean.
    tufts = noise(26)+.55*noise(83)
    grass = .34+.075*tufts+.07*noise(360)
    a,b = (rng.random((2,85000))*N).astype(int)
    angle = .28+.44*noise(8)[b,a]+rng.normal(0,.65,len(a))
    length = rng.uniform(6,24,len(a))
    light = rng.uniform(.18,.51,len(a))+.05*tufts[b,a]
    for i in range(26):
        t = i/25
        u = (a+np.sin(angle)*length*t**1.4).astype(int)%N
        v = (b+np.cos(angle)*length*t).astype(int)%N
        grass[v,u] = light+.35*t
    # Warped Voronoi cracks, small inclusions and rough grains.
    px,py,tint = rng.random((3,17,17))
    u,v = [17*k+.17*noise(9)+.06*noise(37)+.022*noise(120) for k in (x,y)]
    a,b = np.floor(u).astype(int),np.floor(v).astype(int)
    first,second,tone = 9.,9.,0.
    for i in [-1,0,1]:
        for j in [-1,0,1]:
            key = ((b+j)%17,(a+i)%17)
            d = (u-a-i-px[key])**2+(v-b-j-py[key])**2
            tone = np.where(d<first,tint[key],tone)
            first,second = np.minimum(first,d),np.minimum(second,np.maximum(first,d))
    rock = .38+.24*tone-.39*np.exp(-24*(np.sqrt(second)-np.sqrt(first)))+.08*noise(61)+.1*noise(271)
    phase = 2*np.pi*(20*y+3*x+.32*noise(4)+.065*noise(12)+.023*noise(31))
    sand = .5+.21*np.sin(phase)+.072*np.sin(phase*2+.45)+.04*noise(120)
    field = .5+.13*noise(5)+.1*noise(12)+.06*noise(37)+.04*noise(82)
    pixels = np.stack([grass,rock,sand,field],axis=-1)+rng.normal(0,.066,(N,N,1))
    path = Path("assets/grain.png")
    Image.fromarray(np.clip(pixels*255,0,255).astype("uint8")).save(path)
    meta = dict(date="2026-12-18",source="Procedural PCG64 seed 15122026",license="MIT",
                processing="Periodic linear 4 m RGBA grass blades, fractured stone, ripples, patch noise. Body-fixed, no vertical datum.",
                outputs={path.name:hashlib.sha256(path.read_bytes()).hexdigest()})
    path.with_suffix(".json").write_text(json.dumps(meta,indent=2)+"\n")


if __name__=="__main__":
    build()
