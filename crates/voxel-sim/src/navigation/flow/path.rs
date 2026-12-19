//! An individual's route on the same map as a flow field. The search is
//! deliberately separate from a route. Thousands of short or occasional
//! routes can share one scratch arena, even with a fixed expansion budget.
use super::Grid;
use glam::{IVec2,Vec2};
use std::{cmp::Reverse,collections::BinaryHeap};

// A floor in a multi-storey map can share its planar coordinates with
// another floor. Identity and neighbours always use node indices. Only
// the admissible lower bound uses the plane.
pub(in crate::navigation) trait Network {
    fn id(&self) -> u64;
    fn count(&self) -> usize;
    fn coordinates(&self, node: usize) -> IVec2;
    fn edges(&self, node: usize) -> impl Iterator<Item = (usize, IVec2, u32)> + '_;
}

impl Network for Grid {
    fn id(&self) -> u64 { self.id }
    fn count(&self) -> usize { self.len() }
    fn coordinates(&self, node: usize) -> IVec2 { self.xy(node) }
    fn edges(&self, node: usize) -> impl Iterator<Item = (usize, IVec2, u32)> + '_ {
        let here = self.xy(node);
        let mut mask = self.neighbours[node];
        std::iter::from_fn(move || {
            if mask == 0 { return None; }
            let k = mask.trailing_zeros() as usize;
            mask &= mask - 1;
            let j = (node as i32 + self.delta[k]) as usize;
            Some((j, here + super::OFFSETS[k], if k < 4 { 10 } else { 14 }))
        })
    }
}

#[derive(Default)]
pub struct Path {
    map:u64,
    // Index zero is the goal. Consuming a step is a pop.
    cells:Vec<u32>,
}

impl Path {
    pub fn clear(&mut self){
        self.cells.clear();
        self.map=0;
    }
    pub fn end(&self,map:&Grid)->Option<usize>{
        self.nodes(map.id).first().map(|&i|i as usize)
    }
    pub(in crate::navigation) fn nodes(&self, id: u64) -> &[u32] {
        if self.map == id { &self.cells } else { &[] }
    }
    pub(in crate::navigation) fn consume(&mut self, keep: usize) {
        self.cells.truncate(keep);
    }
    pub fn remaining<'a>(&'a self,map:&'a Grid)->impl Iterator<Item=Vec2>+'a{
        let len=if self.map==map.id{self.cells.len()}else{0};
        self.cells[..len].iter().rev().map(|&i|map.centre(i as usize))
    }
    /// Advance only past corners the mover can actually reach. The
    /// lookahead is short to preserve detours around temporary traffic.
    /// A pushed agent can rejoin at a later cell but never cut a wall.
    pub fn steer(&mut self,map:&Grid,at:Vec2,half:f32)->Option<Vec2>{
        self.advance_corners(map,at,half,false)
    }

    /// Follow weighted cells around temporary obstacles even when the
    /// straight line across those cells is clear of static walls.
    pub fn follow_cells(&mut self,map:&Grid,at:Vec2,half:f32)->Option<Vec2>{
        self.advance_corners(map,at,half,true)
    }

    fn advance_corners(&mut self,map:&Grid,at:Vec2,half:f32,precise:bool)->Option<Vec2>{
        self.end(map)?;
        if !(0.0..map.cell*0.5).contains(&half){return None;}
        let threshold=0.57*map.cell;
        let n=self.cells.len();
        if n==1 && at.distance_squared(map.centre(self.cells[0] as usize))<threshold*threshold{
            self.clear();
            return None;
        }
        // Preserve even a very close corner until the next edge is
        // clear for the entire footprint (inside of an L-shaped turn).
        let mut best=None;
        for index in (0..n).rev().take(5){
            let p=map.centre(self.cells[index]as usize);
            let d2=at.distance_squared(p);
            // The mover may be off-centre in its current cell (another
            // body, for example). Always consider the outgoing edge
            // before settling for the centre of this very cell.
            if best.is_some_and(|(d,_)|d2>d && d>map.cell*map.cell*0.5 &&
                d2>map.cell*map.cell*2.05){break;}
            // Weighted costs constrain the corridor, not the exact
            // footprint of a step. Once well inside a cell, use the
            // outgoing edge even if another agent occupies the centre.
            // Keep checking physical clearance through tight turns.
            if precise && best.is_some_and(|(d,_)|d>(0.45*map.cell).powi(2) && d2>=d) {break;}
            if map.clear(at,p,half){best=Some((d2,index));}
        }
        let (_,index)=best?;
        self.cells.truncate(index+1);
        Some(map.centre(self.cells[index]as usize))
    }
}

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Progress{
    Searching,
    Found,
    Unreachable,
    Changed,
}

