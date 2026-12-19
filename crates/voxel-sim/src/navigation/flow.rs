//! Many movers with a shared destination. Build the reverse shortest-path
//! tree once on a walkable layer, then extract as many paths as needed.
//! Movement costs and blocked cells belong to the caller. Each build takes
//! a snapshot so steering can continue on the old field during a rebuild.
//! Use GroundRoute instead where several storeys share a floor coordinate.
pub(super) mod path;
pub use path::{Path,Pathfinder,Progress};
use glam::{IVec2, UVec2, Vec2};
use std::sync::atomic::{AtomicU64,Ordering};

const OFFSETS:[IVec2;8]=[
    IVec2::X, IVec2::Y, IVec2::NEG_X, IVec2::NEG_Y,
    IVec2::new(1,1), IVec2::new(-1,1), IVec2::new(-1,-1), IVec2::new(1,-1)
];
const NO_EDGE:u8=u8::MAX;
const INF:u32=u32::MAX;
static NEXT_MAP:AtomicU64=AtomicU64::new(1);
pub(super) fn fresh_id()->u64{NEXT_MAP.fetch_add(1,Ordering::Relaxed)}

/// An immutable query grid. The origin is the low corner of cell (0,0).
/// Eight-connected edges never pass diagonally between blocked corners.
pub struct Grid{
    id:u64,
    low:Vec2,
    extent:IVec2,
    cell:f32,
    inv:f32,
    roundoff:f32,
    neighbours:Vec<u8>,
    room:Vec<u8>,
    delta:[i32;8],
    regions:Vec<u32>,
}

impl Grid {
    /// The predicate must certify that the whole square is passable.
    /// Keep the cell size at least twice the radius of a querying agent.
    pub fn new(low:Vec2, extent:UVec2, cell:f32, mut passable:impl FnMut(Vec2)->bool)->Self {
        assert!(low.is_finite()&&cell.is_finite()&&cell>0.&&cell.recip().is_finite());
        let size=extent.x as u64*extent.y as u64;
        assert!(size>0 &&size<i32::MAX as u64);
        let extent=extent.as_ivec2();
        // The shortcut uses world-space distances to the nearest wall.
        // Close to tangency, rounding the endpoint and converting it back
        // to grid space can put a corner in the next cell. In that narrow
        // band defer to the same footprint test used to follow a path.
        let roundoff=8.*f32::EPSILON*(low.abs()+extent.as_vec2()*cell).max_element();
        let mut map=Self{id:fresh_id(),low,extent,cell,inv:cell.recip(),roundoff,
            neighbours:vec![0;size as usize], room:vec![0;size as usize],
            regions:Vec::new(),
            delta:OFFSETS.map(|d| d.x+d.y*extent.x)};
        for i in 0..map.len(){
            if passable(map.centre(i)){map.room[i]=u8::MAX;}
        }
        // Square distance transform. Include the outside boundary so a
        // broad group can anticipate when it will have to narrow its front.
        for reverse in [false,true]{
            for j in 0..map.len(){
                let i=if reverse{map.len()-1-j}else{j};
                if map.room[i]==0{continue;}
                let xy=map.xy(i);
                let mut room=map.room[i];
                let mut mask=0u8;
                for (k,&d) in OFFSETS.iter().enumerate(){
                    let free=map.index(xy+d).map_or(0,|n|map.room[n]);
                    room=room.min(free.saturating_add(1));
                    if free==0{continue;}
                    if k>=4 && (mask & (1<<(k-4))==0 || mask & (1<<((k-3)%4))==0){continue;}
                    mask|=1<<k;
                }
                map.room[i]=room;
                map.neighbours[i]=mask;
            }
        }
        map.label_regions();
        map
    }

    // Diagonals only exist when both cardinal sides are open. Flood
    // the cardinal graph once and discard the labels on connected maps.
    // A sealed pocket must not monopolise a shared pathfinding budget.
    fn label_regions(&mut self){
        if !self.room.contains(&0){return;}
        let mut labels=vec![0u32;self.len()];
        let mut stack=Vec::new();
        let mut region=0;
        for root in 0..self.len(){
            if self.room[root]==0 || labels[root]!=0{continue;}
            region+=1;
            labels[root]=region;
            stack.push(root as u32);
            while let Some(i)=stack.pop(){
                let mut edges=self.neighbours[i as usize]&15;
                while edges!=0{
                    let next=(i as i32+self.delta[edges.trailing_zeros() as usize]) as usize;
                    edges&=edges-1;
                    if labels[next]==0{
                        labels[next]=region;
                        stack.push(next as u32);
                    }
                }
            }
        }
        if region>1{self.regions=labels;}
    }

