//! Optional, deterministic preprocessing for procedural terrain. Operations
//! are independent of the renderer and can run in source or asset workers.
mod drainage;
pub use drainage::Drainage;
mod grid;
pub use grid::{Cover, Index};
mod columns;
pub use columns::{Column, Columns};
mod raster;
pub use raster::RasterSearch;
