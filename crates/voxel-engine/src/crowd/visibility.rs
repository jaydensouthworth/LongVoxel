//! Cull placements against two frusta. An implement can extend into
//! view with its owner entirely outside the frame. A limb behind the
//! camera can still cast a shadow on the floor in front of it.
use super::*;

/// Coarse frustum test for a stable, densely indexed roster. Rebuild
/// once per animation interval with *swept* spheres in a common local
/// frame. Each display frame can then reject whole lanes before fetching
/// poses, styles and other cold data. Survivors stay in input order.
#[derive(Default)]
pub struct SweptBounds {
    origin:DVec3,
    len:usize,
    blocks:Vec<[glam::Vec4;4]>,
}

impl SweptBounds {
    pub fn len(&self)->usize{self.len}
    pub fn is_empty(&self)->bool{self.len==0}

    pub fn rebuild(&mut self,origin:DVec3,len:usize,mut sphere:impl FnMut(usize)->(Vec3,f32)){
        self.len=len;
        self.origin=origin;
        self.blocks.clear();
        self.blocks.reserve(len.div_ceil(4));
        for base in (0..len).step_by(4){
            let mut point=|lane|{
                let (p,r)=sphere(base+lane);
                debug_assert!(r>=0. && p.is_finite());
                p.extend(r)
            };
            let a=point(0);
            let b=if base+1<len{point(1)}else{a};
            let c=if base+2<len{point(2)}else{a};
            let d=if base+3<len{point(3)}else{a};
            let columns=glam::Mat4::from_cols(a,b,c,d).transpose();
            self.blocks.push([columns.x_axis,columns.y_axis,columns.z_axis,columns.w_axis]);
        }
    }

    /// Include a small rounding allowance for subtracting the local
    /// eye in single precision. Use AnimationView::project on a surviving
    /// figure's actual bound when its projected size matters.
    pub fn visit(&self,view:AnimationView,mut f:impl FnMut(usize)){
        use glam::Vec4 as L;
        let eye=(view.eye-self.origin).as_vec3();
        for (chunk,&[x,y,z,r]) in self.blocks.iter().enumerate(){
            let x=x-eye.x;
            let y=y-eye.y;
            let z=z-eye.z;
            let r=r+(x.abs()+y.abs()+z.abs()+L::ONE)*(8.*f32::EPSILON);
            let dot=|n:Vec3A| x*n.x + y*n.y + z*n.z;
            let depth=dot(view.forward);
            let h=dot(view.right).abs().cmple(depth*view.tan.x + r*view.margin.x);
            let v=dot(view.up).abs().cmple(depth*view.tan.y + r*view.margin.y);
            let mut lanes=(h&v&depth.cmpge(-r)).bitmask();
            while lanes!=0{
                let i=chunk*4+lanes.trailing_zeros() as usize;
                if i>=self.len{break;}
                f(i);
                lanes&=lanes-1;
            }
        }
    }
}

