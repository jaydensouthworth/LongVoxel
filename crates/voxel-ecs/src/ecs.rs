//! The engine's own entity-component store.
//!
//! An *entity* is a number. What it is, is the *components* it carries:
//! plain values, each kind kept packed together for all the entities
//! that have one ([`Storage`], a sparse set - a walk over one kind of
//! component is a walk over an array). What happens to them is *systems*:
//! functions given the [`World`], run in the order a simulation says
//! (`app`). Things there is one of - the time, a configuration, a cache -
//! are *resources*.
//!
//! A system takes what it needs from the world as guards - `read::<T>()`,
//! `write::<T>()`, `resource::<T>()` - any number of different kinds at
//! once; asking for one kind twice, with one of the two to write, is a
//! mistake in the system and stops the program saying so. What would
//! change which entities there are while their components are held is
//! put off ([`World::despawn_later`], [`World::later`]) until the system
//! has returned.
//!
//! An entity's number means something in its own world, and while the
//! entity is there: one that is gone names nothing, and nothing can be
//! done to the world through it. What a thing is called anywhere else -
//! in a file, in another world - is an id (`id`), which the world finds
//! its entity by.
//!
//! Nothing here is from outside: any `Send + 'static` type is a
//! component or a resource, with nothing to derive.

use crate::id::{Id, Ids};
// (Queries are a world's own, and are found where a world is: a crate
// that has the store under another name gets them with it.)
pub use crate::group::{Kinds, Rows};
pub use crate::link::{Fate, Link, Links, Living, Relation};
pub use crate::query::{Fetch, Filter, Query, QueryData, With, Without};
use std::any::{Any, TypeId};
use std::cell::{Ref, RefCell, RefMut};
use std::collections::HashMap;

/// An entity: which slot, and which of the entities that slot has held
/// (a slot is used again once its entity is gone; the old number then
/// names nothing).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Entity {
    pub index: u32,
    pub generation: u32,
}

const NONE: u32 = u32::MAX;

/// All the components of one kind: packed, in no particular order.
pub struct Storage<T> {
    dense: Vec<T>,
    owners: Vec<Entity>,
    /// By entity slot: where in `dense` its component is.
    sparse: Vec<u32>,
    /// Whether the world keeps this kind packed in one order with
    /// others (`group`). Its rows are then the world's to move.
    grouped: bool,
}

impl<T> Default for Storage<T> {
    fn default() -> Self {
        Self { dense: Vec::new(), owners: Vec::new(), sparse: Vec::new(), grouped: false }
    }
}

/// Said by what would move the rows of one kind of a group and not the
/// rest.
fn kept<T>(what: &str) -> String {
    format!(
        "{} is kept packed by a group: {what} goes through the world (World::insert, World::remove, World::swap_rows)",
        name::<T>()
    )
}

impl<T> Storage<T> {
    pub fn len(&self) -> usize {
        self.dense.len()
    }

    pub fn is_empty(&self) -> bool {
        self.dense.is_empty()
    }

    /// Current position in the packed column. Only valid until the next
    /// structural change. Keep the entity itself across system boundaries.
    #[inline]
    pub fn slot(&self, e: Entity) -> Option<usize> {
        let at = *self.sparse.get(e.index as usize)?;
        (at != NONE && self.owners[at as usize] == e).then_some(at as usize)
    }

    /// Exchange two packed rows without changing component ownership.
    /// This lets a streaming system keep a frequently visited subset
    /// contiguous, e.g. in the same order as a second component type.
    /// As with slice::swap, both slots must be in bounds.
    ///
    /// Not for a kind the world keeps packed in a group: that stops the
    /// program, since the other kinds of the group would not follow.
    pub fn swap_slots(&mut self, a: usize, b: usize) {
        assert!(!self.grouped, "{}", kept::<T>("changing the order of its rows"));
        self.swap_rows(a, b);
    }

    pub(crate) fn swap_rows(&mut self, a: usize, b: usize) {
        self.dense.swap(a, b);
        self.owners.swap(a, b);
        self.sparse[self.owners[a].index as usize] = a as u32;
        self.sparse[self.owners[b].index as usize] = b as u32;
    }

    pub fn contains(&self, e: Entity) -> bool {
        self.slot(e).is_some()
    }

    #[inline]
    pub fn get(&self, e: Entity) -> Option<&T> {
        self.slot(e).map(|at| &self.dense[at])
    }

    #[inline]
    pub fn get_mut(&mut self, e: Entity) -> Option<&mut T> {
        self.slot(e).map(|at| &mut self.dense[at])
    }

