layout(std430, set=1,binding=4) readonly buffer LivePoses {vec4 live[];};
// Use the same deformation for the visible mesh, its shadow and
// the unique positions of exact world-lighting samples.
void livePlacement(vec3 position, uint offset, uint profile, bool component,
                   uint part, inout Unit u, inout vec3 shape, inout vec3 n,
                   out vec3 at) {
    vec3 point = position;
    if (profile != 0xffffffffu) {
        // Three cross sections before the ordinary rigid transform.
        // Derivative of XZ with respect to Y supplies the shear
        // terms in the inverse-transpose normal matrix.
        vec4 row = live[profile];
        shape.x = row.x;
        if (row.z==row.w) {
            // Rigid attachments can share one palette override.
            u.style = (u.style & 65536u) | (uint(row.y)<<17u) | uint(row.z);
        } else if (row.z>row.w && row.y>0.) {
            // Smooth two-pose blend. The derivative of the weight
            // contributes to the Y column. Cofactors transform the
            // normal even through the joint's transition region.
            vec4 a = live[profile+1u], b = live[profile+2u], c = live[profile+3u];
            mat3 delta = mat3(a.xyz,b.xyz,c.xyz);
            vec3 movement = delta*point + vec3(a.w,b.w,c.w);
            float t = clamp((row.z-point.y)*row.y,0.,1.);
            float weight = t*t*(3.-2.*t);
            point += weight*movement;
            mat3 J = mat3(1.) + weight*delta;
            J[1] -= (6.*row.y*t*(1.-t))*movement;
            n = mat3(cross(J[1],J[2]),cross(J[2],J[0]),cross(J[0],J[1]))*n;
        } else if (row.z>row.w) {
            // Bilinear displacement of the free edge. Its derivative
            // in Z matters where the left and right sides move apart.
            vec4 rect = live[profile+1u];
            vec4 a = live[profile+2u], b = live[profile+3u];
            vec2 st = (point.xz-rect.xy)*rect.zw;
            vec2 uv = clamp(st,0.,1.);
            vec2 lo = mix(a.xy,a.zw,uv.x), hi = mix(b.xy,b.zw,uv.x);
            vec2 delta = mix(lo,hi,uv.y);
            float invH = 1./(row.z-row.w);
            float t = max(0.,(row.z-point.y)*invH);
            vec2 dx = mix(a.zw-a.xy,b.zw-b.xy,uv.y)*t*rect.z;
            vec2 dz = (hi-lo)*t*rect.w;
            vec2 u = vec2(1.,0.) + ((st.x>0. && st.x<1.) ? dx : vec2(0.));
            vec2 v = vec2(0.,1.) - (t>0. ? delta*invH : vec2(0.));
            vec2 w = (st.y>0. && st.y<1.) ? dz : vec2(0.);
            // Keep the centre seam still as the free edge spreads.
            // Its Y derivative is a shear along Z. Include that term
            // when transforming normals, including at the side seams.
            float spread = -row.y-1.;
            float widen = (point.z-rect.y-0.5/rect.w)*spread;
            point += vec3(delta,widen)*t;
            vec3 U = vec3(u,0.);
            vec3 V = vec3(v,t>0. ? -widen*invH : 0.);
            vec3 W = vec3(w,1.+t*spread);
            n = mat3(cross(V,W),cross(W,U),cross(U,V))*n;
        } else if (row.y>row.w) {
            // Tilted sections, ordered bottom/middle/top in Z/W/Y.
            // Columns of the local Jacobian are the interpolated bar
            // vector and the change along the sweep at this X.
            bool upper = point.y>=row.w;
            vec2 span = upper ? row.wy : row.zw;
            uint first = profile+(upper ? 2u : 1u);
            vec4 a = live[first], b = live[first+1u];
            float invH = 1.0/(span.y-span.x);
            float t = (point.y-span.x)*invH;
            vec2 u = mix(a.zw,b.zw,t);
            vec2 p = a.xy + point.x*a.zw;
            vec2 v = (b.xy + point.x*b.zw - p)*invH;
            point.xy = p+v*(point.y-span.x);
            n = vec3(v.y*n.x-u.y*n.y, u.x*n.y-v.x*n.x, (u.x*v.y-u.y*v.x)*n.z);
        } else if (row.y>row.z) {
            // Twisted cross sections. Interpolate the two affines,
            // not the angle. The shear column is the displacement
            // between them at this point divided by the row height.
            bool upper = point.y>=row.y;
            vec2 span = upper ? row.yw : row.zy;
            uint first = profile+(upper ? 2u : 1u);
            vec4 a = live[first], b = live[first+1u];
            float invH = 1./(span.y-span.x);
            float t = clamp((point.y-span.x)*invH,0.,1.);
            vec2 s = vec2(a.y,b.y), c = sqrt(max(1.-s*s,vec2(0.)));
            vec2 xa = a.x*vec2(c.x,-s.x), za = vec2(s.x,c.x);
            vec2 xb = b.x*vec2(c.y,-s.y), zb = vec2(s.y,c.y);
            vec2 pa = xa*point.x+za*point.z+a.zw;
            vec2 pb = xb*point.x+zb*point.z+b.zw;
            vec2 x = mix(xa,xb,t), z = mix(za,zb,t);
            vec2 v = (point.y>=row.z && point.y<=row.w) ? (pb-pa)*invH : vec2(0.);
            point.xz = mix(pa,pb,t);
            vec2 xz = vec2(z.y*n.x-x.y*n.z, x.x*n.z-z.x*n.x);
            n = vec3(xz.x,(x.x*z.y-z.x*x.y)*n.y-dot(v,xz),xz.y);
        } else {
            bool upper = point.y>=row.z;
            vec2 span = upper ? row.zw : row.yz;
            uint first = profile+(upper ? 2u : 1u);
            vec4 a = live[first], b = live[first+1u];
            float dy = span.y-span.x;
            float t = clamp((point.y-span.x)/dy,0.,1.);
            vec4 xz = mix(a,b,t);
            vec4 delta = (b-a)/dy;
            n.xz /= xz.xy;
            if (point.y>=row.y && point.y<=row.w)
                n.y -= dot(n.xz,point.xz*delta.xy+delta.zw);
            point.xz = point.xz*xz.xy+xz.zw;
        }
    }
    uint k = component ? offset+1u : cp.first + ((u.motion & 0xffffffu) + part)*3u;
    mat3x4 pose = mat3x4(live[k],live[k+1u],live[k+2u]);
    mat3 axes = mat3(pose);
    at = axes * point + vec3(pose[0].w, pose[1].w, pose[2].w);
    // Inverse transpose for scaled orthogonal axes. A hidden
    // piece has a zero transform, including its normal.
    vec3 lens = vec3(dot(axes[0],axes[0]),dot(axes[1],axes[1]),dot(axes[2],axes[2]));
    n = axes * (n / max(lens,vec3(1.e-10)));
    n *= inversesqrt(max(dot(n,n), 1e-15));
}