#[cfg(test)]
#[test]
fn batched_spheres_cover_every_projected_sample_in_roster_order(){
    let point=|i:usize| {
        let t=i as f32;
        Vec3::new(1180.+t.cos()*120.,t.sin()*12.,1200.+(t*0.37).sin()*80.)
    };
    let origin=DVec3::new(4.9e7,-17.,-3.3e7);
    for n in [0,1,2,3,17,513] {
        let mut cache=SweptBounds::default();
        cache.rebuild(origin,n,|i|(point(i),1.));
        for step in 0..25 {
            let forward=Vec2::from_angle(0.25*step as f32);
            let tan=Vec2::new(0.82,0.54);
            let view=AnimationView{
                eye:origin+DVec3::new(1180.005,1.751,1200.0007),
                forward:Vec3A::new(forward.x,0.,forward.y),
                right:Vec3A::new(-forward.y,0.,forward.x),
                up:Vec3A::Y,tan,margin:(tan*tan+Vec2::ONE).powf(0.5),focal:975.,
            };
            let mut got=Vec::new();
            cache.visit(view,|i|got.push(i));
            assert!(got.windows(2).all(|w|w[0]<w[1]));
            assert!(got.iter().all(|i|*i<n));
            for i in 0..n{
                if view.project(origin+point(i).as_dvec3(),1.).is_some(){
                    assert!(got.binary_search(&i).is_ok());
                }
            }
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Bound {
    centre: Vec3,
    half: Vec3,
}
impl Bound {
    pub(super) fn for_part(m: &Model, part: &Sections) -> Self {
        // Include the coarser variant, whose corners can protrude.
        let mut lo = Vec3::splat(f32::INFINITY);
        let mut hi = -lo;
        for range in part {
            for &i in &m.indices[range.start as usize..range.end as usize] {
                let v = Vec3::from(m.vertices[i as usize].position);
                lo = lo.min(v);
                hi = hi.max(v);
            }
        }
        if !lo.is_finite() {
            return Self {centre: Vec3::ZERO, half: Vec3::ZERO};
        }
        Self {centre: (lo + hi) * 0.5, half: (hi - lo) * 0.5}
    }

    /// Enclose every knot, including expansion below the hem and
    /// extrapolation at either end of a sweep. Each interpolated point
    /// lies in the convex hull of the endpoint transforms. The weight
    /// of a bend is smooth but still in [0,1].
    fn shaped(self, profile: &[[f32;4];4]) -> Self {
        let [header, a, b, c] = *profile;
        let [_, y, z, w] = header;
        if z==w { return self; } // palette override
        let low = self.centre - self.half;
        let high = self.centre + self.half;
        let enclose = |l:Vec3,h:Vec3| Self {centre:(l+h)*0.5,half:(h-l)*0.5};
        if z>w {
            if y>0. {
                let [u,v,t] = [a,b,c].map(glam::Vec4::from_array);
                let axes = glam::Mat3::from_cols(u.truncate(),v.truncate(),t.truncate())+glam::Mat3::IDENTITY;
                let moved = axes*self.centre + Vec3::new(u.w,v.w,t.w);
                let radius = axes.x_axis.abs()*self.half.x + axes.y_axis.abs()*self.half.y + axes.z_axis.abs()*self.half.z;
                return enclose(low.min(moved-radius),high.max(moved+radius));
            }
            let t = ((z-low.y)/(z-w)).max(0.);
            let dz = |x:f32| (x - a[1] - 0.5/a[3]) * (-y-1.);
            let nearer = dz(low.z);
            let farther = dz(high.z);
            let dim = |i:usize| [0.,b[i],b[i+2],c[i],c[i+2]];
            return enclose(
                low+Vec3::new(dim(0).into_iter().fold(0.,f32::min),dim(1).into_iter().fold(0.,f32::min),nearer.min(farther).min(0.))*t,
                high+Vec3::new(dim(0).into_iter().fold(0.,f32::max),dim(1).into_iter().fold(0.,f32::max),nearer.max(farther).max(0.))*t,
            );
        }
        if y>w {
            let [a,b,c]=[a,b,c].map(glam::Vec4::from_array);
            let mut lo=Vec2::splat(f32::INFINITY);
            let mut hi=-lo;
            let line=|height|if height<w{a.lerp(b,(height-z)/(w-z))}else{b.lerp(c,(height-w)/(y-w))};
            for v in [line(low.y),b,line(high.y)] {
                let dx=Vec2::new(v.z,v.w);
                let at=Vec2::new(v.x,v.y)+dx*self.centre.x;
                let r=dx.abs()*self.half.x;
                lo=lo.min(at-r);
                hi=hi.max(at+r);
            }
            return enclose(lo.extend(low.z),hi.extend(high.z));
        }
        let mut lo=Vec2::splat(f32::INFINITY);
        let mut hi=-lo;
        for [sx,sy,tx,ty] in [a,b,c] {
            let (u,v) = if y>z {
                let cosine=(1.-sy*sy).max(0.).sqrt();
                (Vec2::new(cosine,-sy)*sx, Vec2::new(sy,cosine))
            } else { (Vec2::X*sx, Vec2::Y*sy) };
            let at = Vec2::new(tx,ty)+u*self.centre.x+v*self.centre.z;
            let radius = u.abs()*self.half.x + v.abs()*self.half.z;
            lo=lo.min(at-radius);
            hi=hi.max(at+radius);
        }
        enclose(Vec3::new(lo.x,low.y,lo.y),Vec3::new(hi.x,high.y,hi.y))
    }

    fn placed(self, t: PartTransform) -> (Vec3, f32) {
        let [a,b,c] = t.columns.map(glam::Vec4::from_array);
        let centre = a.truncate()*self.centre.x + b.truncate()*self.centre.y
            + c.truncate()*self.centre.z + Vec3::new(a.w,b.w,c.w);
        // Local nonuniform scale precedes an orthogonal rotation.
        let half = self.half;
        let r2 = (a.truncate()*half.x).length_squared() + (b.truncate()*half.y).length_squared()
            + (c.truncate()*half.z).length_squared();
        (centre,r2.sqrt())
    }
}

#[derive(Clone, Copy)]
pub(super) struct Window {
    a: Vec3A,
    b: Vec3A,
    sun: Vec3A,
    receivers: Option<Receivers>,
}

impl Window {
    pub(super) fn new(sun:Vec3) -> Self {
        // See sunAxes in crowd_near.glsl.
        let a = (if sun.y.abs() < 0.97 { Vec3::Y } else { Vec3::Z })
            .cross(sun).normalize();
        Self { a:a.into(), b:sun.cross(a).into(), sun:sun.into(), receivers:None }
    }

    /// Orthographic shadow attachment in crowd_near.glsl, including
    /// light-space snapping and rounding of the normalised axes.
    #[inline]
    pub(super) fn intersects(&self,p:Vec3A,r:f32,forward:Vec3A) -> bool {
        let q=p-forward*2.25;
        q.dot(self.a).abs() < 4.5+r && q.dot(self.b).abs() < 4.5+r
            && q.dot(self.sun).abs() < 12.+r
            && self.receivers.as_ref().is_none_or(|view| view.may_receive(p,r))
    }
}

/// A caster can only influence this frame when sweeping its bound away
/// from the sun intersects the camera frustum. Clip that ray against all
/// four planes at once. The clip needs no division per piece, and retains
/// occluders behind or beside the viewer whenever their shadow can enter.
#[derive(Clone, Copy)]
struct Receivers {
    x:glam::Vec4,
    y:glam::Vec4,
    z:glam::Vec4,
    entry:glam::Vec4,
    exit:glam::Vec4,
}

impl Receivers {
    fn new(view: AnimationView, sun:Vec3A) -> Self {
        let side=|t:f32,v:Vec3A| (view.forward*t+v).normalize();
        let planes=[side(view.tan.x,view.right),side(view.tan.x,-view.right),
            side(view.tan.y,view.up),side(view.tan.y,-view.up)];
        let rows=glam::Mat4::from_cols_array_2d(&planes.map(|p|p.extend(p.dot(sun)).to_array())).transpose();
        let a=rows.w_axis;
        let parallel=a.abs().cmplt(glam::Vec4::splat(1e-6));
        let inv=glam::Vec4::select(parallel,glam::Vec4::ZERO,a.recip());
        Self{x:rows.x_axis,y:rows.y_axis,z:rows.z_axis,
            entry:inv.min(glam::Vec4::ZERO),
            exit:inv.max(glam::Vec4::ZERO)}
    }

    #[inline]
    fn may_receive(&self,p:Vec3A,r:f32)->bool {
        // A two-texel footprint, receiver-plane bias, raster rounding
        // and near-window snapping. The z extent of the light map is 24 m.
        let bound=self.x*p.x+self.y*p.y+self.z*p.z+glam::Vec4::splat(r+0.08);
        if ((self.entry+self.exit).cmpeq(glam::Vec4::ZERO) & bound.cmplt(glam::Vec4::ZERO)).any(){ return false; }
        let start=(bound*self.entry).max_element().max(0.);
        let end=glam::Vec4::select(self.exit.cmpgt(glam::Vec4::ZERO),
            bound*self.exit,glam::Vec4::splat(24.));
        start<=end.min_element()
    }
}

impl Collector<'_> {
    /// Supply the scene's sunlight before submitting figures. This lets
    /// the renderer bin each placed component for the view and the
    /// close contact map separately. Without it all casters are retained.
    pub fn cull_components(&mut self, direction: Vec3) {
        let Some(sun) = direction.try_normalize() else {return};
        let mut window = Window::new(sun);
        window.receivers=Some(Receivers::new(self.animation_view(),window.sun));
        self.window = Some(window);
        self.frame.shadow = self.window;
    }
}

pub(super) struct PieceView<'a> {
    pub bounds: &'a [Bound],
    pub view: AnimationView,
    pub window: Option<Window>,
    pub origin: Vec3A,
    pub heading: Vec2,
    pub scale: f32,
    pub fade: bool,
}

impl PieceView<'_> {
    /// The five bins form three *overlapping*, contiguous intervals.
    /// Opaque     [0 1]
    /// Shadow       [1 2 3]
    /// Fade             [3 4]
    /// Thus both passes reuse a single upload and the number of draws
    /// does not depend on how many attachments were rejected.
    #[inline]
    pub fn bin(&self, part: usize, placement: PartTransform, warp: Option<&[[f32; 4];4]>, fine: bool) -> Option<(u8,u8)> {
        let visible = if self.fade {4} else {0};
        let both = if self.fade {3} else {1};
        let Some(window) = self.window.as_ref() else {
            return Some((if fine {both} else {visible}, 0));
        };
        let bound = self.bounds[part];
        let (local,r) = warp.map_or(bound,|p|bound.shaped(p)).placed(placement);
        let xz = self.heading.rotate(Vec2::new(local.x,local.z));
        let p = self.origin + Vec3A::new(xz.x,local.y,xz.y) * self.scale;
        // Includes rounding of the heading and the map's texel snap.
        let r = r*self.scale + 0.012;
        let depth = p.dot(self.view.forward);
        let seen = depth >= -r && Vec2::new(p.dot(self.view.right),p.dot(self.view.up))
            .abs().cmple(self.view.tan*depth + self.view.margin*r).all();
        let cast = fine && window.intersects(p,r,self.view.forward);
        let bin = match (seen, cast) {
            (true, true) => both,
            (false, true) => 2,
            (true, false) => visible,
            (false, false) => return None,
        };
        // The expensive case is a screen filled several ranks deep.
        // Give the depth test broad, nearby pieces first. The bands
        // change only submission order, never visibility or detail.
        let layer = if fine && bin < 2 {
            ((depth - r * 0.25) * 1.1) as u8
        } else {0};
        Some((bin,layer))
    }
}

