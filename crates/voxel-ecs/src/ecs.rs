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
//! Nothing here is from outside: any `Send + 'static` type is a
//! component or a resource, with nothing to derive.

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
}

impl<T> Default for Storage<T> {
    fn default() -> Self {
        Self { dense: Vec::new(), owners: Vec::new(), sparse: Vec::new() }
    }
}

impl<T> Storage<T> {
    pub fn len(&self) -> usize {
        self.dense.len()
    }

    pub fn is_empty(&self) -> bool {
        self.dense.is_empty()
    }

    #[inline]
    fn slot(&self, e: Entity) -> Option<usize> {
        let at = *self.sparse.get(e.index as usize)?;
        (at != NONE && self.owners[at as usize] == e).then_some(at as usize)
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
    pub fn insert(&mut self, e: Entity, value: T) -> Option<T> {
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

    pub fn remove(&mut self, e: Entity) -> Option<T> {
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

    pub fn iter(&self) -> impl Iterator<Item = (Entity, &T)> {
        self.owners.iter().copied().zip(self.dense.iter())
    }

    pub fn iter_mut(&mut self) -> impl Iterator<Item = (Entity, &mut T)> {
        self.owners.iter().copied().zip(self.dense.iter_mut())
    }
}

trait AnyStorage: Send {
    fn drop_entity(&mut self, e: Entity);
    fn as_any(&self) -> &dyn Any;
    fn as_any_mut(&mut self) -> &mut dyn Any;
}

impl<T: Send + 'static> AnyStorage for Storage<T> {
    fn drop_entity(&mut self, e: Entity) {
        self.remove(e);
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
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
    generations: Vec<u32>,
    alive: Vec<bool>,
    free: Vec<u32>,
    count: usize,
    storages: HashMap<TypeId, RefCell<Box<dyn AnyStorage>>>,
    resources: HashMap<TypeId, RefCell<Box<dyn Any + Send>>>,
    deferred: RefCell<Vec<Deferred>>,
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
    pub fn despawn(&mut self, e: Entity) -> bool {
        if !self.is_alive(e) {
            return false;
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
        s.as_any_mut().downcast_mut::<Storage<T>>().unwrap().insert(e, value);
    }

    pub fn remove<T: Send + 'static>(&mut self, e: Entity) -> Option<T> {
        let s = self.storages.get_mut(&TypeId::of::<T>())?.get_mut();
        s.as_any_mut().downcast_mut::<Storage<T>>().unwrap().remove(e)
    }

    fn cell<T: 'static>(&self) -> &RefCell<Box<dyn AnyStorage>> {
        self.storages
            .get(&TypeId::of::<T>())
            .unwrap_or_else(|| panic!("no component of kind {} has been registered", name::<T>()))
    }

    /// All components of a kind, to read.
    pub fn read<T: Send + 'static>(&self) -> Ref<'_, Storage<T>> {
        let cell = self.cell::<T>();
        let guard = cell.try_borrow().unwrap_or_else(|_| panic!("{} is being written", name::<T>()));
        Ref::map(guard, |s| s.as_any().downcast_ref::<Storage<T>>().unwrap())
    }

    /// All components of a kind, to change.
    pub fn write<T: Send + 'static>(&self) -> RefMut<'_, Storage<T>> {
        let cell = self.cell::<T>();
        let guard = cell.try_borrow_mut().unwrap_or_else(|_| panic!("{} is already held", name::<T>()));
        RefMut::map(guard, |s| s.as_any_mut().downcast_mut::<Storage<T>>().unwrap())
    }

    /// One entity's component of a kind.
    pub fn get<T: Send + 'static>(&self, e: Entity) -> Option<Ref<'_, T>> {
        let cell = self.storages.get(&TypeId::of::<T>())?;
        Ref::filter_map(cell.borrow(), |s| s.as_any().downcast_ref::<Storage<T>>().unwrap().get(e)).ok()
    }

    pub fn get_mut<T: Send + 'static>(&self, e: Entity) -> Option<RefMut<'_, T>> {
        let cell = self.storages.get(&TypeId::of::<T>())?;
        RefMut::filter_map(cell.borrow_mut(), |s| s.as_any_mut().downcast_mut::<Storage<T>>().unwrap().get_mut(e)).ok()
    }

    pub fn insert_resource<T: Send + 'static>(&mut self, value: T) {
        self.resources.insert(TypeId::of::<T>(), RefCell::new(Box::new(value)));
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
}
