# /// script
# requires-python = ">=3.12"
# dependencies = ["rasterio==1.5.2", "numpy==2.5.5"]
# ///
"""Undo the regional samples baked into the shared APS4 parent grids."""
import json
import struct
import zlib
import numpy as np

import tiles as t


def build():
    t.inputs()
    t.read_sources()
    # Use whole tiles, including duplicated border vertices. Outside this
    # extent both samplers are identical, even for the lowest resolutions.
    stack = [(face,0,0,0) for face in range(6)]
    records = []
    while stack:
        k = stack.pop()
        if not t.intersects(k, [-156.6,18.5,-154.3,20.6]):
            continue
        face,level,x,y = k
        lat,lon = t.coords(face,level,np.array([x]),np.array([y]))
        base = t.heights(lat,lon,regional=False)
        if not np.array_equal(base,t.heights(lat,lon)):
            records.append(struct.pack("<BBHH",*k)+base.astype("<i4").tobytes())
        if level<8:
            stack.extend(t.children(*k))
    raw = b"".join(records)
    out = t.OUT/"base_surface.bin"
    out.write_bytes(struct.pack("<III",t.CONFIG["version"],len(raw),zlib.crc32(raw))+zlib.compress(raw))
    meta = dict(date="2026-12-18",version=t.CONFIG["version"],sources="See tiles.json (world.tif, egm08.tif) and water.json",
                crs="WGS84 geodetic cube, signed ellipsoidal decimetres",
                processing="ETOPO 2022 60 arcsec and EGM2008, same pipeline as APS4 without GLO-30 or 3DEP. Replace changed L0-8 tiles only.",
                tiles=len(records),outputs={out.name:t.prepare.digest(out)})
    (t.OUT/"base_surface.json").write_text(json.dumps(meta,indent=2)+"\n")
    print(meta)


if __name__=="__main__":
    build()
