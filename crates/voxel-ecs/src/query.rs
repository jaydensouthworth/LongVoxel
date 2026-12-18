//! Every entity that has several kinds of component at once.
//!
//! A [`World`] keeps each kind of component in a storage of its own and
//! lends one storage at a time. A system that wants "everybody who has a
//! position and a speed" had two ways to get it: walk one storage and
//! look each entity up in the other by hand, or keep the two in the same
//! order itself, row for row, and take both as slices. The second is
//! quick and it is what a game did with three kinds, moving rows about
//! by hand whenever anybody came or went. A query is the first way,
//! written once:
//!
//! ```
//! use voxel_ecs::ecs::World;
//! use voxel_ecs::query::Without;
//!
//! struct Place(f32);
//! struct Speed(f32);
//! struct Asleep;
//!
//! let mut world = World::new();
//! world.register::<Asleep>();
//! let walker = world.spawn((Place(0.), Speed(2.)));
//! let sleeper = world.spawn((Place(5.), Speed(1.), Asleep));
//! let post = world.spawn((Place(9.),));
//!
//! world
//!     .query_filtered::<(&mut Place, &Speed), Without<Asleep>>()
//!     .for_each(|_, (place, speed)| place.0 += speed.0);
//!
//! assert_eq!(world.get::<Place>(walker).unwrap().0, 2.);
//! assert_eq!(world.get::<Place>(sleeper).unwrap().0, 5.);
//! assert_eq!(world.get::<Place>(post).unwrap().0, 9.);
//! ```
//!
//! What is named with `&` is held as [`World::read`] holds it and what is
//! named with `&mut` as [`World::write`] does, for as long as the query
//! lives, so the same rule applies: a kind that is held the other way
//! somewhere else stops the program, saying which.

use crate::ecs::{Entity, Storage, World};
use std::any::TypeId;
use std::cell::{Ref, RefMut};
use std::marker::PhantomData;

/// A kind a query names: which, whether to write, and what Rust calls it.
pub(crate) type Named = (TypeId, bool, &'static str);

/// One component named in a query: `&T` to read it, `&mut T` to change
/// it. Those two forms of every component type, and nothing else.
pub trait Fetch {
    #[doc(hidden)]
    type Kind: Send + 'static;
    #[doc(hidden)]
    const WRITES: bool;
    #[doc(hidden)]
    type Guard<'w>;
    #[doc(hidden)]
    type Item<'a>;
    /// Hold the kind's storage. None where the kind was never
    /// registered: nobody has one.
    #[doc(hidden)]
    fn hold(world: &World) -> Option<Self::Guard<'_>>;
    #[doc(hidden)]
    fn owners<'g>(guard: &'g Self::Guard<'_>) -> &'g [Entity];
    #[doc(hidden)]
    fn slot(guard: &Self::Guard<'_>, e: Entity) -> Option<usize>;
    #[doc(hidden)]
    fn at<'a>(guard: &'a mut Self::Guard<'_>, slot: usize) -> Self::Item<'a>;
    #[doc(hidden)]
    type Slice<'a>;
    /// The first `len` components of the kind, as they lie.
    #[doc(hidden)]
    fn slice<'a>(guard: &'a mut Self::Guard<'_>, len: usize) -> Self::Slice<'a>;
}

impl<T: Send + 'static> Fetch for &T {
    type Kind = T;
    const WRITES: bool = false;
    type Guard<'w> = Ref<'w, Storage<T>>;
    type Item<'a> = &'a T;

    fn hold(world: &World) -> Option<Self::Guard<'_>> {
        world.try_read::<T>()
    }

    fn owners<'g>(guard: &'g Self::Guard<'_>) -> &'g [Entity] {
        guard.entities()
    }

    fn slot(guard: &Self::Guard<'_>, e: Entity) -> Option<usize> {
        guard.slot(e)
    }

    fn at<'a>(guard: &'a mut Self::Guard<'_>, slot: usize) -> &'a T {
        &guard.values()[slot]
    }

    type Slice<'a> = &'a [T];

    fn slice<'a>(guard: &'a mut Self::Guard<'_>, len: usize) -> &'a [T] {
        &guard.values()[..len]
    }
}

