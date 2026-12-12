//! The slice of the density function language the overworld climate roots use, read from the jar.

use std::collections::HashMap;
use std::sync::OnceLock;

use serde_json::Value;

use super::data::{DataError, WorldgenData, strip_namespace};

/// The six climate roots of the overworld noise router.
#[derive(Debug, Clone, Copy)]
pub struct Roots {
    pub temperature: usize,
    pub humidity: usize,
    pub continentalness: usize,
    pub erosion: usize,
    pub depth: usize,
    pub weirdness: usize,
}

#[derive(Debug, Clone, Copy)]
enum Unary {
    Abs,
    Square,
    Cube,
    HalfNegative,
    QuarterNegative,
    Invert,
    Squeeze,
}

#[derive(Debug)]
enum Node {
    Constant(f64),
    Add(usize, usize),
    Mul(usize, usize),
    Min(usize, usize),
    Max(usize, usize),
    Unary(Unary, usize),
    Clamp {
        input: usize,
        min: f64,
        max: f64,
    },
    YClampedGradient {
        from_y: f64,
        to_y: f64,
        from_value: f64,
        to_value: f64,
    },
    Noise {
        noise: usize,
        xz_scale: f64,
        y_scale: f64,
    },
    ShiftedNoise {
        shift_x: usize,
        shift_y: usize,
        shift_z: usize,
        xz_scale: f64,
        y_scale: f64,
        noise: usize,
    },
    Shift {
        axis: ShiftAxis,
        noise: usize,
    },
    Spline(Spline),
    BlendAlpha,
    BlendOffset,
}

#[derive(Debug, Clone, Copy)]
enum ShiftAxis {
    Plain,
    A,
    B,
}

#[derive(Debug)]
struct Spline {
    coordinate: usize,
    locations: Vec<f32>,
    values: Vec<SplineValue>,
    derivatives: Vec<f32>,
}

#[derive(Debug)]
enum SplineValue {
    Constant(f32),
    Nested(Spline),
}

/// A compiled density function DAG; markers and cache wrappers are transparent.
#[derive(Debug)]
pub struct Graph {
    nodes: Vec<Node>,
    /// Noise names without namespace, indexed by the nodes that sample them.
    pub noise_names: Vec<String>,
    pub roots: Roots,
}

fn malformed(why: impl Into<String>) -> DataError {
    DataError::Malformed(why.into())
}

struct Compiler<'a> {
    data: &'a WorldgenData,
    nodes: Vec<Node>,
    noise_names: Vec<String>,
    named: HashMap<String, usize>,
}

