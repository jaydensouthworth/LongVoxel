#!/usr/bin/env python3
"""Write the layered grating fixture into a scratch project's assets/scenes."""
import argparse
from itertools import groupby
from pathlib import Path
import struct
import zlib


def make_model():
    size_x, size_y, size_z = 2, 512, 1024
    voxels = bytearray(size_x * size_y * size_z)
    for z in range(size_z):
        for y in range(size_y):
            if y % 32 and z % 32:
                continue
            for x in range(size_x):
                voxels[x + size_x * (y + size_y * z)] = 1 + ((x + y + z) // 2) % 2

    model = bytearray(b"LVM\x01")
    model.extend(struct.pack("<3Iq3dH", size_x, size_y, size_z, 16, 0, 0, 0, 2))
    for material_id, name in [(1, b"steel"), (2, b"paint")]:
        model.extend(struct.pack("<BH", material_id, len(name)))
        model.extend(name)
    runs = bytearray()
    for material, cells in groupby(voxels):
        runs.extend(struct.pack("<BI", material, sum(1 for _ in cells)))
    return model + zlib.compress(runs) + b"END1"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("project", type=Path)
    args = parser.parse_args()
    folder = args.project / "assets/scenes/gratings"
    folder.mkdir(parents=True, exist_ok=True)
    (folder / "screen.lvm").write_bytes(make_model())

    entities = ['(id:"start",parts:{"Spawn":(),"View":(fov_deg:60),"Transform":(at:(14.0,16.0,32.0),rot:Yaw(0.0))})']
    for i in range(16):
        x, y, z = float(16 + 2 * i), (i * 3 % 32) / 16, (i * 7 % 32) / 16
        entities.append(
            f'(id:"screen{i}",parts:{{"Placed":(model:"screen",layer:"props"),'
            f'"Transform":(at:({x},{y},{z}))}})'
        )
    scene = '''(format:1,name:"Gratings",role:Scene,defs:{
"world":{"main":(voxel_m:0.0625,depth:5,block:16)},
"material":{"steel":(id:1,look:Hard(albedo:(0.18,0.22,0.26))),"paint":(id:2,look:Hard(albedo:(0.86,0.34,0.03)))},
"model":{"screen":(from:File("screen.lvm"))},
"layer":{"floor":(is:Generator(kind:"core:flat",with:(top_m:0.0,surface:"steel"))),"props":(is:Placed(by:List))}},
entities:[''' + ",\n".join(entities) + "])\n"
    (folder / "gratings.scene.ron").write_text(scene)


if __name__ == "__main__":
    main()
