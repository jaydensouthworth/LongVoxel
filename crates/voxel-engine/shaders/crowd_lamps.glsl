#ifdef COMPUTE_LAMPS
shared uint lampMask[LAMP_SLOTS];

void probeLamps(uint actor, vec3 center, vec2 extent) {
    uint id = gl_LocalInvocationIndex;
    if (id < LAMP_SLOTS) lampMask[id] = 0u;
    barrier();

    vec3 position = pc.pos.xyz + center;
    vec3 reach = extent.xyx + 0.125;
    float frequency = lampFrequency(extent.x);
    vec2 anchor = lampAnchor(position.xz,frequency);
    vec3 point = position;
    point.xz += (vec2(id%3u,(id/3u)%3u) - anchor)/frequency;
    point.y += (float(id/9u)-1.)*extent.y*LAMP_HEIGHT;
    uint base = lampBase(actor);
    uint count = 0u;
    for (uint i = 0u; i < pc.localLights.x;) {
        uint leaf = i++;
        LightNode node = lamps[leaf];
        if (node.a.w == 0.) {
            if (any(lessThan(position + reach, node.a.xyz)) || any(greaterThan(position - reach, node.b.xyz)))
                i = floatBitsToUint(node.b.w);
            continue;
        }
        vec3 outside = max(abs(node.a.xyz - position) - reach, vec3(0.));
        if (dot(outside, outside) >= node.a.w * node.a.w) continue;
        // A long list falls back to the full walk in the fragment stage.
        if (count == LAMP_SLOTS) {
            count++;
            break;
        }
        if (id == count) sunlight[base + 1u + 2u * id] = leaf;
        if (id < 27u) {
            float v = lampVisibility(point / VOXEL_M, node.a.xyz - point, VOXEL_M, false, vec3(0.));
            if (v > .5) atomicOr(lampMask[count], 1u << id);
        }
        count++;
    }

    barrier();
    if (id == 0u) sunlight[base] = count;
    if (id < min(count, LAMP_SLOTS))
        sunlight[base + 2u + 2u * id] = lampMask[id];
}
#else
layout(location=2,component=2) flat in uint actorIndex;
layout(location=11) centroid in vec3 lampUV;

float lampFactor(uint mask, vec3 coord) {
    if (mask == 0x7ffffffu) return 1.;
    vec3 q = clamp(coord,vec3(0.),vec3(2.));
    uvec3 c = min(uvec3(q),uvec3(1u));
    vec3 d = q-vec3(c);
    uint m = mask>>(c.x+3u*c.z+9u*c.y);
    vec4 lo = vec4((uvec4(m)>>uvec4(0,1,3,4))&1u);
    vec4 hi = vec4((uvec4(m)>>uvec4(9,10,12,13))&1u);
    vec4 v = mix(lo,hi,d.y);
    return mix(mix(v.x,v.y,d.x),mix(v.z,v.w,d.x),d.z);
}

// Share only obstruction by world geometry. Distance, falloff and
// facing still use the true surface at each fragment.
vec3 unitLamps(vec3 p, vec3 n) {
    uint base = lampBase(actorIndex);
    if (cp.corners.z==0xffffffffu || !haveLampLists() || sunlight[base] > LAMP_SLOTS)
        return sampleLocalLights(p,n,n,1.,false,false);
    uint count = sunlight[base];
    vec3 result = vec3(0.);
    for (uint i = 0u; i < count; i++) {
        uint mask = sunlight[base + 2u + 2u * i];
        if (mask == 0u) continue;
        LightNode node = lamps[sunlight[base + 1u + 2u * i]];
        vec3 toLight = node.a.xyz - p * VOXEL_M;
        float d2 = dot(toLight, toLight);
        if (d2 >= node.a.w * node.a.w) continue;
        float diffuse = max(0.,dot(n,toLight) * inversesqrt(max(d2,1e-12)));
        float visible = lampFactor(mask,lampUV);
        result += localEnergy(node,d2,node.a.w*node.a.w,diffuse,visible);
    }
    return result;
}
#endif
