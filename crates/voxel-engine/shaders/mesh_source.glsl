#include "mesh_skin.glsl"
// Vertex layout matches mesh::Vertex. Indices for rays are sorted once at
// asset load. The rasterizer keeps the original triangle order.
layout(std430, set = 1, binding = 8) readonly buffer MeshGeometry { uint meshWords[]; };
vec3 meshTriple(uint p) {
    return uintBitsToFloat(uvec3(meshWords[p], meshWords[p+1u], meshWords[p+2u]));
}
uvec3 meshTriangle(uint tri) {
    return uvec3(meshWords[tri], meshWords[tri+1u], meshWords[tri+2u]);
}
vec3 deformVertex(uint firstJoint, uint vert) {
    uvec2 j = uvec2(meshWords[vert+6u], meshWords[vert+7u]);
    uvec4 joints = uvec4(j.x & 65535u, j.x >> 16u, j.y & 65535u, j.y >> 16u);
    vec4 weights = uintBitsToFloat(uvec4(meshWords[vert+8u], meshWords[vert+9u],
                                         meshWords[vert+10u], meshWords[vert+11u]));
    return meshPosition(firstJoint, meshTriple(vert), joints, weights);
}
