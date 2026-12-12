//! `Climate`: quantized parameters and the `RTree` nearest-entry index.

use std::cmp::Ordering;

/// Temperature, humidity, continentalness, erosion, depth, weirdness, then the offset.
pub const AXES: usize = 7;

/// `Climate.quantizeCoord`: a float product truncated to a long.
#[inline]
pub fn quantize(value: f32) -> i64 {
    (value * 10_000.0) as i64
}

/// A quantized interval, ends included.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Parameter {
    pub min: i64,
    pub max: i64,
}

impl Parameter {
    pub const fn new(min: i64, max: i64) -> Self {
        Self { min, max }
    }

    /// `Parameter.distance(long)`: how far a value lies outside, zero inside.
    #[inline]
    fn distance(self, value: i64) -> i64 {
        let above = value - self.max;
        let below = self.min - value;
        if above > 0 { above } else { below.max(0) }
    }

    fn span(self, other: Option<Self>) -> Self {
        other.map_or(self, |other| {
            Self::new(self.min.min(other.min), self.max.max(other.max))
        })
    }

    /// Java's long division truncates toward zero.
    fn center(self) -> i64 {
        i64::midpoint(self.min, self.max)
    }
}

/// Where a biome entry sits: six intervals and an offset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParameterPoint {
    pub climate: [Parameter; 6],
    pub offset: i64,
}

impl ParameterPoint {
    fn space(&self) -> [Parameter; AXES] {
        let mut space = [Parameter::new(self.offset, self.offset); AXES];
        space[..6].copy_from_slice(&self.climate);
        space
    }
}

/// One sampled climate, quantized, in the order of [`ParameterPoint::climate`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TargetPoint {
    pub climate: [i64; 6],
}

impl TargetPoint {
    /// `Climate.target` over six doubles narrowed to floats.
    pub fn from_sampled(sampled: [f64; 6]) -> Self {
        Self {
            climate: sampled.map(|value| quantize(value as f32)),
        }
    }

    fn axes(&self) -> [i64; AXES] {
        let mut axes = [0; AXES];
        axes[..6].copy_from_slice(&self.climate);
        axes
    }
}

/// The leaf a search last returned, which the next search starts from (`RTree.lastResult`).
#[derive(Debug, Clone, Copy, Default)]
pub struct LastResult(Option<u32>);

#[derive(Debug, Clone, Copy)]
enum Kind {
    Leaf,
    /// A range into [`SearchTree::children`].
    Sub {
        first: u32,
        len: u32,
    },
}

#[derive(Debug, Clone)]
struct Node {
    space: [Parameter; AXES],
    kind: Kind,
}

impl Node {
    #[inline]
    fn distance(&self, target: &[i64; AXES]) -> i64 {
        self.space
            .iter()
            .zip(target)
            .map(|(parameter, &value)| {
                let apart = parameter.distance(value);
                apart * apart
            })
            .sum()
    }
}

/// `Climate.RTree` over a parameter list, answering with the index of the nearest entry.
#[derive(Debug, Clone)]
pub struct SearchTree {
    /// Leaves first, one per list entry, then every subtree.
    nodes: Vec<Node>,
    children: Vec<u32>,
    root: u32,
}

/// `RTree.CHILDREN_PER_NODE` in 1.21.11.
const CHILDREN_PER_NODE: usize = 6;

impl SearchTree {
    /// Builds the index with `RTree.create`, sorts included.
    pub fn new(points: &[ParameterPoint]) -> Self {
        assert!(
            !points.is_empty(),
            "need at least one value to build the search tree"
        );
        let mut tree = Self {
            nodes: points
                .iter()
                .map(|point| Node {
                    space: point.space(),
                    kind: Kind::Leaf,
                })
                .collect(),
            children: Vec::new(),
            root: 0,
        };
        let mut leaves: Vec<u32> = (0..points.len() as u32).collect();
        tree.root = tree.build(&mut leaves);
        tree
    }