#[cfg(test)]
mod tests {
    use super::*;


    #[test]
    fn light_rays_hitting_a_visible_receiver_are_never_clipped() {
        let mut rejects=0;
        let mut attempts=0;
        for step in 0..47{
            let t=step as f32;
            let q=Quat::from_rotation_y(t*1.7)*Quat::from_rotation_z((t*0.43).sin());
            let tan=Vec2::new(0.42+0.021*t,0.3+0.011*t);
            let view=AnimationView{
                eye:DVec3::ZERO,right:(q*Vec3::Z).into(),up:(q*Vec3::Y).into(),
                forward:(q*Vec3::X).into(),tan,margin:(tan*tan+Vec2::ONE).powf(0.5),focal:800.,
            };
            let sun=Vec3A::new(t.sin(),0.03+(0.83*t).cos().abs(),t.cos()).normalize();
            let clip=Receivers::new(view,sun);
            for j in 0..600{
                let u=j as f32;
                let p=(view.forward+view.right*tan.x*u.cos()+view.up*tan.y*(u*2.3).sin())
                    *(0.1+0.014*u);
                let r=0.05+0.0008*u;
                let caster=p+sun*(u*0.04)+view.right*(r+0.037);
                assert!(clip.may_receive(caster,r));
                rejects+=usize::from(!clip.may_receive(-caster,r));
                attempts+=1;
            }
        }
        assert!(rejects>attempts/2);
    }

