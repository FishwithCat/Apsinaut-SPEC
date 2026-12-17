# /// script
# requires-python = ">=3.12"
# dependencies = ["rasterio==1.5.2", "numpy==2.5.5"]
# ///
"""Walk the shipped tree and independently check shared samples, bounds and layout."""
from collections import Counter
import json
import zlib

import numpy as np
from tiles import OUT, ROW, HEADER, CONFIG, N, plan, children, prepare


def check():
    metadata = json.loads((OUT/"aps4.json").read_text())
    assert metadata["config"] == CONFIG
    for name,info in metadata["outputs"].items():
        assert prepare.digest(OUT/name) == info["sha256"],name

    def load(name,kind):
        data = (OUT/(name+".aps4")).read_bytes()
        magic,version,layer,crc = HEADER.unpack_from(data)
        assert (magic,version,layer) == (b"APS4",CONFIG["version"],kind)
        return data,crc

    directory,root_crc = load("earth",b"ROOT")
    detail,_ = load("detail",b"DETL")
    roots = directory[16:16+6*ROW.size]
    assert zlib.crc32(roots) == root_crc
    splits = plan()
    counts = Counter()
    edges = {}

    def visit(key,entry):
        face,level,x,y = key
        counts[level] += 1
        error,low,high,offset,size,crc,page,check = entry
        pack = directory if level <= 6 else base if level <= 9 else detail
        data = pack[offset:offset+size]
        assert len(data)==size and zlib.crc32(data)==crc
        if size:
            planes = np.frombuffer(zlib.decompress(data),"u1").reshape(4,-1)
            a = planes.T.copy().view("<i4").reshape(N+1,N+1)
        else:
            a = zero
        assert low-.001 <= a.min()*.1 and a.max()*.1 <= high+.001
        assert bool(page)==(key in splits)
        if page:
            rows = directory[page:page+4*ROW.size]
            assert len(rows)==4*ROW.size and zlib.crc32(rows)==check
            for k,row in zip(children(*key), ROW.iter_unpack(rows)):
                assert row[0] <= error and row[1]>=low and row[2]<=high
                tile = visit(k,row)
                i,j = (k[2]%2)*N//2,(k[3]%2)*N//2
                assert np.array_equal(tile[::2,::2],a[j:j+N//2+1,i:i+N//2+1]),k
        # Every interior edge at a given depth has one mate. For adaptive
        # refinements the parent/child comparison already covers half-edges.
        if level <= 8:
            n = 1<<level
            def vertex(i,j):
                d = ((1-2*(face%2))*n, 2*i-n, 2*j-n)
                k = face//2
                return d[-k:]+d[:-k]
            bl,br,tl,tr = vertex(x,y),vertex(x+1,y),vertex(x,y+1),vertex(x+1,y+1)
            for p,q,values in ((bl,br,a[0]),(tl,tr,a[-1]),(bl,tl,a[:,0]),(br,tr,a[:,-1])):
                if p>q:
                    p,q,values = q,p,values[::-1]
                other = edges.pop((p,q),None)
                if other is None:
                    edges[p,q] = values.tobytes()
                else:
                    assert other == values.tobytes(),key
        return a

    zero = np.zeros((N+1,N+1),"<i4")
    for face,entry in enumerate(ROW.iter_unpack(roots)):
        base,_ = load(f"face{face}",f"DEM{face}".encode())
        visit((face,0,0,0),entry)
        print("face",face,"ok",flush=True)
    assert not edges
    assert all(counts[l]==6*4**l for l in range(9))
    assert {str(k):v for k,v in counts.items()}==metadata["levels"]
    print(sum(counts.values()),"tiles, all page and block CRCs, subtree bounds and shared samples OK")


if __name__ == "__main__":
    check()
