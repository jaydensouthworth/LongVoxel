//! Continuous narrow phase for articulated motion. The two ends
//! of each segment can move independently. All positions should be
//! relative to a common nearby origin in metres. For curved motion,
//! submit the chords between successive animation samples.
use glam::Vec3;

/// Axis of a capsule. Equal ends describe a ball.
#[derive(Debug,Clone,Copy)]
pub struct Segment(pub Vec3,pub Vec3);

impl Segment {
    #[inline]
    pub fn at(self,u:f32)->Vec3{self.0.lerp(self.1,u)}

    /// Closest points, as fractions along each segment. Also handles
    /// parallel spans and either or both spans degenerating to points.
    pub fn closest(self,other:Self)->(f32,f32) {
        let a=self.1-self.0;
        let b=other.1-other.0;
        let r=self.0-other.0;
        let aa=a.length_squared();
        let bb=b.length_squared();
        let ab=a.dot(b);
        let ar=a.dot(r);
        let br=b.dot(r);
        let clamp=|f:f32|f.clamp(0.,1.);
        if aa<1e-12 {return (0.,if bb<1e-12{0.}else{clamp(br/bb)})}
        if bb<1e-12 {return (clamp(-ar/aa),0.)}
        let n=a.cross(b);
        let det=n.length_squared();
        let u=if det<1e-10*aa*bb {0.}else{clamp(b.cross(r).dot(n)/det)};
        let v=(ab*u+br)/bb;
        if v<0. {(clamp(-ar/aa),0.)}
        else if v>1. {(clamp((ab-ar)/aa),1.)}
        else {(u,v)}
    }
}

/// Linearly swept capsule. The radius is constant through the step.
#[derive(Debug,Clone,Copy)]
pub struct Sweep {
    pub from:Segment,
    pub to:Segment,
    pub radius:f32,
}

/// Normal points from the second surface towards the first.
/// The instant and both axial parameters are in [0,1].
#[derive(Debug,Clone,Copy)]
pub struct Contact {
    pub time:f32,
    pub point:Vec3,
    pub normal:Vec3,
    pub along:f32,
    pub other:f32,
}

/// A circular face with a unit normal, rotating around its centre.
/// The near and far faces and rounded rim share the same padding.
#[derive(Debug,Clone,Copy)]
pub struct Disc {
    pub centre:Vec3,
    pub normal:Vec3,
}

impl Disc {
    fn closest(self,p:Vec3,r:f32)->Vec3{
        let v=p-self.centre;
        let planar=v-self.normal*v.dot(self.normal);
        self.centre+planar.clamp_length_max(r)
    }

    fn against(self,axis:Segment,r:f32)->(f32,Vec3) {
        // Squared distance to a convex set is convex on the axis.
        // The derivative vanishes at the minimum. In the usual case
        // of contact inside the rim, intersect the plane directly.
        let delta=axis.1-axis.0;
        let across=delta.dot(self.normal);
        if across.abs()>1e-7 {
            let u=((self.centre-axis.0).dot(self.normal)/across).clamp(0.,1.);
            let p=axis.at(u);
            let d=p-self.centre;
            let projected=d-self.normal*d.dot(self.normal);
            if projected.length_squared()<=r*r {
                return (u,self.centre+projected);
            }
        }
        let start=self.closest(axis.0,r);
        if (axis.0-start).dot(delta)>=0. {return (0.,start)}
        let end=self.closest(axis.1,r);
        if (axis.1-end).dot(delta)<=0. {return (1.,end)}
        let (mut left,mut right)=(0.,1.);
        for _ in 0..14{
            let u=(left+right)*0.5;
            let p=axis.at(u);
            if (p-self.closest(p,r)).dot(delta)<0.{left=u}else{right=u}
        }
        let u=(left+right)*0.5;
        (u,self.closest(axis.at(u),r))
    }
}

impl Sweep {
    pub fn ball(from:Vec3,to:Vec3,radius:f32)->Self {
        Self{from:Segment(from,from),to:Segment(to,to),radius}
    }