    #[test]
    fn a_piece_can_leave_the_picture_but_still_cast_in_front() {
        let part = Bound { centre:Vec3::ZERO, half: Vec3::splat(0.10) };
        let bounds = [part];
        let mut view = PieceView {
            bounds:&bounds,
            view:AnimationView{
                eye:DVec3::ZERO, right:Vec3A::Z, up:Vec3A::Y, forward:Vec3A::X,
                tan:Vec2::ONE, margin:Vec2::splat(std::f32::consts::SQRT_2), focal:960.,
            },
            window:Some(Window {a:Vec3A::X,b:Vec3A::Z,sun:Vec3A::Y,receivers:None}),
            origin:Vec3A::ZERO, heading:Vec2::X, scale:1., fade:false,
        };
        let pose=|x:f32|PartTransform::from(Pose{rotation:Quat::IDENTITY,translation:Vec3::X*x});
        assert_eq!(view.bin(0,pose(-10.),None,true),None);
        assert_eq!(view.bin(0,pose(-1.),None,true),Some((2,0)));
        assert_eq!(view.bin(0,pose(-1.),None,false),None);
        assert_eq!(view.bin(0,pose(2.),None,true),Some((1,2)));
        assert_eq!(view.bin(0,pose(12.),None,true),Some((0,13)));
        view.fade=true;
        assert_eq!(view.bin(0,pose(2.),None,true),Some((3,0)));
        assert_eq!(view.bin(0,pose(12.),None,true),Some((4,0)));
    }
}
