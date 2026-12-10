// The gases' picture (gas.comp), for whoever lays it over something or
// is veiled by it: a quarter of the frame's size each way, read smoothly.
//   gasWhole: rgb = the light the gas along the pixel's ray gives - all
//     of it, to where it ends; a = 1 if the ray met a cube of gas;
//   gasBefore: the light of what lies before the first cube the ray
//     meets, and (a) how much that hides of what is behind it - nothing
//     at all for a ray that met none: read between four rays, and over
//     gasWhole's a read there too, it is what those of them that met one
//     say;
//   gasWhere: where along the ray the gas lies - r, g = the sums over it
//     of how far off each part is, and of that squared, each by how much
//     the part hides of what the eye sees (so: b times their mean); b =
//     how much it hides in all; a = how far along the ray it comes to
//     the place of the first cube of gas it meets (0: none; not to be
//     read smoothly).
// Everything but that last is a sum over the gas along the ray, so that
// between four of its pixels the picture is what a ray between them
// would have found.
// The set it is bound in is to be given as GAS_LAYER_SET (by whoever
// reads it; gas.comp, which writes it, gives none).

#ifdef GAS_LAYER_SET
layout(set = GAS_LAYER_SET, binding = 0) uniform sampler2D gasWhole;
layout(set = GAS_LAYER_SET, binding = 1) uniform sampler2D gasBefore;
layout(set = GAS_LAYER_SET, binding = 2) uniform sampler2D gasWhere;
#endif

// Of the gas along a ray, the share that is nearer than `d` metres:
// taken as lying evenly about its middle, as far either way as its
// spread says. `dep`: gasWhere, read at the ray's place.
//   (Three depths - where it begins, where half of it is passed, where it
// ends - would say more of a plume with a thin near side. They are not
// sums: between a pixel with gas and one without they are nothing at
// all, and what is cut by them has the picture's pixels for an edge.)
float gasNearer(vec4 dep, float d) {
    float all = max(dep.b, 1e-6);
    float mean = dep.r / all;
    float spread = sqrt(max(dep.g / all - mean * mean, 0.0));
    return clamp((d - mean) / (3.4641 * spread + 0.25) + 0.5, 0.0, 1.0);
}
