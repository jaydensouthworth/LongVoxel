//! Remove faces wholly inside another closed surface on the same bone.
//! Test the actual triangles after shaping. A box that meets a boundary,
//! a seam, or even a numerically ambiguous ray keeps the original face.
use super::*;
use std::collections::HashMap;

#[derive(Clone, Copy)]
struct Bounds {
    low: Vec3,
    high: Vec3,
}

impl Bounds {
    fn of(v: &[Vertex]) -> Self {
        let mut low=Vec3::splat(f32::INFINITY);
        let mut high=-low;
        for point in v {
            let p=Vec3::from(point.position);
            low=low.min(p);
            high=high.max(p);
        }
        Self{low,high}
    }

    fn holds(&self, b:&Self)->bool{
        self.low.cmplt(b.low).all() && self.high.cmpgt(b.high).all()
    }

    fn disjoint(&self,b:&Self)->bool{
        self.low.cmpgt(b.high).any() || self.high.cmplt(b.low).any()
    }
}

const CLEARANCE:f32=0.0003;

struct Shell {
    start:usize,
    end:usize,
    bone:usize,
    bounds:Bounds,
}

type Point=[u32;3];

fn closed(vertices:&[Vertex],edges:&mut HashMap<(Point,Point),i32>)->bool{
    edges.clear();
    for face in vertices.chunks_exact(4){
        let mut a=face[3].position.map(f32::to_bits);
        for v in face{
            let b=v.position.map(f32::to_bits);
            if a!=b{
                *edges.entry((a.min(b),a.max(b))).or_default()+=if a<b{1}else{-1};
            }
            a=b;
        }
    }
    edges.values().all(|&v|v==0)
}

impl Shell{
    // An oriented convex half-space test also works on the kernel of
    // a concave volume. Every point behind every outward triangle is
    // inside. This admits tilted faces even when their axis-aligned
    // bounds clip the surface. Decline degenerate or ambiguous planes.
    fn kernel(&self, target:&[Vertex], points:&[Vertex])->bool{
        let p:[glam::DVec3;4]=std::array::from_fn(|i|Vec3::from(target[i].position).as_dvec3());
        for face in points[self.start*4..self.end*4].chunks_exact(4) {
            let point=|i:usize|Vec3::from(face[i].position).as_dvec3();
            let a=point(0);
            let b=point(1)-a;
            let c=point(2)-a;
            let d=point(3)-a;
            for n in [b.cross(c),c.cross(d)]{
                let margin=CLEARANCE as f64*n.length();
                if !p.iter().all(|&q|n.dot(a-q)>margin){return false;}
            }
        }
        true
    }

    fn covers(&self, q:Bounds, boxes:&[Bounds],points:&[Vertex],target:usize)->bool{
        if !self.bounds.holds(&q){return false;}
        // First establish that the entire box belongs to the same open
        // region. The winding number at any point then answers for all
        // four corners and both complete triangles.
        let mut winding=0;
        // Choose an asymmetric interior point so rows of equal vertices
        // are unlikely to share either screen coordinate with the ray.
        let p=(q.low.as_dvec3()*0.617+q.high.as_dvec3()*0.383)
            +glam::DVec3::new(0.,0.00000917,0.00001371);
        for i in self.start..self.end{
            let b=boxes[i];
            if b.high.x < q.low.x || b.low.y > q.high.y || b.high.y < q.low.y
                || b.low.z > q.high.z || b.high.z < q.low.z {continue;}
            if !b.disjoint(&q){return self.kernel(&points[target*4..target*4+4],points);}
            if b.low.y as f64 > p.y || (b.high.y as f64)<p.y
                || b.low.z as f64 >p.z || (b.high.z as f64)<p.z {continue;}
            // Entire face is to +X of the box, so a signed 2D crossing
            // suffices. Never make a decision with a grazing test.
            let at=|k:usize| {
                let [_,y,z]=points[4*i+k].position;
                glam::DVec2::new(y as f64-p.y,z as f64-p.z)
            };
            let a=at(0);
            let c=at(2);
            for (a,b,c) in [(a,at(1),c),(a,c,at(3))] {
                let sides=[a.perp_dot(b),b.perp_dot(c),c.perp_dot(a)];
                let min=sides.into_iter().fold(f64::INFINITY,f64::min);
                let max=sides.into_iter().fold(f64::NEG_INFINITY,f64::max);
                if min < -1e-13 && max > 1e-13 { continue; }
                if min>1e-13{winding+=1;}
                else if max< -1e-13{winding-=1;}
                else{return false;}
            }
        }
        winding>0
    }
}


