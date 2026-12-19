//! Planar broad phase for many moving points. Store just indices, so
//! querying for neighbours never pulls a rig or animation into cache.
use glam::Vec2;

const END: u32=u32::MAX;

/// Rebuild once after movement, then query a conservative range for
/// each participant. A point belongs to just one cell. Positions outside
/// the expected area overflow into the border cells and are still found.
pub struct Neighbours {
    min: Vec2,
    scale: f32,
    width: usize,
    height: usize,
    heads: Vec<u32>,
    next: Vec<u32>,
}

impl Neighbours {
    pub fn new(min: Vec2, max: Vec2, cell: f32)->Self {
        assert!(cell.is_finite() && cell>0. && min.is_finite() && max.is_finite());
        let span=((max-min)/cell).ceil().max(Vec2::ONE).as_uvec2();
        let (width,height)=(span.x as usize,span.y as usize);
        Self{min,scale:cell.recip(),width,height,heads:vec![END;width*height],next:Vec::new()}
    }
    #[inline]
    fn cell(&self,p:Vec2)->(usize,usize){
        let q=(p-self.min)*self.scale;
        ((q.x as usize).min(self.width-1),(q.y as usize).min(self.height-1))
    }
    /// Indices are positions in the supplied slice. None skips an
    /// inactive point without changing anyone else's index.
    pub fn rebuild<T>(&mut self,points:&[T],mut at:impl FnMut(&T)->Option<Vec2>){
        assert!(points.len()<END as usize);
        self.heads.fill(END);
        self.next.resize(points.len(),END);
        for (i,item) in points.iter().enumerate().rev(){
            if let Some(p)=at(item) {
                let (x,y)=self.cell(p);
                self.next[i]=std::mem::replace(&mut self.heads[y*self.width+x],i as u32);
            }
        }
    }
    /// Rebuild a sparse subset without renumbering its sources or
    /// walking the inactive records. Duplicate IDs cannot create cycles.
    pub fn subset<T>(&mut self, points: &[T], ids: &[usize], mut at: impl FnMut(&T) -> Option<Vec2>) {
        assert!(points.len()<END as usize);
        self.heads.fill(END);
        self.next.resize(points.len(),END);
        // A valid link is never a self-loop, so use one as the
        // unvisited marker without clearing the whole sparse vector.
        for &i in ids {self.next[i]=i as u32;}
        for &i in ids.iter().rev(){
            if self.next[i]!=i as u32{continue;}
            self.next[i]=END;
            if let Some(p)=at(&points[i]){
                let (x,y)=self.cell(p);
                self.next[i]=std::mem::replace(&mut self.heads[y*self.width+x],i as u32);
            }
        }
    }

    /// Candidates only. Test actual distance or the swept volumes in
    /// the caller. Results include the source point if present.
    #[inline]
    pub fn around(&self,p:Vec2,radius:f32)->impl Iterator<Item=usize>+'_ {
        let half=Vec2::splat(radius.max(0.));
        let (x0,y0)=self.cell(p-half);
        let (x1,y1)=self.cell(p+half);
        (y0..=y1).flat_map(move|y|self.heads[y*self.width+x0..=y*self.width+x1].iter())
            .flat_map(move |&first|{
                let mut i=first;
                std::iter::from_fn(move||{
                    if i==END {return None;}
                    let index=i as usize;
                    i=self.next[index];
                    Some(index)
                })
            })
    }
}

/// A counting-sort spatial index for dense, read-mostly populations.
/// Each rectangle query is one contiguous slice of IDs per row, including
/// empty cells at no extra cost. Use [Neighbours] for small moving subsets
/// of a large roster, where the prefix sum would outweigh the lookups.
pub struct NeighbourRows {
    min: Vec2,
    scale: f32,
    width: usize,
    height: usize,
    offsets: Vec<u32>,
    keys: Vec<u32>,
    indices: Vec<u32>,
}

impl NeighbourRows {
    pub fn new(min:Vec2,max:Vec2,cell:f32)->Self {
        assert!(cell.is_finite() && cell>0. && min.is_finite() && max.is_finite());
        let span=((max-min)/cell).ceil().max(Vec2::ONE).as_uvec2();
        let (width,height)=(span.x as usize,span.y as usize);
        let cells=width.checked_mul(height).expect("spatial grid too large");
        assert!(cells<END as usize);
        Self{min,scale:cell.recip(),width,height,offsets:vec![0;cells+1],keys:Vec::new(),indices:Vec::new()}
    }

    #[inline]
    fn cell(&self,p:Vec2)->(usize,usize){
        let q=(p-self.min)*self.scale;
        ((q.x as usize).min(self.width-1),(q.y as usize).min(self.height-1))
    }

