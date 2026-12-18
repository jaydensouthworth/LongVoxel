//! Components that name other entities, kept true when one of those is
//! despawned.
//!
//! An [`Entity`] held in a component goes on being a number after its
//! entity is gone. It names nothing then ([`World::is_alive`] says so),
//! but nothing tells the component, and whoever wrote "my companion",
//! "who carries me" or "what I am harnessed to" had to go round every
//! holder by hand at each despawn and put it right. A kind registered
//! with [`World::keep_links`] is gone round by the world:
//!
//! ```
//! use voxel_ecs::ecs::World;
//! use voxel_ecs::link::{Fate, Link, Relation};
//!
//! /// A rider is on a mount. Without the mount it is on foot.
//! struct Rides;
//! impl Relation for Rides {
//!     const WHEN_GONE: Fate = Fate::Remove;
//! }
//! /// A saddle belongs to a horse and goes with it.
//! struct Belongs;
//! impl Relation for Belongs {
//!     const WHEN_GONE: Fate = Fate::Despawn;
//! }
//!
//! let mut world = World::new();
//! world.keep_links::<Link<Rides>>();
//! world.keep_links::<Link<Belongs>>();
//! let horse = world.spawn(("a cob",));
//! let rider = world.spawn(("a courier", Link::<Rides>::to(horse)));
//! let saddle = world.spawn(("a saddle", Link::<Belongs>::to(horse)));
//!
//! world.despawn(horse);
//! assert!(world.is_alive(rider) && world.get::<Link<Rides>>(rider).is_none());
//! assert!(!world.is_alive(saddle));
//! ```
//!
//! The links are read as they are at each despawn, every one of the
//! kinds registered. Nothing is kept beside them that a careless write
//! could leave stale; the price is a walk over those components for
//! each [`World::despawn`], and [`World::despawn_all`] makes it one walk
//! for many.

use crate::ecs::{Entity, Storage, World};
use std::any::TypeId;
use std::marker::PhantomData;

/// What becomes of a component that names an entity now gone.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Fate {
    /// Leave it. The component has cleared the link itself, or does not
    /// care.
    Keep,
    /// Take the component off its entity.
    Remove,
    /// Despawn the entity that carries it.
    Despawn,
}

/// Which entities are alive, for a component to check its links against.
pub struct Living<'w> {
    alive: &'w [bool],
    generations: &'w [u32],
}

impl Living<'_> {
    /// Whether the entity is in the world.
    pub fn has(&self, e: Entity) -> bool {
        self.alive.get(e.index as usize).copied().unwrap_or(false)
            && self.generations[e.index as usize] == e.generation
    }
}

/// A component that names other entities. Once its kind is registered
/// with [`World::keep_links`], every component of the kind is asked
/// after each despawn whether what it names is still alive.
pub trait Links: Send + 'static {
    /// Clear any link whose entity is gone, and say what is to become
    /// of this component.
    fn check(&mut self, living: &Living<'_>) -> Fate;
}

/// The meaning of a [`Link`], and what happens to the holder when its
/// target goes: [`Fate::Remove`] or [`Fate::Despawn`] ([`Fate::Keep`]
/// would leave a link that names nothing).
pub trait Relation: 'static {
    const WHEN_GONE: Fate;
}

/// A ready-made link to one entity: a component. `R` says what the link
/// means, so that an entity can carry several, and what is done when
/// its target is despawned.
pub struct Link<R: Relation> {
    pub to: Entity,
    kind: PhantomData<fn() -> R>,
}

impl<R: Relation> Link<R> {
    pub fn to(e: Entity) -> Self {
        Self { to: e, kind: PhantomData }
    }
}

impl<R: Relation> Clone for Link<R> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<R: Relation> Copy for Link<R> {}

impl<R: Relation> Links for Link<R> {
    fn check(&mut self, living: &Living<'_>) -> Fate {
        if living.has(self.to) {
            Fate::Keep
        } else {
            R::WHEN_GONE
        }
    }
}

/// One kind of component kept up: which, and how its components are
/// gone round (written out for the kind where it is registered).
pub(crate) struct Rule {
    kind: TypeId,
    check: fn(&mut World, &mut Vec<Entity>),
}

