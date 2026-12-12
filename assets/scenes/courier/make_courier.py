#!/usr/bin/env python3
"""Build the original courier character as a portable GLB. Python stdlib only."""
import json
import math
from pathlib import Path
import struct

# Metres. Forward is +X, up is +Y. Model the character in the bind pose.
nodes, pivots = [], []
points, colours, joints, weights, indices = [], [], [], [], []
data = bytearray()
views, accessors, animations = [], [], []


def bone(name, xyz, parent=None):
    i = len(nodes)
    p = (0, 0, 0)
    if parent is not None:
        p = pivots[parent]
        nodes[parent].setdefault("children", []).append(i)
    nodes.append(dict(name=name, translation=[a - b for a, b in zip(xyz, p)]))
    pivots.append(xyz)
    return i


def vertex(p, colour, joint):
    points.append(p)
    # Vertex colours in glTF are linear. Use normalised 16-bit components.
    rgb = bytes.fromhex(colour)
    colours.append([round((x / 255) ** 2.2 * 65535) for x in rgb] + [65535])
    a, b, blend = joint if isinstance(joint, tuple) else (joint, 0, 0)
    joints.append([a, b, 0, 0])
    weights.append([1 - blend, blend, 0, 0])
    return len(points) - 1


def connect(rings):
    n = len(rings[0])
    for lower, upper in zip(rings, rings[1:]):
        for i, a in enumerate(lower):
            j = (i + 1) % n
            indices.extend([a, upper[i], upper[j], a, upper[j], lower[j]])
    for i in range(1, n - 1):
        indices.extend([rings[0][0], rings[0][i], rings[0][i+1],
                        rings[-1][0], rings[-1][i+1], rings[-1][i]])


def shape(joint, colour, rows, sides=8):
    rings = []
    for x, y, z, rx, rz in rows:
        ring = []
        for i in range(sides):
            a = (i + 0.5) * math.tau / sides
            ring.append(vertex((x + rx * math.cos(a), y, z + rz * math.sin(a)), colour, joint))
        rings.append(ring)
    connect(rings)


def box(joint, colour, centre, size):
    x, y, z = centre
    w, h, d = (n * 0.5 for n in size)
    connect([[vertex((x + i*w, y + k*h, z + j*d), colour, joint)
              for i, j in [(1, 1), (-1, 1), (-1, -1), (1, -1)]] for k in (-1, 1)])


def plate(joint, colour, face, dx):
    rings = [[vertex((x + t, y, z), colour, joint) for x, y, z in face] for t in (0, dx)]
    connect(rings)


def plume(colour, rows):
    rings = []
    for joint, x, y, radius in rows:
        rings.append([vertex((x, y + radius * math.cos(i*math.pi/4),
                              radius * math.sin(i*math.pi/4)), colour, joint)
                      for i in range(8)])
    connect(rings)


ink, coal, slate = "171e32", "32384a", "445269"
fur, ember, shade = "f87728", "ffa138", "b94323"
ivory, gold, leather = "ffe9b4", "ffbf50", "75462c"
teal, dark, mint = "09acac", "116374", "92f2d1"

hip = bone("Pelvis", (0, .79, 0))
spine = bone("Jacket", (0, .88, 0), hip)
head = bone("Head", (.025, 1.39, 0), spine)
tail = bone("Tail", (-.12, .79, 0), hip)
brush = bone("Tail tip", (-.58, .67, 0), tail)
legs, arms, ears = [], [], []

# Coat, belt and scarf.
shape(hip, dark, [(0,.69,0,.18,.26), (0,.82,0,.165,.215), (0,.9,0,.15,.191)])
shape(spine, teal, [(0,.85,0,.15,.2), (0,1.18,0,.204,.26), (0,1.33,0,.163,.197)])
shape(spine, dark, [(0,1.24,0,.206,.26), (0,1.34,0,.178,.225)])
shape(hip, leather, [(0,.81,0,.185,.248), (0,.91,0,.173,.232)])
box(hip, gold, (.17,.86,0), (.035,.075,.105))
box(hip, ink, (.19,.86,0), (.02,.04,.055))
shape(spine, gold, [(0,1.285,0,.189,.227), (.01,1.37,0,.215,.23), (.026,1.445,0,.19,.204)])
plate(spine, ember, [(.19,1.347,-.105), (.19,1.345,.102), (.193,1.118,.005)], .018)
box(spine, leather, (-.207,1.106,0), (.19,.325,.355))
box(spine, shade, (-.225,1.208,0), (.20,.163,.366))
box(spine, gold, (-.33,1.14,0), (.025,.08,.073))
for side in [-1, 1]:
    box(spine, leather, (.146,1.165,side*.151), (.04,.262,.043))
    box(spine, gold, (.17,1.184,side*.151), (.03,.06,.054))
    box(spine, leather, (-.24,1.084,side*.186), (.065,.329,.025))
    box(spine, gold, (-.244,1.079,side*.205), (.075,.047,.02))

