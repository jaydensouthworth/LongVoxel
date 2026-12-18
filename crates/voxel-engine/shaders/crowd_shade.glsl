#include "frame.glsl"
#include "scene_depth.glsl"
#include "atmo.glsl"
// Use the same point-light walk as light.comp. Fragment invocations
// keep their own stack and visit lamps in list order.
#define LIGHTING_TRACE
#include "svo.glsl"
#undef LIGHTING_TRACE
#include "body_depth.glsl"
#include "crowd.glsl"
#include "local_sample.glsl"
#ifdef MESH_LAMPS
#include "crowd_lamps.glsl"
#endif
#include "finish.glsl"
#ifdef NEAR_RECEIVE
#include "crowd_near.glsl"
#include "crowd_finish.glsl"
#endif

layout(constant_id=2) const bool crowdPointLights = true;
layout(location=0) out vec4 outColor;
#ifdef MESH_LAMPS
layout(location=0,component=3) centroid in float visibility;
#else
layout(location=6) centroid in float visibility;
#endif

// How many of a pixel's four samples the mesh of a figure draws when
// the mesh has `share` sixteenths of it and its distant view the rest.
// Nothing given means the whole of it.
int tierSamples(int share) {
    if (share==0) return 4;
    ivec2 at = ivec2(gl_FragCoord.xy) & 1;
    return clamp((share + ((at.x*2 + at.y*3) & 3)) >> 2,0,4);
}

vec3 decodeNormal(uint encoded) {
    vec2 p = vec2(encoded&255u, (encoded>>8u)&255u)*(2./255.)-1.;
    vec3 n = vec3(p, 1.-abs(p.x)-abs(p.y));
    n.xy += mix(vec2(-1.),vec2(1.),lessThan(p,vec2(0.))) * max(-n.z,0.);
    return normalize(n);
}

#ifdef FAR_LAMPS
// A distant view has its lamps from its vertex shader: their light on
// the middle of the figure, and the mean direction it comes from
// (crowd_view.glsl).
layout(location=8) flat in vec3 lampLight;
layout(location=9) flat in vec3 lampFrom;
#endif

