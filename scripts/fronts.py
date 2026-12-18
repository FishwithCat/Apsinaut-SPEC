# /// script
# requires-python = ">=3.12"
# dependencies = ["rasterio==1.5.2", "numpy==2.5.5"]
# ///
"""Synoptic moisture field on a sphere, in the local weather frame."""
import json
import warnings

import numpy as np
import rasterio

from prepare import OUT, digest

SEED = 5102019
WIDTH = 4096


def build():
    rng = np.random.default_rng(SEED)
    # Cartesian noise avoids an artificial longitudinal seam. The equator
    # of this chart is rotated relative to the geographic equator.
    lattice = rng.normal(size=(128, 128, 128)).astype(np.float32)

    def noise(p, frequency):
        xyz = p * frequency + 64
        i, j, k = xyz.astype(np.int32) % 128
        a, b, c = xyz % 1
        def plane(z):
            left = lattice[i, j, z]*(1-a) + lattice[(i+1)%128, j, z]*a
            right = lattice[i, (j+1)%128, z]*(1-a) + lattice[(i+1)%128, (j+1)%128, z]*a
            return left*(1-b)+right*b
        return plane(k)*(1-c)+plane((k+1)%128)*c

    # Differential rotation of the noise coordinates bends long ridges
    # into fronts. Rotate on the sphere itself, in both directions.
    systems = []
    for _ in range(32):
        axis = rng.normal(size=3).astype(np.float32)
        systems.append((axis/np.linalg.norm(axis), rng.uniform(.085, .24), rng.choice([-1, 1])*rng.uniform(1.35, 3.75)))
    field = np.empty((WIDTH//2, WIDTH), dtype=np.uint8)
    lon = ((np.arange(WIDTH, dtype=np.float32)+.5)/WIDTH-.5)*2*np.pi
    for row in range(0, WIDTH//2, 64):
        lat = (.25-(np.arange(row, row+64, dtype=np.float32)[:, None]+.5)/WIDTH)*2*np.pi
        p = np.stack(np.broadcast_arrays(np.cos(lat)*np.cos(lon), np.cos(lat)*np.sin(lon), np.sin(lat)))
        original = p.copy()
        for axis, radius, strength in systems:
            cos_angle = np.einsum("i,ijk->jk", axis, p)
            mask = cos_angle > np.cos(radius*2)
            if not mask.any():
                continue
            r2 = 2*(1-cos_angle[mask])/radius**2
            angle = strength*np.maximum(0, np.exp(-r2)-np.exp(-4))
            axis = axis[:, None]
            points = p[:, mask]
            centre = axis*cos_angle[mask]
            p[:, mask] = centre + (points-centre)*np.cos(angle) + np.cross(axis, points, axis=0)*np.sin(angle)
        # Independent displacements avoid the diagonal creases produced by
        # adding a single scalar to all three coordinates. Elongate systems
        # along latitude, in the geographic frame before vortex distortion.
        pole = np.array([0., .9432, .3322], dtype=np.float32)[:, None, None]
        warped = p + .65*pole*np.sum(p*pole, axis=0)
        for i in range(3):
            q = np.roll(original, i, axis=0)
            warped[i] += .023*noise(q, 12)+.006*noise(q, 43)+.002*noise(q, 132)
        front = np.exp(-((noise(warped, 5)+.21*noise(warped, 18))/.21)**2)
        cover = (.437 + .215*front + .154*noise(warped, 8) + .096*noise(warped, 31)
                 + .06*noise(warped, 78) + .034*noise(warped, 205))
        field[row:row+64] = np.clip(cover*255, 0, 255).astype(np.uint8)
    path = OUT/"fronts.png"
    warnings.filterwarnings("ignore", category=rasterio.errors.NotGeoreferencedWarning)
    with rasterio.open(path, "w", driver="PNG", width=WIDTH, height=WIDTH//2, count=1, dtype="uint8") as dst:
        dst.write(field, 1)
    meta = dict(seed=SEED, generator="scripts/fronts.py, PCG64",
                source="Procedural zonally stretched spherical noise, 32 differential rotations, no observations",
                coordinates="Body-fixed weather frame, equirectangular 4096x2048, ~9.8 km at equator",
                outputs={path.name:digest(path)})
    (OUT/"fronts.json").write_text(json.dumps(meta, indent=2)+"\n")


if __name__ == "__main__":
    build()
