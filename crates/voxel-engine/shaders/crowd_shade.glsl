#include "frame.glsl"
#include "atmo.glsl"
#include "svo.glsl"
#include "body_depth.glsl"
#include "crowd.glsl"
#include "local_sample.glsl"

layout(constant_id=2) const bool crowdPointLights = true;
layout(binding=5, r32f) uniform readonly image2D tOut;
layout(location=0) out vec4 outColor;
layout(location=6) in float visibility;

vec3 decodeNormal(uint encoded) {
    vec2 p = vec2(encoded&255u, (encoded>>8u)&255u)*(2./255.)-1.;
    vec3 n = vec3(p, 1.-abs(p.x)-abs(p.y));
    n.xy += mix(vec2(-1.),vec2(1.),lessThan(p,vec2(0.))) * max(-n.z,0.);
    return normalize(n);
}

vec4 shadeUnit(vec3 relative, vec3 normal, uint material, uint style, float occlusion) {
    vec2 at = (gl_FragCoord.xy - cp.origin) / cp.target;
    float terrainM = imageLoad(tOut, ivec2(at * pc.params.zw)).r * VOXEL_M;
    float distanceM = length(relative);
    if (distanceM > terrainM) discard;
    // Material tables follow the last view in the same read-only buffer.
    uint variant = style >> 17u;
    if (variant != 0u) {
        uint base = 16u * 9u * cp.phases * 1028u + (variant - 1u) * 64u;
        uint ids = views[base + (material >> 2u)];
        material = (ids >> ((material & 3u) * 8u)) & 255u;
    }
    if (material == (style&255u)) material = (style>>8u)&255u;
    MaterialDef m = materials[material];
    vec3 p = (pc.pos.xyz + relative) / VOXEL_M;
    float direct = pc.sun.y > 0. ? max(0., dot(normal, pc.sun.xyz)) : 0.;
    direct *= visibility;
    vec3 energy = skyAmbient(normal) + pc.sunColor.rgb * direct;
    if (crowdPointLights && pc.localLights.x>0u) {
        energy += sampleLocalLights(p,normal,normal,1.,false,false);
    }
    energy *= 1. - occlusion;
    vec3 colour = energy*m.albedo + emittedRadiance(m.albedo,m.emission);
    if ((style&65536u)!=0u) colour = colour*0.75 + vec3(0.1,1.1,0.6);
    return vec4(tonemap(aerialPerspective(colour,relative/distanceM,distanceM)),1.);
}