impl Compiler<'_> {
    fn push(&mut self, node: Node) -> usize {
        self.nodes.push(node);
        self.nodes.len() - 1
    }

    fn noise_index(&mut self, name: &Value) -> Result<usize, DataError> {
        let name = name
            .as_str()
            .map(strip_namespace)
            .ok_or_else(|| malformed("a noise reference is not a name"))?;
        if self.data.noise(name).is_none() {
            return Err(malformed(format!("unknown noise {name}")));
        }
        if let Some(found) = self.noise_names.iter().position(|known| known == name) {
            return Ok(found);
        }
        self.noise_names.push(name.to_owned());
        Ok(self.noise_names.len() - 1)
    }

    fn compile(&mut self, value: &Value) -> Result<usize, DataError> {
        match value {
            Value::Number(number) => {
                let constant = number
                    .as_f64()
                    .ok_or_else(|| malformed("a constant is not a number"))?;
                Ok(self.push(Node::Constant(constant)))
            }
            Value::String(name) => self.reference(name),
            Value::Object(_) => self.object(value),
            other => Err(malformed(format!("density function {other}"))),
        }
    }

    fn reference(&mut self, name: &str) -> Result<usize, DataError> {
        let key = strip_namespace(name);
        if let Some(&found) = self.named.get(key) {
            return Ok(found);
        }
        let data = self.data;
        let json = data
            .density_function(key)
            .ok_or_else(|| malformed(format!("unknown density function {name}")))?;
        let compiled = self.compile(json)?;
        self.named.insert(key.to_owned(), compiled);
        Ok(compiled)
    }

    fn field(&mut self, value: &Value, field: &str) -> Result<usize, DataError> {
        let inner = value
            .get(field)
            .ok_or_else(|| malformed(format!("density function without {field}")))?;
        self.compile(inner)
    }

    fn number(value: &Value, field: &str) -> Result<f64, DataError> {
        value
            .get(field)
            .and_then(Value::as_f64)
            .ok_or_else(|| malformed(format!("density function field {field}")))
    }

    fn object(&mut self, value: &Value) -> Result<usize, DataError> {
        let kind = value
            .get("type")
            .and_then(Value::as_str)
            .map(strip_namespace)
            .ok_or_else(|| malformed("density function without a type"))?;
        let node = match kind {
            "flat_cache" | "cache_2d" | "cache_once" | "cache_all_in_cell" | "interpolated" => {
                return self.field(value, "argument");
            }
            "add" | "mul" | "min" | "max" => {
                let a = self.field(value, "argument1")?;
                let b = self.field(value, "argument2")?;
                match kind {
                    "add" => Node::Add(a, b),
                    "mul" => Node::Mul(a, b),
                    "min" => Node::Min(a, b),
                    _ => Node::Max(a, b),
                }
            }
            "abs" | "square" | "cube" | "half_negative" | "quarter_negative" | "invert"
            | "squeeze" => {
                let input = self.field(value, "argument")?;
                let unary = match kind {
                    "abs" => Unary::Abs,
                    "square" => Unary::Square,
                    "cube" => Unary::Cube,
                    "half_negative" => Unary::HalfNegative,
                    "quarter_negative" => Unary::QuarterNegative,
                    "invert" => Unary::Invert,
                    _ => Unary::Squeeze,
                };
                Node::Unary(unary, input)
            }
            "clamp" => Node::Clamp {
                input: self.field(value, "input")?,
                min: Self::number(value, "min")?,
                max: Self::number(value, "max")?,
            },
            "y_clamped_gradient" => Node::YClampedGradient {
                from_y: Self::number(value, "from_y")?,
                to_y: Self::number(value, "to_y")?,
                from_value: Self::number(value, "from_value")?,
                to_value: Self::number(value, "to_value")?,
            },
            "noise" => Node::Noise {
                noise: self.noise_index(&value["noise"])?,
                xz_scale: Self::number(value, "xz_scale")?,
                y_scale: Self::number(value, "y_scale")?,
            },
            "shifted_noise" => Node::ShiftedNoise {
                shift_x: self.field(value, "shift_x")?,
                shift_y: self.field(value, "shift_y")?,
                shift_z: self.field(value, "shift_z")?,
                xz_scale: Self::number(value, "xz_scale")?,
                y_scale: Self::number(value, "y_scale")?,
                noise: self.noise_index(&value["noise"])?,
            },
            "shift" | "shift_a" | "shift_b" => Node::Shift {
                axis: match kind {
                    "shift" => ShiftAxis::Plain,
                    "shift_a" => ShiftAxis::A,
                    _ => ShiftAxis::B,
                },
                noise: self.noise_index(&value["argument"])?,
            },
            "spline" => {
                let spline = self.spline(
                    value
                        .get("spline")
                        .ok_or_else(|| malformed("spline without a body"))?,
                )?;
                match spline {
                    SplineValue::Nested(spline) => Node::Spline(spline),
                    SplineValue::Constant(constant) => Node::Constant(f64::from(constant)),
                }
            }
            "blend_alpha" => Node::BlendAlpha,
            "blend_offset" => Node::BlendOffset,
            other => return Err(malformed(format!("unsupported density function {other}"))),
        };
        Ok(self.push(node))
    }

    fn spline(&mut self, value: &Value) -> Result<SplineValue, DataError> {
        if let Some(constant) = value.as_f64() {
            return Ok(SplineValue::Constant(constant as f32));
        }
        let coordinate = self.field(value, "coordinate")?;
        let points = value
            .get("points")
            .and_then(Value::as_array)
            .filter(|points| !points.is_empty())
            .ok_or_else(|| malformed("spline without points"))?;
        let mut spline = Spline {
            coordinate,
            locations: Vec::with_capacity(points.len()),
            values: Vec::with_capacity(points.len()),
            derivatives: Vec::with_capacity(points.len()),
        };
        for point in points {
            let float = |field: &str| {
                point
                    .get(field)
                    .and_then(Value::as_f64)
                    .map(|number| number as f32)
                    .ok_or_else(|| malformed(format!("spline point {field}")))
            };
            spline.locations.push(float("location")?);
            spline.derivatives.push(float("derivative")?);
            let inner = point
                .get("value")
                .ok_or_else(|| malformed("spline point without a value"))?;
            spline.values.push(self.spline(inner)?);
        }
        Ok(SplineValue::Nested(spline))
    }
}

