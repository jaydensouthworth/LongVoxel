//! Distance-parametrized paths and a sparse graph of connections in world XZ.
//! The links keep their centre lines in metres. Travel times, restrictions,
//! preferred surfaces and the choice of direction belong to the caller.
use anyhow::{ensure, Result};
use glam::DVec2;
use std::{cmp::Ordering, collections::BinaryHeap};

#[derive(Clone, Debug)]
pub struct Path {
    points: Vec<DVec2>,
    distances: Vec<f64>,
}

#[derive(Clone, Copy, Debug)]
pub struct Sample {
    pub at: DVec2,
    pub forward: DVec2,
    pub metres: f64,
}

impl Path {
    /// Duplicate adjacent points at joins are harmless. A single remaining
    /// point represents a stopped traveller and has a zero tangent.
    pub fn new(points: impl IntoIterator<Item = DVec2>) -> Result<Self> {
        let mut line = Self {
            points: Vec::new(),
            distances: Vec::new(),
        };
        let mut d = 0.;
        for p in points {
            ensure!(p.is_finite(), "non-finite path coordinate");
            if let Some(last) = line.points.last() {
                let next = d + last.distance(p);
                ensure!(next.is_finite(), "path length overflow");
                if next == d {
                    continue;
                }
                d = next;
            }
            line.points.push(p);
            line.distances.push(d);
        }
        ensure!(!line.points.is_empty(), "empty path");
        Ok(line)
    }

    pub fn points(&self) -> &[DVec2] {
        &self.points
    }
    pub fn distances(&self) -> &[f64] {
        &self.distances
    }
    pub fn metres(&self) -> f64 {
        *self.distances.last().unwrap()
    }

    /// At a bend choose the outgoing segment. At the end keep the arrival heading.
    pub fn at(&self, metres: f64) -> Sample {
        let metres = metres.max(0.).min(self.metres());
        if self.points.len() == 1 {
            return Sample {
                at: self.points[0],
                forward: DVec2::ZERO,
                metres,
            };
        }
        let hi = self
            .distances
            .partition_point(|d| *d <= metres)
            .min(self.points.len() - 1);
        let a = self.points[hi - 1];
        let b = self.points[hi];
        let t = (metres - self.distances[hi - 1]) / (self.distances[hi] - self.distances[hi - 1]);
        Sample {
            at: a.lerp(b, t),
            forward: (b - a).normalize(),
            metres,
        }
    }

    pub fn closest(&self, p: DVec2) -> Sample {
        let mut best = f64::INFINITY;
        let mut m = 0.;
        for (j, ab) in self.points.windows(2).enumerate() {
            let d = ab[1] - ab[0];
            let t = ((p - ab[0]).dot(d) / d.length_squared()).clamp(0., 1.);
            let e = p.distance_squared(ab[0] + t * d);
            if e < best {
                best = e;
                m = self.distances[j] + d.length() * t;
            }
        }
        self.at(m)
    }