    /// Whether a route exists between two cell indices on this grid.
    pub fn connected(&self,a:usize,b:usize)->bool{
        self.room[a]!=0 && self.room[b]!=0 && (self.regions.is_empty()||self.regions[a]==self.regions[b])
    }

    pub fn len(&self)->usize{self.room.len()}
    pub fn is_empty(&self)->bool{self.room.is_empty()}
    pub fn size(&self)->UVec2{self.extent.as_uvec2()}
    pub fn spacing(&self)->f32{self.cell}
    pub fn min(&self)->Vec2{self.low}
    pub fn max(&self)->Vec2{self.low+self.extent.as_vec2()*self.cell}
    fn xy(&self,i:usize)->IVec2{
        IVec2::new(i as i32%self.extent.x,i as i32/self.extent.x)
    }
    #[inline]
    fn index(&self,xy:IVec2)->Option<usize>{
        if xy.as_uvec2().cmplt(self.extent.as_uvec2()).all(){
            Some((xy.y*self.extent.x+xy.x)as usize)
        }else{None}
    }
    pub fn centre(&self,i:usize)->Vec2{self.low+(self.xy(i).as_vec2()+0.5)*self.cell}
    pub fn locate(&self,p:Vec2)->Option<usize>{
        if !p.is_finite(){return None;}
        self.index(((p-self.low)*self.inv).floor().as_ivec2())
    }
    /// Radius of a conservative clear square centred at this cell, in
    /// world units. Zero denotes a solid.
    pub fn room(&self,i:usize)->f32{(self.room[i]as f32-0.5).max(0.)*self.cell}
    /// Visit cells whose centres are within `radius` of a segment in
    /// world units. Useful for stamping dynamic obstacles into a cost
    /// map. Include the mover's radius for a swept-disc clearance test.
    /// A point obstacle is simply a zero-length segment.
    #[inline]
    pub fn capsule(&self, a: Vec2, b: Vec2, radius: f32, mut visit: impl FnMut(usize)) {
        if !a.is_finite() || !b.is_finite() || !(radius >= 0. && radius.is_finite()) {
            return;
        }
        // All distances below are measured from the centre of cell zero.
        let a = (a - self.low) * self.inv - Vec2::splat(0.5);
        let b = (b - self.low) * self.inv - Vec2::splat(0.5);
        let r = radius * self.inv;
        let lo = (a.min(b) - r).ceil().as_ivec2().max(IVec2::ZERO);
        let hi = (a.max(b) + r).floor().as_ivec2().min(self.extent - 1);
        let d = b - a;
        let length2 = d.length_squared();
        let r2 = r * r;
        for y in lo.y..=hi.y {
            let row = y as usize * self.extent.x as usize;
            for x in lo.x..=hi.x {
                let v = Vec2::new(x as f32, y as f32) - a;
                let along = v.dot(d);
                // Compare the perpendicular distance without dividing
                // and multiplying back onto the segment. A centre on a
                // zero-width segment must survive that test exactly.
                let inside = if along <= 0. {
                    v.length_squared() <= r2
                } else if along >= length2 {
                    (v - d).length_squared() <= r2
                } else {
                    v.perp_dot(d).powi(2) <= r2 * length2
                };
                if inside {
                    visit(row + x as usize);
                }
            }
        }
    }

    /// Find a nearby passable centre when a click is on a parapet.
    pub fn nearest(&self,p:Vec2,rings:u32)->Option<usize>{
        self.nearest_in(p,rings,None)
    }

    /// Like [Grid::nearest], restricted to the starting cell's connected
    /// component. An order on a roof or inside a sealed yard may still
    /// have a useful approach point on this side of the wall.
    pub fn nearest_reachable(&self,from:usize,p:Vec2,rings:u32)->Option<usize>{
        if self.room[from]==0{return None;}
        self.nearest_in(p,rings,self.regions.get(from).copied())
    }