/// Ask every component of a kind. Those to be taken off are; the
/// holders to be despawned are added to `doomed`.
fn check<T: Links>(world: &mut World, doomed: &mut Vec<Entity>) {
    let mut off = Vec::new();
    {
        let living = Living { alive: &world.alive, generations: &world.generations };
        let Some(cell) = world.storages.get(&TypeId::of::<T>()) else {
            return;
        };
        // (The whole world is held to change, so nothing of it is lent.)
        let mut held = cell.borrow_mut();
        let storage = held.as_any_mut().downcast_mut::<Storage<T>>().unwrap();
        for (e, link) in storage.iter_mut() {
            match link.check(&living) {
                Fate::Keep => {}
                Fate::Remove => off.push(e),
                Fate::Despawn => doomed.push(e),
            }
        }
    }
    for e in off {
        world.remove::<T>(e);
    }
}

impl World {
    /// Keep the links of this kind up. From now on a despawn leaves no
    /// component of the kind naming a dead entity: each is cleared,
    /// removed, or its holder despawned in turn, as [`Links::check`]
    /// says. Asking twice for one kind does nothing more.
    pub fn keep_links<T: Links>(&mut self) {
        self.register::<T>();
        let kind = TypeId::of::<T>();
        if self.links.iter().all(|rule| rule.kind != kind) {
            self.links.push(Rule { kind, check: check::<T> });
        }
    }

