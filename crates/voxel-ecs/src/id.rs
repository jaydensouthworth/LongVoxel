//! What a thing is called outside its world.
//!
//! An [`Entity`] is a slot of one world and which of the entities that
//! slot has held: it means nothing in another world, nothing in a file,
//! and nothing once its entity is gone and the slot is someone else's.
//! What a file, a save, a command sent to a simulation or the record it
//! publishes says instead is an [`Id`]: a number given to a thing once
//! and never to another. Two worlds that each hold the same thing - a
//! scene's, and the simulation's on its thread - have an entity each for
//! it and one id between them.
//!
//! A world is told the id as the entity is made ([`World::spawn_id`]),
//! finds the entity by it from then on ([`World::by_id`]), and forgets it
//! when the entity goes. The entity carries the id as a component too,
//! for a system that walks a kind and has to say whose each one is.
//!
//! Where ids come from, and how they are written in a file, is not
//! decided here, with one exception: those a running session makes are a
//! count ([`IdMint`]) with the top bit set, so that they cannot meet one
//! that was written down, and so that a run with no window gives the
//! same ids every time.

use crate::ecs::{Bundle, Entity, World};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

/// What a thing is called wherever it is spoken of: a component, given
/// with [`World::spawn_id`]. Never used again for another thing, and
/// never an [`Entity`].
///
/// `Id(0)` is no thing's: it is what a record that may name a thing
/// says when it names none (`voxel-sim`'s `BodyPose::scene`), and a
/// world refuses it.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
pub struct Id(pub u64);

impl Id {
    /// The bit that is set in an id a session made (see [`IdMint`]) and
    /// in no other.
    pub const SESSION: u64 = 1 << 63;

    /// Whether a running session made it - a piece broken off, a thing
    /// thrown in - and not whoever wrote the scene.
    pub fn session(self) -> bool {
        self.0 & Self::SESSION != 0
    }
}

/// What a thing is called by the people who look at it: a component.
/// Free to change, and so never what anything is found by.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Name(pub String);

/// The entity this one stands on: a component. An entity of the same
/// world - what stands on what across worlds, or in a file, is said by
/// [`Id`]. It is not kept up for whoever holds it: a parent that is gone
/// leaves a number that names nothing ([`World::is_alive`]), and what
/// becomes of its children is theirs to say who made them so.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Parent(pub Entity);

/// Which entity of a world has which [`Id`]: the world's own
/// ([`World::ids`]), written as [`World::spawn_id`] gives an id and as
/// [`World::despawn`] ends one, and by nothing else. (An `Id` put on an
/// entity as any component is, with `insert` or in a bundle, is carried
/// and not found by.)
///
/// It is not a resource: `despawn` would have to look for it by its type
/// for every entity that goes, in a world that has never heard of an id
/// as in one that has - and a resource is anyone's to take out or put
/// another in the place of.
#[derive(Default)]
pub struct Ids(
    // (in the order of the ids, not of a hash: whatever comes to walk
    // it does so in the same order every run)
    BTreeMap<Id, Entity>,
);

impl Ids {
    /// How many entities there are that are found by an id.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// `id` is `e`'s no longer - if it is `e`'s: an id carried by an
    /// entity that was not given it by `spawn_id` is not that entity's
    /// to end.
    pub(crate) fn forget(&mut self, id: Id, e: Entity) {
        if self.0.get(&id) == Some(&e) {
            self.0.remove(&id);
        }
    }
}

/// Where a session's ids come from: a count, begun at one, each with
/// [`Id::SESSION`] set. Cloned, it is the same count - held by whatever
/// makes things while the session runs, on whichever thread - so no two
/// of a session's things are given one id; and being a count and not
/// chance, the same run makes the same ids.
#[derive(Clone)]
pub struct IdMint(Arc<AtomicU64>);

impl IdMint {
    pub fn new() -> Self {
        Self(Arc::new(AtomicU64::new(1)))
    }

    /// An id no thing has had.
    pub fn mint(&self) -> Id {
        Id(Id::SESSION | self.0.fetch_add(1, Ordering::Relaxed))
    }
}

impl Default for IdMint {
    fn default() -> Self {
        Self::new()
    }
}

impl World {
    /// A new entity with these components, to be found by `id` for as
    /// long as it is there: it carries the id as a component (whatever
    /// the bundle says of one), and [`World::by_id`] answers with it.
    ///
    /// An id is one thing's. Giving it while an entity of this world
    /// still has it is a mistake in whoever asks, and stops the program
    /// saying so; so is `Id(0)`, which is how a record says "none". The
    /// same thing come back once it has gone - a change undone, a save
    /// read in - is given the id it had.
    pub fn spawn_id(&mut self, id: Id, bundle: impl Bundle) -> Entity {
        assert!(id != Id(0), "Id(0) is no thing's: it is what a record says that names none");
        if let Some(has) = self.by_id(id) {
            panic!("{id:?} is already an entity's ({has:?})");
        }
        let e = self.spawn(bundle);
        self.insert(e, id);
        self.ids.0.insert(id, e);
        e
    }