// Index the diagonal used by the two triangles, not just the set of
// corners. Equal corners in a twisted quad with a different diagonal
// describe two different surfaces. Rotating by two corners preserves
// both diagonal and winding. Reversing only the other pair of corners
// then gives the neighbour which would seal this entire face.
fn cancel_shared(shells:&[Shell],points:&[Vertex],hidden:&mut [bool]){
    let mut seams = HashMap::<(usize,[Point;4]),(usize,usize)>::new();
    for shell in shells {
        let origin=Vec3::from(points[4*shell.start].position).as_dvec3();
        let volume6:f64=points[4*shell.start..4*shell.end].chunks_exact(4).map(|face|{
            let [a,b,c,d]=[0,1,2,3].map(|i|Vec3::from(face[i].position).as_dvec3()-origin);
            a.dot(b.cross(c)+c.cross(d))
        }).sum();
        if !(volume6>1e-12) {continue;}
        for i in shell.start..shell.end {
            let mut q=[0,1,2,3].map(|k|points[4*i+k].position.map(f32::to_bits));
            if q[2]==q[0]||q[1]==q[3] {continue;}
            if q[2]<q[0]{q.rotate_left(2);}
            let mut other=q;
            other.swap(1,3);
            if let Some(&(start,j))=seams.get(&(shell.bone,other)) {
                if start!=shell.start{
                    seams.remove(&(shell.bone,other));
                    hidden[i]=true;
                    hidden[j]=true;
                    continue;
                }
            }
            seams.insert((shell.bone,q),(shell.start,i));
        }
    }
}

impl FineSurface{
    /// Trim buried faces on rigid joints after all stamps and contact
    /// bakes are finished. Only opt in joints that will always move as
    /// a whole (no bend, stretch profile or other nonlinear deformation).
    /// Each potential occluder must be a closed orientable voxel stamp.
    /// Includes a small metric allowance for precision and depth bias.
    pub fn trim_interior(&mut self, rigid:impl Fn(usize)->bool) {
        let mut starts=std::mem::take(&mut self.stamps);
        if starts.len()<2{return;}
        let boxes:Vec<_>=self.vertices.chunks_exact(4).map(Bounds::of).collect();
        starts.push(boxes.len());
        let mut edges=HashMap::new();
        let mut shells=Vec::new();
        let joint=|v:&Vertex| ((v.face>>16)&255) as usize;
        for pair in starts.windows(2){
            let start=pair[0];
            let end=pair[1];
            let vertices=&self.vertices[start*4..end*4];
            let bone=joint(&vertices[0]);
            if !rigid(bone) || vertices.iter().any(|v|joint(v)!=bone) {continue;}
            let bounds=Bounds::of(vertices);
            if closed(vertices,&mut edges){
                shells.push(Shell{start,end,bone,bounds});
            }
        }
        let mut hidden=vec![false;boxes.len()];
        for shell in &shells {
            for i in shell.start..shell.end{
                let b=boxes[i];
                let margin=Vec3::splat(CLEARANCE);
                let q=Bounds{low:b.low-margin,high:b.high+margin};
                hidden[i]=shells.iter().any(|other|other.bone==shell.bone && other.start!=shell.start
                    && other.covers(q,&boxes,&self.vertices,i));
            }
        }
        cancel_shared(&shells,&self.vertices,&mut hidden);
        let mut n=0;
        for (i,drop) in hidden.into_iter().enumerate(){
            if drop{continue;}
            if n!=i{
                self.vertices.copy_within(i*4..i*4+4,n*4);
            }
            n+=1;
        }
        self.vertices.truncate(n*4);
        // FineSurface stamps all use the same consecutive quad pattern.
        self.indices.truncate(n*6);
    }
}