impl<T: Send + 'static> Fetch for &mut T {
    type Kind = T;
    const WRITES: bool = true;
    type Guard<'w> = RefMut<'w, Storage<T>>;
    type Item<'a> = &'a mut T;

    fn hold(world: &World) -> Option<Self::Guard<'_>> {
        world.storage_mut::<T>()
    }

    fn owners<'g>(guard: &'g Self::Guard<'_>) -> &'g [Entity] {
        guard.entities()
    }

    fn slot(guard: &Self::Guard<'_>, e: Entity) -> Option<usize> {
        guard.slot(e)
    }

    fn at<'a>(guard: &'a mut Self::Guard<'_>, slot: usize) -> &'a mut T {
        &mut guard.values_mut()[slot]
    }

    type Slice<'a> = &'a mut [T];

    fn slice<'a>(guard: &'a mut Self::Guard<'_>, len: usize) -> &'a mut [T] {
        &mut guard.values_mut()[..len]
    }
}

/// What a query hands over for each entity: a tuple of one to six
/// `&T` / `&mut T`.
pub trait QueryData {
    #[doc(hidden)]
    type Guards<'w>;
    /// The components of one entity, as the query's closure is given them.
    type Item<'a>;
    #[doc(hidden)]
    fn kinds(out: &mut Vec<Named>);
    #[doc(hidden)]
    fn hold(world: &World) -> Option<Self::Guards<'_>>;
    /// Which of the kinds has the fewest components, and how many.
    #[doc(hidden)]
    fn shortest(guards: &Self::Guards<'_>) -> (usize, usize);
    #[doc(hidden)]
    fn owner(guards: &Self::Guards<'_>, which: usize, row: usize) -> Entity;
    /// Where the entity's component lies in each kind, if it has all.
    #[doc(hidden)]
    fn slots(guards: &Self::Guards<'_>, e: Entity) -> Option<[usize; 6]>;
    #[doc(hidden)]
    fn at<'a>(guards: &'a mut Self::Guards<'_>, slots: [usize; 6]) -> Self::Item<'a>;
    /// One slice for each kind named, of its first `len` components: a
    /// tuple of `&[T]` / `&mut [T]`.
    type Slices<'a>;
    #[doc(hidden)]
    fn slices<'a>(guards: &'a mut Self::Guards<'_>, len: usize) -> Self::Slices<'a>;
    /// The entities of the first kind named, as its components lie.
    #[doc(hidden)]
    fn first_owners<'g>(guards: &'g Self::Guards<'_>) -> &'g [Entity];
}

/// Stop the program if a kind is named twice with either mention to
/// write (`what` is the thing that named them: "a query").
pub(crate) fn named_once(kinds: &[Named], what: &str) {
    for (i, a) in kinds.iter().enumerate() {
        for b in &kinds[i + 1..] {
            assert!(
                a.0 != b.0 || !(a.1 || b.1),
                "{what} names {} twice, and one of the two is to write",
                a.2
            );
        }
    }
}

macro_rules! tuple_query {
    ($(($t:ident, $i:tt)),+) => {
        impl<$($t: Fetch),+> QueryData for ($($t,)+) {
            type Guards<'w> = ($($t::Guard<'w>,)+);
            type Item<'a> = ($($t::Item<'a>,)+);

            fn kinds(out: &mut Vec<Named>) {
                $(out.push((
                    TypeId::of::<$t::Kind>(),
                    $t::WRITES,
                    std::any::type_name::<$t::Kind>(),
                ));)+
            }

            fn hold(world: &World) -> Option<Self::Guards<'_>> {
                Some(($($t::hold(world)?,)+))
            }

            fn shortest(guards: &Self::Guards<'_>) -> (usize, usize) {
                let mut best = (0, usize::MAX);
                $(
                    let n = $t::owners(&guards.$i).len();
                    if n < best.1 {
                        best = ($i, n);
                    }
                )+
                best
            }

            fn owner(guards: &Self::Guards<'_>, which: usize, row: usize) -> Entity {
                match which {
                    $($i => $t::owners(&guards.$i)[row],)+
                    _ => unreachable!("a query has no such kind"),
                }
            }

            fn slots(guards: &Self::Guards<'_>, e: Entity) -> Option<[usize; 6]> {
                let mut slots = [0; 6];
                $(slots[$i] = $t::slot(&guards.$i, e)?;)+
                Some(slots)
            }