    /// The entity that was made with this id, while it is there.
    pub fn by_id(&self, id: Id) -> Option<Entity> {
        // (`despawn` takes an id out as its entity goes, by the
        // component; an entity whose `Id` was taken off it by hand
        // first is the one case it does not find, and such a one is not
        // answered with either)
        self.ids.0.get(&id).copied().filter(|&e| self.is_alive(e))
    }

    /// Which entities are found by an id.
    pub fn ids(&self) -> &Ids {
        &self.ids
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, PartialEq, Clone, Copy)]
    struct Pos(f32);

    #[test]
    fn an_id_finds_its_entity_whoever_has_the_slot() {
        let mut w = World::new();
        let a = w.spawn_id(Id(7), (Pos(1.0),));
        assert_eq!(w.by_id(Id(7)), Some(a));
        assert_eq!(*w.get::<Id>(a).unwrap(), Id(7));
        assert_eq!(w.by_id(Id(8)), None);
        // gone, it is found by nothing: not by its id, and its number
        // names nothing
        assert!(w.despawn(a));
        assert_eq!(w.by_id(Id(7)), None);
        assert!(w.get::<Id>(a).is_none());
        // its slot taken by a thing with no id, then by a thing with
        // another: the old id finds neither
        let plain = w.spawn((Pos(2.0),));
        assert_eq!(plain.index, a.index);
        assert_eq!(w.by_id(Id(7)), None);
        assert!(w.despawn(plain));
        let b = w.spawn_id(Id(8), (Pos(3.0),));
        assert_eq!(b.index, a.index);
        assert_eq!(w.by_id(Id(7)), None);
        assert_eq!(w.by_id(Id(8)), Some(b));
        // the first thing come back - a change undone, a save read in -
        // is found by the id it had, in whatever slot it is now: the
        // entity it is now, and not the one it was
        let again = w.spawn_id(Id(7), (Pos(1.0),));
        assert_ne!(again.index, a.index);
        assert_eq!(w.by_id(Id(7)), Some(again));
        assert_eq!(w.by_id(Id(8)), Some(b));
        // and in the slot it had: despawned and made again at once, it
        // is the same slot, another entity, and the id finds the new one
        assert!(w.despawn(again));
        let third = w.spawn_id(Id(7), (Pos(1.0),));
        assert_eq!(third.index, again.index);
        assert_ne!(third, again);
        assert_eq!(w.by_id(Id(7)), Some(third));
        assert_eq!(*w.get::<Pos>(w.by_id(Id(7)).unwrap()).unwrap(), Pos(1.0));
        assert!(w.get::<Pos>(again).is_none());
        // put off, as a system has to: the id is gone with the entity
        w.despawn_later(third);
        assert_eq!(w.by_id(Id(7)), Some(third));
        w.apply_deferred();
        assert_eq!(w.by_id(Id(7)), None);
    }

    #[test]
    fn an_id_is_what_spawn_id_was_told_and_nothing_else() {
        let mut w = World::new();
        // (a bundle that says another id is not believed)
        let a = w.spawn_id(Id(5), (Id(6), Pos(1.0)));
        assert_eq!(*w.get::<Id>(a).unwrap(), Id(5));
        assert_eq!(w.by_id(Id(5)), Some(a));
        assert_eq!(w.by_id(Id(6)), None);
        // an id put on as any component is carried, and not found by -
        // nor does its going take from the entity that is
        let b = w.spawn((Id(5), Pos(2.0)));
        assert_eq!(w.by_id(Id(5)), Some(a));
        assert!(w.despawn(b));
        assert_eq!(w.by_id(Id(5)), Some(a));
        // an id taken off by hand, and the entity then gone: the one
        // case `despawn` cannot take out of the index, and it is not
        // answered with a number that names nothing - nor is the id
        // kept from the thing when it comes back
        assert_eq!(w.remove::<Id>(a), Some(Id(5)));
        assert_eq!(w.by_id(Id(5)), Some(a));
        assert!(w.despawn(a));
        assert_eq!(w.by_id(Id(5)), None);
        let again = w.spawn_id(Id(5), (Pos(1.0),));
        assert_eq!(w.by_id(Id(5)), Some(again));
    }

    #[test]
    #[should_panic(expected = "Id(7) is already an entity's")]
    fn one_id_is_not_two_things() {
        let mut w = World::new();
        w.spawn_id(Id(7), (Pos(1.0),));
        w.spawn_id(Id(7), (Pos(2.0),));
    }

    #[test]
    #[should_panic(expected = "Id(0) is no thing's")]
    fn no_thing_is_called_nothing() {
        let mut w = World::new();
        w.spawn_id(Id(0), (Pos(1.0),));
    }

    #[test]
    fn the_index_of_ids_holds_the_living_and_no_more() {
        let mut w = World::new();
        assert!(w.ids().is_empty());
        // things with no id are not in it
        let plain: Vec<Entity> = (0..10).map(|i| w.spawn((Pos(i as f32),))).collect();
        assert!(w.ids().is_empty());
        // a thousand things come and gone, eight there at a time: it
        // holds the eight, not the thousand
        let mut there = std::collections::VecDeque::new();
        for n in 1..=1000u64 {
            there.push_back(w.spawn_id(Id(n), (Pos(n as f32),)));
            if there.len() > 8 {
                assert!(w.despawn(there.pop_front().unwrap()));
            }
            assert_eq!(w.ids().len(), there.len());
        }
        assert_eq!(w.len(), 18);
        for n in 1..=1000u64 {
            assert_eq!(w.by_id(Id(n)).is_some(), n > 992, "{n}");
        }
        for e in plain {
            assert!(w.despawn(e));
        }
        assert_eq!(w.ids().len(), 8);
        for e in there {
            assert!(w.despawn(e));
        }
        assert!(w.ids().is_empty() && w.is_empty());
    }

    #[test]
    fn a_name_is_carried_and_changed_and_finds_nothing() {
        let mut w = World::new();
        let a = w.spawn_id(Id(1), (Name("storm".into()),));
        let b = w.spawn_id(Id(2), (Name("storm".into()),));
        // two things may be called the same: it is the id that tells them
        assert_eq!(*w.get::<Name>(a).unwrap(), *w.get::<Name>(b).unwrap());
        assert_ne!(w.by_id(Id(1)), w.by_id(Id(2)));
        w.get_mut::<Name>(a).unwrap().0 = "the storm over the lake".into();
        assert_eq!(w.get::<Name>(a).unwrap().0, "the storm over the lake");
        assert_eq!(w.by_id(Id(1)), Some(a));
        let kinds = w.kinds_of(a);
        assert_eq!(kinds, ["voxel_ecs::id::Id", "voxel_ecs::id::Name"]);
    }

    #[test]
    fn a_child_names_its_parent_and_a_parent_gone_is_named_by_no_one() {
        let mut w = World::new();
        let storm = w.spawn_id(Id(1), (Name("storm".into()), Pos(100.0)));
        let cloud = w.spawn_id(Id(2), (Name("cloud".into()), Pos(150.0), Parent(storm)));
        let rain = w.spawn_id(Id(3), (Name("rain".into()), Parent(storm)));
        // up from a child, and down from a parent (a walk over the kind)
        let up = w.get::<Parent>(cloud).unwrap().0;
        assert_eq!(up, storm);
        assert_eq!(w.get::<Name>(up).unwrap().0, "storm");
        let children: Vec<Entity> = w.read::<Parent>().iter().filter(|(_, p)| p.0 == storm).map(|(e, _)| e).collect();
        assert_eq!(children, [cloud, rain]);
        assert!(w.get::<Parent>(storm).is_none());
        // the parent gone: the children stand, and what they name is
        // no one - not even the entity that takes the parent's slot
        assert!(w.despawn(storm));
        let other = w.spawn((Name("another thing".into()),));
        assert_eq!(other.index, storm.index);
        let up = w.get::<Parent>(cloud).unwrap().0;
        assert!(!w.is_alive(up));
        assert!(w.get::<Name>(up).is_none());
        assert!(w.is_alive(cloud) && w.is_alive(rain));
    }

    #[test]
    fn a_sessions_ids_are_a_count_shared_by_all_who_hold_it() {
        let mint = IdMint::new();
        let first = mint.mint();
        assert_eq!(first, Id(Id::SESSION | 1));
        assert!(first.session());
        // what was written down is not a session's, whatever its number
        assert!(!Id(1).session() && !Id(u64::MAX >> 1).session());
        // held by four threads at once: no id twice, none missed
        let threads: Vec<_> = (0..4)
            .map(|_| {
                let mint = mint.clone();
                std::thread::spawn(move || (0..500).map(|_| mint.mint()).collect::<Vec<Id>>())
            })
            .collect();
        let mut all: Vec<Id> = threads.into_iter().flat_map(|t| t.join().unwrap()).collect();
        all.sort();
        let want: Vec<Id> = (2..2002).map(|n| Id(Id::SESSION | n)).collect();
        assert_eq!(all, want);
        assert_eq!(mint.mint(), Id(Id::SESSION | 2002));
        // a count, not chance: another session's are the same ids in the
        // same order, and each finds its thing in its own world
        let (one, two) = (IdMint::new(), IdMint::default());
        let (mut w1, mut w2) = (World::new(), World::new());
        for n in 0..5 {
            let (a, b) = (one.mint(), two.mint());
            assert_eq!(a, b);
            let (e1, e2) = (w1.spawn_id(a, (Pos(n as f32),)), w2.spawn_id(b, (Pos(n as f32),)));
            assert_eq!((w1.by_id(a), w2.by_id(a)), (Some(e1), Some(e2)));
        }
    }
}