    /// Retain source indices and ascending order inside every cell. Each
    /// accessor is evaluated once, even when it skips an inactive source.
    pub fn rebuild<T>(&mut self,points:&[T],mut at:impl FnMut(&T)->Option<Vec2>){
        assert!(points.len()<END as usize);
        self.offsets.fill(0);
        self.keys.clear();
        self.keys.reserve(points.len());
        for point in points{
            let mut key=END;
            if let Some(p)=at(point){
                let (x,y)=self.cell(p);
                let cell=y*self.width+x;
                self.offsets[cell]+=1;
                key=cell as u32;
            }
            self.keys.push(key);
        }
        // Convert counts to exclusive ends. Writing backwards turns
        // these into starts and leaves the end sentinel in place.
        let mut count=0;
        for end in &mut self.offsets {
            count+=*end;
            *end=count;
        }
        self.indices.resize(count as usize,0);
        for (i,&key) in self.keys.iter().enumerate().rev(){
            if key==END{continue;}
            let offset=&mut self.offsets[key as usize];
            *offset-=1;
            self.indices[*offset as usize]=i as u32;
        }
    }

    /// Publish the readable part of this index without sorting the
    /// population a second time. Reuse both destination allocations.
    /// The writer's per-entity scratch keys never leave its thread.
    pub fn snapshot_from(&mut self, source: &Self) {
        self.min = source.min;
        self.scale = source.scale;
        self.width = source.width;
        self.height = source.height;
        self.offsets.clone_from(&source.offsets);
        self.indices.clone_from(&source.indices);
        self.keys.clear();
    }

    /// Gather a read-only snapshot in cell order. Reuse the allocation
    /// across ticks. Refresh after rebuilding or changing the source.
    /// Multiple query passes can then read adjacent small records instead
    /// of following each index into a potentially large source component.
    pub fn gather<T>(&self, column: &mut Vec<T>, mut sample: impl FnMut(usize) -> T) {
        column.clear();
        column.extend(self.indices.iter().map(|&i| sample(i as usize)));
    }

    /// Rows intersecting a query square. Points outside the survey are
    /// binned into border cells. Narrow-phase tests belong at the call site.
    #[inline]
    pub fn rows(&self, p: Vec2, radius: f32) -> impl Iterator<Item = &[u32]> {
        self.column_rows(&self.indices, p, radius)
    }

    /// Same rows and ordering as [Self::rows] in a column that was
    /// populated by [Self::gather] for this rebuild.
    #[inline]
    pub fn column_rows<'a,T>(&'a self, column: &'a [T], p: Vec2, radius: f32)
        -> impl Iterator<Item = &'a [T]>
    {
        debug_assert_eq!(column.len(), self.indices.len());
        self.column_ranges(p,radius).map(|range| &column[range])
    }

    /// Offsets in any gathered column for the current query. This is
    /// useful for a group of columns or SIMD storage, where a slice
    /// of scalar records would require an extra gather.
    #[inline]
    pub fn column_ranges(&self, p: Vec2, radius: f32)
        -> impl Iterator<Item = std::ops::Range<usize>> + '_
    {
        let half = Vec2::splat(radius.max(0.));
        let (x0,y0) = self.cell(p-half);
        let (x1,y1) = self.cell(p+half);
        (y0..=y1).map(move |y| {
            let row = y*self.width;
            let start = self.offsets[row+x0] as usize;
            let end = self.offsets[row+x1+1] as usize;
            start..end
        })
    }

    /// Same candidates and order as [Neighbours::around].
    #[inline]
    pub fn around(&self,p:Vec2,radius:f32)->impl Iterator<Item=usize>+'_ {
        self.rows(p,radius).flatten().map(|&i|i as usize)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_reader_can_keep_querying_while_the_writer_rebuilds() {
        let mut source = NeighbourRows::new(Vec2::splat(-15.), Vec2::splat(36.), 1.5);
        let mut snapshot = NeighbourRows::new(Vec2::ZERO, Vec2::ONE, 1.);
        let points = [Some(Vec2::splat(-4.)), None, Some(Vec2::ONE)];
        source.rebuild(&points, |p| *p);
        snapshot.snapshot_from(&source);
        source.rebuild(&points, |_| Some(Vec2::ONE));
        let at_one = |rows: &NeighbourRows| rows.around(Vec2::ONE, 0.1).collect::<Vec<_>>();
        assert_eq!(at_one(&snapshot), [2]);
        assert_eq!(at_one(&source), [0, 1, 2]);
        snapshot.snapshot_from(&source);
        assert_eq!(at_one(&snapshot), [0, 1, 2]);
        snapshot.rebuild(&points, |p| *p);
        assert_eq!(at_one(&snapshot), [2]);
    }

