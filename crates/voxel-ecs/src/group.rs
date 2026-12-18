//! Kinds of component the world keeps packed in one order, to be taken
//! as slices that match row for row.
//!
//! A [query](crate::query) looks each entity up in every kind it names.
//! That is the right tool nearly always. A loop that runs over the same
//! few kinds for every entity many times a second (a crowd's movers:
//! who they are, how they carry themselves, where their feet are) wants
//! more: the components lying side by side in memory, row `i` of each
//! the same entity, so that it can take three slices and index them.
//! A game got that by moving rows itself with
//! [`Storage::swap_slots`](crate::ecs::Storage::swap_slots) whenever
//! anybody came or went, and by mending every index it had kept. A
//! group is the world doing it:
//!
//! ```
//! use voxel_ecs::ecs::World;
//!
//! struct Place(f32);
//! struct Speed(f32);
//!
//! let mut world = World::new();
//! world.group::<(Place, Speed)>();
//! let post = world.spawn((Place(9.),));
//! let walker = world.spawn((Place(0.), Speed(2.)));
//! let runner = world.spawn((Place(1.), Speed(5.)));
//!
//! {
//!     let mut rows = world.rows::<(&mut Place, &Speed)>();
//!     assert_eq!(rows.len(), 2);
//!     let (places, speeds) = rows.slices();
//!     for (place, speed) in places.iter_mut().zip(speeds) {
//!         place.0 += speed.0;
//!     }
//! }
//! assert_eq!(world.get::<Place>(walker).unwrap().0, 2.);
//! assert_eq!(world.get::<Place>(runner).unwrap().0, 6.);
//! assert_eq!(world.get::<Place>(post).unwrap().0, 9.);
//!
//! // Whoever stops having every kind leaves the rows, and the world
//! // closes them up.
//! world.remove::<Speed>(walker);
//! assert_eq!(world.group_len::<(Place, Speed)>(), 1);
//! ```
//!
//! For a group of kinds with `n` members, the world holds to two things:
//! the first `n` rows of each kind are the same entities in the same
//! order, and an entity has every kind exactly when its rows are among
//! those. The rows after the first `n` belong to entities that lack one
//! of the kinds, in no order that matches.
//!
//! A kind belongs to one group, or to groups that lie one inside the
//! next: `(A, B)` and `(A, B, C)` can both be kept, and then those who
//! have all three lie first in each kind, those who have `A` and `B`
//! and no `C` after them in `A` and `B`, and the rest after that. Three
//! tiers of a crowd are that: everybody who acts, those of them who are
//! out of doors, those of them who are walking. Groups that share a
//! kind and are not one inside the other cannot both be kept (their
//! orders would contradict), and asking stops the program.
//!
//! What comes and goes must go
//! through the world for a grouped kind ([`World::insert`],
//! [`World::remove`], despawning, or any of them put off): the ways
//! that move one storage alone stop the program for such a kind.

use crate::ecs::{Entity, World};
use crate::query::{named_once, QueryData};
use std::any::TypeId;

