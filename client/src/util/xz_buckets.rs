//! A uniform 2D bucket grid over the XZ plane, built once and queried many
//! times.
//!
//! The nav queries ask the same two questions over and over: "which triangles
//! lie under this point" and "which edges could this short segment cross".
//! Scanning a whole mesh for each answer is what made per-frame grounding of
//! every moving entity expensive. This grid answers both by looking only at the
//! buckets the point or segment's bounding box touches.
//!
//! Items are registered in every bucket their (slightly padded) bounding box
//! overlaps, so a query never misses an item the exact test would accept. The
//! grid is conservative: callers still run their exact geometric test on what
//! it returns. Storage is compressed-row (one offsets array, one item array),
//! so a built grid is two allocations however many buckets it has.

use bevy::math::Vec2;

/// Padding added to every item's bounding box, in the grid's units. Absorbs
/// the f32 slop of the callers' own inclusive point-in-triangle and segment
/// tests at bucket borders.
const ITEM_PAD: f32 = 0.05;

#[derive(Clone, Debug, Default)]
pub struct XzBuckets {
    origin: Vec2,
    cell: f32,
    nx: u32,
    nz: u32,
    /// `nx * nz + 1` entries; bucket `i` holds `items[offsets[i]..offsets[i + 1]]`.
    offsets: Vec<u32>,
    items: Vec<u32>,
}

impl XzBuckets {
    /// Buckets `boxes[i]` (min, max) under item id `i`. `min_cell` is the
    /// smallest bucket side; the side grows so no axis exceeds `max_cells`
    /// buckets, which bounds memory for very large meshes.
    ///
    /// A box with a non-finite corner is skipped: its id is reserved but sits
    /// in no bucket, which lets a caller keep ids aligned with its own list
    /// while leaving some entries out.
    pub fn build(boxes: &[(Vec2, Vec2)], min_cell: f32, max_cells: u32) -> Self {
        let live = |(min, max): &&(Vec2, Vec2)| min.is_finite() && max.is_finite();
        if !boxes.iter().any(|b| live(&b)) {
            return Self::default();
        }
        let (lo, hi) = boxes.iter().filter(live).fold(
            (Vec2::splat(f32::MAX), Vec2::splat(f32::MIN)),
            |(lo, hi), (min, max)| (lo.min(*min), hi.max(*max)),
        );
        let origin = lo - Vec2::splat(ITEM_PAD);
        let extent = (hi - lo + Vec2::splat(2.0 * ITEM_PAD)).max(Vec2::splat(1e-3));
        let cell = min_cell.max(extent.max_element() / max_cells.max(1) as f32);
        let nx = ((extent.x / cell).ceil() as u32).max(1);
        let nz = ((extent.y / cell).ceil() as u32).max(1);

        let mut grid = Self {
            origin,
            cell,
            nx,
            nz,
            offsets: Vec::new(),
            items: Vec::new(),
        };

        // Two passes: count per bucket, then fill.
        let mut counts = vec![0u32; (nx * nz) as usize];
        for (min, max) in boxes.iter().filter(live) {
            let (x0, z0, x1, z1) =
                grid.range(*min - Vec2::splat(ITEM_PAD), *max + Vec2::splat(ITEM_PAD));
            for z in z0..=z1 {
                for x in x0..=x1 {
                    counts[(z * nx + x) as usize] += 1;
                }
            }
        }
        let mut offsets = Vec::with_capacity(counts.len() + 1);
        let mut total = 0u32;
        offsets.push(0);
        for count in &counts {
            total += count;
            offsets.push(total);
        }
        let mut cursor: Vec<u32> = offsets[..counts.len()].to_vec();
        let mut items = vec![0u32; total as usize];
        for (id, (min, max)) in boxes.iter().enumerate().filter(|(_, b)| live(b)) {
            let (x0, z0, x1, z1) =
                grid.range(*min - Vec2::splat(ITEM_PAD), *max + Vec2::splat(ITEM_PAD));
            for z in z0..=z1 {
                for x in x0..=x1 {
                    let bucket = (z * nx + x) as usize;
                    items[cursor[bucket] as usize] = id as u32;
                    cursor[bucket] += 1;
                }
            }
        }
        grid.offsets = offsets;
        grid.items = items;
        grid
    }

