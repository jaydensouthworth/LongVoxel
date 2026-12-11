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
pub(crate) fn visible<'a>(
    stage: &Stage,
    registry: &Registry,
    adding: bool,
    rows: impl Iterator<Item = Result<Candidate<'a>>>,
    mut visit: impl FnMut(Candidate<'a>),
) -> Result<()> {
    let mut layers = None;
    let mut checked_models = BTreeSet::new();
    for row in rows {
        let row = row?;
        let part = &row.part;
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
                row.entity.id.0,
                part.layer
            );
            check_pose(row.pose, &row.entity.id.0)?;
            if !checked_models.contains(&part.model) {
                checked_models.insert(part.model.clone());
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
        visit(row);
    }
    Ok(())
}

/// Validate authored references on scene open, before any generator runs.
pub(crate) fn validate(stage: &Stage, registry: &Registry) -> Result<Targets> {
    let mut targets = Targets::default();
    let rows = (0..stage.entities.len()).filter_map(|row| Candidate::read(stage, row));
    visible(stage, registry, true, rows, |item| {
        targets.add(stage, stage.number_rows[&item.id])
    })?;
    Ok(targets)
}