            fn at<'a>(guards: &'a mut Self::Guards<'_>, slots: [usize; 6]) -> Self::Item<'a> {
                ($($t::at(&mut guards.$i, slots[$i]),)+)
            }

            type Slices<'a> = ($($t::Slice<'a>,)+);

            fn slices<'a>(guards: &'a mut Self::Guards<'_>, len: usize) -> Self::Slices<'a> {
                ($($t::slice(&mut guards.$i, len),)+)
            }

            fn first_owners<'g>(guards: &'g Self::Guards<'_>) -> &'g [Entity] {
                tuple_query!(@first guards $($t)+)
            }
        }
    };
    (@first $guards:ident $first:ident $($rest:ident)*) => {
        $first::owners(&$guards.0)
    };
}
tuple_query!((A, 0));
tuple_query!((A, 0), (B, 1));
tuple_query!((A, 0), (B, 1), (C, 2));
tuple_query!((A, 0), (B, 1), (C, 2), (D, 3));
tuple_query!((A, 0), (B, 1), (C, 2), (D, 3), (E, 4));
tuple_query!((A, 0), (B, 1), (C, 2), (D, 3), (E, 4), (F, 5));

/// A condition on which entities a query visits, fetching nothing:
/// [`With`], [`Without`], a tuple of up to four of them, or `()`.
pub trait Filter {
    #[doc(hidden)]
    type Guards<'w>;
    #[doc(hidden)]
    fn kinds(out: &mut Vec<Named>);
    #[doc(hidden)]
    fn hold(world: &World) -> Self::Guards<'_>;
    #[doc(hidden)]
    fn passes(guards: &Self::Guards<'_>, e: Entity) -> bool;
}

impl Filter for () {
    type Guards<'w> = ();

    fn kinds(_: &mut Vec<Named>) {}

    fn hold(_: &World) {}

    fn passes(_: &(), _: Entity) -> bool {
        true
    }
}

/// Only entities that have a `T`. The kind is held to read. A kind that
/// was never registered is one nobody has: nothing passes.
pub struct With<T>(PhantomData<fn() -> T>);

/// Only entities that have no `T`. The kind is held to read. A kind that
/// was never registered excludes nobody.
pub struct Without<T>(PhantomData<fn() -> T>);

impl<T: Send + 'static> Filter for With<T> {
    type Guards<'w> = Option<Ref<'w, Storage<T>>>;

    fn kinds(out: &mut Vec<Named>) {
        out.push((TypeId::of::<T>(), false, std::any::type_name::<T>()));
    }

    fn hold(world: &World) -> Self::Guards<'_> {
        world.try_read::<T>()
    }

    fn passes(guards: &Self::Guards<'_>, e: Entity) -> bool {
        guards.as_ref().is_some_and(|kind| kind.contains(e))
    }
}

impl<T: Send + 'static> Filter for Without<T> {
    type Guards<'w> = Option<Ref<'w, Storage<T>>>;

    fn kinds(out: &mut Vec<Named>) {
        out.push((TypeId::of::<T>(), false, std::any::type_name::<T>()));
    }

    fn hold(world: &World) -> Self::Guards<'_> {
        world.try_read::<T>()
    }

    fn passes(guards: &Self::Guards<'_>, e: Entity) -> bool {
        guards.as_ref().is_none_or(|kind| !kind.contains(e))
    }
}

macro_rules! tuple_filter {
    ($(($t:ident, $i:tt)),+) => {
        impl<$($t: Filter),+> Filter for ($($t,)+) {
            type Guards<'w> = ($($t::Guards<'w>,)+);

            fn kinds(out: &mut Vec<Named>) {
                $($t::kinds(out);)+
            }

            fn hold(world: &World) -> Self::Guards<'_> {
                ($($t::hold(world),)+)
            }

            fn passes(guards: &Self::Guards<'_>, e: Entity) -> bool {
                $($t::passes(&guards.$i, e))&&+
            }
        }
    };
}
tuple_filter!((A, 0));
tuple_filter!((A, 0), (B, 1));
tuple_filter!((A, 0), (B, 1), (C, 2));
tuple_filter!((A, 0), (B, 1), (C, 2), (D, 3));

