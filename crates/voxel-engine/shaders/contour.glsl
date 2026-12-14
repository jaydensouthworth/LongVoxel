// Intersect the outer courses of a WallGrid at full detail. See
// source.rs. The volume still defines each opening, overhang, eroded
// edge, material and shadow caster. Reuse the primary ray's ancestors
// if the few cells needed across a ledge cross a leaf boundary.
uint contourMaterial(ivec3 cell, ivec3 first, uint leaf, out uint idx) {
    uvec3 q = uvec3(cell - pc.nearRoot.xyz);
    idx = leaf;
    uvec3 delta = q ^ uvec3(first - pc.nearRoot.xyz);
    uint different = delta.x | delta.y | delta.z;
    if (different >= 4u) {
        if (different >= uint(pc.misc.y)) return 0u;
#if defined(SVO_GROUP_STACK) && !defined(SWAY_PASS)
        int level = findMSB(different) & ~1;
        idx = groupStack[level >> 1][gl_LocalInvocationIndex];
#else
        int level = findMSB(uint(pc.misc.y)) - 2;
        idx = 0u;
#endif
        for (; level >= 2; level -= 2) {
            Node parent = readNode(idx);
            if ((parent.meta & META_HOMOG) != 0u) return parent.base;
            if ((parent.meta & META_LEAF) != 0u) return 0u;
            uvec3 a = (q >> level) & 3u;
            uint bit = a.x | (a.y<<2u) | (a.z<<4u);
            if (!maskHas(parent.mask,bit)) return 0u;
            idx = parent.base + popBelow(parent.mask,bit);
        }
    }
    Node n = readNode(idx);
    if ((n.meta & META_HOMOG) != 0u) return n.base;
    if ((n.meta & META_LEAF) == 0u) return 0u;
    q &= 3u;
    uint bit = q.x | (q.y<<2u) | (q.z<<4u);
    if (!maskHas(n.mask,bit)) return 0u;
    return leafMaterial(n.base,n.meta,popBelow(n.mask,bit));
}

void followContour(vec3 ro, vec3 dir, inout Hit hit) {
    if ((materials[hit.matId].flags & MAT_CONTOUR) == 0u) return;
    vec3 axis = nodeNormal(hit.normalIdx);
    if (abs(axis.y) > 0.015) return;
    bool alongX = abs(axis.x) > abs(axis.z);
    float minor = alongX ? axis.z : axis.x;
    float major = alongX ? axis.x : axis.z;
    int pitch = int(round(abs(minor/major)*1024.));
    // Match WallGrid::new. Treat the few quantisation steps around
    // a cardinal direction as an ordinary axis-aligned voxel wall.
    if (pitch < 40) return;
    float slope = float(pitch) * (1./1024.);
    // Outward displacement along the dominant axis is one unit.
    // In the other direction the grid rises by pitch/1024 per cell.
    vec3 plane = sign(axis) * (alongX ? vec3(1.,0.,slope) : vec3(slope,0.,1.));
    bool edge = hit.normal.y == 0.;
    if (edge && dot(plane, hit.normal)<0.) return;
    float ray = -dot(plane,dir);
    if (ray < 0.24) return;
    ivec3 first = ivec3(hit.cellPos);
    ivec3 world = worldCell(first,0u,0u);
    int line = alongX ? world.z : world.x;
    if (minor < 0.) line = ~line;
    float shift = float(((line&1023)*pitch)&1023)*(1./1024.) + slope*0.5;
    vec3 at = (ro - hit.cellPos) + dir*hit.t;
    float gap = dot(at - 0.5, plane) + shift - 0.5;
    if (gap <= 0.) return;
    int dy = dir.y < 0. ? -1 : 1;
    float stepY = 1. / max(1.e-6, abs(dir.y));
    float nextY = max(0., (dy < 0 ? at.y : 1. - at.y)) * stepY;
    float along = gap / ray;
    // Most of the coverage lies wholly within a single course.
    if (edge && nextY > along) {
        hit.t += along;
        return;
    }
    ivec3 forward = ivec3(sign(major)) * (alongX ? ivec3(1,0,0) : ivec3(0,0,1));
    // Traverse the section in (outward displacement, height).
    // Keep a return's own normal and material for a continuous jamb.
    // At an unresolvable gap leave the original contact intact.
    ivec3 row = first;
    float dt = 0.;
    if (edge) {
        row.y += dy;
        dt = nextY;
        nextY += stepY;
    }
    int index = int(ceil(gap - dt*ray));
    bool vertical = false;
    for (int i = 0; i < 5; ++i) {
        ivec3 cell = row + index * forward;
        uint leaf;
        uint id = contourMaterial(cell, first, hit.normalIdx, leaf);
        if (id != 0u) {
            if ((materials[id].flags & MAT_CONTOUR) == 0u) return;
            // A side return can extend beyond the fitted front plane.
            // There is no underside if the same block continues below.
            uint unused;
            if (!vertical && edge && contourMaterial(cell - ivec3(0,dy,0), first, hit.normalIdx, unused) != 0u)
                return;
            if (edge && index == 0 && id == hit.matId && leaf == hit.normalIdx) {
                hit.t += dt;
                return;
            }
            hit.matId = id;
            hit.color = materials[id].albedo;
            hit.normal = vertical ? (edge && index == 0 ? hit.normal : vec3(forward)) : vec3(0., -float(dy), 0.);
            hit.normalIdx = leaf;
            hit.t += dt;
            hit.cellPos = vec3(cell);
            return;
        }
        float next = (gap - float(index - 1)) / ray;
        vertical = next <= nextY;
        if (vertical) {
            dt = next;
            --index;
        } else {
            dt = nextY;
            row.y += dy;
            nextY += stepY;
        }
    }
}