vec4 shadeUnit(vec3 relative, vec3 normal, uint material, uint style, float occlusion, vec3 opening) {
#ifdef NEAR_RECEIVE
    // A small triangle at a silhouette can borrow helper invocations
    // far off its own plane. Use the supplied surface normal before
    // rolling its edge for lighting. Avoid fitting a shadow slope to
    // derivatives of the projected position at these boundaries.
    Grain grain = footprint(relative);
    uint patchIndex = material >> 8u;
    material &= 255u;
    vec3 plane = normal;
#endif
    vec2 at = (gl_FragCoord.xy - cp.origin) / cp.target;
    float terrainM = sceneDepth(ivec2(at * pc.params.zw)) * VOXEL_M;
    float distanceM = length(relative);
#if defined(RESOLVE_ATLAS) || defined(OPAQUE)
    // Early-tested mesh fragments write depth before reaching this
    // test. Transparent black suppresses terrain-hidden colour and
    // marks those samples as clear depth for the layer resolve.
    if (distanceM > terrainM) return vec4(0.);
#else
    if (distanceM > terrainM) discard;
#endif
    // Material tables follow the last view in the same read-only buffer.
    uint variant = style >> 17u;
    uint paint = 16u * 9u * cp.phases * 1028u;
    if (variant != 0u) {
        uint base = paint + (hasPaint() ? 1024u : 0u) + (variant - 1u) * 64u;
        uint ids = views[base + (material >> 2u)];
        material = (ids >> ((material & 3u) * 8u)) & 255u;
    }
    if (material == (style&255u)) material = (style>>8u)&255u;
    MaterialDef m = MaterialDef(vec3(0.),0.,0.,0.,0.,0u,vec3(0.),0.);
    vec3 p = (pc.pos.xyz + relative) / VOXEL_M;
    float wrap = 0.;
    bool finish = false;
    bool matte = false;
    if (hasPaint()) {
        uint base = paint + material * 4u;
        uint flags = views[base+3u];
        if (flags!=0u) {
            finish = true;
            uvec3 rgb = uvec3(views[base],views[base+1u],views[base+2u]);
            matte = (flags>>30u)==1u;
            if (matte) {
                vec2 bc = unpackUnorm2x16(rgb.y);
                vec3 baseColour = vec3(unpackUnorm2x16(rgb.x),bc.x);
                vec3 stain = vec3(uvec3(rgb.z,rgb.z>>10u,rgb.z>>20u)&1023u)/1023.;
                float amount = bc.y;
#ifdef NEAR_RECEIVE
                amount = weatheredMix(grain,amount,occlusion,variant);
#endif
                m.albedo = mix(baseColour,stain*stain,amount);
            } else {
                m.albedo = uintBitsToFloat(rgb);
            }
            m.roughness = float(flags & 1023u) / 1023.;
            m.f0 = float((flags>>10u) & 1023u) / 1023.;
            wrap = float((flags>>20u) & 1023u) / 1023.;
            m.emission = 0.;
#ifdef NEAR_RECEIVE
            if ((flags & (1u<<30u)) != 0u) {
                finishEdge(grain,normal,m.albedo,m.roughness,wrap,matte);
                uint key = patchIndex * 0x9e3779b9u;
                key ^= key >> 15u;
                key *= 0x85ebca6bu;
                float shade = float(key)*(2./4294967296.)-1.;
                // (gone by the time a pixel is a centimetre across:
                // see weatheredMix)
                float detail = (1.-smoothstep(0.003,0.010,grain.footprint));
                m.albedo *= 1.+shade * detail * mix(0.147,0.021,smoothstep(0.08,0.28,wrap));
            }
#endif
        }
    }
    if (!finish) m = materials[material];
    // A figure is lit by the rule the traced world is lit by
    // (shade.comp): the sun by the cosine and what it can see of it,
    // the sky by the share of it the face can see, and for the rest
    // of the hemisphere the light that comes back from the ground.
    // Nothing else. It had a rule of its own (a wrapped sun, three
    // fills, a sheen round the outline, and the sky scaled by eye),
    // and however that was tuned a figure looked like another picture
    // laid over this one, because no wall or paving beside it was lit
    // that way.
    //
    // `opening` is how much of the sky is open where the figure
    // stands, and to which side. A face of a voxel in the open has all
    // of the sky if it looks up, half if it is upright (the other half
    // of what it faces is ground) and none if it looks down: that is
    // what the world's light cache finds for it, ray by ray.
    float open = clamp(opening.y + dot(normal.xz,opening.xz)*1.11,0.,1.);
    float sky = open * (0.5 + 0.5*normal.y);
    float direct = max(0., dot(normal,pc.sun.xyz));
    float sunMask = visibility;
#ifdef NEAR_RECEIVE
    // Only the direct terms use the contact map.
    if (direct>0. && visibility>0. && distanceM<nearReach)
        sunMask *= nearOcclusion(relative,plane,1.);
#endif
    direct *= sunMask;
    vec3 local = vec3(0.);
#ifdef FAR_LAMPS
    if (crowdPointLights && pc.localLights.x>0u) {
        // Lamps on every side light a surface a quarter as much as one
        // it faces.
        float gathered = length(lampFrom);
        float facing = gathered > 1e-4 ? max(dot(normal,lampFrom)/gathered,0.) : 0.25;
        local = lampLight * mix(0.25,facing,min(gathered,1.));
    }
#else
    if (crowdPointLights && pc.localLights.x>0u)
#ifdef MESH_LAMPS
        local = unitLamps(p,normal);
#else
        local = sampleLocalLights(p,normal,normal,1.,false,false);
#endif
#endif
    // (0.142 of the ground's light on a finished surface and 0.55 on
    // a plain one, as in shade.comp.)
    vec3 indirect = skyAmbient(normal) * sky
                  + pc.ambDown.rgb * ((1.-sky) * (finish ? 0.142 : 0.55));
    vec3 light = pc.sunColor.rgb * direct + indirect + local;
    vec3 colour = m.albedo * light * (1.-occlusion);
    if (finish) {
        vec3 view = -relative/distanceM;
        colour = colour * (1.-m.f0)
               + highlight(m,normal,view,sunMask,sky,local) * (1.-occlusion) * (matte ? 0.28 : 1.);
    }
    colour += emittedRadiance(m.albedo,m.emission);
    if ((style&65536u)!=0u) colour = colour*0.75 + vec3(0.1,1.1,0.6);
    return vec4(tonemap(aerialPerspective(colour,relative/distanceM,distanceM)),1.);
}