    /// Inclusive bucket range covering the box, clamped to the grid.
    fn range(&self, min: Vec2, max: Vec2) -> (u32, u32, u32, u32) {
        let clamp = |v: f32, n: u32| (v.floor().max(0.0) as u32).min(n - 1);
        let a = (min - self.origin) / self.cell;
        let b = (max - self.origin) / self.cell;
        (
            clamp(a.x, self.nx),
            clamp(a.y, self.nz),
            clamp(b.x, self.nx),
            clamp(b.y, self.nz),
        )
    }

    fn bucket(&self, x: u32, z: u32) -> &[u32] {
        let i = (z * self.nx + x) as usize;
        &self.items[self.offsets[i] as usize..self.offsets[i + 1] as usize]
    }

    /// Items whose box may contain `p`. Empty outside the grid.
    pub fn at(&self, p: Vec2) -> &[u32] {
        if self.offsets.is_empty() {
            return &[];
        }
        let local = (p - self.origin) / self.cell;
        if local.x < 0.0 || local.y < 0.0 {
            return &[];
        }
        let (x, z) = (local.x as u32, local.y as u32);
        if x >= self.nx || z >= self.nz {
            return &[];
        }
        self.bucket(x, z)
    }

    /// Items whose box may overlap the box `min..max`. An item spanning several
    /// of the touched buckets is yielded once per bucket; callers run an exact
    /// test per item, so repeats only cost a repeated test.
    pub fn overlapping(&self, min: Vec2, max: Vec2) -> impl Iterator<Item = u32> + '_ {
        let empty = self.offsets.is_empty()
            || max.x < self.origin.x
            || max.y < self.origin.y
            || min.x > self.origin.x + self.nx as f32 * self.cell
            || min.y > self.origin.y + self.nz as f32 * self.cell;
        let (x0, z0, x1, z1) = if empty {
            (1, 1, 0, 0)
        } else {
            self.range(min, max)
        };
        (z0..=z1).flat_map(move |z| (x0..=x1).flat_map(move |x| self.bucket(x, z).iter().copied()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn point_and_box_queries_find_what_they_cover() {
        let boxes = [
            (Vec2::new(0.0, 0.0), Vec2::new(10.0, 10.0)),
            (Vec2::new(90.0, 90.0), Vec2::new(100.0, 100.0)),
            (Vec2::new(0.0, 0.0), Vec2::new(100.0, 5.0)),
        ];
        let grid = XzBuckets::build(&boxes, 10.0, 64);

        let mut at = grid.at(Vec2::new(5.0, 3.0)).to_vec();
        at.sort();
        assert_eq!(at, vec![0, 2]);
        assert_eq!(grid.at(Vec2::new(95.0, 95.0)), &[1]);
        assert!(grid.at(Vec2::new(50.0, 50.0)).is_empty());
        assert!(grid.at(Vec2::new(-50.0, 0.0)).is_empty());

        let mut over: Vec<u32> = grid
            .overlapping(Vec2::new(85.0, 85.0), Vec2::new(200.0, 200.0))
            .collect();
        over.sort();
        over.dedup();
        assert_eq!(over, vec![1]);
        assert_eq!(
            grid.overlapping(Vec2::splat(500.0), Vec2::splat(600.0))
                .count(),
            0
        );
    }

    #[test]
    fn a_point_on_a_bucket_border_still_finds_the_item() {
        // Item ends exactly where the next bucket starts.
        let boxes = [
            (Vec2::new(0.0, 0.0), Vec2::new(10.0, 10.0)),
            (Vec2::new(10.0, 0.0), Vec2::new(20.0, 10.0)),
        ];
        let grid = XzBuckets::build(&boxes, 5.0, 64);
        assert!(grid.at(Vec2::new(10.0, 5.0)).contains(&0));
        assert!(grid.at(Vec2::new(10.0, 5.0)).contains(&1));
    }

    #[test]
    fn non_finite_boxes_keep_their_id_but_sit_nowhere() {
        let boxes = [
            (Vec2::NAN, Vec2::NAN),
            (Vec2::new(0.0, 0.0), Vec2::new(10.0, 10.0)),
        ];
        let grid = XzBuckets::build(&boxes, 10.0, 64);
        assert_eq!(grid.at(Vec2::new(5.0, 5.0)), &[1]);
    }

    #[test]
    fn empty_grid_answers_nothing() {
        let grid = XzBuckets::build(&[], 10.0, 64);
        assert!(grid.at(Vec2::ZERO).is_empty());
        assert_eq!(grid.overlapping(Vec2::ZERO, Vec2::ONE).count(), 0);
    }
}
