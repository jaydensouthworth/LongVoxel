//! First-use compilation must not hold the viewport's input thread.
//! Geometry is sampled from the latest live scene only at installation.
//! A delete, reimport, undo or document switch can supersede it at any time.
use super::{editor::PreviewStatus, App};
use anyhow::Result;

impl App {
    pub(super) fn poll_mesh_preview(&mut self) {
        if self.editor.mesh_status() != PreviewStatus::Building {
            return;
        }
        let (Some(gpu), Some(swap), Some(live)) = (&mut self.gpu, &mut self.swap, &self.live)
        else {
            return;
        };
        let meshes = &live.animation.meshes;
        let install = (|| -> Result<PreviewStatus> {
            if meshes.joint_count() == 0 {
                return Ok(PreviewStatus::Ready);
            }
            if !swap.bodies.prepare_meshes(gpu)? {
                return Ok(PreviewStatus::Building);
            }
            swap.bodies.set_meshes(
                gpu,
                &meshes.assets().map(|a| a.geometry()).collect::<Vec<_>>(),
                meshes.joint_count(),
            )?;
            Ok(PreviewStatus::Ready)
        })();
        match install {
            Ok(PreviewStatus::Building) => {}
            Ok(state) => self.editor.set_mesh_status(state),
            Err(e) => {
                self.editor.set_mesh_status(PreviewStatus::Failed);
                self.editor
                    .status(Some(format!("Mesh preview failed   {e}")));
                log::error!("installing mesh preview: {e:#}");
            }
        }
    }
}
