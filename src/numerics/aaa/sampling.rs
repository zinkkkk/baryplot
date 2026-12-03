//! Cached function evaluation and local continuum/verification probes.
use super::*;

#[derive(Clone, Copy)]
pub(super) struct Sample {
    pub(super) position: C,
    pub(super) z: C,
    pub(super) value: C,
}
/// Cache evaluations by exact coordinates, including rejected nonfinite values.
/// Unchanged gaps reuse their samples when a new support point splits another gap.
pub(super) struct Evaluator<'a> {
    request: &'a Request,
    epoch: u64,
    latest: &'a AtomicU64,
    pub(super) cache: std::collections::BTreeMap<[u64; 2], Option<C>>,
}
fn compare(a: &C, b: &C) -> std::cmp::Ordering {
    a.re.total_cmp(&b.re).then_with(|| a.im.total_cmp(&b.im))
}
impl<'a> Evaluator<'a> {
    pub(super) fn new(request: &'a Request, epoch: u64, latest: &'a AtomicU64) -> Self {
        Self {
            request,
            epoch,
            latest,
            cache: Default::default(),
        }
    }
    pub(super) fn samples(
        &mut self,
        positions: &[C],
        validation: bool,
        progress: &mut impl FnMut(Progress),
    ) -> Result<Option<Vec<Sample>>, String> {
        let key = |z: C| [z.re, z.im].map(|x| if x == 0. { 0 } else { x.to_bits() });
        let mut missing: Vec<_> = positions
            .iter()
            .copied()
            .filter(|x| !self.cache.contains_key(&key(*x)))
            .collect();
        missing.sort_by(compare);
        missing.dedup();
        let mut completed = positions.len() - missing.len();
        progress(Progress::Sampling {
            completed,
            total: positions.len(),
            validation,
        });
        for batch in missing.chunks(512) {
            if cancelled(self.epoch, self.latest) {
                return Ok(None);
            }
            let request = self.request;
            let epoch = self.epoch;
            let latest = self.latest;
            let values: Vec<_> = batch
                .par_iter()
                .with_min_len(128)
                .map(|&x| {
                    if cancelled(epoch, latest) {
                        return Ok(None);
                    }
                    let z = request.location(x);
                    match request.value(z) {
                        Ok(value) => Ok(Some(value)),
                        Err(e) if e.contains("not finite") => Ok(None),
                        Err(e) => Err(format!("{}({z}): {e}", request.function)),
                    }
                })
                .collect();
            if cancelled(self.epoch, self.latest) {
                return Ok(None);
            }
            for (&x, value) in batch.iter().zip(values) {
                self.cache.insert(key(x), value?);
            }
            completed += batch.len();
            progress(Progress::Sampling {
                completed,
                total: positions.len(),
                validation,
            });
        }
        if cancelled(self.epoch, self.latest) {
            return Ok(None);
        }
        Ok(Some(
            positions
                .iter()
                .filter_map(|&x| {
                    self.cache
                        .get(&key(x))
                        .copied()
                        .flatten()
                        .map(|value| Sample {
                            position: x,
                            z: self.request.location(x),
                            value,
                        })
                })
                .collect(),
        ))
    }
    pub(super) fn learned_samples(&self) -> Vec<Sample> {
        let mut samples: Vec<_> = self
            .cache
            .iter()
            .filter_map(|(&bits, &value)| {
                let [x, y] = bits.map(f64::from_bits);
                let position = C::new(x, y);
                value.map(|value| Sample {
                    position,
                    z: self.request.location(position),
                    value,
                })
            })
            .collect();
        samples.sort_by(|a, b| compare(&a.position, &b.position));
        samples
    }
}

pub(super) struct Probes {
    segment: [f64; 2],
    chebyshev: bool,
    rectangle: Option<Region>,
}
impl Probes {
    pub(super) fn new(req: &Request) -> Self {
        let rectangle = match req.domain {
            Domain::Segment(_) => None,
            Domain::Rectangle([min, max]) => Some(Region {
                cells: vec![Cell { min, max }],
                density: req.probes_per_axis,
            }),
        };
        Self {
            segment: req.parameter_interval(),
            chebyshev: req.mode == Mode::Complex,
            rectangle,
        }
    }
    pub(super) fn initial(&self, max_nodes: usize) -> Vec<C> {
        if let Some(region) = &self.rectangle {
            return region.positions(false);
        }
        let [a, b] = self.segment;
        if max_nodes == 1 {
            vec![C::new(a.midpoint(b), 0.)]
        } else {
            vec![C::new(a, 0.), C::new(b, 0.)]
        }
    }
    pub(super) fn positions(&self, support: &[C], density: usize, validation: bool) -> Vec<C> {
        if let Some(region) = &self.rectangle {
            let mut positions = region.positions(validation);
            positions.extend_from_slice(support);
            positions.sort_by(compare);
            positions.dedup();
            return positions;
        }
        let support: Vec<_> = support.iter().map(|z| z.re).collect();
        let positions = if validation {
            verification_positions(&support, self.segment, self.chebyshev)
        } else {
            gap_positions(&support, self.segment, density, self.chebyshev)
        };
        positions.into_iter().map(|t| C::new(t, 0.)).collect()
    }
    pub(super) fn refine(&mut self, position: C) {
        if let Some(region) = &mut self.rectangle {
            region.refine(position);
        }
    }
}

