//! Entities whose transforms can affect a visible manual placement.
use super::*;

/// Each entry counts the entity's own placement and its direct children
/// with at least one placement. An ancestor only needs updating when
/// a child crosses zero. IDs stay stable when a file row is inserted.
#[derive(Default, Debug, PartialEq)]
pub(crate) struct Targets(BTreeMap<Id, usize>);

impl Targets {
    pub fn contains(&self, id: &Id) -> bool {
        self.0.contains_key(id)
    }

    pub fn add(&mut self, stage: &Stage, row: usize) {
        let mut next = Some(row);
        while let Some(row) = next {
            let count = self.0.entry(stage.id(row)).or_default();
            *count += 1;
            if *count > 1 {
                break;
            }
            next = stage.parents[row];
        }
    }

    pub fn remove(&mut self, stage: &Stage, row: usize) {
        let mut next = Some(row);
        while let Some(row) = next {
            let id = stage.id(row);
            let count = self.0.get_mut(&id).expect("indexed visible placement");
            *count -= 1;
            if *count != 0 {
                break;
            }
            self.0.remove(&id);
            next = stage.parents[row];
        }
    }
}

/// Share the same validation between full composition and structural edits.
/// Disabling a record never needs to reload an asset which is going away.
pub(crate) fn visible<'a, T>(
    stage: &Stage,
    registry: &Registry,
    adding: bool,
    rows: impl Iterator<Item = (T, &'a Record, WorldTransform)>,
    mut visit: impl FnMut(T, &'a Record, WorldTransform),
) -> Result<()> {
    let mut layers = None;
    let mut checked_models = BTreeSet::new();
    for (key, entity, pose) in rows {
        let Some(fields) = entity.parts.get(Placed::NAME) else {
            continue;
        };
        let part: Placed = fields.to()?;
        if hidden_layer(stage, &part.layer) {
            continue;
        }
        if adding {
            let layers = match &layers {
                Some(names) => names,
                None => layers.insert(
                    stage
                        .defs_of::<LayerDef>()?
                        .into_iter()
                        .filter_map(|(name, row)| {
                            matches!(
                                row.is,
                                LayerIs::Placed {
                                    by: PlacementBy::List,
                                    ..
                                }
                            )
                            .then_some(name)
                        })
                        .collect::<BTreeSet<_>>(),
                ),
            };
            ensure!(
                layers.contains(part.layer.as_str()),
                "Placed {:?} names missing list layer {:?}",
                entity.id.0,
                part.layer
            );
            check_pose(pose, &entity.id.0)?;
            if checked_models.insert(part.model.clone()) {
                let (from, _) = model_member(stage, &part.model)?;
                match from {
                    ModelRef::Made { by, .. } => ensure!(
                        registry.model_makers.contains_key(by.as_str()),
                        "unregistered model maker {by:?}"
                    ),
                    ModelRef::File(path) => {
                        ensure!(path.is_file(), "missing model file {}", path.display())
                    }
                }
            }
        }
        visit(key, entity, pose);
    }
    Ok(())
}

/// Validate authored references on scene open, before any generator runs.
pub(crate) fn validate(stage: &Stage, registry: &Registry) -> Result<Targets> {
    let mut targets = Targets::default();
    let rows = stage
        .entities
        .iter()
        .enumerate()
        .filter(|(row, _)| stage.in_use[*row])
        .map(|(row, record)| (row, record, stage.placed(row)));
    visible(stage, registry, true, rows, |row, _, _| {
        targets.add(stage, row)
    })?;
    Ok(targets)
}