/// One set of kinds kept packed together.
pub(crate) struct Group {
    kinds: [TypeId; 6],
    names: [&'static str; 6],
    count: usize,
    /// How many entities have every kind: their rows come first.
    len: usize,
}

impl Group {
    fn kinds(&self) -> &[TypeId] {
        &self.kinds[..self.count]
    }
}

/// The kinds a group keeps: a tuple of two to six different component
/// types.
pub trait Kinds {
    #[doc(hidden)]
    fn register(world: &mut World) -> Vec<(TypeId, &'static str)>;
    #[doc(hidden)]
    fn named() -> Vec<(TypeId, &'static str)>;
}

macro_rules! tuple_kinds {
    ($($t:ident),+) => {
        impl<$($t: Send + 'static),+> Kinds for ($($t,)+) {
            fn register(world: &mut World) -> Vec<(TypeId, &'static str)> {
                $(world.register::<$t>();)+
                Self::named()
            }

            fn named() -> Vec<(TypeId, &'static str)> {
                vec![$((TypeId::of::<$t>(), std::any::type_name::<$t>())),+]
            }
        }
    };
}
tuple_kinds!(A, B);
tuple_kinds!(A, B, C);
tuple_kinds!(A, B, C, D);
tuple_kinds!(A, B, C, D, E);
tuple_kinds!(A, B, C, D, E, F);

impl World {
    /// Keep the storages of these kinds packed together. Every entity
    /// that has all of them lies first in each storage, in the same
    /// order in each, so row `i` of each is the same entity. The world
    /// keeps this up by itself on `insert`, `remove`, `spawn` and
    /// `despawn`, including those put off with `later`.
    ///
    /// Call it at any time. Storages that already hold data are packed
    /// on the spot, in the order the entities lay in the first kind
    /// named, which moves rows as any structural change does. Asking
    /// again for the same kinds does nothing. A kind belongs to one
    /// group or to groups nested one inside the next (every kind of the
    /// one among the kinds of the other): naming a kind that a group
    /// neither inside nor around this one keeps, or one kind twice,
    /// stops the program, saying which.
    pub fn group<G: Kinds>(&mut self) {
        let named = G::register(self);
        let same = |g: &Group| {
            g.count == named.len() && named.iter().all(|(kind, _)| g.kinds().contains(kind))
        };
        if self.groups.iter().any(same) {
            return;
        }
        for (i, (kind, name)) in named.iter().enumerate() {
            assert!(
                named[..i].iter().all(|(other, _)| other != kind),
                "a group names {name} twice"
            );
            for owner in self.groups.iter().filter(|g| g.kinds().contains(kind)) {
                let inside = owner.kinds().iter().all(|k| named.iter().any(|(n, _)| n == k));
                let around = named.iter().all(|(n, _)| owner.kinds().contains(n));
                assert!(
                    inside || around,
                    "{name} is already kept packed by the group of {}, which is neither inside this one nor around it",
                    owner.names[..owner.count].join(", ")
                );
            }
        }
        // Those of the nearest group inside this one are members of this
        // one too, and lie first already, in one order in every kind
        // this one keeps.
        let inner = self
            .groups
            .iter()
            .filter(|g| g.count > named.len() && named.iter().all(|(n, _)| g.kinds().contains(n)))
            .min_by_key(|g| g.count)
            .map_or(0, |g| g.len);
        let mut group = Group {
            kinds: [TypeId::of::<()>(); 6],
            names: [""; 6],
            count: named.len(),
            len: inner,
        };
        for (i, (kind, name)) in named.iter().enumerate() {
            group.kinds[i] = *kind;
            group.names[i] = name;
            self.storages.get_mut(kind).unwrap().get_mut().set_grouped();
        }
        let at = self.groups.len();
        self.groups.push(group);
        // Whoever has them all already, in the order they lie in the
        // first kind. (A row brought forward changes places with one
        // nearer the front that has been looked at and is not a member,
        // so the walk goes on from where it is.)
        let first = named[0].0;
        let mut row = inner;
        while row < self.storages.get_mut(&first).unwrap().get_mut().count() {
            let e = self.storages.get_mut(&first).unwrap().get_mut().owner(row);
            self.join_group(at, e);
            row += 1;
        }
    }

    /// How many entities have every kind of the group. Stops the
    /// program if there is no such group.
    pub fn group_len<G: Kinds>(&self) -> usize {
        let named = G::named();
        self.groups
            .iter()
            .find(|g| g.count == named.len() && named.iter().all(|(kind, _)| g.kinds().contains(kind)))
            .unwrap_or_else(|| panic!("no group keeps {} packed together", list(&named)))
            .len
    }

    /// Hold some or all of one group's storages, each to read (`&T`) or
    /// to change (`&mut T`), for use as slices that match row for row.
    /// Where groups are nested, the rows are those of the widest group
    /// that keeps every kind named (the one with the most members);
    /// [`Self::rows_of`] names the group. Stops the program if no one
    /// group keeps every kind named, and under the same rules as
    /// [`Self::query`] for kinds held elsewhere or named twice.
    pub fn rows<P: QueryData>(&self) -> Rows<'_, P> {
        let mut kinds = Vec::new();
        P::kinds(&mut kinds);
        named_once(&kinds, "a group's rows");
        let group = self
            .groups
            .iter()
            .filter(|g| kinds.iter().all(|(kind, _, _)| g.kinds().contains(kind)))
            .min_by_key(|g| g.count)
            .unwrap_or_else(|| {
                let named: Vec<_> = kinds.iter().map(|k| (k.0, k.2)).collect();
                panic!("{} are not kept packed together by one group", list(&named))
            });
        let guards = P::hold(self).expect("a grouped kind is registered");
        Rows { guards, len: group.len }
    }

    /// As [`Self::rows`], of the group `G` exactly: the kinds held (`P`)
    /// are some or all of its kinds, and the rows are its members. For
    /// a group inside another, whose kinds the other keeps too.
    pub fn rows_of<G: Kinds, P: QueryData>(&self) -> Rows<'_, P> {
        let named = G::named();
        let group = self
            .groups
            .iter()
            .find(|g| g.count == named.len() && named.iter().all(|(kind, _)| g.kinds().contains(kind)))
            .unwrap_or_else(|| panic!("no group keeps {} packed together", list(&named)));
        let mut kinds = Vec::new();
        P::kinds(&mut kinds);
        named_once(&kinds, "a group's rows");
        for (kind, _, name) in &kinds {
            assert!(
                group.kinds().contains(kind),
                "{name} is not one of the kinds of the group of {}",
                list(&named)
            );
        }
        let guards = P::hold(self).expect("a grouped kind is registered");
        Rows { guards, len: group.len }
    }