#[cfg(test)]
mod tests{
    use super::*;


    #[test]
    fn neighbouring_stamps_only_seal_their_shared_rigid_wall()->Result<()>{
        for (other,rigid,gap,lost) in [(0,true,0.,2),(1,true,0.,0),(0,false,0.,0),(0,true,0.00001,0)]{
            let mut fine=FineSurface{parts:2,replaced:[false;MAX_PARTS],vertices:vec![],indices:vec![],stamps:vec![]};
            for (joint,base,paint) in [(0,0.,2),(other,1.+gap,3)]{
                let grid=Part{dims:[1;3],cells:&[paint],voxel_size_m:1.};
                fine.stamp(joint,grid,0.,[&[];3],|p|{
                    let q=Vec3::from(p.map(|v|v as f32))+Vec3::X*base;
                    q+Vec3::X*(q.y*q.z*0.03)
                })?;
            }
            fine.trim_interior(|_|rigid);
            assert_eq!(fine.indices.len(),6*(12-lost));
            assert_eq!(fine.vertices.len(),4*(12-lost));
        }
        Ok(())
    }

    #[test]
    fn reverse_corners_on_a_different_diagonal_cannot_seal_a_twisted_quad(){
        let mut cells=FineSurface{parts:1,replaced:[false;MAX_PARTS],vertices:vec![],indices:vec![],stamps:vec![]};
        for x in [0.,1.]{
            let grid=Part{dims:[1;3],cells:&[2],voxel_size_m:1.};
            cells.stamp(0,grid,0.,[&[];3],|k|Vec3::from(k.map(|x|x as f32))+Vec3::X*(x+0.002*(k[1]*k[2])as f32)).unwrap();
        }
        for quad in cells.vertices[24..].chunks_exact_mut(4){
            quad.rotate_left(1);
        }
        cells.trim_interior(|_|true);
        assert_eq!(cells.indices.len(),12*6);
    }

    #[test]
    fn rotated_nested_plates_keep_the_outer_shell()->Result<()>{
        let grid=Part{dims:[1;3],cells:&[2],voxel_size_m:1.};
        let mut fine=FineSurface{parts:1,replaced:[false;MAX_PARTS],vertices:vec![],indices:vec![],stamps:vec![]};
        let tilt=glam::Quat::from_rotation_z(0.7)*glam::Quat::from_rotation_x(-0.21);
        for span in [1.,0.91]{
            fine.stamp(0,grid,0.,[&[];3],|p|tilt*((Vec3::from(p.map(|v|v as f32))-Vec3::splat(0.5))*span))?;
        }
        let original=fine.vertices.len()/2;
        fine.trim_interior(|_|true);
        assert_eq!(fine.vertices.len(),original);
        assert!(fine.vertices.iter().all(|v|((tilt.inverse()*Vec3::from(v.position)).abs()-Vec3::splat(0.5)).length()<1.0e-5));
        Ok(())
    }

    #[test]
    fn only_closed_rigid_volumes_can_hide_a_plate()->Result<()>{
        let grid=Part{dims:[1;3],cells:&[2],voxel_size_m:1.};
        let mut fine=FineSurface{parts:3,replaced:[false;MAX_PARTS],vertices:vec![],indices:vec![],stamps:vec![]};
        for (joint,base,span) in [(0,0.,1.),(0,0.1,0.7),(0,0.2,0.8),(1,0.3,0.4),(2,0.,1.),(2,0.3,0.4)]{
            fine.stamp(joint,grid,0.,[&[];3],|p|Vec3::from(p.map(|v|v as f32))*span+Vec3::splat(base))?;
        }
        fine.trim_interior(|id|id!=2);
        // The plate flush on three sides is retained. A trimmed face
        // of it cannot erase the outside of the larger enclosing cube.
        assert_eq!(fine.indices.len(),5*36);
        assert_eq!(fine.vertices.len(),5*24);
        assert!(fine.indices.iter().all(|&i|(i as usize)<fine.vertices.len()));
        assert!(fine.vertices.iter().all(|v|!v.position.contains(&0.1)));
        Ok(())
    }
}
