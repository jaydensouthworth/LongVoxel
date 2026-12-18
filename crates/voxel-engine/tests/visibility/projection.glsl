const int N = 256;
#if defined(D234)
const ivec3 D=ivec3(2,3,4);
const ivec2 XY=ivec2(2,3), XZ=ivec2(1,2), YZ=ivec2(3,4);
#else
const ivec3 D=ivec3(1,1,2);
const ivec2 XY=ivec2(1,1), XZ=ivec2(1,2), YZ=ivec2(1,2);
#endif
const int W=(XY.x+XY.y)*N+1, H=(XZ.x+XZ.y)*N+1, L=(YZ.x+YZ.y)*N+1;
const int Y0=W*H, Z0=Y0+W*L, COUNT=Z0+H*L;

// In each projection, the lower edge is open and the upper edge closed.
// Complementary bins differ at an exact lattice boundary.
ivec2 codes(ivec2 r,ivec2 ab){
    int det=ab.x*r.y-ab.y*r.x;
    return N*ab.yx+ivec2((det+1023)>>10,-(det>>10));
}
int fetchDepth(int i){
#ifdef PACKED
    return int((depth[COUNT+(i>>1)]>>((i&1)*16))&65535u);
#else
    return int(depth[i]);
#endif
}
ivec3 readExits(ivec2 a,ivec2 b,ivec2 c){
    return ivec3(fetchDepth(a.x+W*b.x), fetchDepth(Y0+a.y+W*c.x), fetchDepth(Z0+b.y+H*c.y));
}
uint projectSun(ivec3 r){
    ivec3 exits=readExits(codes(r.xy,XY),codes(r.xz,XZ),codes(r.yz,YZ));
    return uint(all(lessThanEqual(exits,r>>10)));
}
#ifndef D234
// A live receiver can be arbitrarily close to the end of a cell. Rounding
// the origin to Q10 before the depth comparison can jump over its blocker.
vec3 determinants(vec3 p){
    return vec3(p.y-p.x,p.z-2.*p.x,p.z-2.*p.y);
}
ivec3 liveExits(vec3 p){
    vec3 det=determinants(p);
    ivec3 a=ivec3(ceil(det)), b=ivec3(ceil(-det));
    return readExits(N*XY.yx+ivec2(a.x,b.x),N*XZ.yx+ivec2(a.y,b.y),N*YZ.yx+ivec2(a.z,b.z));
}
#endif
