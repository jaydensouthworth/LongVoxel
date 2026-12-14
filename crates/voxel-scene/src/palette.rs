//! Palette authoring. The visual editor leaves pinned IDs, material
//! names and physical properties of existing rows alone. In particular,
//! adjusting emission alone does not rebake the world.
use crate::{
    file::raw_of,
    kinds::{Look, MaterialDef},
    Change, Cost, Fields, Scene, Target,
};
use anyhow::{ensure, Context, Result};

fn validate(def: &MaterialDef) -> Result<()> {
    let m = def.material();
    let unit = |v: f32| (0.0..=1.0).contains(&v);
    ensure!(
        m.albedo.into_iter().all(unit),
        "RGB channels must be in 0..1"
    );
    ensure!(
        m.emission.is_finite() && m.emission >= 0.,
        "expected finite, nonnegative emission"
    );
    if m.finish {
        ensure!(!m.transparent && !m.foliage, "a finish requires an opaque surface");
        ensure!(unit(m.roughness), "roughness must be in 0..1");
    }
    m.validate_relief()?;
    ensure!(unit(m.f0), "reflectance must be in 0..1");
    ensure!(
        m.absorb.into_iter().all(|a| a.is_finite() && a >= 0.),
        "absorption must be finite and nonnegative"
    );
    ensure!(
        unit(m.variation) && unit(m.macro_variation),
        "variation and drift must be in 0..1"
    );
    Ok(())
}

impl Scene {
    /// Read a composed palette entry by its stable name.
    pub fn material_definition(&self, name: &str) -> Result<MaterialDef> {
        self.defs("material")
            .find(|(n, _)| *n == name)
            .with_context(|| format!("no material {name:?}"))?
            .1
            .to()
    }

    /// Start a new material in the lowest unused slot, optionally copying
    /// another material's appearance and physical properties.
    pub fn new_material(&self, copy: Option<&str>) -> Result<MaterialDef> {
        let id = (1..=u8::MAX)
            .find(|&id| self.materials().name(id).is_empty())
            .context("all 255 palette slots are in use")?;
        if let Some(name) = copy {
            return Ok(MaterialDef {
                id,
                ..self.material_definition(name)?
            });
        }
        Ok(MaterialDef {
            id,
            look: Look::Hard {
                albedo: [0.36, 0.48, 0.57],
                vary: 0.08,
                drift: 0.,
            },
            emission: 0.,
            sways: false,
            finish: None,
            relief: None,
            matter: None,
        })
    }

    /// Return one undoable definition. Use plan_world_change for a live
    /// editor. Never reuse an occupied slot, even after a stale preview.
    pub fn define_material(&self, name: &str, def: &MaterialDef) -> Result<Change> {
        ensure!(
            !name.is_empty() && name.trim() == name && !name.chars().any(char::is_control),
            "choose a material name without surrounding space or control characters"
        );
        ensure!(
            self.materials().id(name).is_none(),
            "material {name:?} already exists"
        );
        ensure!(
            def.id != 0 && self.materials().name(def.id).is_empty(),
            "slot {} is in use",
            def.id
        );
        validate(def)?;
        Ok(Change::Define {
            kind: "material".into(),
            name: name.into(),
            fields: Fields::of(def)?,
        })
    }

    /// Edit just the changed visual properties. Return the cost so live
    /// callers can distinguish a background rebuild from a palette upload.
    pub fn material_change(&self, name: &str, def: &MaterialDef) -> Result<(Change, Cost)> {
        let old = self.material_definition(name)?;
        ensure!(old.id == def.id, "a material's palette slot is fixed");
        ensure!(
            old.matter == def.matter,
            "appearance edits must preserve physical properties"
        );
        validate(def)?;
        let mut changes = Vec::new();
        let mut set = |field: &str, value| {
            changes.push(Change::Set {
                target: Target::Def("material".into(), name.into()),
                kind: "material".into(),
                field: field.into(),
                value: Some(value),
            });
        };
        if old.look != def.look {
            set("look", raw_of(&def.look)?);
        }
        if old.sways != def.sways {
            set("sways", raw_of(&def.sways)?);
        }
        let cost = if old.look == def.look && old.sways == def.sways {
            Cost::Reupload
        } else {
            Cost::World
        };
        if old.emission != def.emission {
            set("emission", raw_of(&def.emission)?);
        }
        if old.relief != def.relief {
            changes.push(Change::Set {
                target: Target::Def("material".into(), name.into()),
                kind: "material".into(),
                field: "relief".into(),
                value: def.relief.as_ref().map(raw_of).transpose()?,
            });
        }
        if old.finish != def.finish {
            changes.push(Change::Set {
                target: Target::Def("material".into(), name.into()),
                kind: "material".into(),
                field: "finish".into(),
                value: def.finish.as_ref().map(raw_of).transpose()?,
            });
        }
        ensure!(!changes.is_empty(), "material unchanged");
        Ok((Change::Group(changes), cost))
    }
}