#[derive(Default,Clone,Copy)]
struct Visit {
    serial:u32,
    cost:u32,
    parent:u32,
}

/// Eight-neighbour A* with a generation stamp per touched cell. A new
/// destination does no work proportional to map size after warm-up.
#[derive(Default)]
pub struct Pathfinder {
    map:u64,
    serial:u32,
    region:u64,
    visited:Vec<Visit>,
    queue:BinaryHeap<Reverse<(u32,u32,u32)>>,
    end:usize,
    expanded:usize,
    finished:Option<Progress>,
    weight:u8,
}

fn octile(v:IVec2)->u32{
    let d=v.abs().as_uvec2();
    d.max_element().saturating_mul(10).saturating_add(d.min_element().saturating_mul(4))
}

impl Pathfinder{
    pub fn begin(&mut self,map:&Grid,start:usize,goal:usize){
        self.begin_weighted(map,start,goal,10);
    }

    /// Weighted A* for frequently changing objectives. Weight is in
    /// tenths (10 = ordinary A*, 15 = 1.5 times the distance estimate).
    /// Higher values favour reaching the goal sooner over optimal cost.
    /// Edge tests, footprint checks and per-call work limits are unchanged.
    pub fn begin_weighted(&mut self,map:&Grid,start:usize,goal:usize,weight:u8){
        assert!(map.room[start]!=0&&map.room[goal]!=0);
        self.start(map,start,goal);
        self.weight=weight.max(10);
        if !map.connected(start,goal){self.queue.clear();}
    }

    pub(in crate::navigation) fn start(&mut self,map:&impl Network,start:usize,goal:usize){
        self.map=map.id();
        self.region=0;
        self.serial=self.serial.wrapping_add(1);
        self.weight=10;
        if self.serial>i32::MAX as u32{self.visited.clear();self.serial=1;}
        if self.visited.len()<map.count(){self.visited.resize(map.count(),Visit::default());}
        self.visited[start]=Visit{serial:self.serial,cost:0,parent:start as u32};
        self.queue.clear();
        self.end=goal;
        self.finished=None;
        self.expanded=0;
        let remaining=octile(map.coordinates(start)-map.coordinates(goal));
        self.queue.push(Reverse((remaining,remaining,start as u32)));
    }
    pub fn expanded(&self)->usize{self.expanded}
    /// Extra cost of entering a cell, in tenths of a step. Keep costs
    /// stable for optimality. Moving hazards can be updated on a later
    /// search. An incomplete search leaves the previous path intact.
    pub fn advance(&mut self,map:&Grid,out:&mut Path,extra:impl FnMut(usize)->u8,budget:usize)->Progress{
        self.resume(map,out,extra,budget)
    }

    /// Charge a diagonal step for brushing either neighbouring cell.
    /// A shoulder-width body has little clearance on the inside of a
    /// diagonal corner. Prefer the two axis-aligned steps around a
    /// stationary obstacle. A moving or low-cost one needn't stop it.
    pub fn advance_with_clearance(&mut self,map:&Grid,out:&mut Path,mut extra:impl FnMut(usize)->u8,budget:usize)->Progress{
        self.advance_edges(map,out,|from,to,step|{
            let cost=extra(to);
            if step==10{return cost;}
            let width=map.size().x as usize;
            let (a,b)=if (from%width)<(to%width) {(from+1,to-1)}else{(from-1,to+1)};
            let shoulder=extra(a).max(extra(b));
            cost.max(shoulder/2)
        },budget)
    }

    pub(in crate::navigation) fn resume(&mut self,map:&impl Network,out:&mut Path,mut extra:impl FnMut(usize)->u8,budget:usize)->Progress{
        self.advance_edges(map,out,|_,j,_|extra(j),budget)
    }