    pub fn at(self,t:f32)->Segment{
        Segment(self.from.0.lerp(self.to.0,t),self.from.1.lerp(self.to.1,t))
    }

    pub fn travel(self,u:f32)->Vec3 {self.to.at(u)-self.from.at(u)}

    fn bounds(self)->(Vec3,Vec3){
        let lo=self.from.0.min(self.from.1).min(self.to.0.min(self.to.1));
        let hi=self.from.0.max(self.from.1).max(self.to.0.max(self.to.1));
        (lo-self.radius,hi+self.radius)
    }

    fn overlaps(self,other:Self)->bool{
        let (a,b)=self.bounds();
        let (c,d)=other.bounds();
        a.cmple(d).all() && c.cmple(b).all()
    }

    // Advance to the earliest instant the two shapes could meet along
    // the present separating axis. No fixed number of spatial samples
    // along the shaft, and identical translation cancels exactly.
    fn advance(self,other:Self,extra_speed:f32,
        mut nearest:impl FnMut(f32,Segment)->(f32,f32,Vec3))->Option<Contact>{
        let va=self.to.0-self.from.0;
        let vb=self.to.1-self.from.1;
        let vc=other.to.0-other.from.0;
        let vd=other.to.1-other.from.1;
        let mut sample=|t:f32|{
            let axis=self.at(t);
            let (along,against,p)=nearest(t,axis);
            let separation=axis.at(along)-p;
            let distance=separation.length();
            let gap=distance-(self.radius+other.radius);
            let normal=separation.try_normalize().unwrap_or_else(||
                (vc.lerp(vd,against)-va.lerp(vb,along)).normalize_or(Vec3::Y));
            (gap,Contact{time:t,point:p+normal*other.radius,normal,along,other:against})
        };
        let mut t=0.;
        for _ in 0..20{
            let (gap,hit)=sample(t);
            if gap<=0.00002{return Some(hit)}
            let normal=hit.normal;
            let rate=normal.dot(vc).max(normal.dot(vd))-normal.dot(va).min(normal.dot(vb))+extra_speed;
            if rate<=0. || rate*(1.-t)+0.00001<gap {return None;}
            t=(t+gap/rate).min(1.);
        }
        // Grazing contact near the stationary centre of two rapidly
        // crossing axes converges very slowly: tip speed can dwarf
        // closing speed. Bound the gap over the remaining interval
        // and visit its possible contacts in chronological order.
        let speed=extra_speed+(va-vc).length_squared().max((vb-vc).length_squared())
            .max((va-vd).length_squared()).max((vb-vd).length_squared()).sqrt();
        let mut ends=[1.;24];
        let mut depth=0;
        loop {
            let end=ends[depth];
            let mid=(t+end)*0.5;
            let (gap,hit)=sample(mid);
            let bound=speed*((end-t)*0.5);
            if gap<=bound+0.00001 {
                if bound<=0.00001||mid==t||mid==end||depth+1==ends.len(){return Some(hit)}
                depth+=1;
                ends[depth]=mid;
            }else{
                if depth==0{return None}
                depth-=1;
                t=end;
            }
        }
    }

    /// Earliest contact between two moving segments with rounded ends.
    pub fn against(self,other:Self)->Option<Contact>{
        if !self.overlaps(other){return None;}
        self.advance(other,0.,|t,a|{
            let b=other.at(t);
            let (s,r)=a.closest(b);
            (s,r,b.at(r))
        })
    }