    /// Give `e` this component (in place of the one it had, which is
    /// returned).
    ///
    /// The crate's own, where it was anyone's: a storage cannot tell
    /// whether `e` is alive, and takes whatever it is handed. Handed an
    /// entity that is gone, it pointed that entity's slot at the new
    /// component - and the entity that has the slot now, if it had one
    /// of this kind, was left with a component nobody could find by it,
    /// which went on being walked over and was never taken out. So the
    /// ways in are those that can ask first: [`World::insert`], and
    /// [`Write::insert`] for a system that holds the kind.
    pub(crate) fn insert(&mut self, e: Entity, value: T) -> Option<T> {
        if let Some(at) = self.slot(e) {
            return Some(std::mem::replace(&mut self.dense[at], value));
        }
        let i = e.index as usize;
        if self.sparse.len() <= i {
            self.sparse.resize(i + 1, NONE);
        }
        self.sparse[i] = self.dense.len() as u32;
        self.dense.push(value);
        self.owners.push(e);
        None
    }

    /// Take an entity's component away. Not for a kind the world keeps
    /// packed in a group (use [`World::remove`]): that stops the program.
    pub fn remove(&mut self, e: Entity) -> Option<T> {
        assert!(!self.grouped, "{}", kept::<T>("taking one away"));
        self.take(e)
    }

    pub(crate) fn take(&mut self, e: Entity) -> Option<T> {
        let at = self.slot(e)?;
        self.sparse[e.index as usize] = NONE;
        let value = self.dense.swap_remove(at);
        self.owners.swap_remove(at);
        if let Some(moved) = self.owners.get(at) {
            self.sparse[moved.index as usize] = at as u32;
        }
        Some(value)
    }

    /// The entities that have one, in the order the components lie in.
    pub fn entities(&self) -> &[Entity] {
        &self.owners
    }

    /// Packed components, in the same order as [`Self::entities`].
    /// Structural changes can move a component. Keep the entity when
    /// referring to it beyond this borrow, even across other storages.
    pub fn values(&self) -> &[T] {
        &self.dense
    }

    /// Lend the packed data directly to a solver or parallel slice
    /// operation. The owner of each slot stays fixed, so swapping the
    /// values also exchanges which entity has which value.
    pub fn values_mut(&mut self) -> &mut [T] {
        &mut self.dense
    }

    pub fn iter(&self) -> impl Iterator<Item = (Entity, &T)> {
        self.owners.iter().copied().zip(self.dense.iter())
    }

    pub fn iter_mut(&mut self) -> impl Iterator<Item = (Entity, &mut T)> {
        self.owners.iter().copied().zip(self.dense.iter_mut())
    }
}

pub(crate) trait AnyStorage: Send {
    fn drop_entity(&mut self, e: Entity);
    /// Where an entity's component lies, and the moving of rows, for a
    /// world that keeps kinds packed together without naming them.
    fn row(&self, e: Entity) -> Option<usize>;
    fn owner(&self, row: usize) -> Entity;
    fn count(&self) -> usize;
    fn swap(&mut self, a: usize, b: usize);
    fn grouped(&self) -> bool;
    fn set_grouped(&mut self);
    /// Whether `e` has one, and what the kind is called: asked of every
    /// kind there is, by whoever wants to know what an entity is made
    /// of and cannot name the kinds ([`World::kinds_of`]).
    fn contains(&self, e: Entity) -> bool;
    fn name(&self) -> &'static str;
    fn as_any(&self) -> &dyn Any;
    fn as_any_mut(&mut self) -> &mut dyn Any;
}

impl<T: Send + 'static> AnyStorage for Storage<T> {
    fn drop_entity(&mut self, e: Entity) {
        self.take(e);
    }

    fn row(&self, e: Entity) -> Option<usize> {
        self.slot(e)
    }

    fn owner(&self, row: usize) -> Entity {
        self.owners[row]
    }

    fn count(&self) -> usize {
        self.dense.len()
    }

    fn swap(&mut self, a: usize, b: usize) {
        self.swap_rows(a, b);
    }

    fn grouped(&self) -> bool {
        self.grouped
    }

    fn set_grouped(&mut self) {
        self.grouped = true;
    }

    fn contains(&self, e: Entity) -> bool {
        Storage::contains(self, e)
    }

    fn name(&self) -> &'static str {
        name::<T>()
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

