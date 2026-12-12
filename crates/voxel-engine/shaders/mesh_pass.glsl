layout(push_constant) uniform Pass {
    vec2 target;
    vec2 origin;
    uint firstJoint;
    uint stride;
    uint depthPass;
    uint nodeCount;
    // Camera-relative centre and radius of the current sun projection.
    vec4 volume;
    uint nodeBase;
    uint instanceBase;
    uint meshBase;
    uint meshCount;
} pp;
