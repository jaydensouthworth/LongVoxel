//! Sparse storage for a bounded raster. Rows have a stable external index
//! even when the corresponding tiles have never been allocated.
use anyhow::{ensure, Result};
const SHIFT: u32 = 5;
const SIDE: u32 = 1 << SHIFT;

pub struct RasterTiles<T> {
    size: [u32; 2],
    pitch: u32,
    pages: Vec<Option<Box<[T]>>>,
}

impl<T: Default + Clone> RasterTiles<T> {
    pub fn new(size: [u32; 2]) -> Result<Self> {
        let [w, h] = size;
        ensure!(
            w > 0 && h > 0 && w.checked_mul(h).is_some(),
            "invalid raster size"
        );
        let pitch = w.div_ceil(SIDE);
        let pages = vec![None; (pitch * h.div_ceil(SIDE)) as usize];
        Ok(Self { size, pitch, pages })
    }
    pub fn size(&self) -> [u32; 2] {
        self.size
    }

    /// Access by row-major index. The first access to a tile initializes it
    /// with the default value. Panics for indices beyond the rectangle.
    #[inline]
    pub fn cell(&mut self, i: u32) -> &mut T {
        let [w, h] = self.size;
        let (x, y) = (i % w, i / w);
        assert!(y < h);
        let page = (y >> SHIFT) * self.pitch + (x >> SHIFT);
        let cell = (y & (SIDE - 1)) * SIDE + (x & (SIDE - 1));
        let data = self.pages[page as usize]
            .get_or_insert_with(|| vec![T::default(); (SIDE * SIDE) as usize].into_boxed_slice());
        &mut data[cell as usize]
    }

    pub fn allocated_tiles(&self) -> usize {
        self.pages.iter().filter(|p| p.is_some()).count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn index_across_partial_edge_tiles() -> Result<()> {
        let mut cache = RasterTiles::<u32>::new([33, 65])?;
        for i in 0..33 * 65 {
            let v = cache.cell(i);
            assert_eq!(*v, 0);
            *v = i + 15;
        }
        for i in 0..33 * 65 {
            assert_eq!(*cache.cell(i), i + 15);
        }
        assert_eq!(cache.allocated_tiles(), 6);
        assert!(RasterTiles::<u32>::new([0, 13]).is_err());
        assert!(RasterTiles::<u32>::new([65536, 65536]).is_err());
        Ok(())
    }
}
