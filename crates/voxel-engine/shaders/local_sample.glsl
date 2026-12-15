// Branches use a skip index to jump over every light outside the texel.
// Leaves contain one light in metres from the same origin as the near camera.
struct LightNode { vec4 a; vec4 b; };
layout(std430, binding = 39) readonly buffer LocalLights { LightNode lamps[]; };

float lampVisibility(vec3 surface, vec3 toLight, float voxelM, bool farTree, vec3 bias) {
    vec3 ray = toLight / voxelM - bias;
    float distanceVox = length(ray);
    float visible = 1.0;
    if (distanceVox > 0.5) {
        vec3 rd = ray / distanceVox;
        uint root = farTree ? floatBitsToUint(pc.misc3.x) : 0u;
        float treeSize = farTree ? pc.farAt.w : pc.misc.y;
        visible = traceOcc(root, treeSize, surface + bias, rd, 0., 0., distanceVox - 0.5, 1., false);
        // For a receiver near the outermost edge of the near root the
        // source may lie beyond it. Continue in far coordinates there.
        if (!farTree && pc.misc3.w > 0.5 && visible > 0.) {
            vec3 start = surface + bias;
            vec3 inv = 1.0 / (rd + vec3(equal(rd, vec3(0))) * 1e-9);
            vec3 a = (vec3(pc.nearRoot.xyz) - start) * inv;
            vec3 b = (vec3(pc.nearRoot.xyz) + treeSize - start) * inv;
            vec3 edges = max(a, b);
            float leave = min(min(edges.x, edges.y), edges.z);
            if (leave < distanceVox - 0.5)
                visible *= traceOcc(floatBitsToUint(pc.misc3.x), pc.farAt.w, start / pc.misc3.z + pc.farAt.xyz, rd,
                                    0., max(leave, 0.) / pc.misc3.z, (distanceVox - 0.5) / pc.misc3.z, 1., false);
        }
    }
    return visible;
}

vec3 localEnergy(LightNode node, float d2, float radius2, float diffuse, float visible) {
    float window = max(1.0 - d2 / radius2, 0.0);
    return node.b.rgb * (visible * diffuse * window * window / max(d2, 0.0625));
}

#ifdef BODY_POINT_SHADOWS
vec3 sampleBodyLocalTerms(vec3 surface, vec3 n, vec3 faceNormal, float cell, bool farTree,
                          bool foliage, vec3 bodyOrigin, uint skipBody, bool measureBlocked, out vec3 blocked) {
    blocked = vec3(0);
#else
vec3 sampleLocalLights(vec3 surface, vec3 n, vec3 faceNormal, float cell, bool farTree, bool foliage) {
#endif
    float scale = farTree ? pc.misc3.z : 1.0;
    float voxelM = VOXEL_M * scale;
    vec3 point = (farTree ? surface - pc.farAt.xyz : surface) * voxelM;
    vec3 result = vec3(0);
    // Same order and radius tests as the BVH. The list count is
    // followed by fifteen 16-bit indices. A longer list or an
    // unrepresentable coordinate falls back to the entire tree.
    uint end = pc.localLights.x;
    bool listed = (pc.localLights.w & 2u) != 0u && all(lessThan(abs(point), vec3(2.e7)));
    uvec4 low, high;
    if (listed) {
        uvec3 q = uvec3(ivec3(floor(point * 0.25))) & uvec3(31, 7, 31);
        uint tile = end + q.x + 32u * (q.y + 8u * q.z);
        low = floatBitsToUint(lamps[tile].a);
        high = floatBitsToUint(lamps[tile].b);
        uint count = low.x & 65535u;
        listed = count <= 15u;
        if (listed) end = count;
    }
    // Collect each lane's next contributing light before doing the
    // long shadow walk. The sequence and sum stay in the original order.
    for (uint i = 0u; i < end;) {
        LightNode node;
        vec3 toLight, dir;
        float d2, radius2, diffuse;
#ifdef LIGHTING_TRACE
        bool found = false;
        do {
#endif
            uint index = i++;
            if (listed) {
                uint lane = (i >> 1u) & 3u;
                uint word = i < 8u ? low[lane] : high[lane];
                index = (word >> ((i & 1u) * 16u)) & 65535u;
            }
            node = lamps[index];
            if (node.a.w == 0.0) {
                if (any(lessThan(point, node.a.xyz)) || any(greaterThan(point, node.b.xyz)))
                    i = floatBitsToUint(node.b.w);
                continue;
            }
            toLight = node.a.xyz - point;
            d2 = dot(toLight, toLight);
            radius2 = node.a.w * node.a.w;
            if (d2 >= radius2) continue;
            dir = toLight * inversesqrt(max(d2, 1e-12));
            float cosine = dot(n, dir);
            diffuse = foliage ? clamp((cosine + 0.45) / 1.45, 0.0, 1.0) + 0.22 * max(-cosine, 0.0) : max(cosine, 0.0);
            if (diffuse <= 0.0) continue;
#ifdef LIGHTING_TRACE
            found = true;
        } while (!found && i < end);
        if (!found) break;
#endif
#ifdef BODY_POINT_SHADOWS
        bool caster = bodyBlocksPointLight(bodyOrigin, node.a.xyz - pc.pos.xyz, skipBody);
        if (caster && !measureBlocked) continue;
#endif
        vec3 bias = (foliage ? dir : faceNormal) * (max(cell, 1.0) * 0.501);
        float visible = lampVisibility(surface,toLight,voxelM,farTree,bias);
        vec3 energy = localEnergy(node,d2,radius2,diffuse,visible);
#ifdef BODY_POINT_SHADOWS
        if (caster) blocked += energy;
        else
#endif
        result += energy;
    }
    return result;
}

#ifdef BODY_POINT_SHADOWS
vec3 sampleBodyLocalLights(vec3 surface, vec3 n, bool foliage, vec3 bodyOrigin, uint skipBody) {
    vec3 ignored;
    return sampleBodyLocalTerms(surface, n, n, 1., false, foliage, bodyOrigin, skipBody, false, ignored);
}
#endif