    /// The groups a kind is kept in, by how many kinds each keeps: the
    /// one around the others first, when `outer_first`.
    fn groups_of(&self, kind: TypeId, outer_first: bool) -> impl Iterator<Item = usize> + use<> {
        let mut found: Vec<(usize, usize)> = self
            .groups
            .iter()
            .enumerate()
            .filter(|(_, g)| g.kinds().contains(&kind))
            .map(|(i, g)| (g.count, i))
            .collect();
        found.sort_unstable();
        if !outer_first {
            found.reverse();
        }
        found.into_iter().map(|(_, i)| i)
    }

    /// An entity has been given a component of a grouped kind it did
    /// not have: bring it into the rows of each group it now has every
    /// kind of, the outermost first (a member of an inner group lies
    /// among the members of the one around it).
    pub(crate) fn join(&mut self, kind: TypeId, e: Entity) {
        for group in self.groups_of(kind, true) {
            self.join_group(group, e);
        }
    }

    fn join_group(&mut self, group: usize, e: Entity) {
        let Group { kinds, count, len, .. } = self.groups[group];
        for kind in &kinds[..count] {
            match self.storages.get_mut(kind).unwrap().get_mut().row(e) {
                // (lacks one, or is among the rows already)
                None => return,
                Some(row) if row < len => return,
                Some(_) => {}
            }
        }
        for kind in &kinds[..count] {
            let storage = self.storages.get_mut(kind).unwrap().get_mut();
            let row = storage.row(e).unwrap();
            storage.swap(row, len);
        }
        self.groups[group].len = len + 1;
    }

    /// An entity is about to lose a component of a grouped kind: take
    /// it out of the rows, if it is among them, before the component
    /// goes.
    pub(crate) fn leave(&mut self, kind: TypeId, e: Entity) {
        // (the innermost first: it leaves the rows of the one around it
        // from among those who are in that one alone)
        for group in self.groups_of(kind, false) {
            self.leave_group(group, e);
        }
    }

    /// An entity is about to go altogether: out of every group, each
    /// chain from the inside.
    pub(crate) fn leave_all(&mut self, e: Entity) {
        let mut order: Vec<(usize, usize)> =
            self.groups.iter().enumerate().map(|(i, g)| (g.count, i)).collect();
        order.sort_unstable_by(|a, b| b.cmp(a));
        for (_, group) in order {
            self.leave_group(group, e);
        }
    }

