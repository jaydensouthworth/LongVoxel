// Visibility and the horizontal sky moment measured below the waist
// and above the shoulders. Far views use the same representation.
layout(location=7) out vec3 sky;
layout(std430,set=1,binding=3) readonly buffer Lighting {uint sunlight[];};
vec3 unpackSky(uint bits) {
    return vec3((uvec3(bits)>>uvec3(0u,5u,10u)) & 31u);
}
vec3 skyAt(float height, uint instance) {
    if (!hasPaint()) return vec3(0.,1.,0.);
    uint bits = sunlight[sunlight.length()/2 + instance];
    vec3 q = mix(unpackSky(bits),unpackSky(bits>>16u),clamp(0.5+height*0.71,0.,1.));
    return (q-vec3(15.,0.,15.))*vec3(1./48.,1./16.,1./48.);
}
