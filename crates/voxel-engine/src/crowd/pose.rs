use super::Pose;

impl Pose {
    /// Attach a local pose to a socket or parent joint.
    pub fn compose(self, local: Self) -> Self {
        Self { rotation:self.rotation*local.rotation, translation:self.translation+self.rotation*local.translation }
    }

    /// Express a model-space pose in the coordinates of a rigid parent.
    pub fn relative_to(self,parent:Self)->Self{
        let inv=parent.rotation.conjugate();
        Self{rotation:inv*self.rotation,translation:inv*(self.translation-parent.translation)}
    }

    fn between(a:Self,b:Self,t:f32)->Self{
        Self {rotation:a.rotation.slerp(b.rotation,t),translation:a.translation.lerp(b.translation,t)}
    }

    /// Interpolate model-space palettes through their local transforms.
    /// A bent chain keeps its bind offsets while its joints turn. Also
    /// useful across changes of support, where the two sources have
    /// already been fitted in different frames. No heap allocation.
    ///
    /// Each parent precedes its child, or is the joint itself for a root.
    /// Translations must already use the same units and origin.
    pub fn blend_local<const N:usize>(from:&[Self;N],to:&[Self;N],parents:&[usize;N],t:f32)->[Self;N]{
        if t<=0.{return *from;}
        if t>=1.{return *to;}
        let mut out=*from;
        for (j,&p) in parents.iter().enumerate(){
            assert!(p<=j,"a joint must follow its parent");
            out[j]=if p==j{
                Self::between(from[j],to[j],t)
            }else{
                let a=from[j].relative_to(from[p]);
                let b=to[j].relative_to(to[p]);
                out[p].compose(Self::between(a,b,t))
            };
        }
        out
    }
}

#[test]
fn a_moving_chain_keeps_the_same_length_through_a_turn(){
    use glam::{Quat,Vec3};
    let base=Pose{translation:Vec3::Y,rotation:Quat::IDENTITY};
    let make=|a:f32|{
        let first=Pose{translation:Vec3::X*a,rotation:Quat::from_rotation_y(a)};
        let upper=first.compose(Pose{rotation:Quat::from_rotation_z(-a),..base});
        [first,upper,upper.compose(base)]
    };
    let a=make(0.);
    let b=make(2.73);
    for i in 0..=48{
        let q=Pose::blend_local(&a,&b,&[0,0,1],i as f32/48.);
        for pair in q.windows(2){
            assert!((pair[0].translation.distance(pair[1].translation)-1.).abs()<1e-5);
        }
        let anchor=q[2].relative_to(q[1]);
        assert!((anchor.translation-Vec3::Y).length()<1e-5);
    }
}
