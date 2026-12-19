// Shared with src/crowd.rs and src/crowd/atlas.rs. The model and all
// default animation samples are resident. An optional stream overrides
// individual poses within the geometric detail range.
layout(push_constant) uniform CrowdPass {
    vec2 target;
    vec2 origin;
    float centerY;
    float radius;
    uint parts; // low 16 count, 16..23 foreground fade, 31 paints and overhead cover
    uint first; // first unit for compute, first live part for drawing
    vec2 extent; // horizontal radius and vertical half extent
    uint phases;
    float sightHeight;
    vec4 sight; // eye-relative actor anchor, radius in metres
    uvec4 corners; // first unit, count, first visibility mask, masks per unit
    uvec4 rig; // first actor, count, first cached joint, density grid offset
    uvec4 list; // quads per draw, index and vertex bases, indirect list
    uvec4 work; // first instance, count, first word of bitset, output offset
} cp;

// Atlas units have no mesh-lighting lattice. Instead, store the two
// filtered caster heights as unorm16s and tag the lower sky word.
const uint ATLAS_SUN = 0x8000u;
float casterY(float height, float scale) {
    return mix(0.2,1.8,height)*cp.centerY*scale;
}

bool hasPaint() { return (cp.parts & 0x80000000u) != 0u; }
uint partCount() { return cp.parts & 0xffffu; }
uint lensMask() { return (cp.parts >> 8u) & 0xff00u; }

struct Unit {
    vec3 position;
    uint motion; // 00: phase, 01: layered tracks, 1: fallback (7) and live pose offset (24)
    uint direction;
    float scale;
    uint style;
    uint gradient;
};
struct PartPose { vec4 rotation; vec4 translation; };
layout(std430, set = 1, binding = 0) readonly buffer Instances { Unit units[]; };
#ifdef CROWD_SAMPLE
layout(std430,set=1,binding=3) buffer Lighting {uint sunlight[];};
#elif defined(CROWD_LIGHT)
layout(std430,set=1,binding=3) writeonly buffer Lighting {uint sunlight[];};
#else
layout(std430,set=1,binding=3) readonly buffer Lighting {uint sunlight[];};
#endif

// The sun and sky planes each contain units.length() words. With a
// large enough storage range they are followed by one list per actor.
// Each light has its exact BVH leaf and a 3 x 3 x 3 visibility mask.
// The final word holds the previous direction's sun mask on short
// daylight transitions. Keep the stride in sync with formations.rs.
const uint LAMP_SLOTS = 8u;
uint lampBase(uint actor) {
    return 2u * uint(units.length()) + (2u + 2u * LAMP_SLOTS) * actor;
}
bool haveLampLists() {
    return sunlight.length() > 2 * units.length();
}
uint priorSunIndex(uint actor) {
    return lampBase(actor) + 1u + 2u * LAMP_SLOTS;
}

layout(std430, set = 1, binding = 1) readonly buffer Poses { PartPose poses[]; };
layout(std430, set = 1, binding = 2) readonly buffer Views { uint views[]; };

vec3 worldTurn(vec3 v, vec2 heading) {
    vec2 xz = v.x * heading + v.z * vec2(-heading.y, heading.x);
    return vec3(xz.x, v.y, xz.y);
}

vec4 projectPoint(vec3 relative) {
    vec3 v = vec3(dot(relative, pc.right.xyz), dot(relative, pc.up.xyz), dot(relative, pc.forward.xyz));
    vec2 proj = vec2(1.0 / (pc.params.x * pc.params.y), -1.0 / pc.params.x);
    return vec4(v.xy * proj, BODY_NEAR, v.z);
}

// Direction in the character's own coordinate system. Both orthographic
// axes are reconstructed continuously, even when the view rounds to a pole.
uint viewOf(Unit u, vec3 toward, vec3 right) {
    float c = dot(unpackSnorm2x16(u.direction), vec2(-right.z, right.x));
    float s = dot(unpackSnorm2x16(u.direction), right.xz);
    uint yaw = uint(int(round(atan(s,c) * (16.0 / 6.28318530718)))) & 15u;
    uint elev = uint(round(asin(clamp(toward.y, -1., 1.)) * (8.0 / 3.14159265359) + 4.0));
    float t = (u.motion & 0x80000000u) != 0u
            ? float((u.motion >> 24u) & 127u) / 128.
            : (u.motion & 0x40000000u) != 0u
            ? float((u.gradient >> 1u) & 15u) / 16. : fract(uintBitsToFloat(u.motion));
    uint phase = uint(round(t * float(cp.phases))) & (cp.phases - 1u);
    return ((phase * 9u + elev) * 16u + yaw) * 1028u;
}

vec4 viewRectangle(uint offset) {
    return uintBitsToFloat(uvec4(views[offset],views[offset+1],views[offset+2],views[offset+3]));
}

uint texelOf(uint offset, vec2 uv) {
    // One material and depth, four occupancy bits. Match the
    // quadrants of the rotated sample grid in crowd/atlas.rs.
    uvec2 p = uvec2(clamp(uv*64., vec2(0.), vec2(63.)));
    uint pixel = views[offset + 4u + (p.y>>1u)*32u + (p.x>>1u)];
    uint quadrant = (p.x&1u) + 2u*(p.y&1u);
    return ((pixel >> (20u + quadrant)) & 1u) != 0u ? pixel : 0u;
}

// Share a sliding lamp grid. Choose a whole number of cells every
// 16 metres so a change of drawing origin preserves the phase.
float lampFrequency(float radius) {
    return max(1.,round(16./max(0.01,.91*radius))) * (1./16.);
}

vec2 lampAnchor(vec2 position, float frequency) {
    return fract(position*frequency+.5)+.5;
}

const float LAMP_HEIGHT = .805;
