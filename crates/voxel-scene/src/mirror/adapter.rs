//! A plugin's typed operations at the boundary between scene and simulation.

use crate::{Cost, Fields, Home, Id, Kind, Part, Registry, WorldTransform};
use anyhow::Result;
use std::sync::Arc;
use voxel_ecs::ecs::World;

/// A prepared part owns its typed data until the worker consumes it.
pub(super) trait Update: Send {
    fn apply(self: Box<Self>, world: &mut World, id: Id);
}

struct TypedUpdate<T> {
    part: T,
    at: WorldTransform,
    apply: fn(&mut World, Id, T, WorldTransform),
}

impl<T: Part> Update for TypedUpdate<T> {
    fn apply(self: Box<Self>, world: &mut World, id: Id) {
        (self.apply)(world, id, self.part, self.at);
    }
}

pub(crate) struct Adapter {
    pub(super) check: fn(&Fields) -> Result<()>,
    pub(super) prepare: Box<dyn Fn(&Fields, WorldTransform) -> Result<Box<dyn Update>> + Send + Sync>,
    pub(super) remove: fn(&mut World, Id),
}

impl Registry {
    /// Register a scene part and its simulation behavior. The simulation
    /// entity exists under the supplied ID when either callback runs.
    /// Removing the part leaves any sibling parts and their entity alive.
    /// The upsert receives the composed transform, including parent changes.
    pub fn sim_part<T: Part>(
        &mut self,
        upsert: fn(&mut World, Id, T, WorldTransform),
        remove: fn(&mut World, Id),
    ) -> &mut Kind {
        self.sim_parts.insert(
            T::NAME,
            Arc::new(Adapter {
                check: |fields| fields.to::<T>().map(drop),
                prepare: Box::new(move |fields, at| {
                    Ok(Box::new(TypedUpdate { part: fields.to::<T>()?, at, apply: upsert }))
                }),
                remove,
            }),
        );
        let kind = self.part::<T>();
        kind.home = Home::Sim;
        kind.cost = Cost::Sim;
        kind
    }
}
