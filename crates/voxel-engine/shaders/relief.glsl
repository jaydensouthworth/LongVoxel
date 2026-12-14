// Small features on an otherwise continuous surface. Geometry, visibility
// and cached lighting use the original normal. Work on the *sample* at
// the end, once per lit ray, so glazing bars can cast a shadow across a
// stone joint and a groove can turn the highlight within one voxel.
const uint MINERAL = 1u, RUNNING_BOND = 2u, BOARDS = 3u,
           GRAIN = 4u, OVERLAP = 5u, WEAVE = 6u, LATTICE = 7u, SETTS = 8u;

// A rolling fixed point coordinate. Do not project a float world
// position onto the surface. A window shift would slide the pattern.
float laying(vec3 p, vec3 axis) {
    const float unit = 262144.;
    ivec3 w = pc.corner[0].xyz + ivec3(floor(p));
    ivec3 f = ivec3(round(axis * unit));
    uint base = uint(w.x)*uint(f.x) + uint(w.y)*uint(f.y) + uint(w.z)*uint(f.z);
    return (float(base & 0x0fffffffu) + dot(fract(p), vec3(f))) / unit;
}

float fleck(vec2 uv) {
    uvec2 at = uvec2(ivec2(floor(uv))) & 1023u;
    return float(pcgHash(at.x + at.y * 1024u)) * (1./4294967296.) - 0.5;
}

// Fractional coverage of two perpendicular strips centred on zero.
vec2 groove(vec2 d, vec2 pixel, float radius) {
    vec2 width = max(pixel, vec2(0.00005));
    return clamp((radius - abs(d))/width + 0.5, vec2(0.), min(vec2(1.), 2.*radius/width));
}

void surfaceRelief(MaterialDef m, vec3 plane, vec3 ray, float t,
                   inout vec3 n, inout vec3 albedo) {
    uint kind = (m.flags >> 6u) & 15u;
    if (kind == 0u || t >= 1344.) return;
    // A roadbed can crown or turn down to a drain. Keep one course
    // over its steps even where the lighting normal varies per sample.
    if (kind == SETTS) {
        if (plane.y < 0.35) return;
        plane = vec3(0.,1.,0.);
    }
    vec3 p = pc.pos.xyz/VOXEL_M + ray*t;
    vec3 u = abs(plane.y) > 0.995 ? vec3(1.,0.,0.) : normalize(vec3(plane.z,0.,-plane.x));
    vec3 v = cross(plane,u);
    float proj = max(abs(dot(plane,ray)),0.045);
    vec2 slope = vec2(dot(ray,u),dot(ray,v)) / proj;
    vec2 px = (2.*pc.params.x*t*VOXEL_M/pc.params.w) * sqrt(1.+slope*slope);
    vec2 uv = vec2(laying(p,u*m.absorb.x), laying(p,v*m.absorb.y));
    vec2 size = VOXEL_M / m.absorb.xy;
    vec2 footprint = px / size;
    float amount = m.absorb.z * (1.-smoothstep(946.,1344.,t));
    float tint = 0.;
    vec2 tilt = vec2(0.);
    if (kind == RUNNING_BOND || kind == OVERLAP || kind == BOARDS) {
        bool board = kind == BOARDS;
        bool tile = kind == OVERLAP;
        // Lay alternate courses half a block out. A broken bond stays
        // legible on the return of a wall, even on oblique elevations.
        if (!board) uv.x += 0.5*mod(floor(uv.y),2.);
        vec2 d = (fract(uv+0.5)-0.5)*size;
        float cut = board ? 0.0035 : tile ? 0.006 : 0.0068;
        vec2 seam = groove(d,px,cut);
        vec2 shoulder = groove(d,px,cut*2.6) - seam;
        vec2 resolved = 1.-smoothstep(vec2(0.13),vec2(0.6),footprint);
        if (board) resolved.y = 0.;
        seam *= resolved;
        float joint = max(seam.x,seam.y);
        tilt = -sign(d)*shoulder*resolved*0.63;
        tint += fleck(uv) * (board ? 0.21 : 0.18) * resolved.x - 0.52*joint;
        if (tile) {
            tint += (fract(uv.y)-0.5)*0.21*resolved.y;
            tilt.x += 0.31 * (fract(uv.x)-0.5)*resolved.x;
        }
    }
    if (kind == BOARDS || kind == GRAIN) {
        // Short bands of late wood along the longer dimension.
        vec2 wood = size.x < size.y ? uv : uv.yx;
        float visible = 1. - smoothstep(0.025,0.14, min(footprint.x,footprint.y));
        tint += fleck(wood*vec2(16.,4.)) * visible * 0.14;
        tint += fleck(wood*vec2(4.,1.)) * visible * 0.105;
    } else if (kind == WEAVE) {
        vec2 weft = 1.-smoothstep(vec2(0.20),vec2(0.76),footprint);
        vec2 cord = (fract(uv) - 0.5) * weft;
        tint += 0.41 * (dot(cord,cord) - dot(weft,weft)/12.);
        tilt += 0.27*cord;
    }
    // Fine aggregate, band limited in both tangents. Load no textures
    // and fade it out before the surface projects to one pixel.
    if (kind == SETTS) {
        // One closing stone and a stretcher per pair, alternating
        // their order and the length of the headers along every row.
        float row = floor(uv.y);
        uv.x += fleck(vec2(93.,row));
        vec2 pair = vec2(floor(uv.x * 0.5),row);
        float x = uv.x - pair.x * 2.;
        float split = 1. + 0.69*fleck(pair);
        bool odd = x > split;
        float w = odd ? 2.-split : split;
        vec2 pos = vec2(odd ? x - split : x, fract(uv.y));
        vec2 extent = vec2(w,1.);
        vec2 fromMid = (pos - 0.5*extent)*size;
        vec2 dst = 0.5*extent*size-abs(fromMid);
        vec2 index = vec2(pair.x * 2. + float(odd),row);
        float stone = fleck(index+79.);
        // Nicked arrises, a narrow joint and two shallow sloping
        // shoulders. Resolve the widths on each axis independently.
        float nick = 0.005 + 0.031*(0.5+fleck(index.yx+14.));
        dst -= max(vec2(0.),nick - dst.yx) * 0.63;
        float width = 0.0075 + 0.003*stone;
        vec2 joint = groove(max(vec2(0.),dst),px,width);
        vec2 bank = groove(max(vec2(0.),dst),px,width+0.016);
        vec2 wear = 1. - smoothstep(0.15,0.74,footprint);
        float close = min(wear.x,wear.y);
        float dark = max(joint.x*wear.x,joint.y*wear.y);
        float trim = max(bank.x*wear.x,bank.y*wear.y);
        tint += stone * 0.33 * close - dark * 0.48 - trim * 0.14;
        tilt = sign(fromMid)*(bank-joint)*wear*0.78;
        float edge = abs(dot(tilt, -slope));
        tint += min(0.14,edge*0.068)*trim;
        // Mineral grains on the face of the stone. Let the block
        // outline outlive both the grit and small chisel marks.
        float pxMax = max(px.x,px.y);
        tint += fleck(uv*vec2(11.,7.)) * (1.-smoothstep(0.026,0.089,pxMax)) * 0.09;
        tint += fleck(uv*vec2(57.,35.)) * (1.-smoothstep(0.004,0.016,pxMax)) * 0.169;
    }
    if (kind == MINERAL) {
        float projected = max(footprint.x,footprint.y);
        tint += fleck(uv) * (1.-smoothstep(0.27,0.93,projected)) * 0.084;
        tint += fleck(uv*4.) * (1.-smoothstep(0.11,0.30,projected)) * 0.122;
    }
    albedo *= 1.+amount*tint;
    n = normalize(n + amount * (u*tilt.x + v*tilt.y));
}