/// Every entity that has all the components named in `Q` and passes `F`.
/// It holds those storages for as long as it lives, exactly as the
/// guards from [`World::read`] and [`World::write`] do. Nothing can be
/// spawned, despawned, given or taken a component while it lives: put
/// such changes off with [`World::later`] or [`World::despawn_later`].
pub struct Query<'w, Q: QueryData, F: Filter = ()> {
    /// None where one of the kinds was never registered: nobody matches.
    data: Option<Q::Guards<'w>>,
    filter: F::Guards<'w>,
}

impl World {
    /// Hold the storages named by `Q` and return a query over every
    /// entity that has all of them. `&T` holds a kind as [`Self::read`]
    /// does and `&mut T` as [`Self::write`] does, so the same rule
    /// applies: asking for a kind that is already held the other way
    /// stops the program, naming the kind.
    ///
    /// Naming one kind twice, with either mention to write, is a mistake
    /// in the caller and stops the program before anything is held. A
    /// kind that has never been registered is not an error: no entity
    /// has it, so the query is empty.
    pub fn query<Q: QueryData>(&self) -> Query<'_, Q> {
        self.query_filtered::<Q, ()>()
    }

    /// As [`Self::query`], visiting only the entities that pass the
    /// filter `F`.
    pub fn query_filtered<Q: QueryData, F: Filter>(&self) -> Query<'_, Q, F> {
        let mut kinds = Vec::new();
        Q::kinds(&mut kinds);
        F::kinds(&mut kinds);
        named_once(&kinds, "a query");
        Query { data: Q::hold(self), filter: F::hold(self) }
    }
}

