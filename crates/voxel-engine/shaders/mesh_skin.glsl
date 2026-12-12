// Shared between rasterization and secondary rays. One 3x4 matrix per joint.
layout(std430, set = 1, binding = 6) readonly buffer Skin { vec4 rows[]; };

vec3 meshTransform(uint index, vec4 p) {
    uint row = index * 3u;
    return vec3(dot(rows[row], p), dot(rows[row+1u], p), dot(rows[row+2u], p));
}

vec3 meshPosition(uint base, vec3 position, uvec4 joint, vec4 weight) {
    vec4 p = vec4(position, 1.);
    vec3 v = meshTransform(base + joint.x, p) * weight.x;
    if (weight.y > 0.) v += meshTransform(base + joint.y, p) * weight.y;
    if (weight.z > 0.) v += meshTransform(base + joint.z, p) * weight.z;
    if (weight.w > 0.) v += meshTransform(base + joint.w, p) * weight.w;
    return v;
}