    pub(in crate::navigation) fn start_region(&mut self,map:&impl Network,start:usize,region:u64){
        self.start(map,start,start);
        self.region=region;
    }

    /// A shared reverse search can supply a tighter heuristic and
    /// several interchangeable destinations. Keys change on every
    /// rebuild so work cannot resume against a different set of goals.
    pub(in crate::navigation) fn resume_region(
        &mut self, map:&impl Network, region:u64, out:&mut Path, mut extra:impl FnMut(usize)->u8,
        estimate:impl Fn(usize)->u32, done:impl Fn(usize)->bool, budget:usize,
    )->Progress{
        if self.map!=map.id() || self.region!=region || region==0 {return Progress::Changed;}
        self.run(map,out,|_,j,_|extra(j),|j,_|estimate(j),done,budget)
    }

    fn advance_edges(&mut self,map:&impl Network,out:&mut Path,extra:impl FnMut(usize,usize,u32)->u8,budget:usize)->Progress{
        if self.map!=map.id()||self.region!=0{return Progress::Changed;}
        let end=self.end;
        let dest=map.coordinates(end);
        let weight=self.weight;
        self.run(map,out,extra,|_,at|{
            let h=octile(at-dest);
            if weight==10{h}else{(h as u64*weight as u64/10).min(u32::MAX as u64) as u32}
        },|i|i==end,budget)
    }