    fn nearest_in(&self,p:Vec2,rings:u32,region:Option<u32>)->Option<usize>{
        if !p.is_finite(){return None;}
        let a=((p-self.low)*self.inv).floor().as_ivec2().clamp(IVec2::ZERO,self.extent-1);
        let mut best=None;
        let mut distance=f32::INFINITY;
        for r in 0..=rings.min(self.extent.max_element()as u32)as i32{
            for y in (a.y-r).max(0)..=(a.y+r).min(self.extent.y-1){
                for x in (a.x-r).max(0)..=(a.x+r).min(self.extent.x-1){
                    if (x-a.x).abs().max((y-a.y).abs())!=r{continue;}
                    let i=(y*self.extent.x+x)as usize;
                    if self.room[i]==0 || region.is_some_and(|n|self.regions[i]!=n){continue;}
                    let d=p.distance_squared(self.centre(i));
                    if d<distance{best=Some(i);distance=d;}
                }
            }
            if distance<=((r as f32+0.5)*self.cell).powi(2){break;}
        }
        best
    }

    /// Full footprint, including cells touched only by a corner.
    pub fn fits(&self,p:Vec2,half:f32)->bool{
        let local=(p-self.low)*self.inv;
        let r=half*self.inv;
        let lo=(local-r).floor().as_ivec2();
        let hi=(local+r).floor().as_ivec2();
        if half<0. || !half.is_finite() || !local.is_finite() || lo.min_element()<0 || hi.cmpge(self.extent).any(){return false;}
        if lo==hi{return self.room[(lo.y*self.extent.x+lo.x)as usize]>0;}
        for y in lo.y..=hi.y{
            let m=(y*self.extent.x)as usize;
            if self.room[m+lo.x as usize..=m+hi.x as usize].contains(&0){return false;}
        }
        true
    }

    /// Test a straight shortcut swept along the segment, including both
    /// ends. For each slab along the major axis test all the cells touched
    /// on the minor axis while the square overlaps that slab.
    pub fn clear(&self,a:Vec2,b:Vec2,radius:f32)->bool{
        let Some(i)=self.locate(a)else{return false;};
        let d=b-a;
        if radius<0.||!radius.is_finite()||!d.is_finite(){return false;}
        let r=radius.max(self.cell*0.00001);
        if self.room(i)>r+self.roundoff+(a-self.centre(i)).abs().max_element()+d.abs().max_element(){return true;}
        if !self.fits(a,r)||!self.fits(b,r){return false;}
        let along=usize::from(d.y.abs()>d.x.abs());
        let across=1-along;
        let (a,b)=if d[along]>=0.{(a,b)}else{(b,a)};
        let a=(a-self.low)*self.inv;
        let b=(b-self.low)*self.inv;
        let delta=b-a;
        if delta[along]<=0.{return true;}
        let slope=delta[across]/delta[along];
        let r=r*self.inv;
        for k in (a[along]-r).floor()as i32..=(b[along]+r).floor()as i32{
            let start=a[across]+slope*(k as f32-r-a[along]).max(0.);
            let stop=a[across]+slope*((k+1)as f32+r-a[along]).min(delta[along]);
            for n in (start.min(stop)-r).floor()as i32..=(start.max(stop)+r).floor()as i32{
                let xy=if along==0{IVec2::new(k,n)}else{IVec2::new(n,k)};
                if self.index(xy).is_none_or(|i|self.room[i]==0){return false;}
            }
        }
        true
    }

    /// Slide a short local step. Moving one axis at a time also keeps a
    /// crowd push from cutting across a diagonal corner.
    pub fn slide(&self,mut p:Vec2,delta:Vec2,radius:f32)->Vec2{
        if !delta.is_finite(){return p;}
        if let Some(i)=self.locate(p){
            if self.room(i)>(p-self.centre(i)).abs().max_element()+delta.abs().max_element()+radius+self.roundoff{return p+delta;}
        }
        let steps=(delta.abs().max_element()*self.inv*2.).ceil().max(1.) as usize;
        if steps>self.len().saturating_mul(2){return p;}
        let step=delta/steps as f32;
        for _ in 0..steps{
            for k in 0..2{
                let mut q=p;q[k]+=step[k];
                if self.fits(q,radius){p=q;}
            }
        }
        p
    }
}

#[derive(Default)]
pub struct Flow{
    map:u64,
    goal:Option<usize>,
    link:Vec<u8>,
    distance:Vec<u32>,
}

