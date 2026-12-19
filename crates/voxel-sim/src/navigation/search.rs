//! Incremental A* over an implicit graph. The caller supplies the
//! neighbours, a key for dominance, and the heuristic. A vehicle can,
//! for example, keep exact continuous poses while binning by position
//! and heading. Reading the current branch never consumes the frontier.

use std::{cmp::Ordering, collections::{BinaryHeap,HashMap}, hash::Hash};

struct Entry {
    estimate: f64,
    remaining: f64,
    node: usize,
}

impl PartialEq for Entry {
    fn eq(&self, other:&Self) -> bool {self.cmp(other)==Ordering::Equal}
}

impl Eq for Entry {}

impl PartialOrd for Entry {
    fn partial_cmp(&self, other:&Self)->Option<Ordering> {Some(self.cmp(other))}
}

impl Ord for Entry {
    fn cmp(&self, other:&Self)->Ordering {
        other.estimate.total_cmp(&self.estimate)
            .then_with(||other.remaining.total_cmp(&self.remaining))
            .then_with(||other.node.cmp(&self.node))
    }
}

struct Label<K,S> {
    key: K,
    state: S,
    parent: Option<usize>,
    cost: f64,
}

/// Search scratch reusable across requests. State and parent links are
/// immutable even if a later expansion finds a cheaper path to a key.
pub struct Frontier<K,S> {
    best: HashMap<K,usize>,
    open: BinaryHeap<Entry>,
    labels: Vec<Label<K,S>>,
    current: Option<usize>,
}

impl<K,S> Default for Frontier<K,S> {
    fn default()->Self {
        Self{best:HashMap::new(),open:BinaryHeap::new(),labels:Vec::new(),current:None}
    }
}

impl<K:Copy+Eq+Hash,S:Copy> Frontier<K,S>{
    /// Start a new search. The first expansion returns this position.
    pub fn begin(&mut self,key:K,state:S) {
        self.open.clear();
        self.labels.clear();
        self.best.clear();
        self.current=None;
        self.offer(key,state,0.,0.);
    }

    /// Expand one position and return its exact state and cost so far.
    /// Call `offer` for each usable neighbour before expanding again.
    pub fn expand(&mut self)->Option<(S,f64)> {
        while let Some(Entry{node,..})=self.open.pop() {
            let label=&self.labels[node];
            if self.best.get(&label.key)==Some(&node) {
                self.current=Some(node);
                return Some((label.state,label.cost))
            }
        }
        None
    }

    /// Propose a transition from the current position, retaining just
    /// the cheapest arrival at this key. Costs are finite and nonnegative.
    /// For optimal A* use a lower bound on the cost to go.
    pub fn offer(&mut self,key:K,state:S,step:f64,remaining:f64)->bool {
        let cost=self.current.map_or(0.,|p|self.labels[p].cost)+step;
        let estimate=cost+remaining;
        if !(step>=0. && remaining>=0. && estimate.is_finite()) {return false}
        let node=self.labels.len();
        let old=self.best.entry(key).or_insert(node);
        if *old<node && self.labels[*old].cost<=cost {return false}
        *old=node;
        self.labels.push(Label{key,state,parent:self.current,cost});
        self.open.push(Entry{estimate,remaining,node});
        true
    }

    /// The latest expansion, back to the start. Useful for reconstructing
    /// a solution or showing the best partial path reached so far.
    pub fn backtrack(&self)->impl Iterator<Item=S> + '_ {
        std::iter::successors(self.current,|i|self.labels[*i].parent)
            .map(|i|self.labels[i].state)
    }
}

#[cfg(test)]
mod tests{
    use super::*;

    #[test]
    fn improving_an_arrival_keeps_previous_descendants_consistent(){
        let mut search=Frontier::default();
        search.begin(0,"origin");
        assert_eq!(search.expand(),Some(("origin",0.)));
        search.offer(1,"direct",7.,0.);
        search.offer(2,"bypass",2.,6.);
        assert_eq!(search.expand(),Some(("direct",7.)));
        search.offer(3,"first goal",3.,0.);
        assert_eq!(search.expand(),Some(("bypass",2.)));
        assert!(search.offer(1,"cheaper",2.,0.));
        assert_eq!(search.expand(),Some(("cheaper",4.)));
        assert_eq!(search.expand(),Some(("first goal",10.)));
        assert_eq!(search.backtrack().collect::<Vec<_>>(),["first goal","direct","origin"]);
        assert!(search.expand().is_none());
    }

    #[test]
    fn ties_are_stable_replaced_labels_are_skipped_and_requests_reset(){
        let mut search=Frontier::default();
        search.begin(0,0);
        assert_eq!(search.expand(),Some((0,0.)));
        assert!(search.offer(1,10,6.,1.));
        assert!(search.offer(1,11,1.,1.));
        assert!(search.offer(2,20,1.,1.));
        assert!(!search.offer(2,21,1.,1.));
        assert!(!search.offer(3,30,f64::NAN,0.));
        assert!(!search.offer(3,30,-1.,0.));
        assert_eq!(search.expand(),Some((11,1.)));
        assert_eq!(search.expand(),Some((20,1.)));
        assert!(search.expand().is_none());
        search.begin(1,12);
        assert_eq!(search.expand(),Some((12,0.)));
        assert_eq!(search.backtrack().collect::<Vec<_>>(),[12]);
    }
}