impl Graph {
    /// The graph of the jar's overworld router, built once.
    pub fn global() -> Result<&'static Self, &'static DataError> {
        static GRAPH: OnceLock<Result<Graph, &'static DataError>> = OnceLock::new();
        GRAPH
            .get_or_init(|| Self::compile(WorldgenData::global()?))
            .as_ref()
            .map_err(|why| *why)
    }

    fn compile(data: &WorldgenData) -> Result<Self, &'static DataError> {
        Self::build(data).map_err(|why| &*Box::leak(Box::new(why)))
    }

    pub fn build(data: &WorldgenData) -> Result<Self, DataError> {
        let mut compiler = Compiler {
            data,
            nodes: Vec::new(),
            noise_names: Vec::new(),
            named: HashMap::new(),
        };
        let mut root = |name: &str| {
            let entry = data
                .router_entry(name)
                .ok_or_else(|| malformed(format!("noise router without {name}")))?;
            compiler.compile(entry)
        };
        let roots = Roots {
            temperature: root("temperature")?,
            humidity: root("vegetation")?,
            continentalness: root("continents")?,
            erosion: root("erosion")?,
            depth: root("depth")?,
            weirdness: root("ridges")?,
        };
        Ok(Self {
            nodes: compiler.nodes,
            noise_names: compiler.noise_names,
            roots,
        })
    }

    pub fn scratch(&self) -> Scratch {
        Scratch {
            values: vec![0.0; self.nodes.len()],
            stamps: vec![0; self.nodes.len()],
            current: 0,
        }
    }

    /// Evaluates `root` at a block position; `noises` follows [`Self::noise_names`].
    pub fn compute(
        &self,
        root: usize,
        noises: &[super::noise::NormalNoise],
        scratch: &mut Scratch,
        position: [i32; 3],
    ) -> f64 {
        Eval {
            graph: self,
            noises,
            scratch,
            position,
        }
        .node(root)
    }
}

/// Per-point memo so shared nodes are computed once; reusable across points.
#[derive(Debug, Clone)]
pub struct Scratch {
    values: Vec<f64>,
    stamps: Vec<u32>,
    current: u32,
}

impl Scratch {
    /// Forgets every memoized value; call before moving to the next point.
    pub fn next_point(&mut self) {
        self.current = self.current.wrapping_add(1);
        if self.current == 0 {
            self.stamps.fill(0);
            self.current = 1;
        }
    }
}

struct Eval<'a> {
    graph: &'a Graph,
    noises: &'a [super::noise::NormalNoise],
    scratch: &'a mut Scratch,
    position: [i32; 3],
}