impl Flow{
    /// A unique destination, if the current field has one.
    pub fn goal(&self,map:&Grid)->Option<usize>{self.goal.filter(|_|map.id==self.map)}
    pub fn distance(&self,map:&Grid,i:usize)->Option<u32>{
        let cost=*self.distance.get(i)?;
        (map.id==self.map && cost!=INF).then_some(cost)
    }
    pub fn next(&self,map:&Grid,i:usize)->Option<usize>{
        if map.id!=self.map{return None;}
        let k=*self.link.get(i)?;
        (k!=NO_EDGE).then(||(i as i32+map.delta[k as usize])as usize)
    }
    /// Aim ahead only along the winning branch. A bend must be visible
    /// with the requested footprint before the file can begin to turn.
    pub fn steer(&self,map:&Grid,from:Vec2,radius:f32,horizon:usize)->Option<Vec2>{
        let i=map.locate(from)?;
        self.distance(map,i)?;
        let mut node=i;
        let mut p=map.centre(i);
        for _ in 0..horizon{
            let Some(j)=self.next(map,node)else{break;};
            let q=map.centre(j);
            if !map.clear(from,q,radius){break;}
            p=q;
            node=j;
        }
        Some(p)
    }
}

/// Reverse Dijkstra using a circular integer priority queue (Dial's
/// algorithm). Step costs are 10 or 14 plus a caller tariff, so the
/// active frontier fits within 270 consecutive costs. No node hashes
/// or per-agent searches. A bounded advance can be spread over frames.
pub struct Solver{
    pending:Flow,
    open:Vec<Vec<u32>>,
    cost:Vec<u8>,
    count:usize,
    cursor:u32,
    limit:u32,
}

const QUEUE:usize=270;

impl Default for Solver{
    fn default()->Self{
        Self{pending:Flow::default(),open:(0..QUEUE).map(|_|Vec::new()).collect(),
            cost:Vec::new(),count:0,cursor:0,limit:INF}
    }
}
impl Solver{
    /// The extra charge is the cost of entering the cell, in tenths
    /// of a grid step. Hard obstacles belong to Grid.
    pub fn begin(&mut self,map:&Grid,goal:usize,extra:impl FnMut(usize)->u8){
        assert!(self.begin_to_any(map,[goal],INF,extra));
    }

