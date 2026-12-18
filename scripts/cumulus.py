# /// script
# requires-python = ">=3.12"
# dependencies = ["rasterio==1.5.2", "numpy==2.5.5"]
# ///
"""Windward enhancement and a periodic 3-D billow field for M1.1."""
import json
import warnings
import numpy as np
import rasterio
from prepare import OUT, digest, sample
from region import relief
from tiles import LAT, LON, NOTICE


def windward(*, gradients=False):
    # Downsample the island DEM to ~230 m, then smooth before differentiating.
    h = np.zeros((1024, 1024), np.float32)
    x = (np.arange(1024)+.5-512)*.25
    lon = LON+x[None,:]/105.
    lat = LAT-x[:,None]/110.7
    for n, w in [(19,156),(19,155),(19,157),(20,156),(20,157),(18,156)]:
        u, v = (lon+w)*3600, (n+1-lat)*3600
        h += sample(relief(f"N{n}_00_W{w}.tif"),u,v)*((u>=0)&(v>=0)&(u<3600)&(v<3600))
    k = np.fft.fftfreq(1024, .25)*2*np.pi
    k2 = k[:,None]**2+k**2
    def blur(a, distance):
        return np.fft.ifft2(np.fft.fft2(a)*np.exp(-.5*k2*distance**2)).real
    z = blur(h, 3)
    south, east = np.gradient(z, 250.)
    if gradients:
        return east, -south
    lift = np.clip((-east+.38*south)/.036, -1, 1)
    # ENE trades: favour rising air below the inversion, suppress the lee
    # and high summits. A compact near-rim cell anchors the two crossings.
    bias = .145*lift - .25*np.clip((z-1600)/1400,0,1)
    bias -= .115*blur(np.clip((h-500)/1200,0,1),12)
    bias -= .14*np.exp(-((x[None,:]+36)**2+(x[:,None]-8)**2)/740)
    bias += .13*np.exp(-((x[None,:]-9)**2+(x[:,None]+20)**2)/100)
    return np.clip(128+350*bias,0,255).astype('uint8')


def coverage():
    # Tabulate the regional low-frequency field once. Retain a full 64 km
    # skirt to blend into the analytic globe field. +Y in the texture = north.
    lift = windward()
    with rasterio.open(OUT/"weather.png") as f:
        fields = np.pad(f.read()/255., ((0,0),(0,1),(0,1)), mode="wrap")
    def noise(u, v, band):
        return sample(fields[band], (u*1024-.5)%1024, (v*1024-.5)%1024)
    result = np.empty((4096,4096), np.uint8)
    x = (np.arange(4096)[None,:]+.5-2048)*.15625
    for row in range(0,4096,128):
        y = (np.arange(row,row+128)[:,None]+.5-2048)*.15625
        u, v = .93*x+.37*y, -.37*x+.93*y
        system = noise(u/750+.21,v/465+.74,0)
        bank = noise((x-.35*y)/181+.23,(y+.35*x)/181+.72,0)
        cells = noise(u/57+.54,v/57+.11,1)
        field = .50*system+.38*bank+.36*cells-.156
        edge = np.clip((128-np.maximum(abs(x),abs(y)))/22,0,1)
        field += (sample(lift,x*4+511.5,511.5-y*4)/255-.502)*.56*edge
        field -= .168*np.exp(-((x-18)/21)**2-((y-25)/24)**2)+.18*np.exp(-(x*x+y*y)*.11)
        # Offshore trades form a wider bank to the north-east.
        field += .063*np.exp(-((u-142)/135)**2-((v-68)/17)**2)
        result[row:row+128] = np.clip(255*field,0,255)
    return result


def billows(seed):
    rng = np.random.default_rng(seed)
    k = np.fft.fftfreq(128)*128
    k2 = k[:,None,None]**2+k[None,:,None]**2+k**2
    def noise(cut):
        field = np.fft.fftn(rng.normal(size=k2.shape))*(cut**2+k2)**-1.23
        value = np.fft.ifftn(field).real
        return (value-value.mean())/value.std()
    shape = noise(5)-.33*np.abs(noise(13))+.26*noise(23)
    return np.clip(128+49*(shape-shape.mean()),0,255).astype('uint8')


if __name__ == "__main__":
    seed = json.loads((OUT/"weather.json").read_text())["seed"]
    warnings.filterwarnings("ignore", category=rasterio.errors.NotGeoreferencedWarning)
    with rasterio.open(OUT/"coverage.png","w",driver="PNG",width=4096,height=4096,count=1,dtype="uint8") as f:
        f.write(coverage(),1)
    (OUT/"billows.r8").write_bytes(billows(seed).tobytes())
    meta = dict(seed=seed, attribution=NOTICE, generator="scripts/cumulus.py",
                lift="GLO-30, see tiles.json, ENE winds, 640 km square centred on survey origin",
                billows="128 cubed periodic, R8, PCG64", outputs={k:digest(OUT/k) for k in ["coverage.png","billows.r8"]})
    (OUT/"cumulus.json").write_text(json.dumps(meta,indent=2,ensure_ascii=False)+"\n")