    /// The nearest entry; `last` is kept unless something is strictly nearer.
    pub fn search(&self, target: &TargetPoint, last: &mut LastResult) -> usize {
        let axes = target.axes();
        let found = match self.nodes[self.root as usize].kind {
            Kind::Leaf => self.root,
            Kind::Sub { first, len } => {
                let best = last
                    .0
                    .map_or(i64::MAX, |leaf| self.nodes[leaf as usize].distance(&axes));
                #[expect(clippy::expect_used, reason = "tree invariant")]
                self.descend(first, len, &axes, last.0, best)
                    .0
                    .expect("a subtree holds a leaf nearer than i64::MAX")
            }
        };
        last.0 = Some(found);
        found as usize
    }

    /// `RTree.SubTree.search`, the candidate's distance carried down.
    fn descend(
        &self,
        first: u32,
        len: u32,
        axes: &[i64; AXES],
        mut result: Option<u32>,
        mut best: i64,
    ) -> (Option<u32>, i64) {
        for &child in &self.children[first as usize..(first + len) as usize] {
            let node = &self.nodes[child as usize];
            let bound = node.distance(axes);
            if best <= bound {
                continue;
            }
            let (leaf, distance) = match node.kind {
                Kind::Leaf => (Some(child), bound),
                Kind::Sub { first, len } => self.descend(first, len, axes, result, best),
            };
            if best > distance {
                best = distance;
                result = leaf;
            }
        }
        (result, best)
    }

    /// `RTree.build`, only ever handed leaves: a bucket's children are list elements.
    fn build(&mut self, leaves: &mut [u32]) -> u32 {
        if leaves.len() == 1 {
            return leaves[0];
        }
        if leaves.len() <= CHILDREN_PER_NODE {
            leaves.sort_by_key(|&leaf| {
                self.nodes[leaf as usize]
                    .space
                    .iter()
                    .map(|parameter| parameter.center().abs())
                    .sum::<i64>()
            });
            let space = self.span(leaves);
            return self.push_sub(space, leaves);
        }

        let mut best_cost = i64::MAX;
        let mut best: Option<(usize, Vec<u32>)> = None;
        let size = bucket_size(leaves.len());
        for axis in 0..AXES {
            self.sort(leaves, axis, false);
            let cost: i64 = leaves
                .chunks(size)
                .map(|bucket| cost(&self.span(bucket)))
                .sum();
            if best_cost > cost {
                best_cost = cost;
                best = Some((axis, leaves.to_vec()));
            }
        }
        #[expect(clippy::expect_used, reason = "tree invariant")]
        let (axis, mut order) = best.expect("a list longer than a node has a cheapest axis");

        let mut buckets: Vec<(&mut [u32], [Parameter; AXES])> = order
            .chunks_mut(size)
            .map(|bucket| {
                let space = self.span(bucket);
                (bucket, space)
            })
            .collect();
        buckets.sort_by(|a, b| compare(&a.1, &b.1, axis, true));

        let built: Vec<u32> = buckets
            .into_iter()
            .map(|(bucket, _)| self.build(bucket))
            .collect();
        let space = self.span(&built);
        self.push_sub(space, &built)
    }

    fn push_sub(&mut self, space: [Parameter; AXES], children: &[u32]) -> u32 {
        let first = self.children.len() as u32;
        self.children.extend_from_slice(children);
        self.nodes.push(Node {
            space,
            kind: Kind::Sub {
                first,
                len: children.len() as u32,
            },
        });
        (self.nodes.len() - 1) as u32
    }

    /// `RTree.buildParameterSpace`.
    fn span(&self, members: &[u32]) -> [Parameter; AXES] {
        let mut held: [Option<Parameter>; AXES] = [None; AXES];
        for &member in members {
            for (slot, parameter) in held.iter_mut().zip(self.nodes[member as usize].space) {
                *slot = Some(parameter.span(*slot));
            }
        }
        #[expect(clippy::expect_used, reason = "tree invariant")]
        held.map(|parameter| parameter.expect("a subtree has at least one child"))
    }

