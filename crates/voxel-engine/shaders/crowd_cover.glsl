// Two sets of 16 sky directions. Use the same probes on the
// directional depth image and on the posed geometry.
layout(location=7) out float sky;
layout(std430,set=1,binding=3) readonly buffer Lighting {uint sunlight[];};
float skyAt(float height, uint instance) {
    if (!hasPaint()) return 1.;
    uint bits = sunlight[sunlight.length()/2 + instance];
    float low = float(bitCount(bits & 65535u));
    float high = float(bitCount(bits >> 16u));
    return mix(low,high,clamp(0.5 + height*0.71,0.,1.)) / 16.;
}
