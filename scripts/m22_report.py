# /// script
# requires-python = ">=3.12"
# dependencies = ["rasterio==1.5.2", "numpy==2.5.5"]
# ///
"""Audit M2.0 profiles against an independent EGM96 surface. No viewer downloads."""
import csv
import gzip
import json
from pathlib import Path
import sys
import shutil

import numpy as np
import rasterio

from himalaya import CACHE, Survey, sources
from prepare import fetch, sample
from m21_report import read, summary

OUT = Path("docs/m22")
VIEWS = ["valley","ridge","side","12km","30km","400km"]


def reference():
    urls = {"15s.tif":"https://www.ngdc.noaa.gov/mgg/global/relief/ETOPO2022/data/15s/15s_surface_elev_gtif/ETOPO_2022_v1_15s_N30E075_surface.tif",
            "egm96.tif":"https://cdn.proj.org/us_nga_egm96_15.tif"}
    for n in (27,28):
        urls[f"N{n}.hgt.gz"]=f"https://s3.amazonaws.com/elevation-tiles-prod/skadi/N{n}/N{n}E086.hgt.gz"
    inputs = [fetch(item,CACHE) for item in urls.items()]
    manifest = OUT/"reference.json"
    if manifest.exists() and inputs != json.loads(manifest.read_text())["inputs"]:
        raise ValueError("reference hash mismatch")
    manifest.write_text(json.dumps(dict(date="2026-12-18", inputs=inputs,
        etopo="NOAA NCEI ETOPO 2022 surface, 15 arcsec cells, EGM2008, public domain",
        geoid="NGA EGM96 15 arcmin, public domain",
        skadi="Mapzen terrain tiles, SRTM composite, WGS84, EGM96 metres, 1 arcsec nodes. Reference only.",
        attribution="https://github.com/tilezen/joerd/blob/master/docs/attribution.md",
        processing="Bilinear H96 + N96 - N08. No missing nodes on either transect."),indent=2)+"\n")
    with rasterio.open(CACHE/"15s.tif") as f:
        assert list(f.bounds)==[75.,15.,90.,30.]
        candidate=f.read(1)
    with rasterio.open(CACHE/"egm96.tif") as f:
        egm96=f.read(1)
    a,b = [np.frombuffer(gzip.decompress((CACHE/f"N{n}.hgt.gz").read_bytes()),">i2").reshape(3601,3601)
           for n in (28,27)]
    assert np.array_equal(a[-1],b[0])
    return candidate, egm96, np.vstack((a[:-1],b))


def basis(lat,lon):
    c,s = np.cos(lat),np.sin(lat)
    east = np.stack((-np.sin(lon),np.cos(lon),np.zeros_like(lon)),axis=-1)
    up = np.stack((c*np.cos(lon),c*np.sin(lon),s),axis=-1)
    return east,np.cross(up,east),up


def ecef(up,h):
    radii = np.array([6378137.,6378137.,6378137.*(1-1/298.257223563)])
    return up*(radii**2/np.linalg.norm(up*radii,axis=-1,keepdims=True)+np.asarray(h)[...,None])


def project(pose,up,h):
    lat,lon,alt,yaw,pitch,fov = [float(pose[k]) for k in
        ("latitude_rad","longitude_rad","height_m","yaw_rad","pitch_rad","hfov_deg")]
    east,north,z=basis(lat,lon)
    right=east*np.cos(yaw)-north*np.sin(yaw)
    forward=(north*np.cos(yaw)+east*np.sin(yaw))*np.cos(pitch)+z*np.sin(pitch)
    delta=ecef(up,h)-ecef(z,alt)
    depth=delta@forward
    scale=800/np.tan(np.radians(fov)/2)/np.where(depth>0,depth,np.nan)
    return [800,500]+np.stack((delta@right,-delta@np.cross(right,forward)),axis=-1)*scale[:,None]


def save(name,rows):
    with (OUT/name).open("w") as f:
        w=csv.DictWriter(f,fieldnames=list(rows[0]),lineterminator="\n")
        w.writeheader()
        w.writerows(rows)


def p95(x):
    return np.quantile(x,.95,method="inverted_cdf")


def ranges(offsets):
    return " ".join(f"{g[0]}:{g[-1]}" for g in np.split(offsets,np.where(np.diff(offsets)>100)[0]+1) if len(g))


