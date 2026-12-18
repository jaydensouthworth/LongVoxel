// Fixed centre (1,1,2), positive jittered directions, opaque unit voxels.
// 0 = fall back to the normal ray, 1 = blocked, 2 = clear.
layout(set=1,binding=1,std430) readonly buffer Bricks { uvec2 brick[]; };

uint certify(vec3 start,vec3 dir,float cap,float cone,float footprint){
    if(any(lessThan(start,vec3(0.))) || any(greaterThanEqual(start,vec3(N)))) return 0u;
    ivec3 last=liveExits(start);
    if(any(greaterThan(last,ivec3(start)))){
        // Use the map only to guess a parameter. Require a point well
        // inside an actual occupied cell along this request's own ray.
        vec3 t=(vec3(last)-start)/pc.sun.xyz;
        float probe=min(max(t.x,max(t.y,t.z)),cap)-0.08;
        vec3 at=start+dir*probe;
        if(probe>0. && all(greaterThanEqual(at,vec3(0.))) && all(lessThan(at,vec3(N))) &&
           all(lessThan(abs(fract(at)-0.5),vec3(0.498)))){
            ivec3 p=ivec3(at), b=p>>2, v=p&3;
            if(maskHas(brick[b.x+64*(b.y+64*b.z)],uint(v.x+4*v.y+16*v.z))) return 1u;
        }
    }else{
        // A clear centre ray is usable only inside the same open bins.
        // Every determinant is affine along the segment, so the extrema
        // are at its ends. Stay below the first coarsening threshold.
        vec3 edge=(vec3(N)-start)/dir;
        float limit=min(min(edge.x,edge.y),min(edge.z,cap));
        if(limit>0. && max(footprint,cone*limit)<1.99 &&
           all(greaterThan(abs(start-roundEven(start)),vec3(0.001)))){
            vec3 a=determinants(start), b=a+limit*determinants(dir);
            vec3 centre=floor(a)+0.5;
            if(all(lessThan(max(abs(a-centre),abs(b-centre)),vec3(0.497)))) return 2u;
        }
    }
    return 0u;
}