    pub(crate) fn leave_group(&mut self, group: usize, e: Entity) {
        let Group { kinds, count, len, .. } = self.groups[group];
        let among = self.storages.get_mut(&kinds[0]).unwrap().get_mut().row(e);
        if among.is_none_or(|row| row >= len) {
            return;
        }
        // Its row changes places with the last of the group's in every
        // kind, and the group is one shorter.
        for kind in &kinds[..count] {
            let storage = self.storages.get_mut(kind).unwrap().get_mut();
            let row = storage.row(e).unwrap();
            storage.swap(row, len - 1);
        }
        self.groups[group].len = len - 1;
    }
}

fn list(named: &[(TypeId, &'static str)]) -> String {
    named.iter().map(|(_, name)| *name).collect::<Vec<_>>().join(", ")
}

/// Storages of one group, held together: what [`World::rows`] gives.
/// Nothing can come into the group or leave it while this lives.
pub struct Rows<'w, P: QueryData> {
    guards: P::Guards<'w>,
    len: usize,
}

impl<P: QueryData> Rows<'_, P> {
    /// How many rows the group has.
    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// The entity of each row.
    pub fn entities(&self) -> &[Entity] {
        &P::first_owners(&self.guards)[..self.len]
    }

    /// The row of an entity, if it is in the group.
    pub fn slot(&self, e: Entity) -> Option<usize> {
        P::slots(&self.guards, e).map(|slots| slots[0]).filter(|&row| row < self.len)
    }

    /// One slice for each kind named, all of length [`Self::len`].
    /// Index `i` of each is the same entity.
    pub fn slices(&mut self) -> P::Slices<'_> {
        P::slices(&mut self.guards, self.len)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, PartialEq, Clone, Copy)]
    struct A(u32);
    #[derive(Debug, PartialEq, Clone, Copy)]
    struct B(u32);
    #[derive(Debug, PartialEq, Clone, Copy)]
    struct C(u32);
    #[derive(Debug, PartialEq, Clone, Copy)]
    struct D(u32);
    struct Mark;

    /// What the world holds to, read from outside: the first rows of
    /// each kind are one entity each, and they are exactly those who
    /// have all the kinds.
    fn check(world: &mut World, model: &[(Entity, [Option<u32>; 4])], step: u32) {
        let n = world.group_len::<(A, B, C)>();
        let want = model.iter().filter(|(_, has)| has[..3].iter().all(Option::is_some)).count();
        assert_eq!(n, want, "after {step} steps");
        {
            let (a, b, c) = (world.read::<A>(), world.read::<B>(), world.read::<C>());
            assert_eq!(&a.entities()[..n], &b.entities()[..n], "after {step} steps");
            assert_eq!(&a.entities()[..n], &c.entities()[..n], "after {step} steps");
            // Nobody past the group's rows has all three.
            for &e in &a.entities()[n..] {
                assert!(!(b.contains(e) && c.contains(e)), "after {step} steps");
            }
            assert_eq!(a.len(), model.iter().filter(|(_, has)| has[0].is_some()).count());
            assert_eq!(b.len(), model.iter().filter(|(_, has)| has[1].is_some()).count());
            assert_eq!(c.len(), model.iter().filter(|(_, has)| has[2].is_some()).count());
        }
        let mut rows = world.rows::<(&A, &mut B, &C)>();
        assert_eq!(rows.len(), n);
        let entities = rows.entities().to_vec();
        let (a, b, c) = rows.slices();
        assert_eq!((a.len(), b.len(), c.len()), (n, n, n));
        for (i, e) in entities.iter().enumerate() {
            let (_, has) = model.iter().find(|(m, _)| m == e).expect("a row is somebody's");
            assert_eq!(
                [Some(a[i].0), Some(b[i].0), Some(c[i].0)],
                has[..3],
                "row {i} after {step} steps"
            );
        }
        drop(rows);
        for (e, has) in model {
            assert_eq!(world.get::<A>(*e).map(|v| v.0), has[0]);
            assert_eq!(world.get::<B>(*e).map(|v| v.0), has[1]);
            assert_eq!(world.get::<C>(*e).map(|v| v.0), has[2]);
            assert_eq!(world.get::<D>(*e).map(|v| v.0), has[3]);
        }
    }

    #[test]
    fn a_groups_rows_stay_one_entity_each_through_random_change() {
        for (seed, late) in [(0x2545_f491_4f6c_dd1du64, false), (0x9e37_79b9_7f4a_7c15, true), (7, false)] {
            let mut world = World::new();
            world.register::<D>();
            // (grouped from the start, or once the storages are full)
            if !late {
                world.group::<(A, B, C)>();
            }
            let mut model: Vec<(Entity, [Option<u32>; 4])> = Vec::new();
            let mut most = 0;
            let mut state = seed;
            let mut next = move || {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                state
            };
            for step in 0..4000u32 {
                if late && step == 900 {
                    world.group::<(A, B, C)>();
                }
                let r = next();
                let pick = (r >> 8) as usize;
                let which = ((r >> 40) % 4) as usize;
                // (three come for every one or two that go, so that the
                // group fills)
                match r % 10 {
                    0..=2 => {
                        let e = world.spawn((Mark,));
                        let mut has = [None; 4];
                        // (some with everything at once)
                        if r & (1 << 20) != 0 {
                            world.insert(e, A(step));
                            world.insert(e, B(step + 1));
                            world.insert(e, C(step + 2));
                            has = [Some(step), Some(step + 1), Some(step + 2), None];
                        }
                        model.push((e, has));
                    }
                    3 if !model.is_empty() => {
                        let (e, _) = model.swap_remove(pick % model.len());
                        assert!(world.despawn(e));
                    }
                    4..=6 if !model.is_empty() => {
                        let at = pick % model.len();
                        let (e, has) = &mut model[at];
                        match which {
                            0 => world.insert(*e, A(step)),
                            1 => world.insert(*e, B(step)),
                            2 => world.insert(*e, C(step)),
                            _ => world.insert(*e, D(step)),
                        }
                        has[which] = Some(step);
                    }
                    7 if !model.is_empty() => {
                        let at = pick % model.len();
                        let (e, has) = &mut model[at];
                        let had = match which {
                            0 => world.remove::<A>(*e).map(|v| v.0),
                            1 => world.remove::<B>(*e).map(|v| v.0),
                            2 => world.remove::<C>(*e).map(|v| v.0),
                            _ => world.remove::<D>(*e).map(|v| v.0),
                        };
                        assert_eq!(had, has[which]);
                        has[which] = None;
                    }
                    8 if !model.is_empty() && r & (1 << 21) != 0 => {
                        // put off while the rows are held, done after
                        let (e, _) = model.swap_remove(pick % model.len());
                        if late && step < 900 {
                            world.despawn_later(e);
                        } else {
                            let rows = world.rows::<(&A, &B)>();
                            world.despawn_later(e);
                            drop(rows);
                        }
                        world.apply_deferred();
                    }
                    _ => {}
                }
                if (!late || step >= 900) && step % 23 == 0 {
                    check(&mut world, &model, step);
                    most = most.max(world.group_len::<(A, B, C)>());
                }
            }
            check(&mut world, &model, 4000);
            // (the run is of a group with people in it)
            assert!(most > 20, "the group never held more than {most}");
        }
    }

    /// Two groups, one inside the other, through the same kind of run:
    /// (A, B) around (A, B, C), asked for in either order and before or
    /// after the storages fill.
    #[test]
    fn a_group_inside_another_is_packed_first() {
        for (seed, order) in [(0x2545_f491_4f6c_dd1du64, 0), (0x9e37_79b9_7f4a_7c15, 1), (11, 2), (5, 3)] {
            let mut world = World::new();
            let register = |world: &mut World, step: u32| match (order, step) {
                (0, 0) => {
                    world.group::<(A, B)>();
                    world.group::<(A, B, C)>();
                }
                (1, 0) => {
                    world.group::<(C, A, B)>();
                    world.group::<(B, A)>();
                }
                (2, 0) => world.group::<(A, B)>(),
                (2, 700) => world.group::<(A, B, C)>(),
                (3, 0) => world.group::<(A, B, C)>(),
                (3, 700) => world.group::<(A, B)>(),
                _ => {}
            };
            let mut model: Vec<(Entity, [Option<u32>; 3])> = Vec::new();
            let (mut most_in, mut most_out) = (0, 0);
            let mut state = seed;
            let mut next = move || {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                state
            };
            for step in 0..4000u32 {
                register(&mut world, step);
                let r = next();
                let pick = (r >> 8) as usize;
                let which = ((r >> 40) % 3) as usize;
                match r % 10 {
                    0..=2 => {
                        let e = world.spawn((Mark,));
                        model.push((e, [None; 3]));
                    }
                    3 if !model.is_empty() => {
                        let (e, _) = model.swap_remove(pick % model.len());
                        assert!(world.despawn(e));
                    }
                    4..=7 if !model.is_empty() => {
                        let at = pick % model.len();
                        let (e, has) = &mut model[at];
                        match which {
                            0 => world.insert(*e, A(step)),
                            1 => world.insert(*e, B(step)),
                            _ => world.insert(*e, C(step)),
                        }
                        has[which] = Some(step);
                    }
                    8 if !model.is_empty() => {
                        let at = pick % model.len();
                        let (e, has) = &mut model[at];
                        match which {
                            0 => drop(world.remove::<A>(*e)),
                            1 => drop(world.remove::<B>(*e)),
                            _ => drop(world.remove::<C>(*e)),
                        }
                        has[which] = None;
                    }
                    _ => {}
                }
                if step < 700 || step % 19 != 0 {
                    continue;
                }
                let inner = world.group_len::<(A, B, C)>();
                let outer = world.group_len::<(A, B)>();
                let all = |has: &[Option<u32>; 3], n: usize| has[..n].iter().all(Option::is_some);
                assert_eq!(inner, model.iter().filter(|(_, has)| all(has, 3)).count(), "after {step} steps");
                assert_eq!(outer, model.iter().filter(|(_, has)| all(has, 2)).count(), "after {step} steps");
                (most_in, most_out) = (most_in.max(inner), most_out.max(outer));
                {
                    let (a, b, c) = (world.read::<A>(), world.read::<B>(), world.read::<C>());
                    assert_eq!(&a.entities()[..outer], &b.entities()[..outer], "after {step} steps");
                    assert_eq!(&a.entities()[..inner], &c.entities()[..inner], "after {step} steps");
                    // Those with all three first, then those with two.
                    for (row, &e) in a.entities().iter().enumerate() {
                        let has = model.iter().find(|(m, _)| *m == e).unwrap().1;
                        assert_eq!(row < inner, all(&has, 3), "row {row} after {step} steps");
                        assert_eq!(row < outer, all(&has, 2), "row {row} after {step} steps");
                    }
                    for &e in &c.entities()[inner..] {
                        assert!(!(a.contains(e) && b.contains(e)), "after {step} steps");
                    }
                }
                // The widest group that keeps the kinds named, and the
                // one named.
                let mut wide = world.rows::<(&A, &B)>();
                assert_eq!(wide.len(), outer);
                let entities = wide.entities().to_vec();
                let (a, b) = wide.slices();
                for (i, e) in entities.iter().enumerate() {
                    let has = model.iter().find(|(m, _)| m == e).unwrap().1;
                    assert_eq!([Some(a[i].0), Some(b[i].0)], has[..2], "row {i} after {step} steps");
                }
                drop(wide);
                let mut narrow = world.rows_of::<(A, B, C), (&mut A, &C)>();
                assert_eq!(narrow.len(), inner);
                let entities = narrow.entities().to_vec();
                let (a, c) = narrow.slices();
                for (i, e) in entities.iter().enumerate() {
                    let has = model.iter().find(|(m, _)| m == e).unwrap().1;
                    assert_eq!([Some(a[i].0), Some(c[i].0)], [has[0], has[2]], "row {i} after {step} steps");
                }
            }
            assert!(most_in > 20 && most_out > most_in, "{most_in} and {most_out} at most");
        }
    }

    #[test]
    #[should_panic(expected = "neither inside this one nor around it")]
    fn groups_that_share_a_kind_lie_one_inside_the_other() {
        let mut world = World::new();
        world.group::<(A, B)>();
        world.group::<(B, C)>();
    }

    #[test]
    #[should_panic(expected = "is not one of the kinds of the group")]
    fn the_rows_of_a_group_are_of_its_own_kinds() {
        let mut world = World::new();
        world.group::<(A, B)>();
        world.group::<(A, B, C)>();
        world.rows_of::<(A, B), (&A, &C)>();
    }

    #[test]
    fn a_group_packs_what_was_already_there() {
        let mut world = World::new();
        let mut both = Vec::new();
        for n in 0..30u32 {
            let e = world.spawn((Mark,));
            if n % 2 == 0 {
                world.insert(e, A(n));
            }
            if n % 3 == 0 {
                world.insert(e, B(n));
            }
            if n % 6 == 0 {
                both.push(e);
            }
        }
        world.group::<(A, B)>();
        assert_eq!(world.group_len::<(A, B)>(), both.len());
        // (in the order they lay in the first kind named, and the same
        // set of kinds asked for again changes nothing)
        world.group::<(B, A)>();
        let mut rows = world.rows::<(&A, &B)>();
        assert_eq!(rows.entities(), &both[..]);
        let (a, b) = rows.slices();
        assert!(a.iter().zip(b).all(|(a, b)| a.0 == b.0 && a.0 % 6 == 0));
        assert_eq!(rows.slot(both[2]), Some(2));
    }

    #[test]
    fn replacing_a_component_moves_nobody() {
        let mut world = World::new();
        world.group::<(A, B)>();
        let made: Vec<Entity> = (0..5).map(|n| world.spawn((A(n), B(n)))).collect();
        world.insert(made[1], A(50));
        assert_eq!(world.write::<B>().insert(made[3], B(70)), Some(B(3)));
        let rows = world.rows::<(&A, &B)>();
        assert_eq!(rows.entities(), &made[..]);
        drop(rows);
        assert_eq!(*world.get::<A>(made[1]).unwrap(), A(50));
        assert_eq!(*world.get::<B>(made[3]).unwrap(), B(70));
    }

    #[test]
    fn two_readers_of_a_group_may_hold_it_at_once() {
        let mut world = World::new();
        world.group::<(A, B)>();
        world.spawn((A(1), B(2)));
        let one = world.rows::<(&A, &B)>();
        let two = world.rows::<(&B,)>();
        assert_eq!((one.len(), two.len()), (1, 1));
    }

    #[test]
    #[should_panic(expected = "is already held")]
    fn a_groups_rows_are_not_taken_while_one_of_its_kinds_is_held() {
        let mut world = World::new();
        world.group::<(A, B)>();
        let _held = world.read::<A>();
        world.rows::<(&mut A, &B)>();
    }

    #[test]
    #[should_panic(expected = "twice")]
    fn a_groups_rows_do_not_name_a_kind_twice_to_write() {
        let mut world = World::new();
        world.group::<(A, B)>();
        world.rows::<(&mut A, &A)>();
    }

    #[test]
    #[should_panic(expected = "not kept packed together")]
    fn rows_are_asked_only_of_kinds_one_group_keeps() {
        let mut world = World::new();
        world.group::<(A, B)>();
        world.register::<C>();
        world.rows::<(&A, &C)>();
    }

    #[test]
    #[should_panic(expected = "kept packed by a group")]
    fn a_grouped_kind_is_not_taken_off_through_its_storage() {
        let mut world = World::new();
        world.group::<(A, B)>();
        let e = world.spawn((A(1), B(2)));
        world.write::<A>().remove(e);
    }

    #[test]
    #[should_panic(expected = "kept packed by a group")]
    fn a_grouped_storage_does_not_swap_its_own_rows() {
        let mut world = World::new();
        world.group::<(A, B)>();
        world.spawn((A(1), B(2)));
        world.spawn((A(3), B(4)));
        world.write::<A>().swap_slots(0, 1);
    }

    #[test]
    #[should_panic(expected = "kept packed by a group")]
    fn a_grouped_kind_is_not_newly_given_through_a_held_storage() {
        let mut world = World::new();
        world.group::<(A, B)>();
        let e = world.spawn((B(2),));
        world.write::<A>().insert(e, A(1));
    }

    #[test]
    #[should_panic(expected = "twice")]
    fn a_group_does_not_name_a_kind_twice() {
        let mut world = World::new();
        world.group::<(A, A)>();
    }

    #[test]
    fn a_link_in_a_group_leaves_the_group_packed() {
        use crate::link::{Fate, Link, Relation};
        struct On;
        impl Relation for On {
            const WHEN_GONE: Fate = Fate::Remove;
        }
        let mut world = World::new();
        world.keep_links::<Link<On>>();
        world.group::<(A, Link<On>)>();
        let horses: Vec<Entity> = (0..4).map(|n| world.spawn((B(n),))).collect();
        let riders: Vec<Entity> = horses.iter().map(|&h| world.spawn((A(h.index), Link::<On>::to(h)))).collect();
        assert_eq!(world.group_len::<(A, Link<On>)>(), 4);
        world.despawn(horses[1]);
        assert_eq!(world.group_len::<(A, Link<On>)>(), 3);
        let rows = world.rows::<(&A, &Link<On>)>();
        assert!(!rows.entities().contains(&riders[1]));
        assert_eq!(rows.entities().len(), 3);
    }
}