def profiles(root):
    survey=Survey(sources())
    medium,egm96,skadi=reference()
    track=read(Path("docs/m20/everest.csv"))
    terrain,screen=[],[]
    for axis in ("cross","valley"):
        nodes=read(root/"base/runs"/f"{axis}-30km.csv")
        def values(rows,key):
            return np.array([float(r[key]) for r in rows])
        lat,lon=values(nodes,"latitude"),values(nodes,"longitude")
        d=values(nodes,"offset_m").astype(int)
        assert np.array_equal(d,np.arange(-10000,10001,100))
        up=basis(np.radians(lat),np.radians(lon))[2]
        n=sample(survey.egm08,(lon-80)*24,(35-lat)*24)
        n96=sample(egm96,(lon+180)*4,(90-lat)*4)
        raw96=sample(skadi,(lon-86)*3600,(29-lat)*3600)
        ref=raw96+n96-n
        layers=dict(skadi=ref,etopo60=sample(survey.world,(lon-80)*60-.5,(35-lat)*60-.5),
                    etopo15=sample(medium,(lon-75)*240-.5,(30-lat)*240-.5),
                    glo30=sample(survey.dsm,(lon-86)*3600,(29-lat)*3600))
        assert all(np.min(h)>0 and np.max(h)<9000 for h in layers.values())
        trace=dict(offset_m=d,lat=lat,lon=lon,H96=raw96,N96=n96,N08=n,**layers)
        for view,pose in zip(VIEWS,track[::60]):
            expected=project(pose,up,ref+n)
            inside=np.all((expected>=[0,0]) & (expected<[1600,1000]),axis=1)
            for folder,source in [("base","etopo60"),("final","glo30")]:
                rows=read(root/folder/"runs"/f"{axis}-{view}.csv")
                assert all(r["latitude"]==q["latitude"] and r["longitude"]==q["longitude"]
                           for r,q in zip(rows,nodes,strict=True))
                mesh=values(rows,"ellipsoid_m")
                xy=np.stack([values(rows,k) for k in ("screen_x","screen_y")],axis=1)
                assert np.nanmax(abs(xy[inside]-project(pose,up,mesh)[inside]))<.1
                raw=project(pose,up,layers[source]+n)
                err=np.linalg.norm(xy-expected,axis=1)
                geom=np.linalg.norm(xy-raw,axis=1)
                sensor=np.linalg.norm(raw-expected,axis=1)
                mask=inside & np.isfinite(err)
                screen.append(dict(profile=axis,view=view,pack=folder,points=mask.sum(),
                    p95_px=round(p95(err[mask]),3),max_px=round(err[mask].max(),3),
                    mesh_p95_px=round(p95(geom[mask]),3),source_p95_px=round(p95(sensor[mask]),3),
                    over_budget=(mask & (err>1.5)).sum(),
                    source_over_1_5_m_offsets=ranges(d[mask & (sensor>1.5)]),
                    mesh_over_1_5_m_offsets=ranges(d[mask & (geom>1.5)])))
                if view=="30km":
                    layers[folder]=mesh-n
                    vlat,vlon=values(rows,"vertex_latitude"),values(rows,"vertex_longitude")
                    vertex=values(rows,"vertex_ellipsoid_m")
                    quant=survey.heights(vlat,vlon) if folder=="final" else np.rint(10*(
                        sample(survey.world,(vlon-80)*60-.5,(35-vlat)*60-.5)+
                        sample(survey.egm08,(vlon-80)*24,(35-vlat)*24)))
                    assert np.max(abs(quant*.1-vertex))<.001
                    trace.update({folder+"_"+k:v for k,v in dict(vertex_lat=vlat,vertex_lon=vlon,
                        vertex_h=vertex,triangle_h=mesh,level=values(rows,"level"),x=xy[:,0],y=xy[:,1],
                        error_m=mesh-n-ref).items()})
        save(axis+".csv",[{k:round(float(v[i]),8 if "lat" in k or "lon" in k else 3)
                          for k,v in trace.items()} for i in range(len(d))])
        for name,h in layers.items():
            terrain.append(dict(profile=axis,layer=name,peak_offset_m=d[h.argmax()],
                peak_m=round(h.max(),3),relief_m=round(np.ptp(h),3),
                relief_error_m=round(abs(np.ptp(h)-np.ptp(ref)),3),p95_m=round(p95(abs(h-ref)),3)))
        for metric in ("relief_error_m","p95_m"):
            assert terrain[-1][metric]<terrain[-2][metric]
    save("profiles.csv",terrain)
    save("projection.csv",screen)


def comparison(root):
    table={}
    for axis in ("cross","valley"):
        rows=read(OUT/f"{axis}.csv")
        table[axis]=[[round(float(row[f"{pack}_triangle_h"])-float(row["N08"]),1)
                     for pack in ("base","final")]+[round(float(row["skadi"]),1)] for row in rows]
    for kind in ("no-imagery","no-shadows","auto-mesh"):
        name = f"valley-{kind}.png"
        shutil.copyfile(root/"final/runs"/name, OUT/name)
    template=Path(__file__).with_name("m22_compare.html").read_text()
    (OUT/"index.html").write_text(template.replace("__PROFILES__",json.dumps(table)))
    for folder,suffix in [("base","base"),("final","pack")]:
        shutil.copyfile(root/folder/"runs/valley-auto.png",OUT/f"valley-{suffix}.png")
        shutil.copyfile(root/folder/"runs/summit.csv",OUT/f"summit-{suffix}.csv")


def motion(root):
    times,changes,tracks=[],[],{}
    for version in ("base","hysteresis","adaptive","morph"):
        folder="bench" if version=="hysteresis" else "bench-"+version
        for row in summary(root/folder/"runs","bench",tracks):
            times.append(dict(version=version,**row))
        if version=="base":
            continue
        folder=root/version/"runs"
        assert (folder/"everest.csv").read_bytes()==Path("docs/m20/everest.csv").read_bytes()
        rows=read(folder/"terrain-motion.csv")
        assert len(rows)==601 and max(int(r["failed"]) for r in rows)==0
        height=np.array([float(r["height_m"]) for r in rows])
        changes.append(dict(mode=version,level_changes=sum(a["level"]!=b["level"] for a,b in zip(rows,rows[1:])),
            max_step_m=abs(np.diff(height)).max().round(3),min_agl_m=min(float(r["agl_m"]) for r in rows),
            max_admitted_bytes=max(int(r["admitted_bytes"]) for r in rows)))
    save("bench.csv",times)
    save("motion.csv",changes)


if __name__=="__main__":
    root=Path(sys.argv[1])
    OUT.mkdir(exist_ok=True)
    profiles(root)
    comparison(root)
    if (root/"bench-morph/runs/bench.csv").exists():
        motion(root)