# Faceted face, tapered muzzle, ears, cheek fur and brow markings.
shape(head, fur, [(.04,1.38,0,.17,.19), (.044,1.5,0,.25,.3),
                  (.022,1.683,0,.239,.286), (0,1.783,0,.172,.212)])
shape(head, ivory, [(.166,1.381,0,.099,.097), (.203,1.485,0,.179,.181), (.163,1.544,0,.13,.16)])
shape(head, ink, [(.359,1.478,0,.034,.035), (.364,1.532,0,.048,.077), (.35,1.548,0,.035,.063)])
for side in [-1, 1]:
    ear = bone("Ear " + str(side), (.01,1.72,side*.17), head)
    ears.append(ear)
    def face(coords):
        return [(x,y,z*side) for x,y,z in coords]
    plate(ear, coal, face([(.097,1.699,.086), (.107,1.635,.279), (.021,2.016,.298)]), -.112)
    plate(ear, fur, face([(.11,1.703,.068), (.121,1.657,.268), (.059,1.935,.282)]), -.027)
    plate(ear, "ffb390", face([(.116,1.724,.145), (.125,1.693,.239), (.086,1.872,.261)]), -.008)
    plate(head, ivory, face([(.215,1.48,.067), (.177,1.575,.247), (.066,1.525,.37), (.111,1.432,.236)]), -.099)
    plate(head, ember, face([(.177,1.58,.231), (.186,1.633,.184), (.039,1.628,.337)]), -.075)
    plate(head, ink, face([(.272,1.624,.067), (.216,1.661,.198), (.257,1.555,.151), (.279,1.554,.083)]), -.039)
    box(head, mint, (.273,1.594,.117*side), (.022,.057,.041))
    box(head, "ffffff", (.285,1.612,.105*side), (.012,.022,.019))
    plate(head, ivory, face([(.246,1.672,.067), (.18,1.71,.199), (.254,1.696,.069)]), -.031)

    thigh = bone("Thigh " + str(side), (0,.77,.122*side), hip)
    knee = bone("Knee " + str(side), (.008,.43,.122*side), thigh)
    legs.append((thigh,knee))
    shape(thigh, slate, [(0,.394,.122*side,.09,.095), (0,.72,.122*side,.116,.113)])
    shape(knee, coal, [(0,.146,.122*side,.079,.079), (0,.44,.122*side,.105,.092)])
    shape(knee, leather, [(0,.089,.122*side,.096,.098), (0,.242,.122*side,.097,.09)])
    shape(knee, gold, [(0,.205,.122*side,.099,.098), (0,.241,.122*side,.103,.095)])
    shape(knee, ink, [(.046,.025,.122*side,.185,.115), (.046,.097,.122*side,.187,.121),
                     (.016,.154,.122*side,.129,.101)])
    z = .305 * side
    upper = bone("Shoulder " + str(side), (0,1.24,z), spine)
    elbow = bone("Elbow " + str(side), (0,.995,z), upper)
    arms.append((upper,elbow))
    shape(upper, dark, [(0,.972,z,.074,.074), (0,1.224,z,.113,.105), (0,1.32,z,.071,.068)])
    shape(upper, teal, [(0,1.145,z,.119,.108), (0,1.245,z,.117,.106), (0,1.33,z,.07,.072)])
    shape(elbow, fur, [(0,.821,z,.073,.065), (0,1.016,z,.085,.083)])
    shape(elbow, leather, [(0,.778,z,.081,.073), (0,.863,z,.083,.079)])
    shape(elbow, gold, [(0,.829,z,.086,.082), (0,.866,z,.091,.083)])
    shape(elbow, coal, [(.009,.668,z,.058,.051), (0,.74,z,.094,.081), (0,.796,z,.083,.079)])

# A genuinely skinned surface with blended tail rings at the second joint.
plume(fur, [(tail,-.1,.776,.087), (tail,-.335,.691,.124),
            ((tail,brush,.28),-.501,.664,.149), ((tail,brush,.72),-.641,.686,.166),
            (brush,-.834,.786,.16)])
plume(ivory, [(brush,-.834,.786,.161), (brush,-.979,.87,.112), (brush,-1.118,1.017,.016)])