impl Eval<'_> {
    fn node(&mut self, index: usize) -> f64 {
        if self.scratch.stamps[index] == self.scratch.current {
            return self.scratch.values[index];
        }
        let value = self.compute(index);
        self.scratch.values[index] = value;
        self.scratch.stamps[index] = self.scratch.current;
        value
    }

    fn compute(&mut self, index: usize) -> f64 {
        let [x, y, z] = self.position;
        let (x, y, z) = (f64::from(x), f64::from(y), f64::from(z));
        let graph = self.graph;
        match &graph.nodes[index] {
            Node::Constant(value) => *value,
            Node::Add(a, b) => self.node(*a) + self.node(*b),
            Node::Mul(a, b) => {
                let first = self.node(*a);
                if first == 0.0 {
                    0.0
                } else {
                    first * self.node(*b)
                }
            }
            Node::Min(a, b) => self.node(*a).min(self.node(*b)),
            Node::Max(a, b) => self.node(*a).max(self.node(*b)),
            Node::Unary(kind, input) => unary(*kind, self.node(*input)),
            Node::Clamp { input, min, max } => {
                let value = self.node(*input);
                if value < *min { *min } else { value.min(*max) }
            }
            Node::YClampedGradient {
                from_y,
                to_y,
                from_value,
                to_value,
            } => clamped_map(y, *from_y, *to_y, *from_value, *to_value),
            Node::Noise {
                noise,
                xz_scale,
                y_scale,
            } => self.noises[*noise].value(x * xz_scale, y * y_scale, z * xz_scale),
            Node::ShiftedNoise {
                shift_x,
                shift_y,
                shift_z,
                xz_scale,
                y_scale,
                noise,
            } => {
                let sampled_x = x * xz_scale + self.node(*shift_x);
                let sampled_y = y * y_scale + self.node(*shift_y);
                let sampled_z = z * xz_scale + self.node(*shift_z);
                self.noises[*noise].value(sampled_x, sampled_y, sampled_z)
            }
            Node::Shift { axis, noise } => {
                let (a, b, c) = match axis {
                    ShiftAxis::Plain => (x, y, z),
                    ShiftAxis::A => (x, 0.0, z),
                    ShiftAxis::B => (z, x, 0.0),
                };
                self.noises[*noise].value(a * 0.25, b * 0.25, c * 0.25) * 4.0
            }
            Node::Spline(spline) => f64::from(self.spline(spline)),
            Node::BlendAlpha => 1.0,
            Node::BlendOffset => 0.0,
        }
    }

    fn spline(&mut self, spline: &Spline) -> f32 {
        let at = self.node(spline.coordinate) as f32;
        let locations = &spline.locations;
        let last = locations.len() - 1;
        let start = locations.partition_point(|&location| at >= location) as isize - 1;
        if start < 0 {
            let first = self.spline_value(&spline.values[0]);
            return linear_extend(at, locations, first, &spline.derivatives, 0);
        }
        let start = start as usize;
        if start == last {
            let value = self.spline_value(&spline.values[last]);
            return linear_extend(at, locations, value, &spline.derivatives, last);
        }
        let (g, h) = (locations[start], locations[start + 1]);
        let k = (at - g) / (h - g);
        let (l, m) = (spline.derivatives[start], spline.derivatives[start + 1]);
        let n = self.spline_value(&spline.values[start]);
        let o = self.spline_value(&spline.values[start + 1]);
        let p = l * (h - g) - (o - n);
        let q = -m * (h - g) + (o - n);
        lerp_f32(k, n, o) + k * (1.0 - k) * lerp_f32(k, p, q)
    }

    fn spline_value(&mut self, value: &SplineValue) -> f32 {
        match value {
            SplineValue::Constant(constant) => *constant,
            SplineValue::Nested(spline) => self.spline(spline),
        }
    }
}

#[inline]
fn lerp_f32(t: f32, a: f32, b: f32) -> f32 {
    a + t * (b - a)
}

fn linear_extend(at: f32, locations: &[f32], value: f32, derivatives: &[f32], index: usize) -> f32 {
    let slope = derivatives[index];
    if slope == 0.0 {
        value
    } else {
        value + slope * (at - locations[index])
    }
}

/// `Mth.clampedMap` on doubles.
fn clamped_map(value: f64, from_min: f64, from_max: f64, to_min: f64, to_max: f64) -> f64 {
    let t = (value - from_min) / (from_max - from_min);
    if t < 0.0 {
        to_min
    } else if t > 1.0 {
        to_max
    } else {
        to_min + t * (to_max - to_min)
    }
}

fn unary(kind: Unary, value: f64) -> f64 {
    match kind {
        Unary::Abs => value.abs(),
        Unary::Square => value * value,
        Unary::Cube => value * value * value,
        Unary::HalfNegative => {
            if value > 0.0 {
                value
            } else {
                value * 0.5
            }
        }
        Unary::QuarterNegative => {
            if value > 0.0 {
                value
            } else {
                value * 0.25
            }
        }
        Unary::Invert => 1.0 / value,
        Unary::Squeeze => {
            let clamped = value.clamp(-1.0, 1.0);
            clamped / 2.0 - clamped * clamped * clamped / 24.0
        }
    }
}
