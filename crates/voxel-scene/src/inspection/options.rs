//! Initial components that need an asset, and selections that depend on
//! another field. Keep the saved values in the component's own RON format.
use super::{ComponentAsset, Inspection};
use crate::{
    animation::{Animated, Rig},
    audio::{self, AudioEmitter, Playback},
    crowd::Formation,
    effects::Emitter,
    import::MediaKind,
    kinds::{LayerDef, LayerIs, Placed, PlacementBy},
    mesh::{Asset, Mesh, MeshActor},
    Fields, Part, Registry, Scene,
};
use anyhow::{Context, Result};
use std::collections::BTreeSet;

fn definition<T: Part>(scene: &Scene, name: &str) -> Result<T> {
    scene
        .defs(T::NAME)
        .find(|(n, _)| *n == name)
        .with_context(|| format!("Unknown {} {name}", T::NAME))?
        .1
        .to()
}

fn part<T: Part>(cx: Inspection<'_>) -> Result<T> {
    let row = cx.scene.row_of(cx.entity).context("Missing selection")?;
    cx.scene
        .stage()
        .part(&cx.scene.stage().entities()[row])?
        .with_context(|| format!("Missing {}", T::NAME))
}

fn first_clip(scene: &Scene, name: &str, formation: bool) -> Result<String> {
    let rig = definition::<Rig>(scene, name)?;
    let order = if formation {
        ["march", "walk", "run"]
    } else {
        ["idle", "stand", "rest"]
    };
    order
        .into_iter()
        .find(|n| rig.clips.contains_key(*n))
        .map(str::to_owned)
        .or_else(|| rig.clips.keys().next().cloned())
        .with_context(|| format!("Rig {name} has no clips"))
}

pub(super) fn register(reg: &mut Registry) {
    reg.part_kind_mut(MeshActor::NAME).unwrap().from_asset = Some(ComponentAsset {
        kind: Mesh::NAME,
        build: |_, _, name| {
            Fields::of(&MeshActor {
                mesh: name.into(),
                clip: String::new(),
                phase_s: 0.,
                speed: 1.,
                looping: true,
            })
        },
    });
    reg.part_kind_mut(Animated::NAME).unwrap().from_asset = Some(ComponentAsset {
        kind: Rig::NAME,
        build: |scene, _, name| {
            Fields::of(&Animated {
                rig: name.into(),
                clip: first_clip(scene, name, false)?,
                phase_s: 0.,
                speed: 1.,
                grounded: true,
            })
        },
    });
    reg.part_kind_mut(Formation::NAME).unwrap().from_asset = Some(ComponentAsset {
        kind: Rig::NAME,
        build: |scene, _, name| {
            Fields::of(&Formation {
                rig: name.into(),
                clip: first_clip(scene, name, true)?,
                size: [4, 4],
                spacing_m: [1.8, 1.5],
                team: 0,
                uniform: None,
                speed_mps: 1.5,
                stride_m: 1.5,
                patrol: Vec::new(),
                grounded: false,
                march: None,
            })
        },
    });
    reg.part_kind_mut(AudioEmitter::NAME).unwrap().from_asset = Some(ComponentAsset {
        kind: audio::Sound::NAME,
        build: |_, _, name| {
            Fields::of(&AudioEmitter {
                sound: name.into(),
                ..Default::default()
            })
        },
    });
    reg.part_kind_mut(Emitter::NAME).unwrap().from_asset = Some(ComponentAsset {
        kind: "effect",
        build: |_, _, name| {
            Fields::of(&Emitter {
                effect: name.into(),
                ..Default::default()
            })
        },
    });
    reg.part_kind_mut(Placed::NAME).unwrap().from_asset = Some(ComponentAsset {
        kind: "model",
        build: |scene, _, name| {
            let layer = scene
                .defs("layer")
                .filter_map(|(n, f)| {
                    matches!(
                        f.to::<LayerDef>().ok()?.is,
                        LayerIs::Placed {
                            by: PlacementBy::List,
                            ..
                        }
                    )
                    .then_some(n)
                })
                .last()
                .context("No placement layer. Create one by placing a model from Assets")?;
            Fields::of(&Placed {
                model: name.into(),
                layer: layer.into(),
            })
        },
    });
}

fn strings(values: impl IntoIterator<Item = impl AsRef<str>>) -> Result<Vec<String>> {
    values
        .into_iter()
        .map(|s| Ok(ron::to_string(s.as_ref())?))
        .collect()
}

pub(super) fn voxel_clips(cx: Inspection<'_>) -> Result<Vec<String>> {
    let asset = part::<Animated>(cx)?.rig;
    strings(definition::<Rig>(cx.scene, &asset)?.clips.keys())
}

pub(super) fn formation_clips(cx: Inspection<'_>) -> Result<Vec<String>> {
    let asset = part::<Formation>(cx)?.rig;
    strings(definition::<Rig>(cx.scene, &asset)?.clips.keys())
}

pub(super) fn mesh_clips(cx: Inspection<'_>) -> Result<Vec<String>> {
    let name = part::<MeshActor>(cx)?.mesh;
    let opened;
    let asset = match cx.meshes.and_then(|m| m.asset(&name)) {
        Some(a) => a,
        None => {
            opened = Asset::read(&cx.scene.media_file(MediaKind::Mesh, &name)?)?;
            &opened
        }
    };
    strings(std::iter::once("").chain(asset.clips().map(|(n, _)| n)))
}

pub(super) fn playback(cx: Inspection<'_>) -> Result<Vec<String>> {
    let mut out = vec!["Once".into(), "Loop".into(), "Manual".into()];
    let stage = cx.scene.stage();
    let row = cx.scene.row_of(cx.entity).context("Missing selection")?;
    if let Ok(owner) = audio::actor_above(stage, row) {
        let mut events = BTreeSet::new();
        let record = &stage.entities()[owner];
        if let Some(a) = stage.part::<Animated>(record)? {
            for c in definition::<Rig>(cx.scene, &a.rig)?.clips.into_values() {
                events.extend(c.markers.into_iter().map(|m| m.name));
            }
        }
        if let Some(a) = stage.part::<MeshActor>(record)? {
            for m in definition::<Mesh>(cx.scene, &a.mesh)?
                .markers
                .into_values()
                .flatten()
            {
                events.insert(m.name);
            }
        }
        for name in events {
            out.push(ron::to_string(&Playback::OnMarker(name))?);
        }
    }
    Ok(out)
}
