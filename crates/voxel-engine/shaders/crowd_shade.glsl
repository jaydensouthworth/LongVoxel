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

vec3 decodeNormal(uint encoded) {
    vec2 p = vec2(encoded&255u, (encoded>>8u)&255u)*(2./255.)-1.;
    vec3 n = vec3(p, 1.-abs(p.x)-abs(p.y));
    n.xy += mix(vec2(-1.),vec2(1.),lessThan(p,vec2(0.))) * max(-n.z,0.);
    return normalize(n);
}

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
                float detail = (1.-smoothstep(0.003,0.014,grain.footprint));
                m.albedo *= 1.+shade * detail * mix(0.147,0.021,smoothstep(0.08,0.28,wrap));
            }
#endif
        }
    }
    if (!finish) m = materials[material];
    // Keep the key on the side facing the opening. The sky blocked
    // by architecture is partly replaced by diffuse light returning
    // from the ground, using the same ground term as moving bodies.
    float sky = clamp(opening.y + dot(normal.xz,opening.xz)*1.11,0.,1.);
    vec3 bounce = pc.ambDown.rgb * (0.52 * (1.-sky));
    float direct = max(0., dot(normal,pc.sun.xyz)+wrap)/(1.+wrap);
    float sunMask = visibility;
#ifdef NEAR_RECEIVE
    // A zero wrapped cosine also rules out a direct highlight.
    // Only the direct terms use the contact map.
    if (direct>0. && visibility>0. && distanceM<nearReach) {
        float contact = nearOcclusion(relative,plane,1.);
        sunMask *= mix(contact,1.,wrap*0.20);
    }
#endif
    direct *= sunMask;
    vec3 local = vec3(0.);
    if (crowdPointLights && pc.localLights.x>0u)
#ifdef MESH_LAMPS
        local = unitLamps(p,normal);
#else
        local = sampleLocalLights(p,normal,normal,1.,false,false);
#endif
    vec3 indirect = skyAmbient(normal) * sky + bounce;
    vec3 colour;
    if (finish) {
        // The opening illuminates the figure and the nearby ground.
        // Neither a wall nor the shadow of a hat turns off the lower
        // hemisphere. Broadly scattering finishes see around ridges.
        float wrapMix = smoothstep(0.08,0.34,wrap);
        float exposed = clamp(opening.y,0.,1.);
        float returnLight = (0.32 + 0.45*exposed) * (1.0 - 0.64*sky);
        float tilt = 1. - 0.40 * normal.y;
        indirect += pc.ambDown.rgb * returnLight * tilt * (0.21 + 0.60*wrapMix);
        float ao = occlusion * (1. - 0.4*wrapMix);
        vec3 directLight = pc.sunColor.rgb * direct + local;
        vec3 horizon = pc.ambDown.rgb * (0.14 + 0.19*sky) * (1. - normal.y * 0.41);
        indirect += horizon * mix(vec3(0.43),vec3(0.48,0.82,0.89),wrapMix);
        vec3 view = -relative/distanceM;
        float rim = 1.0-clamp(dot(view,normal),0.,1.);
        vec3 l = normal + vec3(0.,0.15,0.);
        float glint = smoothstep(0.,0.86,l.y);
        float haze = rim * rim * (0.45+glint) * (0.5+0.5*sky);
        float cloth = smoothstep(0.45,0.87,m.roughness);
        colour = m.albedo * (indirect * (1.-ao) + directLight * (1.-ao * 0.46));
        // Loose fibres have a bright grazing lobe. A matted or
        // powdery surface has lost that sheen even along its outline.
        colour += highlight(m,normal,view,sunMask,sky,local) * (1.-ao) * (matte ? 0.28 : 1.);
        colour += (pc.ambUp.rgb + pc.sunColor.rgb * (0.18*visibility)) * haze * (matte ? 0.004 : (0.036 + 0.088*cloth));
    } else {
        colour = m.albedo * (indirect + pc.sunColor.rgb * direct + local) * (1.-occlusion);
    }
    colour += emittedRadiance(m.albedo,m.emission);
    if ((style&65536u)!=0u) colour = colour*0.75 + vec3(0.1,1.1,0.6);
    return vec4(tonemap(aerialPerspective(colour,relative/distanceM,distanceM)),1.);
}