// Filter the leads on the surface of a clear pane after transmission
// and reflection. A sub-pixel lead covers only part of that pixel.
// Both sides look through the same grid in world space.
vec3 paneLattice(vec3 col, MaterialDef m, vec3 dir, vec3 p, vec3 n, vec3 light, float dist) {
    vec3 u = vec3(n.z,0.,-n.x);
    vec2 stepV = vec2(m.variation,m.macroVar);
    vec2 uv = vec2(laying(p,u*stepV.x),laying(p,vec3(0.,stepV.y,0.)));
    float inv = 1./max(0.08, abs(dot(dir,n)));
    vec2 slope = vec2(dot(dir,u),dir.y) * stepV * inv;
    float px = max(0.0001, dist * (2.*pc.params.x/(VOXEL_M*pc.params.w)));
    vec2 skews = vec2(slope.x+slope.y,slope.x-slope.y);
    vec2 span = px * sqrt(dot(stepV,stepV) + skews*skews);
    vec2 d = fract(uv.x + vec2(uv.y,-uv.y)+0.5) - 0.5;
    float halfWidth = 0.036;
    vec2 lead = groove(d,span,halfWidth);
    lead = mix(lead,vec2(2.*halfWidth),smoothstep(vec2(0.40),vec2(0.88),span));
    float mask = lead.x + lead.y - lead.x*lead.y;
    float bevel = dot(lead,clamp(d/halfWidth,-1.,1.));
    vec3 metal = mix(pc.ambSide.rgb,light,0.24) * vec3(0.094,0.104,0.109);
    vec3 highlights = metal * max(0.52,1. + bevel * 1.3);
    return mix(col,highlights,mask * m.roughness * (1.-smoothstep(75.,100.,dist)));
}