    /// Earliest contact against a round face swept between two poses.
    pub fn disc(self,from:Disc,to:Disc,radius:f32,padding:f32)->Option<Contact>{
        let bubble=Self::ball(from.centre,to.centre,radius+padding);
        if !self.overlaps(bubble){return None;}
        let spine=Self::ball(from.centre,to.centre,padding);
        // A disc is two sided. Choose the short arc before normalizing
        // its interpolated normal. Bound the angular speed at mid step.
        let a=from.normal;
        let mut b=to.normal;
        if a.dot(b)<0. {b = -b;}
        let rate=2.*radius*(b-a).length()/(a+b).length().max(1.);
        self.advance(spine,rate,|t,axis|{
            let face=Disc{centre:from.centre.lerp(to.centre,t),normal:a.lerp(b,t).normalize_or(a)};
            let (u,p)=face.against(axis,radius);
            (u,0.,p)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::vec3;

    #[test]
    fn an_interior_contact_precedes_both_endpoints(){
        let a=Sweep{
            from:Segment(vec3(-0.6,0.,-1.),vec3(0.6,0.,-1.)),
            to:Segment(vec3(-0.6,0.,1.),vec3(0.6,0.,1.)),radius:0.013};
        let b=Sweep{
            from:Segment(vec3(0.13,0.5,1.),vec3(0.13,-0.5,1.)),
            to:Segment(vec3(0.13,0.5,-1.),vec3(0.13,-0.5,-1.)),radius:0.067};
        let h=a.against(b).unwrap();
        assert!((h.time-0.48).abs()<0.00001);
        assert!((h.along-0.73/1.2).abs()<0.0001);
        assert!((h.other-0.5).abs()<0.0001);
        let reverse=b.against(a).unwrap();
        assert!((h.point-reverse.point).length()<0.0001);
        assert!(h.normal.dot(reverse.normal)< -0.999);
    }

    #[test]
    fn parallel_motion_and_points(){
        let a=Sweep::ball(Vec3::ZERO,Vec3::X,0.15);
        let b=Sweep::ball(Vec3::X,Vec3::X*2.,0.15);
        assert!(a.against(b).is_none());
        assert_eq!(a.against(a).unwrap().time,0.);
        let p=Segment(Vec3::X,Vec3::X*2.);
        let q=Segment(Vec3::ZERO,Vec3::X*1.25);
        let (u,v)=p.closest(q);
        assert!(p.at(u).distance(q.at(v))<0.0001);
    }

    #[test]
    fn shield_moves_across_and_past_the_line(){
        let arrow=Sweep::ball(-Vec3::Z,Vec3::Z,0.006);
        let shield=|x|Disc{centre:Vec3::X*x,normal:Vec3::Z};
        let hit=arrow.disc(shield(-0.8),shield(0.8),0.27,0.028).unwrap();
        assert!((hit.time-0.483).abs()<0.0001);
        assert!(arrow.disc(shield(0.277),shield(0.277),0.27,0.028).is_some());
        assert!(arrow.disc(shield(0.31),shield(0.31),0.27,0.028).is_none());
        let blade=Sweep{from:Segment(-Vec3::X-Vec3::Z,Vec3::X-Vec3::Z),
            to:Segment(-Vec3::X+Vec3::Z,Vec3::X+Vec3::Z),radius:0.01};
        assert!(blade.disc(shield(0.),shield(0.),0.27,0.018).is_some());
    }

    #[test]
    fn fast_scissoring_links_match_dense_reference(){
        let mut n=0xaefd9234u32;
        let mut v=||{
            let mut next=||{n=n.wrapping_mul(1664525).wrapping_add(1013904223);n as f32*4.656613e-10-1.};
            vec3(next(),next(),next())
        };
        let mut arc=||Sweep{from:Segment(v(),v()),to:Segment(v(),v()),radius:0.06};
        let mut count=0;
        for _ in 0..1500{
            let a=arc();
            let b=arc();
            let d=|t|{
                let (a,b)=(a.at(t),b.at(t));
                let (u,v)=a.closest(b);
                a.at(u).distance(b.at(v))
            };
            if let Some(h)=a.against(b) {
                assert!(d(h.time)<0.12004);
                count+=1;
            }else{
                assert!((0..=230).all(|i|d(i as f32/230.)>0.1199),"{a:?} {b:?}");
            }
        }
        assert!(count>250);
    }
}