    fn run(&mut self,map:&impl Network,out:&mut Path,mut extra:impl FnMut(usize,usize,u32)->u8,
           estimate:impl Fn(usize,IVec2)->u32,done:impl Fn(usize)->bool,budget:usize)->Progress{
        if let Some(result)=self.finished{return result;}
        for _ in 0..budget{
            let Some(Reverse((f,h,i)))=self.queue.pop() else{
                out.clear();
                self.finished=Some(Progress::Unreachable);
                return Progress::Unreachable;
            };
            self.expanded+=1;
            let visit=self.visited[i as usize];
            if visit.serial!=self.serial||visit.cost.saturating_add(h)!=f{continue;}
            // The high bit of the generation marks a settled cell.
            // In particular, an inflated estimate can otherwise cause
            // repeated expansions along the same concave obstacle.
            self.visited[i as usize].serial=!self.serial;
            if done(i as usize){
                out.cells.clear();
                out.map=map.id();
                let mut node=i;
                loop{
                    out.cells.push(node);
                    let parent=self.visited[node as usize].parent;
                    if node==parent{break;}
                    node=parent;
                }
                self.finished=Some(Progress::Found);
                return Progress::Found;
            }
            for (j,at,step) in map.edges(i as usize){
                let v=&mut self.visited[j];
                if v.serial==!self.serial{continue;}
                let cost=visit.cost.saturating_add(step);
                if v.serial==self.serial&&v.cost<=cost{continue;}
                let cost=cost.saturating_add(extra(i as usize,j,step)as u32);
                if v.serial==self.serial&&v.cost<=cost{continue;}
                *v=Visit{serial:self.serial,cost,parent:i};
                let h=estimate(j,at);
                self.queue.push(Reverse((cost.saturating_add(h),h,j as u32)));
            }
        }
        Progress::Searching
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::{vec2,uvec2};

    #[test]
    fn individual_routes_respond_to_costs_and_do_not_cut_corners(){
        let map=Grid::new(Vec2::ZERO,uvec2(15,15),1.,|p|
            (p.x-7.5).abs()>1. || (p.y-7.5).abs()>3.);
        let mut search=Pathfinder::default();
        let start=vec2(1.5,7.5);
        let end=vec2(13.5,7.5);
        let mut paths=[Path::default(),Path::default()];
        for (k,path) in paths.iter_mut().enumerate(){
            search.begin(&map,map.locate(start).unwrap(),map.locate(end).unwrap());
            let cost=|i|if (map.centre(i).y>7.5)==(k==1){52}else{0};
            loop{
                match search.advance(&map,path,cost,3){
                    Progress::Found=>break,Progress::Searching=>assert!(path.end(&map).is_none()),
                    _=>panic!(),
                }
            }
            assert!(path.remaining(&map).any(|p|p.y==[11.5,3.5][k]));
            assert!(search.expanded()<map.len());
        }
        for mut path in paths{
            let mut p=start;
            for _ in 0..300{
                let Some(v)=path.steer(&map,p,0.38)else{break;};
                assert!(map.clear(p,v,0.38));
                p+=(v-p).clamp_length_max(0.18);
            }
            assert!(p.distance(end)<0.6, "{p:?} {:?}", path.remaining(&map).collect::<Vec<_>>());
        }
    }


    #[test]
    fn an_off_centre_mover_can_take_a_visible_diagonal(){
        let map=Grid::new(Vec2::ZERO,uvec2(12,12),1.,|_|true);
        let p=vec2(4.22,6.46);
        let mut search=Pathfinder::default();
        let mut route=Path::default();
        search.begin(&map,map.locate(p).unwrap(),map.locate(vec2(10.5,0.5)).unwrap());
        assert_eq!(search.advance(&map,&mut route,|_|0,12),Progress::Found);
        assert_eq!(route.steer(&map,p,0.34),Some(vec2(5.5,5.5)));
    }

    #[test]
    fn a_weighted_detour_does_not_insist_on_an_occupied_cell_centre(){
        let map=Grid::new(Vec2::ZERO,uvec2(12,12),1.,|_|true);
        let start=vec2(1.5,5.5);
        let goal=vec2(10.5,5.5);
        let mut search=Pathfinder::default();
        let mut route=Path::default();
        search.begin(&map,map.locate(start).unwrap(),map.locate(goal).unwrap());
        let cost=|i|{
            let p=map.centre(i);
            if (p.y-5.5).abs()<1. && (p.x-6.).abs()<2. {210}else{0}
        };
        assert_eq!(search.advance_with_clearance(&map,&mut route,cost,256),Progress::Found);
        let cells=route.remaining(&map).collect::<Vec<_>>();
        assert!(cells.iter().any(|p|p.y!=5.5));
        for pair in cells.windows(2) {
            // A second walker displaced this one sideways by a third
            // of a metre. The next weighted step is still clear.
            let side=(pair[1]-pair[0]).normalize().perp();
            let p=pair[0]+side*0.33;
            assert_eq!(route.follow_cells(&map,p,0.34),Some(pair[1]));
        }
    }

    #[test]
    fn a_sealed_yard_has_no_path_but_a_reachable_outside_wall(){
        let map=Grid::new(Vec2::ZERO,uvec2(129,129),1.,|p|{
            let d=(p-Vec2::splat(64.5)).abs().max_element();
            d!=3.
        });
        let a=map.locate(vec2(8.,64.)).unwrap();
        let target=vec2(62.5,64.5);
        let b=map.nearest(target,5).unwrap();
        assert!(!map.connected(a,b));
        assert_eq!(map.nearest_reachable(a,target,1),None);
        let door=map.nearest_reachable(a,target,4).unwrap();
        assert_eq!(map.centre(door),vec2(60.5,64.5));
        let mut search=Pathfinder::default();
        let mut path=Path::default();
        search.begin(&map,a,door);
        assert_eq!(search.advance(&map,&mut path,|_|0,128),Progress::Found);
        assert_eq!(path.end(&map),Some(door));
        search.begin(&map,a,b);
        assert_eq!(search.advance(&map,&mut path,|_|panic!("no expansion needed"),1),Progress::Unreachable);
        assert_eq!(path.end(&map),None);
        assert_eq!(search.expanded(),0);
    }

    #[test]
    fn a_changed_grid_and_a_sealed_corner_cannot_reuse_a_route(){
        let open=Grid::new(Vec2::ZERO,uvec2(3,3),1.,|_|true);
        let wall=Grid::new(Vec2::ZERO,uvec2(3,3),1.,|p|p.x==p.y);
        let mut search=Pathfinder::default();
        let mut path=Path::default();
        search.begin(&open,0,8);
        assert_eq!(search.advance(&open,&mut path,|_|0,32),Progress::Found);
        assert_eq!(path.end(&open),Some(8));
        assert_eq!(search.advance(&wall,&mut path,|_|0,32),Progress::Changed);
        assert!(path.end(&wall).is_none());
        search.begin(&wall,0,8);
        assert_eq!(search.advance(&wall,&mut path,|_|0,32),Progress::Unreachable);
        assert_eq!(path.end(&wall),None);
    }
}