    #[test]
    fn sorted_rows_match_chains_at_borders_holes_and_coincident_points(){
        let min=Vec2::new(-17.,-3.);
        let max=Vec2::new(50.,35.);
        let mut packed=NeighbourRows::new(min,max,1.62);
        let mut chain=Neighbours::new(min,max,1.62);
        let pop:Vec<_>=(0..567).map(|i|if i%5==0 {min-4.}else{
            Vec2::new((i*173%806)as f32,(i*227%526)as f32)*0.1+min-6.
        }).collect();
        let mut items = Vec::new();
        for n in [0,pop.len(),52,1,0,pop.len()]{
            let sample=|p:&Vec2|(p.x<20.||p.x>=27.).then_some(*p);
            packed.rebuild(&pop[..n],sample);
            packed.gather(&mut items, |i| (i,pop[i]));
            chain.rebuild(&pop[..n],sample);
            for &p in pop.iter().step_by(3){
                for r in [0.,1.62,2.87,11.,128.]{
                    assert!(chain.around(p,r).eq(packed.around(p,r)));
                    assert!(packed.column_ranges(p, r).flatten().map(|i| items[i].0)
                        .eq(chain.around(p, r)));
                    assert!(packed.column_rows(&items,p,r).flatten().copied()
                        .eq(packed.around(p,r).map(|i| (i,pop[i]))));
                }
            }
        }
    }

    #[test]
    fn ranges_do_not_miss_border_or_rebuilt_points(){
        let mut grid=Neighbours::new(Vec2::splat(-5.),Vec2::new(11.,8.),1.6);
        let mut points:Vec<_>=(0..360).map(|i|Vec2::new((i*23%193) as f32*0.119,(i*99%207) as f32*0.12)-8.).collect();
        for _ in 0..3 {
            grid.rebuild(&points,|v|(v.x<=10.).then_some(*v));
            for &p in &points {
                let mut seen=vec![false;points.len()];
                for i in grid.around(p,1.4){
                    assert!(!seen[i] && points[i].x<=10.);
                    seen[i]=true;
                }
                for (i,&q) in points.iter().enumerate(){
                    if q.distance(p)<=1.4 && q.x<=10. {assert!(seen[i]);}
                }
            }
            points.drain(..75);
            points.reverse();
        }
    }

    #[test]
    fn subset_keeps_stable_distinct_indices(){
        let mut grid=Neighbours::new(Vec2::ZERO,Vec2::splat(8.),1.);
        let points=[Vec2::splat(2.);35];
        grid.rebuild(&points,|v| Some(*v));
        grid.subset(&points,&[0,32,7,32,0,7],|v| Some(*v));
        let mut ids:Vec<_>=grid.around(points[0],1.4).take(4).collect();
        ids.sort_unstable();
        assert_eq!(ids,[0,7,32]);
        grid.subset(&points,&[32,32],|_|None);
        assert_eq!(grid.around(points[0],1.4).count(),0);
    }

    /// Time only the broad phase. Index all points, then find overlaps
    /// for this tick's partition. No transforms, contacts, AI or drawing.
    #[test]
    #[ignore="manual throughput study, run on an idle machine"]
    fn thirty_thousand(){
        use std::{hint::black_box,time::Instant};
        let mut crowd:Vec<Vec2>=(0..30000usize).map(|i|{
            let a=(i.wrapping_mul(1789)&1023) as f32*0.00123;
            Vec2::new((i%200) as f32*1.13,(i/200) as f32*1.25)+Vec2::from_angle(a*5.)*0.125
        }).collect();
        let mut cells=Neighbours::new(Vec2::splat(-3.),Vec2::splat(236.),1.8);
        let mut samples=Vec::with_capacity(1024);
        for tick in 0..1048 {
            for p in &mut crowd{
                p.x+=if p.y>94.{0.0015}else{-0.0015};
            }
            let begin=Instant::now();
            cells.rebuild(&crowd,|v|Some(*v));
            let middle=begin.elapsed().as_nanos() as u64;
            let mut pairs=0;
            for i in (tick%6..crowd.len()).step_by(6){
                let p=crowd[i];
                for j in cells.around(p,1.72){
                    pairs+=usize::from(j!=i&&p.distance_squared(crowd[j])<1.72*1.72);
                }
            }
            black_box(pairs);
            let end=begin.elapsed().as_nanos() as u64;
            assert!(pairs>24000);
            if tick>=24 {samples.push((middle,end));}
        }
        samples.sort_unstable();
        let rebuild=samples[512].0;
        samples.sort_unstable_by_key(|q|q.1);
        eprintln!("30000 moving points. Median index {} us, index + 5000 radius queries {} us, p99 {} us",rebuild/1000,samples[512].1/1000,samples[1013].1/1000);
    }
}