/// All the components of a kind, held to change: what [`World::write`]
/// gives. It is the kind's [`Storage`] and is used as one, with the one
/// thing more that a storage cannot do by itself - give an entity a
/// component - because it knows the world it is held in, and so who is
/// alive. (Who is alive cannot change while it is held: that takes the
/// whole world.)
///
/// ```
/// let mut world = voxel_ecs::ecs::World::new();
/// let e = world.spawn((1u32,));
/// let mut held = world.write::<u32>();
/// assert_eq!(held.insert(e, 2), Some(1));
/// ```
///
/// The storage's own `insert` is not to be had from outside the crate
/// (see there): this does not compile, and it is the last line of it
/// that does not.
///
/// ```compile_fail
/// let mut world = voxel_ecs::ecs::World::new();
/// let e = world.spawn((1u32,));
/// let mut held = world.write::<u32>();
/// assert_eq!(voxel_ecs::ecs::Storage::insert(&mut *held, e, 2), Some(1));
/// ```
pub struct Write<'w, T> {
    storage: RefMut<'w, Storage<T>>,
    world: &'w World,
}

impl<T> Write<'_, T> {
    /// Give a living entity this component (in place of the one it had,
    /// which is returned). An entity that is gone is given nothing.
    ///
    /// Of a kind the world keeps packed in a group, a component can be
    /// replaced here and not newly given (the entity might then belong
    /// in the group, and the other kinds are not held to move): that
    /// stops the program. [`World::insert`] gives it.
    pub fn insert(&mut self, e: Entity, value: T) -> Option<T> {
        if !self.world.is_alive(e) {
            return None;
        }
        assert!(
            !self.storage.grouped || self.storage.contains(e),
            "{}",
            kept::<T>("giving one to an entity that has none")
        );
        self.storage.insert(e, value)
    }
}

impl<T> std::ops::Deref for Write<'_, T> {
    type Target = Storage<T>;

    #[inline]
    fn deref(&self) -> &Storage<T> {
        &self.storage
    }
}

impl<T> std::ops::DerefMut for Write<'_, T> {
    #[inline]
    fn deref_mut(&mut self) -> &mut Storage<T> {
        &mut self.storage
    }
}

/// Components to give an entity together: a tuple of them (up to eight),
/// or a type that says how.
pub trait Bundle {
    fn give(self, world: &mut World, e: Entity);
}

macro_rules! tuple_bundle {
    ($($t:ident),+) => {
        impl<$($t: Send + 'static),+> Bundle for ($($t,)+) {
            #[allow(non_snake_case)]
            fn give(self, world: &mut World, e: Entity) {
                let ($($t,)+) = self;
                $(world.insert(e, $t);)+
            }
        }
    };
}
tuple_bundle!(A);
tuple_bundle!(A, B);
tuple_bundle!(A, B, C);
tuple_bundle!(A, B, C, D);
tuple_bundle!(A, B, C, D, E);
tuple_bundle!(A, B, C, D, E, F);
tuple_bundle!(A, B, C, D, E, F, G);
tuple_bundle!(A, B, C, D, E, F, G, H);

type Deferred = Box<dyn FnOnce(&mut World) + Send>;

#[derive(Default)]
pub struct World {
    pub(crate) generations: Vec<u32>,
    pub(crate) alive: Vec<bool>,
    free: Vec<u32>,
    count: usize,
    pub(crate) storages: HashMap<TypeId, RefCell<Box<dyn AnyStorage>>>,
    resources: HashMap<TypeId, RefCell<Box<dyn Any + Send>>>,
    /// The kinds of component that name other entities and are kept up
    /// when one is despawned (`link`), in the order they were registered.
    pub(crate) links: Vec<crate::link::Rule>,
    /// The sets of kinds kept packed together (`group`).
    pub(crate) groups: Vec<crate::group::Group>,
    deferred: RefCell<Vec<Deferred>>,
    /// Which entity is found by which id (`id`).
    pub(crate) ids: Ids,
}

fn name<T>() -> &'static str {
    std::any::type_name::<T>()
}

impl World {
    pub fn new() -> Self {
        Self::default()
    }

    /// How many entities there are.
    pub fn len(&self) -> usize {
        self.count
    }

    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    pub fn is_alive(&self, e: Entity) -> bool {
        self.alive.get(e.index as usize).copied().unwrap_or(false)
            && self.generations[e.index as usize] == e.generation
    }