    /// Include every intervening bend exactly once, in travel order.
    pub fn section(&self, from: f64, to: f64) -> Vec<DVec2> {
        let a = self.at(from);
        let b = self.at(to);
        if a.metres == b.metres {
            return vec![a.at];
        }
        let (low, high) = (a.metres.min(b.metres), a.metres.max(b.metres));
        let i = self.distances.partition_point(|&d| d <= low);
        let j = self.distances.partition_point(|&d| d < high);
        let mut points = Vec::with_capacity(j - i + 2);
        points.push(a.at);
        points.extend_from_slice(&self.points[i..j]);
        if a.metres > b.metres {
            points[1..].reverse();
        }
        points.push(b.at);
        points
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Node(pub usize);
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Edge(pub usize);

#[derive(Debug)]
pub struct Link<T> {
    pub from: Node,
    pub to: Node,
    pub path: Path,
    pub data: T,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Leg {
    pub edge: Edge,
    /// The link's local distance at the departure and arrival points.
    pub start: f64,
    pub end: f64,
}

#[derive(Clone, Debug)]
pub struct Journey {
    pub path: Path,
    pub legs: Vec<Leg>,
    pub cost: f64,
}

/// First step and total cost toward the nearest reachable destination.
/// A destination always points to itself and has no next edge.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Access {
    pub goal: Node,
    pub cost: f64,
    pub next: Option<Edge>,
}

pub struct Network<T> {
    junctions: Vec<(DVec2, Vec<Edge>)>,
    links: Vec<Link<T>>,
}

impl<T> Default for Network<T> {
    fn default() -> Self {
        Self {
            junctions: Vec::new(),
            links: Vec::new(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Candidate(f64, Node);
impl Eq for Candidate {}
impl Ord for Candidate {
    fn cmp(&self, r: &Self) -> Ordering {
        r.0.total_cmp(&self.0).then_with(|| r.1.cmp(&self.1))
    }
}
impl PartialOrd for Candidate {
    fn partial_cmp(&self, r: &Self) -> Option<Ordering> {
        Some(self.cmp(r))
    }
}

impl<T> Network<T> {
    pub fn node(&mut self, p: DVec2) -> Node {
        let id = Node(self.junctions.len());
        self.junctions.push((p, Vec::new()));
        id
    }
    pub fn position(&self, n: Node) -> DVec2 {
        self.junctions[n.0].0
    }
    pub fn nodes(&self) -> impl Iterator<Item = (Node, DVec2)> + '_ {
        self.junctions
            .iter()
            .enumerate()
            .map(|(i, n)| (Node(i), n.0))
    }
    pub fn links(&self) -> &[Link<T>] {
        &self.links
    }
    pub fn incident(&self, n: Node) -> &[Edge] {
        &self.junctions[n.0].1
    }
    pub fn connect(
        &mut self,
        from: Node,
        to: Node,
        bends: impl IntoIterator<Item = DVec2>,
        data: T,
    ) -> Result<Edge> {
        ensure!(
            from.0 < self.junctions.len() && to.0 < self.junctions.len(),
            "unknown route endpoint"
        );
        let path = Path::new(
            std::iter::once(self.position(from))
                .chain(bends)
                .chain([self.position(to)]),
        )?;
        ensure!(path.metres() > 0. && from != to, "degenerate connection");
        let e = Edge(self.links.len());
        self.links.push(Link {
            from,
            to,
            path,
            data,
        });
        self.junctions[from.0].1.push(e);
        self.junctions[to.0].1.push(e);
        Ok(e)
    }

    /// Price every node's trip to the cheapest reachable goal in one pass.
    /// Direction flags still describe travel toward the goal even though
    /// the search fans outward from the destinations. Useful for service
    /// areas or many travellers with the same objectives.
    pub fn nearest_goals(
        &self,
        goals: impl IntoIterator<Item = Node>,
        mut weigh: impl FnMut(&Link<T>, bool) -> Option<f64>,
    ) -> Result<Vec<Option<Access>>> {
        let mut reach = vec![None; self.junctions.len()];
        let mut queue = BinaryHeap::new();
        for goal in goals {
            ensure!(goal.0 < reach.len(), "unknown route goal");
            if reach[goal.0].is_none() {
                reach[goal.0] = Some(Access {
                    goal,
                    cost: 0.,
                    next: None,
                });
                queue.push(Candidate(0., goal));
            }
        }
        while let Some(Candidate(cost, node)) = queue.pop() {
            let latest = reach[node.0].unwrap();
            if cost > latest.cost {
                continue;
            }
            for &edge in self.incident(node) {
                let link = &self.links[edge.0];
                let toward = link.to == node;
                let from = if toward { link.from } else { link.to };
                let Some(price) = weigh(link, toward) else {
                    continue;
                };
                let total = cost + price;
                ensure!(
                    price >= 0. && total.is_finite(),
                    "invalid route cost at {edge:?}"
                );
                if reach[from.0].is_none_or(|prev| total < prev.cost) {
                    reach[from.0] = Some(Access {
                        goal: latest.goal,
                        cost: total,
                        next: Some(edge),
                    });
                    queue.push(Candidate(total, from));
                }
            }
        }
        Ok(reach)
    }

    /// Return the cheapest permissible path. The callback receives each link
    /// and true for its forward direction. None closes that direction only.
    /// Ties use stable junction and insertion order.
    pub fn route(
        &self,
        from: Node,
        to: Node,
        mut weigh: impl FnMut(&Link<T>, bool) -> Option<f64>,
    ) -> Result<Option<Journey>> {
        let n = self.junctions.len();
        ensure!(from.0 < n && to.0 < n, "unknown route endpoint");
        let mut cost = vec![f64::INFINITY; n];
        let mut via = vec![None; n];
        let mut queue = BinaryHeap::new();
        cost[from.0] = 0.;
        queue.push(Candidate(0., from));
        while let Some(Candidate(c, node)) = queue.pop() {
            if c > cost[node.0] {
                continue;
            }
            if node == to {
                break;
            }
            for &edge in self.incident(node) {
                let link = &self.links[edge.0];
                let forward = link.from == node;
                let next = if forward { link.to } else { link.from };
                let Some(weight) = weigh(link, forward) else {
                    continue;
                };
                let total = c + weight;
                ensure!(
                    weight >= 0. && total.is_finite(),
                    "invalid route cost at {edge:?}"
                );
                if total < cost[next.0] {
                    cost[next.0] = total;
                    via[next.0] = Some((node, edge, forward));
                    queue.push(Candidate(total, next));
                }
            }
        }
        if cost[to.0].is_infinite() {
            return Ok(None);
        }
        let mut here = to;
        let mut legs = Vec::new();
        while let Some((last, edge, forward)) = via[here.0] {
            let m = self.links[edge.0].path.metres();
            let (start, end) = if forward { (0., m) } else { (m, 0.) };
            legs.push(Leg { edge, start, end });
            here = last;
        }
        legs.reverse();
        let points = std::iter::once(self.position(from)).chain(
            legs.iter()
                .flat_map(|l| self.links[l.edge.0].path.section(l.start, l.end)),
        );
        Ok(Some(Journey {
            path: Path::new(points)?,
            cost: cost[to.0],
            legs,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::dvec2;
    #[test]
    fn reverse_a_subpath_without_cutting_corners() -> Result<()> {
        let corner = dvec2(1_000_000., -18.);
        let line = Path::new([
            corner - DVec2::X * 10.,
            corner,
            corner,
            corner + DVec2::Y * 5.,
        ])?;
        assert_eq!(line.metres(), 15.);
        assert_eq!(line.at(10.).forward, DVec2::Y);
        assert_eq!(line.closest(corner + dvec2(1., 3.)).metres, 13.);
        assert_eq!(
            line.section(99., 8.),
            [corner + DVec2::Y * 5., corner, corner - DVec2::X * 2.]
        );
        assert_eq!(line.section(-2., 10.), [corner - DVec2::X * 10., corner]);
        assert_eq!(line.section(10., 10.), [corner]);
        assert!(Path::new([DVec2::NAN]).is_err());
        Ok(())
    }

    #[test]
    fn goal_fields_respect_one_way_travel_and_disconnected_nodes() -> Result<()> {
        let mut g = Network::default();
        let [a, b, c, d, e] = std::array::from_fn(|i| g.node(dvec2(i as f64, 0.)));
        g.connect(a, b, [], 2.)?;
        let shortcut = g.connect(b, c, [], 1.)?;
        g.connect(c, d, [], 0.)?;
        g.connect(e, b, [], 1.)?;
        let weight = |link: &Link<f64>, forward: bool| {
            if link.from == e && forward {
                None
            } else {
                Some(link.data)
            }
        };
        let field = g.nearest_goals([d, a, d], weight)?;
        assert_eq!(
            field[b.0],
            Some(Access {
                goal: d,
                cost: 1.,
                next: Some(shortcut)
            })
        );
        assert_eq!(field[e.0], None);
        for (node, _) in g.nodes() {
            let best = [a, d]
                .into_iter()
                .filter_map(|goal| g.route(node, goal, weight).unwrap().map(|j| j.cost))
                .min_by(f64::total_cmp);
            assert_eq!(field[node.0].map(|r| r.cost), best);
        }
        assert!(g.nearest_goals([Node(90)], weight).is_err());
        assert!(g.nearest_goals([a], |_, _| Some(-1.)).is_err());
        Ok(())
    }

    #[test]
    fn connections_preserve_geometry_and_change_without_rebuilding_the_network() -> Result<()> {
        let mut g = Network::default();
        let a = g.node(DVec2::ZERO);
        let b = g.node(DVec2::Y);
        let c = g.node(DVec2::X);
        g.connect(a, b, [dvec2(-1., 0.)], false)?;
        g.connect(c, b, [], false)?;
        let fast = g.connect(a, c, [], true)?;
        let direct = g.route(a, c, |e, _| Some(e.path.metres()))?.unwrap();
        assert_eq!(direct.legs[0].edge, fast);
        let detour = g
            .route(c, a, |e, fwd| (!e.data || fwd).then(|| e.path.metres()))?
            .unwrap();
        assert_eq!(
            detour.path.points(),
            [DVec2::X, DVec2::Y, dvec2(-1., 0.), DVec2::ZERO]
        );
        assert!((detour.path.metres() - detour.cost).abs() < 1e-12);
        assert!(g.route(a, b, |_, _| None)?.is_none());
        assert!(g.route(a, b, |_, _| Some(-1.)).is_err());
        assert_eq!(g.route(a, a, |_, _| None)?.unwrap().path.metres(), 0.);
        Ok(())
    }
}