#[derive(Clone, Copy)]
struct Cell {
    min: C,
    max: C,
}
impl Cell {
    fn center(self) -> C {
        C::new(
            self.min.re.midpoint(self.max.re),
            self.min.im.midpoint(self.max.im),
        )
    }
    fn area(self) -> f64 {
        let size = self.max - self.min;
        size.re * size.im
    }
    fn contains(self, z: C) -> bool {
        (self.min.re..=self.max.re).contains(&z.re) && (self.min.im..=self.max.im).contains(&z.im)
    }
    fn split(self) -> Option<[Self; 4]> {
        let mid = self.center();
        if mid.re <= self.min.re
            || mid.re >= self.max.re
            || mid.im <= self.min.im
            || mid.im >= self.max.im
        {
            return None;
        }
        Some([
            Self {
                min: self.min,
                max: mid,
            },
            Self {
                min: C::new(mid.re, self.min.im),
                max: C::new(self.max.re, mid.im),
            },
            Self {
                min: C::new(self.min.re, mid.im),
                max: C::new(mid.re, self.max.im),
            },
            Self {
                min: mid,
                max: self.max,
            },
        ])
    }
    fn grid(self, density: usize, positions: &mut Vec<C>) {
        let axis = |lo: f64, hi: f64| -> Vec<_> {
            let intervals = density - 1;
            (0..=intervals)
                .map(|j| match j {
                    0 => lo,
                    j if j == intervals => hi,
                    j if 2 * j == intervals => lo.midpoint(hi),
                    _ => lo + (hi - lo) * chebyshev_fraction(j, intervals),
                })
                .collect()
        };
        let real = axis(self.min.re, self.max.re);
        let imaginary = axis(self.min.im, self.max.im);
        for x in real {
            positions.extend(imaginary.iter().map(|&y| C::new(x, y)));
        }
    }
}

struct Region {
    cells: Vec<Cell>,
    density: usize,
}
impl Region {
    fn positions(&self, validation: bool) -> Vec<C> {
        let density = if validation {
            self.density + 2
        } else {
            self.density
        };
        let mut positions = Vec::with_capacity(self.cells.len() * density * density);
        for &cell in &self.cells {
            cell.grid(density, &mut positions);
            if validation {
                let size = cell.max - cell.min;
                positions.push(
                    cell.min
                        + C::new(
                            size.re * 0.321_000_540_520_167,
                            size.im * 0.518_392_820_597_537,
                        ),
                );
                positions.push(
                    cell.min
                        + C::new(
                            size.re * 0.518_392_820_597_537,
                            size.im * 0.678_999_459_479_833,
                        ),
                );
            }
        }
        positions
    }
    fn refine(&mut self, position: C) {
        // On a shared edge, split the larger neighbor to preserve local coverage.
        let selected = self
            .cells
            .iter()
            .enumerate()
            .filter(|(_, cell)| cell.contains(position))
            .max_by(|(_, a), (_, b)| a.area().total_cmp(&b.area()));
        if let Some((index, cell)) = selected
            && let Some(children) = cell.split()
        {
            self.cells.swap_remove(index);
            self.cells.extend(children);
        }
    }
}

fn chebyshev_fraction(j: usize, intervals: usize) -> f64 {
    (0.5 * std::f64::consts::PI * (j as f64 / intervals as f64))
        .sin()
        .powi(2)
}
/// Insert interior probes into each gap in the segment's scalar parameter.
pub(super) fn gap_positions(
    support: &[f64],
    interval: [f64; 2],
    p: usize,
    chebyshev: bool,
) -> Vec<f64> {
    let mut anchors: Vec<_> = support.iter().copied().chain(interval).collect();
    anchors.sort_by(f64::total_cmp);
    anchors.dedup();
    let mut positions = anchors.clone();
    for pair in anchors.windows(2) {
        let [a, b] = [pair[0], pair[1]];
        for j in 1..=p {
            let u = if chebyshev {
                chebyshev_fraction(j, p + 1)
            } else {
                j as f64 / (p + 1) as f64
            };
            let t = a + (b - a) * u;
            if t > a && t < b {
                positions.push(t);
            }
        }
    }
    positions.sort_by(f64::total_cmp);
    positions.dedup();
    positions
}
pub(super) fn verification_positions(
    support: &[f64],
    interval: [f64; 2],
    chebyshev: bool,
) -> Vec<f64> {
    let mut positions = gap_positions(support, interval, 30, chebyshev);
    for t in [-0.357_998_918_959_666, 0.036_785_641_195_074] {
        positions.push((interval[0] + interval[1]) * 0.5 + (interval[1] - interval[0]) * 0.5 * t);
    }
    positions.sort_by(f64::total_cmp);
    positions.dedup();
    positions
}