    /// The entities there are, in the order of their slots.
    pub fn entities(&self) -> impl Iterator<Item = Entity> + '_ {
        self.alive
            .iter()
            .zip(&self.generations)
            .enumerate()
            .filter(|(_, (alive, _))| **alive)
            .map(|(index, (_, &generation))| Entity { index: index as u32, generation })
    }

    /// What an entity is made of: the kinds of component it carries, by
    /// name - as Rust calls the types, which is what this store knows
    /// them by - and in the order of the names, so that it is the same
    /// list from one run to the next. None for an entity that is gone.
    ///
    /// A reading of every kind there is: asked while one of them is
    /// held to write, it stops the program saying so (and cannot say
    /// which - the name is the held thing's to give).
    pub fn kinds_of(&self, e: Entity) -> Vec<&'static str> {
        let mut kinds: Vec<&'static str> = self
            .storages
            .values()
            .filter_map(|cell| {
                let kind = cell
                    .try_borrow()
                    .unwrap_or_else(|_| panic!("a kind of component is being written: what {e:?} is made of cannot be said"));
                kind.contains(e).then(|| kind.name())
            })
            .collect();
        kinds.sort_unstable();
        kinds
    }

    /// A new entity with these components.
    pub fn spawn(&mut self, bundle: impl Bundle) -> Entity {
        let index = match self.free.pop() {
            Some(i) => i,
            None => {
                self.generations.push(0);
                self.alive.push(false);
                self.generations.len() as u32 - 1
            }
        };
        self.alive[index as usize] = true;
        self.count += 1;
        let e = Entity { index, generation: self.generations[index as usize] };
        bundle.give(self, e);
        e
    }

    /// Take an entity and all its components out of the world. False if
    /// it was not in it.
    ///
    /// Where kinds of component have been registered as links
    /// ([`Self::keep_links`]), whatever named this entity is settled
    /// before this returns: cleared, taken off its holder, or its
    /// holder despawned too, and so on down.
    pub fn despawn(&mut self, e: Entity) -> bool {
        let gone = self.take_out(e);
        if gone && !self.links.is_empty() {
            self.settle_links();
        }
        gone
    }

    /// Despawn several entities and settle links once for all of them
    /// (each [`Self::despawn`] by itself reads every link there is).
    /// How many of them were in the world.
    pub fn despawn_all(&mut self, entities: impl IntoIterator<Item = Entity>) -> usize {
        let gone = entities.into_iter().filter(|&e| self.take_out(e)).count();
        if gone > 0 && !self.links.is_empty() {
            self.settle_links();
        }
        gone
    }

    /// An entity and its components out of the world, with nothing done
    /// about who named it.
    pub(crate) fn take_out(&mut self, e: Entity) -> bool {
        if !self.is_alive(e) {
            return false;
        }
        // (the id it was found by finds nothing from now on. Looked for
        // only in a world where ids have been given at all: one in
        // which none has - the simulation's, with its thousands of
        // pieces come and gone - pays one test here, and nothing by the
        // entity.)
        if !self.ids.is_empty() {
            if let Some(id) = self.remove::<Id>(e) {
                self.ids.forget(id, e);
            }
        }
        // (out of whatever groups it is packed in first, so that the
        // rows that take its places are not the groups' own)
        if !self.groups.is_empty() {
            self.leave_all(e);
        }
        for s in self.storages.values_mut() {
            s.get_mut().drop_entity(e);
        }
        self.alive[e.index as usize] = false;
        self.generations[e.index as usize] += 1;
        self.free.push(e.index);
        self.count -= 1;
        true
    }

    /// Make room for a kind of component (done by the first `insert` of
    /// one; a system that may run before any exists says so first, so
    /// that it finds an empty storage and not none).
    pub fn register<T: Send + 'static>(&mut self) {
        self.storages
            .entry(TypeId::of::<T>())
            .or_insert_with(|| RefCell::new(Box::new(Storage::<T>::default())));
    }

    /// Give a living entity a component (in place of one it had).
    pub fn insert<T: Send + 'static>(&mut self, e: Entity, value: T) {
        if !self.is_alive(e) {
            return;
        }
        self.register::<T>();
        let s = self.storages.get_mut(&TypeId::of::<T>()).unwrap().get_mut();
        let storage = s.as_any_mut().downcast_mut::<Storage<T>>().unwrap();
        let new = storage.insert(e, value).is_none();
        if new && storage.grouped {
            self.join(TypeId::of::<T>(), e);
        }
    }

    /// Take a component off an entity, and return it.
    pub fn remove<T: Send + 'static>(&mut self, e: Entity) -> Option<T> {
        let grouped = self.storages.get_mut(&TypeId::of::<T>())?.get_mut().grouped();
        if grouped {
            self.leave(TypeId::of::<T>(), e);
        }
        let s = self.storages.get_mut(&TypeId::of::<T>())?.get_mut();
        s.as_any_mut().downcast_mut::<Storage<T>>().unwrap().take(e)
    }

    fn cell<T: 'static>(&self) -> &RefCell<Box<dyn AnyStorage>> {
        self.storages
            .get(&TypeId::of::<T>())
            .unwrap_or_else(|| panic!("no component of kind {} has been registered", name::<T>()))
    }

    /// All components of a kind, to read.
    pub fn read<T: Send + 'static>(&self) -> Ref<'_, Storage<T>> {
        self.try_read::<T>()
            .unwrap_or_else(|| panic!("no component of kind {} has been registered", name::<T>()))
    }

    /// Read an optional component kind without creating an empty storage.
    pub fn try_read<T: Send + 'static>(&self) -> Option<Ref<'_, Storage<T>>> {
        let cell = self.storages.get(&TypeId::of::<T>())?;
        let guard = cell.try_borrow().unwrap_or_else(|_| panic!("{} is being written", name::<T>()));
        Some(Ref::map(guard, |s| s.as_any().downcast_ref::<Storage<T>>().unwrap()))
    }

    /// All components of a kind, to change.
    pub fn write<T: Send + 'static>(&self) -> Write<'_, T> {
        let cell = self.cell::<T>();
        let guard = cell.try_borrow_mut().unwrap_or_else(|_| panic!("{} is already held", name::<T>()));
        Write { storage: RefMut::map(guard, |s| s.as_any_mut().downcast_mut::<Storage<T>>().unwrap()), world: self }
    }

    /// All components of a kind, to change, where the kind may never
    /// have been registered (then there is nothing to hold, and `None`).
    /// As [`Self::write`], a kind that is already held stops the program.
    pub fn try_write<T: Send + 'static>(&self) -> Option<Write<'_, T>> {
        Some(Write { storage: self.storage_mut::<T>()?, world: self })
    }

    /// The storage of a kind held to change, for the crate's own use
    /// (a query holds several kinds at once and has no need of what a
    /// [`Write`] adds).
    pub(crate) fn storage_mut<T: Send + 'static>(&self) -> Option<RefMut<'_, Storage<T>>> {
        let cell = self.storages.get(&TypeId::of::<T>())?;
        let guard = cell.try_borrow_mut().unwrap_or_else(|_| panic!("{} is already held", name::<T>()));
        Some(RefMut::map(guard, |s| s.as_any_mut().downcast_mut::<Storage<T>>().unwrap()))
    }

    /// One entity's component of a kind.
    pub fn get<T: Send + 'static>(&self, e: Entity) -> Option<Ref<'_, T>> {
        let cell = self.storages.get(&TypeId::of::<T>())?;
        // (as `read` and `write` do: a kind asked for while it is held
        // the other way is named, where the cell by itself said only
        // that something was borrowed)
        let guard = cell.try_borrow().unwrap_or_else(|_| panic!("{} is being written", name::<T>()));
        Ref::filter_map(guard, |s| s.as_any().downcast_ref::<Storage<T>>().unwrap().get(e)).ok()
    }

    pub fn get_mut<T: Send + 'static>(&self, e: Entity) -> Option<RefMut<'_, T>> {
        let cell = self.storages.get(&TypeId::of::<T>())?;
        let guard = cell.try_borrow_mut().unwrap_or_else(|_| panic!("{} is already held", name::<T>()));
        RefMut::filter_map(guard, |s| s.as_any_mut().downcast_mut::<Storage<T>>().unwrap().get_mut(e)).ok()
    }

    pub fn insert_resource<T: Send + 'static>(&mut self, value: T) {
        self.resources.insert(TypeId::of::<T>(), RefCell::new(Box::new(value)));
    }

    /// Take the one value of a kind out of the world: the value, or
    /// nothing if the world had none.
    pub fn remove_resource<T: Send + 'static>(&mut self) -> Option<T> {
        let cell = self.resources.remove(&TypeId::of::<T>())?;
        Some(*cell.into_inner().downcast::<T>().unwrap())
    }

    pub fn has_resource<T: 'static>(&self) -> bool {
        self.resources.contains_key(&TypeId::of::<T>())
    }

    fn resource_cell<T: 'static>(&self) -> &RefCell<Box<dyn Any + Send>> {
        self.resources
            .get(&TypeId::of::<T>())
            .unwrap_or_else(|| panic!("there is no resource {}", name::<T>()))
    }

    /// The one value of a kind, to read.
    pub fn resource<T: Send + 'static>(&self) -> Ref<'_, T> {
        let guard = self.resource_cell::<T>().try_borrow().unwrap_or_else(|_| panic!("{} is being written", name::<T>()));
        Ref::map(guard, |r| r.downcast_ref::<T>().unwrap())
    }

    /// The one value of a kind, to change.
    pub fn resource_mut<T: Send + 'static>(&self) -> RefMut<'_, T> {
        let guard =
            self.resource_cell::<T>().try_borrow_mut().unwrap_or_else(|_| panic!("{} is already held", name::<T>()));
        RefMut::map(guard, |r| r.downcast_mut::<T>().unwrap())
    }

    /// Have `f` run on the world once nothing of it is held: after the
    /// system that asks has returned.
    pub fn later(&self, f: impl FnOnce(&mut World) + Send + 'static) {
        self.deferred.borrow_mut().push(Box::new(f));
    }

    /// Have an entity despawned once nothing of the world is held.
    pub fn despawn_later(&self, e: Entity) {
        self.later(move |w| {
            w.despawn(e);
        });
    }

    /// Do what was put off (a simulation does, after each system).
    pub fn apply_deferred(&mut self) {
        loop {
            let jobs = std::mem::take(self.deferred.get_mut());
            if jobs.is_empty() {
                break;
            }
            for job in jobs {
                job(self);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, PartialEq, Clone, Copy)]
    struct Pos(f32);
    #[derive(Debug, PartialEq, Clone, Copy)]
    struct Vel(f32);

    #[test]
    fn packed_values_follow_their_owners_across_removal_and_reuse() {
        let mut w = World::new();
        let a = w.spawn((Pos(1.0),));
        let b = w.spawn((Pos(2.0), Vel(1.0)));
        let c = w.spawn((Pos(3.0),));
        assert!(w.despawn(b));
        let d = w.spawn((Pos(4.0),));
        {
            let mut p = w.write::<Pos>();
            assert_eq!(p.entities(), [a, c, d]);
            for v in p.values_mut() {
                v.0 *= 2.0;
            }
        }
        let p = w.read::<Pos>();
        assert_eq!(p.values(), [Pos(2.0), Pos(6.0), Pos(8.0)]);
        for (&e, v) in p.entities().iter().zip(p.values()) {
            assert_eq!(p.get(e), Some(v));
        }
        assert_eq!(p.get(b), None);
        assert!(w.read::<Vel>().values().is_empty());
    }

    #[test]
    fn a_streamed_subset_stays_packed_through_replacement() {
        let mut w = World::new();
        let parked = w.spawn((Pos(-1.),));
        let mut last = None;
        for i in 0..64 {
            let visitor = w.spawn((Pos(i as f32), Vel(i as f32)));
            {
                let v = w.read::<Vel>();
                let mut p = w.write::<Pos>();
                let from = p.slot(visitor).unwrap();
                let to = v.slot(visitor).unwrap();
                p.swap_slots(from, to);
                p.swap_slots(0, 0);
                assert_eq!(&p.entities()[..v.len()], v.entities());
                assert_eq!(p.get(visitor), Some(&Pos(i as f32)));
                assert_eq!(p.get(parked), Some(&Pos(-1.)));
                if let Some(gone) = last {
                    assert_eq!(p.slot(gone), None);
                }
            }
            assert!(w.despawn(visitor));
            last = Some(visitor);
        }
        assert_eq!(w.read::<Pos>().slot(parked), Some(0));
    }

    #[test]
    fn components_come_and_go_with_their_entities() {
        let mut w = World::new();
        let a = w.spawn((Pos(1.0), Vel(2.0)));
        let b = w.spawn((Pos(3.0),));
        let c = w.spawn((Pos(5.0), Vel(6.0)));
        assert_eq!(w.len(), 3);
        assert_eq!(*w.get::<Pos>(b).unwrap(), Pos(3.0));
        assert!(w.get::<Vel>(b).is_none());
        // two kinds held at once, one of them to write
        {
            let vels = w.read::<Vel>();
            let mut poss = w.write::<Pos>();
            for (e, v) in vels.iter() {
                poss.get_mut(e).unwrap().0 += v.0;
            }
        }
        assert_eq!(*w.get::<Pos>(a).unwrap(), Pos(3.0));
        assert_eq!(*w.get::<Pos>(c).unwrap(), Pos(11.0));
        // an entity gone takes its components with it, and its number
        // names nothing afterwards - not even the entity that takes its
        // slot
        assert!(w.despawn(a));
        assert!(!w.despawn(a));
        assert!(w.get::<Pos>(a).is_none());
        assert_eq!(w.read::<Pos>().len(), 2);
        assert_eq!(*w.get::<Pos>(c).unwrap(), Pos(11.0));
        let d = w.spawn((Pos(9.0),));
        assert_eq!(d.index, a.index);
        assert_ne!(d, a);
        assert!(w.get::<Pos>(a).is_none());
        assert!(w.get::<Vel>(d).is_none());
        assert_eq!(w.remove::<Pos>(d), Some(Pos(9.0)));
        assert!(w.is_alive(d));
    }

    #[test]
    fn what_is_put_off_is_done_after() {
        let mut w = World::new();
        let a = w.spawn((Pos(1.0),));
        w.insert_resource(7u32);
        {
            let poss = w.read::<Pos>();
            for (e, _) in poss.iter() {
                w.despawn_later(e);
            }
            w.later(|w| *w.resource_mut::<u32>() += 1);
            assert!(w.is_alive(a));
        }
        w.apply_deferred();
        assert!(!w.is_alive(a));
        assert_eq!(*w.resource::<u32>(), 8);
    }

    #[test]
    #[should_panic(expected = "already held")]
    fn one_kind_is_not_written_twice_at_once() {
        let mut w = World::new();
        w.spawn((Pos(1.0),));
        let _a = w.write::<Pos>();
        let _b = w.write::<Pos>();
    }

    #[test]
    fn an_entity_that_is_gone_is_given_nothing() {
        let mut w = World::new();
        let a = w.spawn((Pos(1.0),));
        let b = w.spawn((Pos(2.0),));
        assert!(w.despawn(a));
        // its slot is another entity's, which has a component of the
        // kind: the old number handed to the kind's storage was taken,
        // the slot pointed at what it brought, and `c` left with a
        // component nobody could find by it
        let c = w.spawn((Pos(3.0),));
        assert_eq!(c.index, a.index);
        w.insert(a, Pos(9.0));
        (Pos(9.0), Vel(9.0)).give(&mut w, a);
        assert_eq!(w.write::<Pos>().insert(a, Pos(9.0)), None);
        assert_eq!(*w.get::<Pos>(c).unwrap(), Pos(3.0));
        assert!(w.get::<Pos>(a).is_none());
        assert_eq!(w.read::<Pos>().iter().map(|(e, p)| (e, *p)).collect::<Vec<_>>(), [(b, Pos(2.0)), (c, Pos(3.0))]);
        // ... and one that has none of the kind, where the storage had
        // nothing to tell the old number from the new by
        w.register::<Vel>();
        assert_eq!(w.write::<Vel>().insert(a, Vel(9.0)), None);
        assert!(w.read::<Vel>().is_empty());
        assert!(w.kinds_of(a).is_empty());
        // the living are given theirs through the same door: in place
        // of the one they had, or where they had none
        assert_eq!(w.write::<Pos>().insert(c, Pos(4.0)), Some(Pos(3.0)));
        assert_eq!(w.write::<Vel>().insert(c, Vel(5.0)), None);
        assert_eq!((*w.get::<Pos>(c).unwrap(), *w.get::<Vel>(c).unwrap()), (Pos(4.0), Vel(5.0)));
        // nothing is left behind when they go: the storages hold what
        // the living have, and are empty when no one is
        assert!(w.despawn(b));
        assert_eq!(w.read::<Pos>().entities(), [c]);
        assert!(w.despawn(c));
        assert!(w.read::<Pos>().is_empty() && w.read::<Vel>().is_empty());
        assert!(w.write::<Pos>().remove(a).is_none());
        assert!(w.write::<Pos>().remove(c).is_none());
        // and who comes next finds its own, in any of those slots
        let d = w.spawn((Pos(6.0), Vel(7.0)));
        let e = w.spawn((Pos(8.0),));
        assert_eq!(w.read::<Pos>().iter().map(|(e, p)| (e, *p)).collect::<Vec<_>>(), [(d, Pos(6.0)), (e, Pos(8.0))]);
        assert_eq!(w.read::<Vel>().iter().map(|(e, v)| (e, *v)).collect::<Vec<_>>(), [(d, Vel(7.0))]);
    }

    #[test]
    fn the_living_are_listed_and_no_one_else() {
        let mut w = World::new();
        assert_eq!(w.entities().count(), 0);
        let all: Vec<Entity> = (0..6).map(|i| w.spawn((Pos(i as f32),))).collect();
        assert_eq!(w.entities().collect::<Vec<_>>(), all);
        assert!(w.despawn(all[1]) && w.despawn(all[4]));
        assert_eq!(w.entities().collect::<Vec<_>>(), [all[0], all[2], all[3], all[5]]);
        // a slot taken again is listed as the entity that has it now
        let again = w.spawn((Vel(0.0),));
        assert_eq!(again.index, all[4].index);
        assert_eq!(w.entities().collect::<Vec<_>>(), [all[0], all[2], all[3], again, all[5]]);
        // an entity is one whatever it carries: with its last component
        // taken off it is listed still
        assert_eq!(w.remove::<Vel>(again), Some(Vel(0.0)));
        assert!(w.kinds_of(again).is_empty());
        let living: Vec<Entity> = w.entities().collect();
        assert_eq!(living.len(), w.len());
        assert!(living.contains(&again) && !living.contains(&all[4]) && !living.contains(&all[1]));
        assert!(living.iter().all(|&e| w.is_alive(e)));
        // what is put off is not yet done, and then is
        w.despawn_later(all[0]);
        assert_eq!(w.entities().count(), 5);
        w.apply_deferred();
        assert_eq!(w.entities().collect::<Vec<_>>(), [all[2], all[3], again, all[5]]);
        for e in living {
            w.despawn(e);
        }
        assert_eq!(w.entities().count(), 0);
    }

    #[test]
    fn what_an_entity_is_made_of_is_said_by_name() {
        let mut w = World::new();
        let a = w.spawn((Vel(1.0), Pos(1.0)));
        let b = w.spawn((Pos(2.0),));
        // (in the order of the names, whichever came first)
        assert_eq!(w.kinds_of(a), ["voxel_ecs::ecs::tests::Pos", "voxel_ecs::ecs::tests::Vel"]);
        assert_eq!(w.kinds_of(b), ["voxel_ecs::ecs::tests::Pos"]);
        w.insert(b, 7u32);
        assert_eq!(w.kinds_of(b), ["u32", "voxel_ecs::ecs::tests::Pos"]);
        assert_eq!(w.remove::<Pos>(b), Some(Pos(2.0)));
        assert_eq!(w.kinds_of(b), ["u32"]);
        // asked while kinds are held to read: it is a reading itself
        {
            let _held = (w.read::<Pos>(), w.read::<Vel>());
            assert_eq!(w.kinds_of(a).len(), 2);
        }
        // gone, it is made of nothing - nor is who has its slot now
        // made of what it was
        assert!(w.despawn(a));
        assert!(w.kinds_of(a).is_empty());
        let c = w.spawn((Vel(3.0),));
        assert_eq!(c.index, a.index);
        assert!(w.kinds_of(a).is_empty());
        assert_eq!(w.kinds_of(c), ["voxel_ecs::ecs::tests::Vel"]);
    }

    #[test]
    #[should_panic(expected = "is being written: what Entity")]
    fn what_an_entity_is_made_of_is_not_said_while_a_kind_is_written() {
        let mut w = World::new();
        let a = w.spawn((Pos(1.0), Vel(1.0)));
        let _held = w.write::<Vel>();
        w.kinds_of(a);
    }

    #[test]
    fn a_resource_is_taken_out_whole() {
        let mut w = World::new();
        w.insert_resource(String::from("kept"));
        w.insert_resource(7u32);
        assert_eq!(w.remove_resource::<String>().as_deref(), Some("kept"));
        assert!(!w.has_resource::<String>());
        assert_eq!(w.remove_resource::<String>(), None);
        // (the others are where they were, and one can be put back)
        assert_eq!(*w.resource::<u32>(), 7);
        w.insert_resource(String::from("again"));
        assert_eq!(*w.resource::<String>(), "again");
        assert_eq!(w.remove_resource::<u32>(), Some(7));
        assert!(w.has_resource::<String>() && !w.has_resource::<u32>());
    }

    #[test]
    #[should_panic(expected = "ecs::tests::Pos is being written")]
    fn a_component_is_not_read_while_its_kind_is_written() {
        let mut w = World::new();
        let a = w.spawn((Pos(1.0),));
        let _held = w.write::<Pos>();
        let _ = w.get::<Pos>(a);
    }

    #[test]
    #[should_panic(expected = "ecs::tests::Pos is already held")]
    fn a_component_is_not_written_while_its_kind_is_held() {
        let mut w = World::new();
        let a = w.spawn((Pos(1.0),));
        let _held = w.read::<Pos>();
        let _ = w.get_mut::<Pos>(a);
    }
}