    /// `RTree.sort`: by one axis's center, then each following axis in turn.
    fn sort(&self, leaves: &mut [u32], axis: usize, absolute: bool) {
        leaves.sort_by(|&a, &b| {
            compare(
                &self.nodes[a as usize].space,
                &self.nodes[b as usize].space,
                axis,
                absolute,
            )
        });
    }
}

fn compare(a: &[Parameter; AXES], b: &[Parameter; AXES], axis: usize, absolute: bool) -> Ordering {
    let key = |space: &[Parameter; AXES], at: usize| {
        let center = space[at].center();
        if absolute { center.abs() } else { center }
    };
    (0..AXES)
        .map(|step| (axis + step) % AXES)
        .map(|at| key(a, at).cmp(&key(b, at)))
        .find(|order| order.is_ne())
        .unwrap_or(Ordering::Equal)
}

/// `RTree.cost`: the summed widths of a subtree's intervals.
fn cost(space: &[Parameter; AXES]) -> i64 {
    space
        .iter()
        .map(|parameter| (parameter.max - parameter.min).abs())
        .sum()
}

/// `RTree.bucketize`'s bucket size: the largest power of the node size below the count.
fn bucket_size(count: usize) -> usize {
    let base = CHILDREN_PER_NODE as f64;
    let exponent = ((count as f64 - 0.01).ln() / base.ln()).floor();
    base.powf(exponent) as usize
}

#[cfg(test)]
mod tests {
    use assert2::check;

    use super::*;

    fn point(t: i64, offset: i64) -> ParameterPoint {
        let mut climate = [Parameter::new(0, 0); 6];
        climate[0] = Parameter::new(t, t);
        ParameterPoint { climate, offset }
    }

    /// Entries on one axis, and a target between two of them: brute force and tree agree on distance.
    #[test]
    fn tree_search_finds_the_nearest_distance() {
        let points: Vec<ParameterPoint> = (0..400)
            .map(|i| {
                let mut climate = [Parameter::new(0, 0); 6];
                for (axis, slot) in climate.iter_mut().enumerate() {
                    let base = ((i * 7919 + axis as i64 * 104_729) % 20_000) - 10_000;
                    *slot = Parameter::new(base, base + (i % 5) * 300);
                }
                ParameterPoint {
                    climate,
                    offset: (i % 3) * 500,
                }
            })
            .collect();
        let tree = SearchTree::new(&points);
        let mut last = LastResult::default();
        for probe in 0..500i64 {
            let target = TargetPoint {
                climate: [0, 1, 2, 3, 4, 5]
                    .map(|axis: i64| ((probe * 31 + axis * 977) % 22_000) - 11_000),
            };
            let found = tree.search(&target, &mut last);
            let axes = target.axes();
            let distance = |point: &ParameterPoint| {
                Node {
                    space: point.space(),
                    kind: Kind::Leaf,
                }
                .distance(&axes)
            };
            check!(Some(distance(&points[found])) == points.iter().map(distance).min());
        }
    }

    /// Two entries equally near: a fresh search takes the first in tree order, one primed with the other keeps it.
    #[test]
    fn a_tie_keeps_the_last_result() {
        let points: Vec<ParameterPoint> = (0..10).map(|i| point(i * 100, 0)).collect();
        let tree = SearchTree::new(&points);
        let target = TargetPoint {
            climate: [150, 0, 0, 0, 0, 0],
        };
        let fresh = tree.search(&target, &mut LastResult::default());
        let other = if fresh == 1 { 2 } else { 1 };
        check!(matches!(fresh, 1 | 2));
        let mut primed = LastResult(Some(other as u32));
        check!(tree.search(&target, &mut primed) == other);
    }
}
