//! One bit per indexed row. Iteration follows the stable asset order, even
//! for selections built across unrelated folders and sort orders.
#[derive(Default)]
pub(super) struct Marks {
    words: Vec<u64>,
    count: usize,
}

impl Marks {
    pub fn is_empty(&self) -> bool {
        self.count == 0
    }
    pub fn len(&self) -> usize {
        self.count
    }
    pub fn clear(&mut self) {
        self.words.clear();
        self.count = 0;
    }
    pub fn contains(&self, i: usize) -> bool {
        self.words
            .get(i / 64)
            .is_some_and(|w| w & (1u64 << (i % 64)) != 0)
    }
    pub fn toggle(&mut self, i: usize) {
        if self.contains(i) {
            self.words[i / 64] ^= 1u64 << (i % 64);
            self.count -= 1;
        } else {
            self.insert(i);
        }
    }
    pub fn intersection_len(&self, other: &Self) -> usize {
        self.words
            .iter()
            .zip(&other.words)
            .map(|(a, b)| (a & b).count_ones() as usize)
            .sum()
    }
    pub fn insert(&mut self, i: usize) {
        if i / 64 >= self.words.len() {
            self.words.resize(i / 64 + 1, 0);
        }
        let word = &mut self.words[i / 64];
        let mask = 1u64 << (i % 64);
        self.count += usize::from(*word & mask == 0);
        *word |= mask;
    }
    pub fn extend(&mut self, rows: &[usize]) {
        for &i in rows {
            self.insert(i);
        }
    }
    pub fn iter(&self) -> impl Iterator<Item = usize> + '_ {
        self.words.iter().enumerate().flat_map(|(block, &bits)| {
            let mut word = bits;
            std::iter::from_fn(move || {
                if word == 0 {
                    return None;
                }
                let bit = word.trailing_zeros();
                word &= word - 1;
                Some(block * 64 + bit as usize)
            })
        })
    }
    pub fn remap(&mut self, mapping: &[usize]) {
        if self.is_empty() {
            return;
        }
        let mut next = Self::default();
        for i in self.iter() {
            if mapping[i] != usize::MAX {
                next.insert(mapping[i]);
            }
        }
        *self = next;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ranges_overlap_cross_words_and_survive_renumbering() {
        let mut marks = Marks::default();
        marks.extend(&[1, 64, 64, 63, 65, 4097, 1]);
        marks.toggle(63);
        marks.toggle(0);
        assert_eq!(marks.iter().collect::<Vec<_>>(), [0, 1, 64, 65, 4097]);
        assert_eq!(marks.len(), 5);
        let mut rows: Vec<_> = (0..4098).rev().collect();
        rows[65] = usize::MAX;
        marks.remap(&rows);
        assert_eq!(marks.iter().collect::<Vec<_>>(), [0, 4033, 4096, 4097]);
        assert_eq!(marks.len(), 4);
        marks.clear();
        assert!(!marks.contains(4096));
        assert!(marks.is_empty());
    }
}