def accessor(rows, kind, components, limits=False, normalized=False):
    fmt = {5121:"B",5123:"H",5125:"I",5126:"f"}[kind]
    while len(data) % 4:
        data.append(0)
    start = len(data)
    for row in rows:
        data.extend(struct.pack("<" + fmt*len(row), *row))
    obj = dict(bufferView=len(views), componentType=kind, count=len(rows), type=components)
    views.append(dict(buffer=0, byteOffset=start, byteLength=len(data)-start))
    if limits:
        obj.update(min=list(map(min, zip(*rows))), max=list(map(max, zip(*rows))))
    if normalized:
        obj.update(normalized=True)
    accessors.append(obj)
    return len(accessors)-1


attrs = dict(POSITION=accessor(points,5126,"VEC3",True),
             COLOR_0=accessor(colours,5123,"VEC4",normalized=True),
             JOINTS_0=accessor(joints,5121,"VEC4"),
             WEIGHTS_0=accessor(weights,5126,"VEC4"))
primitive = dict(attributes=attrs, indices=accessor([(i,) for i in indices],5123,"SCALAR"))
inverse = [(1,0,0,0, 0,1,0,0, 0,0,1,0, -x,-y,-z,1) for x,y,z in pivots]
skin = dict(skeleton=hip, joints=list(range(len(nodes))), inverseBindMatrices=accessor(inverse,5126,"MAT4"))
nodes.append(dict(name="Courier", skin=0, mesh=0))


def animate(name, duration, stride, speed=0):
    channels, samplers = [], []
    times = accessor([(i*duration/8,) for i in range(9)],5126,"SCALAR",True)

    def track(joint, path, samples, mode="LINEAR"):
        channels.append(dict(sampler=len(samplers), target=dict(node=joint,path=path)))
        output = accessor(samples,5126,"VEC4" if path=="rotation" else "VEC3")
        samplers.append(dict(input=times,output=output,interpolation=mode))

    def rotate(joint, axis, degrees, mode="LINEAR"):
        qs = []
        for angle in degrees:
            t = math.radians(angle) / 2
            q = [0,0,0,math.cos(t)]
            q[axis] = math.sin(t)
            qs.append(q)
        track(joint,"rotation",qs,mode)

    cycle = [i * math.pi / 4 for i in range(9)]
    # Cubic interpolation with derivatives per second.
    samples = []
    bounce = .024 if stride else .009
    for i, t in enumerate(cycle):
        d = (speed, -bounce * 2*math.pi*2/duration * math.sin(2*t), 0)
        samples.extend([d, (i*duration*speed/8,.79 + bounce*(math.cos(2*t)-1),0), d])
    track(hip,"translation",samples,"CUBICSPLINE")
    rotate(head,1,[(-7 if stride else -28)*math.sin(t) for t in cycle])
    rotate(spine,1,[(7 if stride else -9)*math.sin(t) for t in cycle])
    rotate(tail,1,[16 + 16*math.sin(t+.44) for t in cycle])
    rotate(brush,2,[-17 + 14*math.cos(t) for t in cycle])
    for i, sign in enumerate([-1,1]):
        if stride:
            rotate(legs[i][0],2,[6+sign*25*math.sin(t) for t in cycle])
            rotate(legs[i][1],2,[-8-33*max(0,sign*math.cos(t)) for t in cycle])
        rotate(arms[i][0],2,[-sign*(24 if stride else 3)*math.sin(t) for t in cycle])
        rotate(arms[i][1],2,[16+(10 if stride else 4)*math.cos(t) for t in cycle])
        rotate(ears[i],0,[0,0,0,0,sign*10,sign*4,0,0,0],"STEP")
    animations.append(dict(name=name,channels=channels,samplers=samplers))


animate("stride", 1.2, True)
animate("look", 3.2, False)
animate("travel", 1.2, True, speed=1.5)
document = dict(asset=dict(version="2.0",generator="LongVoxel courier"),scene=0,
                scenes=[dict(nodes=[hip,len(nodes)-1])],nodes=nodes,
                meshes=[dict(primitives=[primitive])],skins=[skin],animations=animations,
                buffers=[dict(byteLength=len(data))],bufferViews=views,accessors=accessors)
text = bytearray(json.dumps(document,separators=(",",":")).encode())
text.extend(b" " * (-len(text) % 4))
data.extend(b"\0" * (-len(data) % 4))
header = struct.pack("<4sII", b"glTF", 2, 28+len(text)+len(data))
Path(__file__).with_name("courier.glb").write_bytes(
    header + struct.pack("<I4s",len(text),b"JSON") + text + struct.pack("<I4s",len(data),b"BIN\0") + data)
print(f"{len(points)} vertices, {len(indices)//3} triangles, {len(pivots)} joints")
