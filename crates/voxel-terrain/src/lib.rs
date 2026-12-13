//! Optional, deterministic preprocessing for procedural terrain. Operations
//! are independent of the renderer and can run in source or asset workers.
mod arbor;
pub use arbor::{Arbor, BakedArbor, Foliage};
mod filter;
pub use filter::{limit_grade, relax_grade, smooth};
mod drainage;
pub use drainage::Drainage;
mod grid;
pub use grid::{Cover, Index};
mod bounds;
pub use bounds::{HeightBounds, HeightRange};
mod layers;
pub use layers::{ColumnProbe, Layers, Pillar};
mod columns;
pub use columns::{sample_columns, Column, Columns};
mod tiles;
pub use tiles::RasterTiles;
mod raster;
pub use raster::{RasterSearch, TiledSearch};
mod catchments;
pub use catchments::{Catchments, Join};
mod districts;
pub use districts::{voronoi, Cell, Side};
mod network;
pub use network::{connect, NetworkEdge};