    /// Build the shortest paths to a changing set of destinations within
    /// an inclusive cost limit. For example, find the cheapest way to
    /// reach any open exit, charging for the crowd at each doorway.
    /// Ignore duplicates and blocked destinations. False means no search
    /// was started and the previous field may be discarded by the caller.
    pub fn begin_to_any(&mut self,map:&Grid,goals:impl IntoIterator<Item=usize>,limit:u32,
        extra:impl FnMut(usize)->u8)->bool{
        self.cursor=0;
        self.count=0;
        self.limit=limit.min(INF-1);
        for queue in &mut self.open{queue.clear();}
        let p=&mut self.pending;
        p.map=map.id;
        p.goal=None;
        p.distance.clear();
        p.distance.resize(map.len(),INF);
        p.link.clear();
        p.link.resize(map.len(),NO_EDGE);
        for goal in goals{
            if goal>=map.len() || map.room[goal]==0 || p.distance[goal]==0{continue;}
            p.distance[goal]=0;
            self.open[0].push(goal as u32);
            self.count+=1;
        }
        if self.count==0{return false;}
        if self.count==1{p.goal=Some(self.open[0][0] as usize);}
        self.cost.clear();
        self.cost.extend((0..map.len()).map(extra));
        true
    }
    /// Return true and swap in a complete field once the reachable
    /// component has been exhausted. An older map cannot be published.
    pub fn advance(&mut self,map:&Grid,out:&mut Flow,budget:usize)->bool{
        if self.count==0||self.pending.map!=map.id{return false;}
        let p=&mut self.pending;
        for _ in 0..budget{
            if self.count==0{break;}
            let here=loop{
                if let Some(node)=self.open[self.cursor as usize%QUEUE].pop(){break node as usize;}
                self.cursor+=1;
            };
            self.count-=1;
            if p.distance[here]!=self.cursor{continue;}
            let base=self.cursor.saturating_add(self.cost[here]as u32);
            let mut mask=map.neighbours[here];
            while mask!=0{
                let direction=mask.trailing_zeros()as usize;
                mask&=mask-1;
                let next=(here as i32+map.delta[direction])as usize;
                let step=base.saturating_add(if direction<4{10}else{14});
                if step>self.limit || step>=p.distance[next]{continue;}
                p.distance[next]=step;
                // Directions are in two groups of four around the compass.
                p.link[next]=(direction^2)as u8;
                self.open[step as usize%QUEUE].push(next as u32);
                self.count+=1;
            }
        }
        if self.count!=0{return false;}
        std::mem::swap(out,p);
        true
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    use glam::vec2;


    #[test]
    fn a_subcell_step_must_leave_the_actor_on_the_route_grid() {
        // The fast clearance check can pass even though the rounded
        // destination touches a blocked row. The next search would
        // start outside the navigable area and reject every first leg.
        for size in [1., 2.] {
            let map = Grid::new(vec2(336., 64.), UVec2::splat(350), size, |p| p.y < 392.);
            for r in [0.35, 0.41] {
                for i in 1..=32 {
                    let start = vec2(642.44, 392. - r - 0.00003*i as f32);
                    assert!(map.fits(start, r));
                    let step = vec2(0., 392. - start.y - r - 0.000002);
                    let at = map.slide(start, step, r);
                    assert!(map.fits(at, r), "{size} {r} {start:?}+{step:?} -> {at:?}");
                    assert!(map.clear(start, at, r));
                    assert!(map.slide(at, -Vec2::X*0.12, r).x < at.x-0.10);
                }
            }
        }
    }

    #[test]
    fn capsule_covers_edges_without_repeating_a_cell() {
        for size in [1., 2.] {
            let map = Grid::new(vec2(-3., 4.), UVec2::new(13, 11), size, |_| true);
            for (a, b, r) in [
                (vec2(-4., 4.2), vec2(6., 7.8), 0.78),
                (vec2(-2., 5.), vec2(-2., 5.), 1.42),
                (vec2(9.5, 3.), vec2(9.5, 15.), 1.),
                (vec2(-6., 2.), vec2(-4., 31.), 0.6),
                (vec2(1.5, 4.5), vec2(6.5, 4.5), 0.),
            ] {
                let mut seen = vec![false; map.len()];
                map.capsule(a, b, r, |k| {
                    assert!(!seen[k]);
                    seen[k] = true;
                });
                for (k, visited) in seen.into_iter().enumerate() {
                    let p = map.centre(k);
                    let dir = (b - a).normalize_or_zero();
                    let closest = a + dir * dir.dot(p - a).clamp(0., b.distance(a));
                    assert_eq!(visited, p.distance(closest) <= r, "{p} on {a}..{b}");
                }
            }
        }
    }


    fn gate(allow_north:bool)->Grid{
        Grid::new(Vec2::ZERO,UVec2::new(33,28),1.,|p|{
            !(15.0..17.).contains(&p.x)||p.y>22.||(allow_north&&p.y<8.)
        })
    }
    fn solve(map:&Grid,penalty:u8)->Flow{
        let mut solver=Solver::default();
        let mut flow=Flow::default();
        let goal=map.locate(vec2(26.,10.)).unwrap();
        solver.begin(map,goal,|i|if map.centre(i).y<8.{penalty}else{0});
        for _ in 0..500{
            if solver.advance(map,&mut flow,11){return flow;}
            assert_eq!(flow.goal(map),None);
        }
        panic!("builder failed to drain")
    }
    fn trace(map:&Grid,flow:&Flow,from:Vec2)->Vec<Vec2>{
        let mut here=from;
        let mut visited=Vec::new();
        for _ in 0..500{
            visited.push(here);
            if map.locate(here)==flow.goal(map){return visited;}
            let q=flow.steer(map,here,0.434,5).unwrap();
            assert!(map.clear(here,q,0.434));
            let step=(q-here).clamp_length_max(0.36);
            let next=map.slide(here,step,0.434);
            assert!(map.fits(next,0.434));
            here=next;
        }
        panic!("stalled on {from:?} at {here:?}");
    }

    #[test]
    fn a_gate_can_close_or_become_dangerous(){
        let open=gate(true);
        let shut=gate(false);
        let direct=solve(&open,0);
        let safer=solve(&open,127);
        let south=solve(&shut,0);
        assert_eq!(direct.next(&shut,42),None);
        for start in [vec2(5.,11.),vec2(11.,14.),vec2(12.4,9.4)]{
            assert!(trace(&open,&direct,start).iter().any(|p|p.y<8.));
            assert!(trace(&open,&safer,start).iter().any(|p|p.y>22.));
            assert!(trace(&shut,&south,start).iter().any(|p|p.y>22.));
        }
    }
    #[test]
    fn multiple_exits_choose_the_cheapest_reachable_approach(){
        let map=gate(true);
        let mut solver=Solver::default();
        let mut field=Flow::default();
        let doors=[6,18,25].map(|x|map.locate(vec2(x as f32,12.)).unwrap());
        let fee=|i|if i==doors[0]{90}else{0};
        let mut expected=vec![INF;map.len()];
        for door in doors{
            solver.begin(&map,door,fee);
            assert!(solver.advance(&map,&mut field,5000));
            for (v,d) in expected.iter_mut().zip(&field.distance){*v=(*v).min(*d);}
        }
        let limit=140;
        let wall=map.locate(vec2(16.,13.)).unwrap();
        assert!(solver.begin_to_any(&map,doors.into_iter().chain([wall,doors[1],usize::MAX]),limit,fee));
        while !solver.advance(&map,&mut field,8){
            assert_eq!(field.goal(&map),Some(doors[2]));
        }
        assert_eq!(field.goal(&map),None);
        for (i,d) in expected.into_iter().enumerate(){
            assert_eq!(field.distance(&map,i),(d<=limit).then_some(d));
            if let Some(j)=field.next(&map,i){assert!(field.distance(&map,j).unwrap()<d);}
        }
        assert!(solver.begin_to_any(&map,[doors[1],doors[1]],0,fee));
        assert!(solver.advance(&map,&mut field,1));
        assert_eq!(field.goal(&map),Some(doors[1]));
        assert_eq!(field.distance(&map,doors[1]+1),None);
        assert!(!solver.begin_to_any(&map,[wall],20,fee));
        assert!(!solver.advance(&map,&mut field,1));
    }

    #[test]
    fn propagation_does_not_leak_through_diagonals(){
        let map=Grid::new(Vec2::splat(-5.),UVec2::splat(10),1.,|p|p.x.signum()==p.y.signum());
        let mut solver=Solver::default();
        let mut flow=Flow::default();
        solver.begin(&map,0,|_|255);
        assert!(solver.advance(&map,&mut flow,500));
        assert_eq!(flow.distance(&map,44),Some(4*(255+14)));
        assert!(flow.distance(&map,55).is_none());
        assert!(!map.clear(Vec2::splat(-2.),Vec2::ONE,0.));
        assert!(!map.fits(Vec2::ZERO,0.13));
        assert!(!map.clear(Vec2::ONE,Vec2::splat(4.8),0.3));
        assert_eq!(map.nearest(vec2(-0.4,0.5),0),None);
        assert!(map.nearest(vec2(-0.4,0.5),1).is_some());
    }
    #[test]
    fn distances_are_optimal_and_shortcuts_are_clear(){
        let map=Grid::new(Vec2::splat(-7.),UVec2::new(40,31),0.85,|p|p.x.sin()+p.y.cos()> -1.16);
        let mut solver=Solver::default();
        let mut flow=Flow::default();
        let tax=|i:usize|((i*107+i/7)%256) as u8;
        let goal=map.nearest(Vec2::ZERO,6).unwrap();
        solver.begin(&map,goal,tax);
        assert!(solver.advance(&map,&mut flow,10000));
        let mut rays=0;
        for i in 0..map.len(){
            if map.room(i)==0.||i==goal{continue;}
            let n=(0usize..8).filter(|&k|map.neighbours[i] & (1<<k)!=0)
                .filter_map(|k|{
                    let j=(i as i32+map.delta[k])as usize;
                    Some(flow.distance(&map,j)?+tax(j)as u32+if k<4{10}else{14})
                }).min();
            assert_eq!(flow.distance(&map,i),n);
            let a=map.centre(i);
            for j in (1..map.len()).step_by(79){
                let b=map.centre(j);
                if map.clear(a,b,0.317){
                    rays+=1;
                    for k in 0..=128{assert!(map.fits(a.lerp(b,k as f32/128.),0.317));}
                }
            }
        }
        assert!(rays>500);
    }

    #[test]
    #[ignore="cost of generating shared routes"]
    fn integration_cost(){
        let map=Grid::new(Vec2::ZERO,UVec2::new(72,96),2.,|p|p.y.sin()+0.75*p.x.cos()>= -1.21);
        let mut solver=Solver::default();
        let mut flow=Flow::default();
        let t=std::time::Instant::now();
        for i in 0..400{
            let goal=map.nearest(map.centre((i*79)%map.len()),4).unwrap();
            solver.begin(&map,goal,|q|((q*17+i*3)%19)as u8);
            assert!(solver.advance(&map,&mut flow,100000));
        }
        eprintln!("{} us each",t.elapsed().as_micros()/400);
    }
}