    /// Go round the kinds kept up until nobody more is to go. It ends:
    /// every round after the first has despawned somebody.
    pub(crate) fn settle_links(&mut self) {
        loop {
            let mut doomed = Vec::new();
            for i in 0..self.links.len() {
                let check = self.links[i].check;
                check(self, &mut doomed);
            }
            let mut gone = false;
            for e in doomed {
                gone |= self.take_out(e);
            }
            if !gone {
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct On;
    impl Relation for On {
        const WHEN_GONE: Fate = Fate::Remove;
    }
    struct Of;
    impl Relation for Of {
        const WHEN_GONE: Fate = Fate::Despawn;
    }

    /// A walker's companion: cleared when the companion goes, the
    /// walker left as it is.
    struct Company(Option<Entity>);
    impl Links for Company {
        fn check(&mut self, living: &Living<'_>) -> Fate {
            if self.0.is_some_and(|e| !living.has(e)) {
                self.0 = None;
            }
            Fate::Keep
        }
    }

    #[test]
    fn a_link_to_one_gone_is_taken_off() {
        let mut world = World::new();
        world.keep_links::<Link<On>>();
        let horse = world.spawn((1u8,));
        let other = world.spawn((2u8,));
        let rider = world.spawn((3u8, Link::<On>::to(horse)));
        let stays = world.spawn((4u8, Link::<On>::to(other)));
        assert!(world.despawn(horse));
        assert!(world.is_alive(rider));
        assert!(world.get::<Link<On>>(rider).is_none());
        assert_eq!(world.get::<Link<On>>(stays).unwrap().to, other);
    }

    #[test]
    fn who_follows_one_gone_goes_too() {
        let mut world = World::new();
        world.keep_links::<Link<Of>>();
        let a = world.spawn((0u8,));
        let b = world.spawn((1u8, Link::<Of>::to(a)));
        let c = world.spawn((2u8, Link::<Of>::to(b)));
        let apart = world.spawn((3u8,));
        world.despawn(a);
        assert!(!world.is_alive(b) && !world.is_alive(c) && world.is_alive(apart));
        assert_eq!(world.len(), 1);

        // Two that belong to each other and a third that is let go: the
        // going round ends.
        let x = world.spawn((0u8,));
        let y = world.spawn((1u8, Link::<Of>::to(x)));
        world.insert(x, Link::<Of>::to(y));
        let z = world.spawn((2u8, Link::<Of>::to(y)));
        world.despawn(z);
        assert!(world.is_alive(x) && world.is_alive(y));
        world.despawn(x);
        assert!(!world.is_alive(y));
        assert_eq!(world.len(), 1);
    }

    #[test]
    fn a_component_clears_its_own_links() {
        let mut world = World::new();
        world.keep_links::<Company>();
        let a = world.spawn((Company(None),));
        let b = world.spawn((Company(Some(a)),));
        world.insert(a, Company(Some(b)));
        world.despawn(b);
        assert!(world.is_alive(a));
        assert!(world.get::<Company>(a).unwrap().0.is_none());
    }

    #[test]
    fn who_takes_the_slot_is_not_linked_to() {
        let mut world = World::new();
        world.keep_links::<Link<On>>();
        let first = world.spawn((1u8,));
        let holder = world.spawn((2u8, Link::<On>::to(first)));
        world.despawn(first);
        // (the slot is used again, by somebody else)
        let second = world.spawn((3u8,));
        assert_eq!(second.index, first.index);
        assert!(world.get::<Link<On>>(holder).is_none());
        world.insert(holder, Link::<On>::to(second));
        world.despawn(second);
        assert!(world.get::<Link<On>>(holder).is_none());
    }

    #[test]
    fn a_world_with_no_link_kinds_despawns_as_before() {
        let mut world = World::new();
        let a = world.spawn((1u8,));
        let b = world.spawn((2u8, Link::<Of>::to(a)));
        world.despawn(a);
        // Nobody asked for these links to be kept: it names one gone.
        assert!(world.is_alive(b));
        assert!(!world.is_alive(world.get::<Link<Of>>(b).unwrap().to));
    }

    #[test]
    fn links_are_kept_up_for_what_is_put_off() {
        let mut world = World::new();
        world.keep_links::<Link<Of>>();
        let a = world.spawn((1u8,));
        let b = world.spawn((2u8, Link::<Of>::to(a)));
        world.despawn_later(a);
        assert!(world.is_alive(b));
        world.apply_deferred();
        assert!(!world.is_alive(b));
    }

    #[test]
    fn many_gone_at_once_are_settled_once() {
        let mut world = World::new();
        world.keep_links::<Link<Of>>();
        world.keep_links::<Link<On>>();
        let herd: Vec<Entity> = (0..20u8).map(|n| world.spawn((n,))).collect();
        let tack: Vec<Entity> = herd.iter().map(|&h| world.spawn((0u8, Link::<Of>::to(h)))).collect();
        let riders: Vec<Entity> = herd.iter().map(|&h| world.spawn((0u8, Link::<On>::to(h)))).collect();
        let gone = world.despawn_all(herd.iter().copied().step_by(2).chain([herd[0]]));
        assert_eq!(gone, 10);
        for i in 0..20 {
            let left = i % 2 == 1;
            assert_eq!(world.is_alive(herd[i]), left);
            assert_eq!(world.is_alive(tack[i]), left);
            assert!(world.is_alive(riders[i]));
            assert_eq!(world.get::<Link<On>>(riders[i]).is_some(), left);
        }
    }

    /// Through a long run of comings and goings no link that is kept up
    /// names one who is gone, and nobody outlives what they belong to.
    #[test]
    fn no_kept_link_names_the_dead_through_random_change() {
        let mut world = World::new();
        world.keep_links::<Link<Of>>();
        world.keep_links::<Link<On>>();
        world.keep_links::<Company>();
        let mut made: Vec<Entity> = Vec::new();
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for step in 0..4000u32 {
            let r = next();
            let pick = |k: u64| (r >> k) as usize;
            match r % 5 {
                0 | 1 => {
                    let e = world.spawn((step,));
                    if !made.is_empty() {
                        let to = made[pick(8) % made.len()];
                        match (r >> 50) % 4 {
                            0 => world.insert(e, Link::<Of>::to(to)),
                            1 => world.insert(e, Link::<On>::to(to)),
                            2 => world.insert(e, Company(Some(to))),
                            _ => {}
                        }
                    }
                    made.push(e);
                }
                2 if !made.is_empty() => {
                    let e = made.swap_remove(pick(8) % made.len());
                    world.despawn(e);
                }
                _ => {}
            }
            made.retain(|&e| world.is_alive(e));
            if step % 29 != 0 {
                continue;
            }
            for (_, link) in world.read::<Link<Of>>().iter() {
                assert!(world.is_alive(link.to), "after {step} steps");
            }
            for (_, link) in world.read::<Link<On>>().iter() {
                assert!(world.is_alive(link.to), "after {step} steps");
            }
            for (_, company) in world.read::<Company>().iter() {
                assert!(company.0.is_none_or(|e| world.is_alive(e)), "after {step} steps");
            }
        }
    }
}