impl<Q: QueryData, F: Filter> Query<'_, Q, F> {
    /// Call `f` once for each matching entity, with its components. The
    /// walk follows whichever kind named has the fewest components and
    /// looks each of its entities up in the others. The order is not
    /// promised. The references are good only inside the call.
    pub fn for_each(&mut self, mut f: impl for<'a> FnMut(Entity, Q::Item<'a>)) {
        let Some(guards) = self.data.as_mut() else {
            return;
        };
        let (which, len) = Q::shortest(guards);
        for row in 0..len {
            let e = Q::owner(guards, which, row);
            if !F::passes(&self.filter, e) {
                continue;
            }
            if let Some(slots) = Q::slots(guards, e) {
                f(e, Q::at(guards, slots));
            }
        }
    }

    /// The components of one entity, or `None` if it does not match.
    pub fn get(&mut self, e: Entity) -> Option<Q::Item<'_>> {
        let guards = self.data.as_mut()?;
        if !F::passes(&self.filter, e) {
            return None;
        }
        let slots = Q::slots(guards, e)?;
        Some(Q::at(guards, slots))
    }

    /// The entities that match, in the order [`Self::for_each`] visits
    /// them: for a system that must decide what to change before
    /// changing it.
    pub fn entities(&self) -> Vec<Entity> {
        let Some(guards) = self.data.as_ref() else {
            return Vec::new();
        };
        let (which, len) = Q::shortest(guards);
        (0..len)
            .map(|row| Q::owner(guards, which, row))
            .filter(|&e| F::passes(&self.filter, e) && Q::slots(guards, e).is_some())
            .collect()
    }

    /// How many entities match.
    pub fn count(&self) -> usize {
        let Some(guards) = self.data.as_ref() else {
            return 0;
        };
        let (which, len) = Q::shortest(guards);
        (0..len)
            .map(|row| Q::owner(guards, which, row))
            .filter(|&e| F::passes(&self.filter, e) && Q::slots(guards, e).is_some())
            .count()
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
    struct D;
    struct Never;
    /// (An entity is spawned with something: this, where a test wants
    /// to give it the rest one kind at a time.)
    struct Mark;

    /// A world of forty entities, each with whichever of A, B, C and D
    /// the bits of its number say.
    fn world() -> (World, Vec<(Entity, u32)>) {
        let mut world = World::new();
        world.register::<A>();
        world.register::<B>();
        world.register::<C>();
        world.register::<D>();
        let mut made = Vec::new();
        for n in 0..40u32 {
            let e = world.spawn((Mark,));
            if n & 1 != 0 {
                world.insert(e, A(n));
            }
            if n & 2 != 0 {
                world.insert(e, B(n * 10));
            }
            if n % 3 == 0 {
                world.insert(e, C(n * 100));
            }
            if n % 5 == 0 {
                world.insert(e, D);
            }
            made.push((e, n));
        }
        (world, made)
    }

    #[test]
    fn a_query_finds_who_has_every_kind_named() {
        let (world, made) = world();
        let mut two = Vec::new();
        world.query::<(&A, &B)>().for_each(|e, (a, b)| two.push((e, a.0, b.0)));
        let mut want: Vec<_> = made
            .iter()
            .filter(|(_, n)| n & 3 == 3)
            .map(|&(e, n)| (e, n, n * 10))
            .collect();
        two.sort_by_key(|t| t.0.index);
        want.sort_by_key(|t| t.0.index);
        assert_eq!(two, want);
        assert!(!two.is_empty());

        let mut three = 0;
        world.query::<(&A, &B, &C)>().for_each(|_, (a, b, c)| {
            assert_eq!((b.0, c.0), (a.0 * 10, a.0 * 100));
            three += 1;
        });
        assert_eq!(three, made.iter().filter(|(_, n)| n & 3 == 3 && n % 3 == 0).count());
        assert_eq!(world.query::<(&A, &B, &C)>().count(), three);
        assert_eq!(world.query::<(&A,)>().count(), 20);
    }

    #[test]
    fn two_kinds_are_changed_at_once() {
        let (world, made) = world();
        world.query::<(&mut A, &mut B)>().for_each(|_, (a, b)| {
            std::mem::swap(&mut a.0, &mut b.0);
        });
        for (e, n) in made {
            if n & 3 == 3 {
                assert_eq!(*world.get::<A>(e).unwrap(), A(n * 10));
                assert_eq!(*world.get::<B>(e).unwrap(), B(n));
            } else if n & 1 != 0 {
                assert_eq!(*world.get::<A>(e).unwrap(), A(n));
            }
        }
    }

    #[test]
    fn with_and_without_narrow_a_query() {
        let (world, made) = world();
        let count = |f: &dyn Fn(u32) -> bool| made.iter().filter(|(_, n)| f(*n)).count();
        assert_eq!(
            world.query_filtered::<(&A,), With<D>>().count(),
            count(&|n| n & 1 != 0 && n % 5 == 0)
        );
        assert_eq!(
            world.query_filtered::<(&A,), Without<D>>().count(),
            count(&|n| n & 1 != 0 && n % 5 != 0)
        );
        assert_eq!(
            world.query_filtered::<(&A,), (With<B>, Without<C>)>().count(),
            count(&|n| n & 3 == 3 && n % 3 != 0)
        );
        // A kind nobody was ever given: with it nobody, without it all.
        assert_eq!(world.query_filtered::<(&A,), With<Never>>().count(), 0);
        assert_eq!(world.query_filtered::<(&A,), Without<Never>>().count(), 20);
    }

    #[test]
    fn a_query_of_a_kind_no_one_has_is_empty() {
        let (world, _) = world();
        let mut seen = 0;
        world.query::<(&A, &Never)>().for_each(|_, _| seen += 1);
        world.query::<(&mut Never,)>().for_each(|_, _| seen += 1);
        assert_eq!(seen, 0);
    }

    #[test]
    fn a_query_gets_one_entity() {
        let (world, made) = world();
        let both = made.iter().find(|(_, n)| n & 3 == 3 && n % 5 != 0).unwrap().0;
        let one = made.iter().find(|(_, n)| n & 3 == 1).unwrap().0;
        let mut query = world.query_filtered::<(&mut A, &B), Without<D>>();
        let (a, b) = query.get(both).unwrap();
        a.0 += b.0;
        assert!(query.get(one).is_none());
        let barred = made.iter().find(|(_, n)| n & 3 == 3 && n % 5 == 0).unwrap().0;
        assert!(query.get(barred).is_none());
        assert!(query.entities().contains(&both) && !query.entities().contains(&barred));
        drop(query);
        let n = made.iter().find(|(e, _)| *e == both).unwrap().1;
        assert_eq!(*world.get::<A>(both).unwrap(), A(n + n * 10));
    }

    #[test]
    fn a_kind_read_twice_is_only_read() {
        let (world, _) = world();
        let mut seen = 0;
        world.query::<(&A, &A)>().for_each(|_, (a, b)| {
            assert_eq!(a, b);
            seen += 1;
        });
        assert_eq!(seen, 20);
    }

    #[test]
    #[should_panic(expected = "twice")]
    fn a_query_does_not_name_a_kind_twice_to_write() {
        let (world, _) = world();
        world.query::<(&mut A, &A)>();
    }

    #[test]
    #[should_panic(expected = "twice")]
    fn a_query_does_not_filter_on_what_it_writes() {
        let (world, _) = world();
        world.query_filtered::<(&mut A,), With<A>>();
    }

    #[test]
    #[should_panic(expected = "is already held")]
    fn a_query_does_not_write_what_is_held() {
        let (world, _) = world();
        let _held = world.read::<A>();
        world.query::<(&mut A, &B)>();
    }

    #[test]
    #[should_panic(expected = "is being written")]
    fn a_query_does_not_read_what_is_written() {
        let (world, _) = world();
        let _held = world.write::<B>();
        world.query::<(&A, &B)>();
    }

    #[test]
    fn queries_that_only_read_may_overlap() {
        let (world, _) = world();
        let mut pairs = 0;
        world.query::<(&A, &B)>().for_each(|_, _| {
            world.query::<(&B, &C)>().for_each(|_, _| pairs += 1);
        });
        assert!(pairs > 0);
    }

    #[test]
    fn what_a_query_puts_off_is_done_after() {
        let (mut world, made) = world();
        let before = world.len();
        world.query::<(&A, &B)>().for_each(|e, _| world.despawn_later(e));
        assert_eq!(world.len(), before);
        world.apply_deferred();
        let gone = made.iter().filter(|(_, n)| n & 3 == 3).count();
        assert_eq!(world.len(), before - gone);
        assert_eq!(world.query::<(&A, &B)>().count(), 0);
    }

    /// The same answers as looking every entity up by hand, through a
    /// long run of comings and goings.
    #[test]
    fn a_query_matches_a_naive_model_through_random_change() {
        let mut world = World::new();
        world.register::<A>();
        world.register::<B>();
        world.register::<C>();
        let mut model: Vec<(Entity, [Option<u32>; 3])> = Vec::new();
        let mut most = 0;
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for step in 0..6000u32 {
            let r = next();
            let pick = (r >> 8) as usize;
            // (two come for each one that goes, so that there are people
            // to find)
            match r % 6 {
                0 | 5 => {
                    let e = world.spawn((Mark,));
                    model.push((e, [None; 3]));
                }
                1 if !model.is_empty() => {
                    let (e, _) = model.swap_remove(pick % model.len());
                    assert!(world.despawn(e));
                }
                2 | 3 if !model.is_empty() => {
                    let at = pick % model.len();
                    let (e, has) = &mut model[at];
                    match (r >> 40) % 3 {
                        0 => {
                            world.insert(*e, A(step));
                            has[0] = Some(step);
                        }
                        1 => {
                            world.insert(*e, B(step));
                            has[1] = Some(step);
                        }
                        _ => {
                            world.insert(*e, C(step));
                            has[2] = Some(step);
                        }
                    }
                }
                4 if !model.is_empty() => {
                    let at = pick % model.len();
                    let (e, has) = &mut model[at];
                    match (r >> 40) % 3 {
                        0 => {
                            world.remove::<A>(*e);
                            has[0] = None;
                        }
                        1 => {
                            world.remove::<B>(*e);
                            has[1] = None;
                        }
                        _ => {
                            world.remove::<C>(*e);
                            has[2] = None;
                        }
                    }
                }
                _ => {}
            }
            if step % 37 != 0 {
                continue;
            }
            let mut got = Vec::new();
            world.query_filtered::<(&A, &mut B), Without<C>>().for_each(|e, (a, b)| got.push((e, a.0, b.0)));
            let mut want: Vec<_> = model
                .iter()
                .filter_map(|(e, has)| match has {
                    [Some(a), Some(b), None] => Some((*e, *a, *b)),
                    _ => None,
                })
                .collect();
            got.sort_by_key(|t| (t.0.index, t.0.generation));
            want.sort_by_key(|t| (t.0.index, t.0.generation));
            assert_eq!(got, want, "after {step} steps");
            most = most.max(got.len());
        }
        assert!(most > 20, "the query never found more than {most}");
    }

    #[test]
    fn a_world_goes_to_another_thread() {
        fn is_send<T: Send>() {}
        is_send::<World>();
        is_send::<crate::app::Sim>();
    }
}
