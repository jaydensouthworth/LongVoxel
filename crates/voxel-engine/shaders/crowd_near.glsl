// A small metric window around the viewer. Snap its light-space origin
// to whole samples as the eye moves. The receiving surface and caster
// use exactly the same live joint matrices, including hidden pieces.
const float nearReach = 9.;
const float nearSpan = 9.0;
const float nearSide = 1536.;
mat3 sunAxes() {
    vec3 w = pc.sun.xyz;
    vec3 u = normalize(cross(abs(w.y) < 0.97 ? vec3(0,1,0) : vec3(0,0,1),w));
    return mat3(u,cross(w,u),w);
}

vec3 nearProject(vec3 relative, mat3 light) {
    float pitch = nearSpan/nearSide;
    vec2 center = (pc.pos.xyz + 2.25*pc.forward.xyz) * mat2x3(light);
    vec2 pixelOffset = (fract(center/pitch+0.5)-0.5)*pitch;
    vec3 at = (relative - 2.25*pc.forward.xyz)*light;
    return vec3((at.xy + pixelOffset)*(2./nearSpan),0.5-at.z/24.);
}

#ifdef NEAR_RECEIVE
layout(set=1,binding=7) uniform sampler2D nearSun;

// Bilinear weighting of comparisons keeps the penumbra continuous at
// texel boundaries. Correct each depth for the slope of the receiver.
float nearOcclusion(vec3 relative, vec3 normal, float beyond) {
    mat3 light = sunAxes();
    vec3 n = normal*light;
    n.z = max(0.28, n.z);
    vec3 p = nearProject(relative,light);
    float edge = max(abs(p.x),abs(p.y));
    if (edge >= 1. || p.z<=0. || p.z>=1.) return beyond;
    vec2 uv = p.xy*0.5+0.5;
    // Address each gather at the intersection of its four texels.
    // Subtexel rounding in hardware can otherwise give us the next
    // set of taps with the previous receiver-plane correction.
    vec2 pTex = uv*nearSide-0.5;
    vec2 t = fract(pTex);
    vec2 center = (floor(pTex)+1.)/nearSide;
    vec2 slope = (n.xy / max(0.08,n.z)) * (nearSpan/(nearSide*24.));
    // The four locations in a Vulkan gather are (0,1) (1,1) (1,0) (0,0).
    vec4 bias = slope.x * vec4(0.,1.,1.,0.) + slope.y * vec4(1.,1.,0.,0.);
    float depthBias = (0.0021 + 0.0033 * (1. - smoothstep(0.2,0.85,n.z))) / 24.;
    const float penumbra = 0.0019 / 24.;
    float shade = 0.;
    float total = 0.;
    for (int j= -1;j<=1;j+=2) for (int i= -1;i<=1;i+=2) {
        vec2 delta = vec2(i,j);
        vec4 depths = textureGather(nearSun,center+delta/nearSide);
        vec4 reference = vec4(p.z + dot(slope,delta-t) - depthBias) + bias;
        vec4 x = 2.-abs(vec4(0.,1.,1.,0.)+delta.x-t.x);
        vec4 y = 2.-abs(vec4(1.,1.,0.,0.)+delta.y-t.y);
        vec4 weight = max(x,0.) * max(y,0.);
        shade += dot(weight,smoothstep(vec4(-penumbra), vec4(penumbra), reference-depths));
        total += dot(weight,vec4(1.));
    }
    float fade = (1.-smoothstep(0.76,1.,edge)) * (1.-smoothstep(6.,nearReach,length(relative)));
    return mix(beyond,1.-shade/max(total,1e-4),fade);
}
#endif
