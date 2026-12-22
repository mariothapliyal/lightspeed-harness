//! Exact boundary representation read from STEP, with exact measurement.
//!
//! Faces may be planes or cylinders, bounded by lines and circles. That covers
//! prismatic parts with drilled and bored holes. Other surfaces are reported
//! as unsupported rather than approximated.
//!
//! Volume comes from the divergence theorem, V = 1/3 of the flux of the
//! position vector through the boundary, and area from the face integrals.
//! Both are evaluated in closed form from the bounding edges: on a plane by the
//! vector area of each loop, and on a cylinder by Green's theorem in the
//! (angle, height) coordinates of the surface.

use std::cell::Cell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::f64::consts::TAU;

use harness_core::geometry::{Feature, FeatureKind, InsideCorner, Measurements, ThinSection};
use harness_core::{Digest, Error, LengthUnit, Result};

use crate::step::{self, Entities, Entity, Value};
use crate::vector::{add, cross, distance, dot, include, norm, scale, sub, unit, Vec3};

mod corners;
mod sections;
use corners::inside_corners;
use sections::thin_sections;

#[derive(Clone, Debug)]
pub enum Curve {
    Line { direction: Vec3 },
    Circle { frame: Frame, radius: f64 },
    Other(String),
}

#[derive(Clone, Copy, Debug)]
pub struct Frame {
    pub origin: Vec3,
    pub axis: Vec3,
    pub x: Vec3,
    pub y: Vec3,
}

impl Frame {
    fn angle(&self, p: Vec3) -> f64 {
        let r = sub(p, self.origin);
        dot(r, self.y).atan2(dot(r, self.x))
    }

    fn height(&self, p: Vec3) -> f64 {
        dot(sub(p, self.origin), self.axis)
    }

    fn at(&self, angle: f64, radius: f64) -> Vec3 {
        add(
            self.origin,
            add(
                scale(self.x, radius * angle.cos()),
                scale(self.y, radius * angle.sin()),
            ),
        )
    }
}

#[derive(Clone, Debug)]
pub enum Surface {
    Plane { frame: Frame },
    Cylinder { frame: Frame, radius: f64 },
    Other(String),
}

/// An edge as one loop walks it.
#[derive(Clone, Debug)]
pub struct Step {
    pub edge: u64,
    pub from: Vec3,
    pub to: Vec3,
    pub curve: Curve,
    /// Whether the walk follows the curve's own direction.
    pub with_curve: bool,
    /// Whether the walk goes from the edge's first vertex to its second.
    pub forward: bool,
}

#[derive(Clone, Debug)]
pub struct Face {
    pub surface: Surface,
    /// Whether the outward normal is the surface's own normal.
    pub same_sense: bool,
    pub loops: Vec<Vec<Step>>,
}

#[derive(Clone, Debug)]
pub struct Model {
    pub unit: LengthUnit,
    /// Faces of each solid, in millimetres.
    pub solids: Vec<Vec<Face>>,
}

pub fn read(bytes: &[u8], declared: Option<LengthUnit>) -> Result<Model> {
    let entities = step::parse(bytes)?;
    let unit = length_unit(&entities)?;
    if let Some(declared) = declared {
        if declared != unit {
            return Err(Error::invalid(
                "STEP file",
                format!("it is written in {unit} but the revision declares {declared}"),
            ));
        }
    }
    let reader = Reader {
        entities: &entities,
        mm: unit.mm_per_unit(),
        uses_left: Cell::new(entities.len().saturating_mul(USES_PER_ENTITY)),
    };
    let mut ids: Vec<u64> = entities
        .iter()
        .filter(|(_, entity)| entity.record("MANIFOLD_SOLID_BREP").is_some())
        .map(|(id, _)| *id)
        .collect();
    ids.sort_unstable();
    let transform_entity = [
        "NEXT_ASSEMBLY_USAGE_OCCURRENCE",
        "ITEM_DEFINED_TRANSFORMATION",
        "MAPPED_ITEM",
    ]
    .into_iter()
    .find(|name| {
        entities.values().any(|entity| {
            entity
                .record(name)
                .is_some_and(|args| *name != "MAPPED_ITEM" || !maps_in_place(&entities, args))
        })
    });
    if let Some(name) = transform_entity {
        return Err(Error::invalid(
            "STEP file",
            format!(
                "it contains a {name} assembly or placement transform, which is not applied yet"
            ),
        ));
    }
    let unread_shapes = [
        "BREP_WITH_VOIDS",
        "SHELL_BASED_SURFACE_MODEL",
        "FACETED_BREP",
        "TESSELLATED_SOLID",
        "OPEN_SHELL",
        "CSG_SOLID",
    ];
    let unread = unread_shapes.into_iter().find(|name| {
        entities
            .values()
            .any(|entity| entity.record(name).is_some())
    });
    if let (Some(name), false) = (unread, ids.is_empty()) {
        return Err(Error::invalid(
            "STEP file",
            format!("it also holds a {name}, which is not read yet, so measuring the rest would leave part of the model out"),
        ));
    }
    if ids.is_empty() {
        return Err(Error::invalid(
            "STEP file",
            match unread {
                Some(name) => format!("its shape is a {name}, which is not read yet"),
                None => "it has no solid".to_owned(),
            },
        ));
    }
    let mut solids = Vec::new();
    for id in ids {
        let shell = reader.reference(reader.args(id, "MANIFOLD_SOLID_BREP")?, 1)?;
        let faces = reader
            .list(reader.args(shell, "CLOSED_SHELL")?, 1)?
            .iter()
            .map(|face| reader.face(as_ref(face)?))
            .collect::<Result<Vec<_>>>()?;
        solids.push(faces);
    }
    Ok(Model { unit, solids })
}

fn si_length_unit(entity: &Entity) -> Option<LengthUnit> {
    let args = entity.record("SI_UNIT")?;
    match args {
        [prefix, Value::Enum(base)] if base == "METRE" => match prefix {
            Value::Unset => Some(LengthUnit::Metre),
            Value::Enum(prefix) => match prefix.as_str() {
                "MILLI" => Some(LengthUnit::Millimetre),
                "CENTI" => Some(LengthUnit::Centimetre),
                "MICRO" => Some(LengthUnit::Micrometre),
                _ => None,
            },
            _ => None,
        },
        _ => None,
    }
}

fn measure_factor(value: &Value) -> Option<f64> {
    match value {
        Value::Num(factor) if factor.is_finite() && *factor > 0.0 => Some(*factor),
        Value::Typed(_, args) => match args.as_slice() {
            [Value::Num(factor)] if factor.is_finite() && *factor > 0.0 => Some(*factor),
            _ => None,
        },
        _ => None,
    }
}

fn conversion_length_unit(entities: &Entities, args: &[Value]) -> Option<LengthUnit> {
    let [Value::Str(name), Value::Ref(measure_id), ..] = args else {
        return None;
    };
    let measure = entities.get(measure_id)?;
    let measure_args = measure
        .record("LENGTH_MEASURE_WITH_UNIT")
        .or_else(|| measure.record("MEASURE_WITH_UNIT"))
        .or_else(|| measure.records.first().map(|(_, a)| a.as_slice()))?;
    let [factor_val, Value::Ref(basis_id), ..] = measure_args else {
        return None;
    };
    let factor = measure_factor(factor_val)?;
    let basis = entities.get(basis_id)?;
    let basis_unit = si_length_unit(basis)?;
    let mm = factor * basis_unit.mm_per_unit();
    match name.trim().to_ascii_uppercase().as_str() {
        "INCH" | "INCHES" | "IN" if (mm - 25.4).abs() <= 1e-6 => Some(LengthUnit::Inch),
        "FOOT" | "FEET" | "FT" if (mm - 304.8).abs() <= 1e-6 => Some(LengthUnit::Foot),
        _ => None,
    }
}

fn length_unit(entities: &Entities) -> Result<LengthUnit> {
    // A unit defined by conversion names its basis unit; that basis is not
    // a unit of the model.
    let bases: std::collections::HashSet<u64> = entities
        .values()
        .filter_map(|entity| match entity.record("CONVERSION_BASED_UNIT")? {
            [_, Value::Ref(measure), ..] => {
                match entities.get(measure)?.records.first()?.1.as_slice() {
                    [_, Value::Ref(basis), ..] => Some(*basis),
                    _ => None,
                }
            }
            _ => None,
        })
        .collect();
    // The units a model uses are those its contexts assign; files without a
    // unit context fall back to every length unit that is not a basis.
    let assigned: std::collections::HashSet<u64> = entities
        .values()
        .filter_map(|entity| entity.record("GLOBAL_UNIT_ASSIGNED_CONTEXT"))
        // The complex form carries only the unit list; the simple form
        // writes the inherited identifier and type first.
        .filter_map(|args| match args.last() {
            Some(Value::List(units)) => Some(units),
            _ => None,
        })
        .flatten()
        .filter_map(|unit| match unit {
            Value::Ref(id) => Some(*id),
            _ => None,
        })
        .collect();
    let mut units = Vec::new();
    for (id, entity) in entities {
        let used = if assigned.is_empty() {
            !bases.contains(id)
        } else {
            assigned.contains(id)
        };
        if !used || entity.record("LENGTH_UNIT").is_none() {
            continue;
        }
        let unit = if entity.record("SI_UNIT").is_some() {
            si_length_unit(entity)
        } else if let Some(args) = entity.record("CONVERSION_BASED_UNIT") {
            conversion_length_unit(entities, args)
        } else {
            None
        };
        match unit {
            Some(unit) => units.push(unit),
            None => {
                return Err(Error::invalid(
                    "STEP file",
                    "it uses a length unit that is not um, mm, cm, m, in or ft",
                ))
            }
        }
    }
    units.sort();
    units.dedup();
    match units.as_slice() {
        [unit] => Ok(*unit),
        [] => Err(Error::invalid(
            "STEP file",
            "it does not state its length unit",
        )),
        _ => Err(Error::invalid(
            "STEP file",
            "it states more than one length unit",
        )),
    }
}

/// Whether a MAPPED_ITEM places its shape where it already is: its target is the very
/// placement its map starts from (as AP242 annotation views map the part into a notes model).
fn maps_in_place(entities: &Entities, args: &[Value]) -> bool {
    let origin = args
        .get(1)
        .and_then(|source| as_ref(source).ok())
        .and_then(|id| entities.get(&id))
        .and_then(|map| map.record("REPRESENTATION_MAP"))
        .and_then(|map| map.first())
        .and_then(|origin| as_ref(origin).ok());
    let target = args.get(2).and_then(|target| as_ref(target).ok());
    origin.is_some() && origin == target
}

fn as_ref(value: &Value) -> Result<u64> {
    match value {
        Value::Ref(id) => Ok(*id),
        _ => Err(Error::invalid(
            "STEP file",
            "expected a reference to an entity",
        )),
    }
}

/// How many faces, bounds and edges the reader follows, for each entity of
/// the file. In a solid each of them is used once, so a real file needs less
/// than one. Without a limit, a shell that lists one face a hundred times,
/// whose face lists one loop a hundred times, whose loop lists one edge a
/// hundred times, makes a million edges out of a few kilobytes.
const USES_PER_ENTITY: usize = 4;

struct Reader<'a> {
    entities: &'a Entities,
    mm: f64,
    /// How many more faces, bounds and edges may be followed.
    uses_left: Cell<usize>,
}

impl Reader<'_> {
    /// Counts one more face, bound or edge followed from a list.
    fn follow(&self) -> Result<()> {
        let left = self.uses_left.get().checked_sub(1).ok_or_else(|| {
            Error::invalid(
                "STEP file",
                "its solids use the same faces, loops or edges over and over, which no real solid does; export the model again",
            )
        })?;
        self.uses_left.set(left);
        Ok(())
    }

    fn entity(&self, id: u64) -> Result<&Entity> {
        self.entities
            .get(&id)
            .ok_or_else(|| Error::invalid("STEP file", format!("entity #{id} is missing")))
    }

    fn args(&self, id: u64, name: &str) -> Result<&[Value]> {
        self.entity(id)?
            .record(name)
            .ok_or_else(|| Error::invalid("STEP file", format!("entity #{id} is not a {name}")))
    }

    fn reference(&self, args: &[Value], index: usize) -> Result<u64> {
        args.get(index)
            .ok_or_else(|| Error::invalid("STEP file", "an entity has too few values"))
            .and_then(as_ref)
    }

    fn list<'b>(&self, args: &'b [Value], index: usize) -> Result<&'b [Value]> {
        match args.get(index) {
            Some(Value::List(items)) => Ok(items),
            _ => Err(Error::invalid("STEP file", "expected a list")),
        }
    }

    fn number(&self, args: &[Value], index: usize) -> Result<f64> {
        match args.get(index) {
            Some(Value::Num(value)) => Ok(*value),
            _ => Err(Error::invalid("STEP file", "expected a number")),
        }
    }

    fn flag(&self, args: &[Value], index: usize) -> Result<bool> {
        match args.get(index) {
            Some(Value::Enum(value)) if value == "T" => Ok(true),
            Some(Value::Enum(value)) if value == "F" => Ok(false),
            _ => Err(Error::invalid("STEP file", "expected .T. or .F.")),
        }
    }

    fn triple(&self, id: u64, name: &str) -> Result<Vec3> {
        let items = self.list(self.args(id, name)?, 1)?;
        let mut out = [0.0; 3];
        for (axis, slot) in out.iter_mut().enumerate() {
            *slot = match items.get(axis) {
                Some(Value::Num(value)) => *value,
                None if axis == 2 => 0.0,
                _ => {
                    return Err(Error::invalid(
                        "STEP file",
                        format!("{name} #{id} is malformed"),
                    ))
                }
            };
        }
        Ok(out)
    }

    fn point(&self, id: u64) -> Result<Vec3> {
        Ok(scale(self.triple(id, "CARTESIAN_POINT")?, self.mm))
    }

    fn direction(&self, id: u64) -> Result<Vec3> {
        unit(self.triple(id, "DIRECTION")?)
            .ok_or_else(|| Error::invalid("STEP file", format!("direction #{id} has zero length")))
    }

    fn frame(&self, id: u64) -> Result<Frame> {
        let args = self.args(id, "AXIS2_PLACEMENT_3D")?;
        let origin = self.point(self.reference(args, 1)?)?;
        let axis = match args.get(2) {
            Some(Value::Ref(axis)) => self.direction(*axis)?,
            _ => [0.0, 0.0, 1.0],
        };
        let reference = match args.get(3) {
            Some(Value::Ref(x)) => self.direction(*x)?,
            _ if axis[0].abs() < 0.9 => [1.0, 0.0, 0.0],
            _ => [0.0, 1.0, 0.0],
        };
        let x = unit(sub(reference, scale(axis, dot(reference, axis)))).ok_or_else(|| {
            Error::invalid("STEP file", format!("placement #{id} has parallel axes"))
        })?;
        Ok(Frame {
            origin,
            axis,
            x,
            y: cross(axis, x),
        })
    }

    fn curve(&self, id: u64) -> Result<Curve> {
        self.curve_at(id, 0)
    }

    fn curve_at(&self, id: u64, depth: usize) -> Result<Curve> {
        const MAX_CURVE_DEPTH: usize = 64;
        if depth >= MAX_CURVE_DEPTH {
            return Err(Error::invalid(
                "STEP file",
                format!("curve #{id} exceeds maximum reference depth of {MAX_CURVE_DEPTH}"),
            ));
        }
        let entity = self.entity(id)?;
        match entity.name() {
            "SURFACE_CURVE" | "SEAM_CURVE" => {
                self.curve_at(self.reference(self.args(id, entity.name())?, 1)?, depth + 1)
            }
            "LINE" => {
                let vector = self.reference(self.args(id, "LINE")?, 2)?;
                let direction = self.direction(self.reference(self.args(vector, "VECTOR")?, 1)?)?;
                Ok(Curve::Line { direction })
            }
            "CIRCLE" => {
                let args = self.args(id, "CIRCLE")?;
                let radius = self.number(args, 2)? * self.mm;
                if !radius.is_finite() || radius <= 0.0 {
                    return Err(Error::invalid(
                        "STEP file",
                        format!("circle #{id} has non-positive radius"),
                    ));
                }
                Ok(Curve::Circle {
                    frame: self.frame(self.reference(args, 1)?)?,
                    radius,
                })
            }
            "" => Ok(Curve::Other("complex curve".to_owned())),
            other => Ok(Curve::Other(other.to_owned())),
        }
    }

    fn surface(&self, id: u64) -> Result<Surface> {
        let entity = self.entity(id)?;
        match entity.name() {
            "PLANE" => Ok(Surface::Plane {
                frame: self.frame(self.reference(self.args(id, "PLANE")?, 1)?)?,
            }),
            "CYLINDRICAL_SURFACE" => {
                let args = self.args(id, "CYLINDRICAL_SURFACE")?;
                let radius = self.number(args, 2)? * self.mm;
                if !radius.is_finite() || radius <= 0.0 {
                    return Err(Error::invalid(
                        "STEP file",
                        format!("cylinder #{id} has non-positive radius"),
                    ));
                }
                Ok(Surface::Cylinder {
                    frame: self.frame(self.reference(args, 1)?)?,
                    radius,
                })
            }
            "" => Ok(Surface::Other("complex surface".to_owned())),
            other => Ok(Surface::Other(other.to_owned())),
        }
    }

    fn vertex(&self, id: u64) -> Result<Vec3> {
        self.point(self.reference(self.args(id, "VERTEX_POINT")?, 1)?)
    }

    fn face(&self, id: u64) -> Result<Face> {
        self.follow()?;
        let entity = self.entity(id)?;
        let name = match entity.name() {
            "ADVANCED_FACE" | "FACE_SURFACE" => entity.name(),
            other => {
                return Err(Error::invalid(
                    "STEP file",
                    format!("face #{id} is a {other:?}, not a face"),
                ))
            }
        };
        let args = self.args(id, name)?;
        let surface = self.surface(self.reference(args, 2)?)?;
        let same_sense = self.flag(args, 3)?;
        let mut loops = Vec::new();
        for bound in self.list(args, 1)? {
            self.follow()?;
            let bound = as_ref(bound)?;
            let bound_entity = self.entity(bound)?;
            let bound_args = match bound_entity.name() {
                "FACE_BOUND" | "FACE_OUTER_BOUND" => self.args(bound, bound_entity.name())?,
                other => {
                    return Err(Error::invalid(
                        "STEP file",
                        format!("bound #{bound} is a {other:?}"),
                    ))
                }
            };
            let bound_sense = self.flag(bound_args, 2)?;
            let edge_loop = self.reference(bound_args, 1)?;
            let mut steps = Vec::new();
            for oriented in self.list(self.args(edge_loop, "EDGE_LOOP")?, 1)? {
                self.follow()?;
                let oriented = self.args(as_ref(oriented)?, "ORIENTED_EDGE")?;
                let edge = self.reference(oriented, 3)?;
                let orientation = self.flag(oriented, 4)?;
                let edge_args = self.args(edge, "EDGE_CURVE")?;
                let start = self.vertex(self.reference(edge_args, 1)?)?;
                let end = self.vertex(self.reference(edge_args, 2)?)?;
                let curve = self.curve(self.reference(edge_args, 3)?)?;
                let edge_sense = self.flag(edge_args, 4)?;
                let forward = orientation == bound_sense;
                let (from, to) = if forward { (start, end) } else { (end, start) };
                steps.push(Step {
                    edge,
                    from,
                    to,
                    curve,
                    with_curve: forward == edge_sense,
                    forward,
                });
            }
            if !bound_sense {
                steps.reverse();
            }
            loops.push(steps);
        }
        Ok(Face {
            surface,
            same_sense,
            loops,
        })
    }
}

/// The angle a walk along a circle sweeps, always positive, in the circle's
/// own sense when `with_curve`, else against it. A closed circle sweeps 2 pi.
fn sweep(frame: &Frame, from: Vec3, to: Vec3, with_curve: bool) -> f64 {
    let a = frame.angle(from);
    let b = frame.angle(to);
    let delta = if with_curve { b - a } else { a - b }.rem_euclid(TAU);
    if (delta < 1e-9 || TAU - delta < 1e-9) && distance(from, to) < 1e-9 {
        TAU
    } else {
        delta
    }
}

/// Area and flux of the position vector `(p - shift)` through one face, outward.
/// Shifting each closed solid by a local anchor cancels large coordinate offsets
/// without changing enclosed volume (`∮ (p - shift) · n dA = ∮ p · n dA`).
fn face_integrals(face: &Face, shift: Vec3) -> std::result::Result<(f64, f64), String> {
    let sense = if face.same_sense { 1.0 } else { -1.0 };
    match &face.surface {
        Surface::Plane { frame } => {
            let normal = scale(frame.axis, sense);
            let mut signed_areas = Vec::with_capacity(face.loops.len());
            for steps in &face.loops {
                let mut doubled = [0.0; 3];
                for step in steps {
                    let term = match &step.curve {
                        Curve::Line { .. } => {
                            cross(sub(step.from, frame.origin), sub(step.to, frame.origin))
                        }
                        Curve::Circle {
                            frame: circle,
                            radius,
                        } => {
                            let turn = if step.with_curve { 1.0 } else { -1.0 };
                            let delta = sweep(circle, step.from, step.to, step.with_curve);
                            add(
                                cross(sub(circle.origin, frame.origin), sub(step.to, step.from)),
                                scale(circle.axis, radius * radius * turn * delta),
                            )
                        }
                        Curve::Other(name) => return Err(format!("a {name} edge")),
                    };
                    doubled = add(doubled, term);
                }
                signed_areas.push(dot(normal, doubled) / 2.0);
            }
            let area = if signed_areas.is_empty() {
                0.0
            } else if signed_areas.len() == 1 {
                signed_areas[0].abs()
            } else {
                let outer = signed_areas
                    .iter()
                    .enumerate()
                    .max_by(|a, b| a.1.abs().total_cmp(&b.1.abs()))
                    .map_or(0, |(index, _)| index);
                let outer_sign = signed_areas[outer].signum();
                let has_opposite = signed_areas
                    .iter()
                    .any(|&a| a != 0.0 && a.signum() != outer_sign);
                if has_opposite {
                    // Coherently oriented loops (outer + holes + islands): signed sum.
                    (signed_areas.iter().sum::<f64>() * outer_sign).max(0.0)
                } else {
                    // Fallback when all loops share one winding: largest minus the rest.
                    let rest: f64 = signed_areas
                        .iter()
                        .enumerate()
                        .filter(|&(index, _)| index != outer)
                        .map(|(_, a)| a.abs())
                        .sum();
                    (signed_areas[outer].abs() - rest).max(0.0)
                }
            };
            Ok((area, area * dot(normal, sub(frame.origin, shift))))
        }
        Surface::Cylinder { frame, radius } => {
            let o = frame.origin;
            let o_shifted = sub(o, shift);
            let (mut g_area, mut g_flux) = (0.0, 0.0);
            for steps in &face.loops {
                for step in steps {
                    match &step.curve {
                        Curve::Line { direction } if dot(*direction, frame.axis).abs() > 1.0 - 1e-9 => {}
                        Curve::Circle { frame: circle, radius: r }
                            if dot(circle.axis, frame.axis).abs() > 1.0 - 1e-9
                                && (r - radius).abs() <= 1e-9 * radius.max(1.0)
                                && norm(cross(sub(circle.origin, o), frame.axis)) <= 1e-7 * radius.max(1.0) =>
                        {
                            let turn = if step.with_curve { 1.0 } else { -1.0 } * dot(circle.axis, frame.axis).signum();
                            let swept = turn * sweep(circle, step.from, step.to, step.with_curve);
                            let h = frame.height(circle.origin);
                            let a0 = frame.angle(step.from);
                            let a1 = a0 + swept;
                            g_area += h * swept;
                            g_flux += h
                                * (dot(o_shifted, frame.x) * (a1.sin() - a0.sin())
                                    - dot(o_shifted, frame.y) * (a1.cos() - a0.cos())
                                    + radius * swept);
                        }
                        Curve::Other(name) => return Err(format!("a {name} edge")),
                        _ => return Err("an edge on a cylinder that is not a circle around its axis or a line along it".to_owned()),
                    }
                }
            }
            if g_area == 0.0 {
                Ok((0.0, 0.0))
            } else {
                let area = radius * g_area.abs();
                Ok((area, sense * radius * g_area.signum() * g_flux))
            }
        }
        Surface::Other(name) => Err(format!("a {name} face")),
    }
}

pub struct Inspection {
    pub valid: bool,
    pub findings: Vec<String>,
    pub measurements: Option<Measurements>,
    pub features: Vec<Feature>,
    pub thin_sections: Vec<ThinSection>,
    pub corners: Vec<InsideCorner>,
}

pub fn inspect(model: &Model) -> Inspection {
    let mut findings = Vec::new();
    let (mut min, mut max) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
    for face in model.solids.iter().flatten() {
        for step in face.loops.iter().flatten() {
            include(&mut min, &mut max, step.from);
            if let Curve::Circle { frame, radius } = &step.curve {
                circle_extremes(frame, *radius, step, &mut min, &mut max);
            }
        }
    }
    let size = norm(sub(max, min)).max(1.0);
    let mut valid = true;
    for (index, faces) in model.solids.iter().enumerate() {
        let problems = topology_problems(faces, size);
        valid &= problems.is_empty();
        findings.extend(
            problems
                .into_iter()
                .map(|p| format!("Solid {}: {p}", index + 1)),
        );
    }
    let mut volume = 0.0;
    let mut area = 0.0;
    let mut unsupported = BTreeMap::new();
    let mut solid_volumes = Vec::with_capacity(model.solids.len());
    for faces in &model.solids {
        let shift = faces
            .iter()
            .flat_map(|f| f.loops.iter().flatten())
            .next()
            .map_or([0.0; 3], |s| s.from);
        let mut solid_volume = 0.0;
        let mut solid_ok = true;
        for face in faces {
            match face_integrals(face, shift) {
                Ok((face_area, face_flux)) => {
                    area += face_area;
                    let dv = face_flux / 3.0;
                    volume += dv;
                    solid_volume += dv;
                }
                Err(what) => {
                    solid_ok = false;
                    *unsupported.entry(what).or_insert(0) += 1;
                }
            }
        }
        solid_volumes.push((solid_ok, solid_volume));
    }
    let measurements = if unsupported.is_empty() {
        for (index, &(_, solid_volume)) in solid_volumes.iter().enumerate() {
            if solid_volume <= 0.0 {
                valid = false;
                findings.push(format!(
                    "Solid {}: enclosed volume is {solid_volume:.6} mm3; the faces may point inwards.",
                    index + 1
                ));
            }
        }
        if solid_volumes.is_empty() && volume <= 0.0 {
            valid = false;
            findings.push(format!(
                "The enclosed volume is {volume:.6} mm3; the faces may point inwards."
            ));
        }
        Some(Measurements {
            volume_mm3: volume,
            area_mm2: area,
            bbox_min_mm: min,
            bbox_max_mm: max,
        })
    } else {
        for (what, count) in &unsupported {
            findings.push(format!(
                "{count} faces have {what}, which exact measurement does not cover yet; measure a mesh export instead."
            ));
        }
        None
    };
    let features = features(model);
    let thin_sections = thin_sections(model);
    let (corners, cut_short) = inside_corners(model, &edge_faces(model), size);
    if cut_short {
        findings.push(
            "The model has more inside corners than are looked at; not all of them were."
                .to_owned(),
        );
    }
    Inspection {
        valid,
        findings,
        measurements,
        features,
        thin_sections,
        corners,
    }
}

fn circle_extremes(frame: &Frame, radius: f64, step: &Step, min: &mut Vec3, max: &mut Vec3) {
    // Walk the arc in the circle's own sense.
    let (start, end) = if step.with_curve {
        (step.from, step.to)
    } else {
        (step.to, step.from)
    };
    let a0 = frame.angle(start);
    let swept = sweep(frame, start, end, true);
    for axis in 0..3 {
        let peak = frame.y[axis].atan2(frame.x[axis]);
        for angle in [peak, peak + std::f64::consts::PI] {
            if (angle - a0).rem_euclid(TAU) <= swept {
                include(min, max, frame.at(angle, radius));
            }
        }
    }
}

fn topology_problems(faces: &[Face], size: f64) -> Vec<String> {
    let mut problems = Vec::new();
    if faces.is_empty() {
        problems.push("it has no faces".to_owned());
    }
    let mut uses: HashMap<u64, (u32, u32)> = HashMap::new();
    let gap = 1e-6 * size;
    let mut open_loops = 0;
    for face in faces {
        for steps in &face.loops {
            for (index, step) in steps.iter().enumerate() {
                let entry = uses.entry(step.edge).or_default();
                if step.forward {
                    entry.0 += 1;
                } else {
                    entry.1 += 1;
                }
                let next = &steps[(index + 1) % steps.len()];
                if distance(step.to, next.from) > gap {
                    open_loops += 1;
                }
            }
        }
    }
    if open_loops > 0 {
        problems.push(format!("{open_loops} edge loops do not join up"));
    }
    let unpaired = uses
        .values()
        .filter(|&&use_count| use_count != (1, 1))
        .count();
    if unpaired > 0 {
        problems.push(format!(
            "{unpaired} edges are not shared by exactly two faces in opposite directions, so the shell is not closed"
        ));
    }
    problems
}

struct Cylinder {
    /// Which solid of the model its faces are on; a hole never runs from one solid into another.
    solid: usize,
    kind: FeatureKind,
    radius: f64,
    point: Vec3,
    direction: Vec3,
    low: f64,
    high: f64,
    area: f64,
    /// Height along the axis and angle turned of each arc of its own circle on its faces.
    rims: Vec<(f64, f64)>,
    /// Its faces, by their place in its solid.
    faces: Vec<usize>,
}

impl Cylinder {
    /// On the same solid, of the same kind, radius and axis line.
    fn lines_up(&self, other: &Cylinder) -> bool {
        let size = self.radius.max(1.0);
        self.solid == other.solid
            && self.kind == other.kind
            && (self.radius - other.radius).abs() <= 1e-9 * size
            && distance(self.point, other.point) <= 1e-7 * size
            && dot(self.direction, other.direction) > 1.0 - 1e-12
    }

    fn joins(&self, other: &Cylinder) -> bool {
        let size = self.radius.max(1.0);
        self.lines_up(other)
            && self.low <= other.high + 1e-7 * size
            && other.low <= self.high + 1e-7 * size
    }

    fn absorb(&mut self, other: Cylinder) {
        self.low = self.low.min(other.low);
        self.high = self.high.max(other.high);
        self.area += other.area;
        self.rims.extend(other.rims);
        self.faces.extend(other.faces);
    }

    /// Angle its own circle turns at `height`, over all its faces.
    fn rim_at(&self, height: f64) -> f64 {
        let size = self.radius.max(1.0);
        self.rims
            .iter()
            .filter(|(h, _)| (h - height).abs() <= 1e-7 * size)
            .map(|(_, turn)| turn)
            .sum()
    }

    /// A whole cylinder: its faces go all the way round, or another feature cuts a
    /// window in its side but its own circle closes both ends, as where two holes cross.
    fn is_whole(&self) -> bool {
        let swept = self.area / (self.radius * (self.high - self.low));
        (swept - TAU).abs() < 1e-6
            || ((self.rim_at(self.low) - TAU).abs() < 1e-6
                && (self.rim_at(self.high) - TAU).abs() < 1e-6)
    }
}

/// Two pieces of one hole with a gap between them that both open into the same hole crossing it,
/// and at the ends facing each other meet nothing else: no floor, and no other face.
fn bridged(
    model: &Model,
    found: &[Cylinder],
    edges: &[HashMap<u64, Vec<usize>>],
) -> Option<(usize, usize)> {
    let owner: HashMap<(usize, usize), usize> = found
        .iter()
        .enumerate()
        .flat_map(|(i, c)| c.faces.iter().map(move |&at| ((c.solid, at), i)))
        .collect();
    // Precompute crossing hole sets once by walking only each cylinder's own
    // incident edges instead of scanning every edge in the solid per pair.
    let crossings: Vec<HashSet<usize>> = found
        .iter()
        .map(|c| {
            let mut set = HashSet::new();
            let (Some(faces), Some(map)) = (model.solids.get(c.solid), edges.get(c.solid)) else {
                return set;
            };
            for &face_idx in &c.faces {
                let Some(face) = faces.get(face_idx) else {
                    continue;
                };
                for step in face.loops.iter().flatten() {
                    for &at in map.get(&step.edge).into_iter().flatten() {
                        if let Some(&j) = owner.get(&(c.solid, at)) {
                            if found.get(j).is_some_and(|other| {
                                other.kind == FeatureKind::Hole
                                    && dot(other.direction, c.direction).abs() < 1.0 - 1e-9
                            }) {
                                set.insert(j);
                            }
                        }
                    }
                }
            }
            set
        })
        .collect();
    // Every edge of piece `i` clear of its far end joins only its own faces or crossing holes.
    let open_toward = |i: usize, up: bool| -> bool {
        let (Some(c), Some(faces)) = (
            found.get(i),
            found.get(i).and_then(|c| model.solids.get(c.solid)),
        ) else {
            return false;
        };
        let Some(map) = edges.get(c.solid) else {
            return false;
        };
        let tol = 1e-7 * c.radius.max(1.0);
        let far = if up { c.low } else { c.high };
        let into = &crossings[i];
        c.faces
            .iter()
            .filter_map(|&at| faces.get(at))
            .flat_map(|face| face.loops.iter().flatten())
            .filter(|step| {
                [step.from, step.to]
                    .iter()
                    .all(|&p| (dot(sub(p, c.point), c.direction) - far).abs() > tol)
            })
            .flat_map(|step| map.get(&step.edge).into_iter().flatten())
            .all(|&at| {
                c.faces.contains(&at) || owner.get(&(c.solid, at)).is_some_and(|j| into.contains(j))
            })
    };
    (0..found.len()).find_map(|a| {
        let hole = found.get(a).filter(|c| c.kind == FeatureKind::Hole)?;
        let into = &crossings[a];
        if into.is_empty() {
            return None;
        }
        (a + 1..found.len()).find_map(|b| {
            let piece = found.get(b)?;
            let up = hole.high < piece.low;
            (hole.lines_up(piece)
                && !hole.joins(piece)
                && !into.is_disjoint(&crossings[b])
                && open_toward(a, up)
                && open_toward(b, !up))
            .then_some((a, b))
        })
    })
}

/// The faces of each solid that use each edge, by their place in the solid.
fn edge_faces(model: &Model) -> Vec<HashMap<u64, Vec<usize>>> {
    model
        .solids
        .iter()
        .map(|faces| {
            let mut map: HashMap<u64, Vec<usize>> = HashMap::new();
            for (at, face) in faces.iter().enumerate() {
                for step in face.loops.iter().flatten() {
                    map.entry(step.edge).or_default().push(at);
                }
            }
            map
        })
        .collect()
}

/// Whether another face on `edge` is a hole's bore whose axis crosses the direction of `hole` (a
/// point, direction and radius): a hole meeting this one from the side (a round part's outside is
/// not one).
fn crossing_cylinder(
    model: &Model,
    edges: &[HashMap<u64, Vec<usize>>],
    solid: usize,
    own: usize,
    edge: u64,
    hole: (Vec3, Vec3, f64),
) -> bool {
    let (point, direction, hole) = hole;
    let faces = model.solids.get(solid);
    edges
        .get(solid)
        .and_then(|map| map.get(&edge))
        .into_iter()
        .flatten()
        .filter(|&&at| at != own)
        .filter_map(|&at| faces.and_then(|faces| faces.get(at)).map(|face| (at, face)))
        .any(|(at, face)| match &face.surface {
            Surface::Cylinder { frame, radius } if !face.same_sense => {
                unit(frame.axis).is_some_and(|axis| dot(axis, direction).abs() < 1.0 - 1e-9)
                    && faces.zip(edges.get(solid)).is_some_and(|(faces, map)| {
                        round_all_the_way(
                            faces,
                            map,
                            at,
                            frame,
                            *radius,
                            Some((edge, point, direction, hole)),
                        )
                    })
            }
            _ => false,
        })
}

/// Whether the bore through face `start`, on `frame` and `radius`, goes all the way round
/// where a hole along `meeting`'s line (a point, direction and radius) meets it on `meeting`'s edge (anywhere along it,
/// without one): the rim arcs at one height, on the faces of that bore joined to `start` edge to
/// edge, add up to a whole turn, as a drilled hole's rim does even when it is split into pieces;
/// or, whatever its ends, it has no straight edge open to another face. A cove or a half-round
/// groove does neither, and another bore on the same axis is not this one.
fn round_all_the_way(
    faces: &[Face],
    map: &HashMap<u64, Vec<usize>>,
    start: usize,
    frame: &Frame,
    radius: f64,
    meeting: Option<(u64, Vec3, Vec3, f64)>,
) -> bool {
    let tol = 1e-7 * radius.max(1.0);
    let Some(axis) = unit(frame.axis) else {
        return false;
    };
    let on_line = |p: Vec3| norm(cross(sub(p, frame.origin), axis)) <= tol;
    let same_bore = |face: &Face| match &face.surface {
        Surface::Cylinder {
            frame: other,
            radius: r,
        } => {
            (r - radius).abs() <= tol
                && on_line(other.origin)
                && unit(other.axis).is_some_and(|a| dot(a, axis).abs() >= 1.0 - 1e-9)
        }
        _ => false,
    };
    let mut bore = vec![start];
    let mut next = 0;
    while let Some(&at) = bore.get(next) {
        next += 1;
        let Some(face) = faces.get(at) else {
            return false;
        };
        for step in face.loops.iter().flatten() {
            for &other in map.get(&step.edge).into_iter().flatten() {
                if !bore.contains(&other) && faces.get(other).is_some_and(same_bore) {
                    bore.push(other);
                }
            }
        }
    }
    // Keyways on both sides of a bore split its wall into pieces joined only through the keyways'
    // faces: the pieces of this bore alongside the ones reached are part of it too.
    let height = |p: Vec3| dot(sub(p, frame.origin), axis);
    let span = |face: &Face| {
        face.loops
            .iter()
            .flatten()
            .flat_map(|step| [height(step.from), height(step.to)])
            .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), h| {
                (lo.min(h), hi.max(h))
            })
    };
    let (reach_low, reach_high) = bore
        .iter()
        .filter_map(|&at| faces.get(at))
        .map(span)
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), (a, b)| {
            (lo.min(a), hi.max(b))
        });
    for (at, face) in faces.iter().enumerate() {
        if bore.contains(&at) || !same_bore(face) {
            continue;
        }
        let (a, b) = span(face);
        if b > reach_low + tol && a < reach_high - tol {
            bore.push(at);
        }
    }
    let mut seen = HashSet::new();
    let mut turns: Vec<(f64, f64)> = Vec::new();
    for face in bore.iter().filter_map(|&at| faces.get(at)) {
        if !same_bore(face) {
            continue;
        }
        for step in face.loops.iter().flatten() {
            let Curve::Circle {
                frame: rim,
                radius: c,
            } = &step.curve
            else {
                continue;
            };
            if (c - radius).abs() > tol || !on_line(rim.origin) || !seen.insert(step.edge) {
                continue;
            }
            let height = dot(sub(rim.origin, frame.origin), axis);
            let swept = sweep(rim, step.from, step.to, step.with_curve);
            match turns.iter_mut().find(|(at, _)| (at - height).abs() <= tol) {
                Some(turn) => turn.1 += swept,
                None => turns.push((height, swept)),
            }
        }
    }
    if turns.iter().any(|(_, swept)| *swept >= TAU - 1e-6) {
        return true;
    }
    // Where its ends are saddles or ellipses (out through a round or sloped face, or into
    // another hole), the bore goes all the way round if its straight edges along it are seams
    // or join two of its own faces. Where some open onto other faces, it goes round if its faces
    // still cover more than five eighths of a turn: a keyway or a slit along a bore leaves most
    // of it, while a half-round cove or groove covers half a turn or less. A cove of any depth
    // never goes round: its long edges open onto the one flat face it is cut into, with its axis
    // behind that face. It is open only if some edge runs alongside where the other face meets
    // it, so a relief elsewhere along it does not open it there.
    let (mut low, mut high) = (f64::NEG_INFINITY, f64::INFINITY);
    if let Some((edge, ..)) = meeting {
        let ends: Vec<f64> = faces
            .get(start)
            .into_iter()
            .flat_map(|face| face.loops.iter().flatten())
            .filter(|step| step.edge == edge)
            .flat_map(|step| [height(step.from), height(step.to)])
            .collect();
        if ends.is_empty() {
            return false;
        }
        low = ends.iter().copied().fold(f64::INFINITY, f64::min);
        high = ends.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    }
    // The hole opens only where it would come out: across the bore from where it meets it.
    let line = meeting.and_then(|(edge, point, drill, hole)| {
        let points: Vec<Vec3> = faces
            .get(start)?
            .loops
            .iter()
            .flatten()
            .filter(|step| step.edge == edge)
            .flat_map(|step| [step.from, step.to])
            .collect();
        let count = points.len() as f64;
        let middle = points
            .iter()
            .fold([0.0; 3], |sum, &p| add(sum, scale(p, 1.0 / count)));
        let sideways = sub(drill, scale(axis, dot(drill, axis)));
        let way = unit(sideways)?;
        let inward = sub(middle, frame.origin);
        let way = if dot(way, sub(inward, scale(axis, dot(inward, axis)))) > 0.0 {
            scale(way, -1.0)
        } else {
            way
        };
        let ray = if dot(sideways, way) < 0.0 {
            scale(drill, -1.0)
        } else {
            drill
        };
        Some((point, ray, way, hole))
    });
    // Where a line along the hole from `p` leaves the bore on the far side, as an angle round it
    // and a point: `None` if it misses the bore, unless `nearest`, when it is judged where it
    // passes nearest (the point's flank alone breaks in).
    let leave = |p: Vec3, nearest: bool| {
        let (_, ray, way, _) = line?;
        let across = |v: Vec3| sub(v, scale(axis, dot(v, axis)));
        let from = across(sub(p, frame.origin));
        let aside = sub(from, scale(way, dot(from, way)));
        let left = radius * radius - dot(aside, aside);
        if left < 0.0 && !nearest {
            return None;
        }
        let out = add(aside, scale(way, left.max(0.0).sqrt()));
        let sideways = across(ray);
        let t = dot(sub(out, from), sideways) / dot(sideways, sideways);
        Some((
            frame.angle(add(frame.origin, out)).rem_euclid(TAU),
            add(p, scale(ray, t)),
        ))
    };
    let exit = line
        .and_then(|(point, ..)| leave(point, true))
        .map(|(angle, _)| angle);
    let mut joined = false;
    let mut lips: Vec<(f64, f64, f64, f64)> = Vec::new();
    let mut onto: HashSet<usize> = HashSet::new();
    let mut near = false;
    for at in &bore {
        let Some(face) = faces.get(*at) else {
            return false;
        };
        let outward = if face.same_sense { 1.0 } else { -1.0 };
        for step in face.loops.iter().flatten() {
            let Curve::Line { .. } = step.curve else {
                continue;
            };
            let along = sub(step.to, step.from);
            if !unit(along).is_some_and(|along| dot(along, axis).abs() >= 1.0 - 1e-9) {
                continue;
            }
            let users = map.get(&step.edge).map(Vec::as_slice).unwrap_or_default();
            if users.len() >= 2 && users.iter().all(|other| bore.contains(other)) {
                joined = true;
                continue;
            }
            let (a, b) = (height(step.from), height(step.to));
            if a.max(b) >= low - tol && a.min(b) <= high + tol {
                near = true;
                onto.extend(users.iter().filter(|other| !bore.contains(other)));
            }
            // The face lies to the left of its edge, seen from the side its normal points to.
            let angle = frame.angle(step.from);
            let radial = add(scale(frame.x, angle.cos()), scale(frame.y, angle.sin()));
            let turning = add(scale(frame.x, -angle.sin()), scale(frame.y, angle.cos()));
            let side = dot(cross(scale(radial, outward), along), turning);
            if side.abs() <= 1e-12 {
                return false;
            }
            lips.push((angle.rem_euclid(TAU), side.signum(), a.min(b), a.max(b)));
        }
    }
    // A lip exported as several edges end to end along one line is one lip,
    // including across the 0 / 2pi angle seam.
    lips.sort_by(|p, q| p.0.total_cmp(&q.0));
    let turn = tol / radius.max(tol);
    let mut open: Vec<(f64, f64)> = Vec::new();
    let mut end = lips.len();
    let mut first = 0;
    while first < end {
        let Some(&(angle, ..)) = lips.get(first) else {
            break;
        };
        let line = lips[first..end]
            .iter()
            .take_while(|lip| lip.0 - angle <= turn)
            .count();
        let mut along: Vec<(f64, f64, f64)> = lips[first..first + line]
            .iter()
            .map(|&(_, side, lo, hi)| (side, lo, hi))
            .collect();
        if first == 0 {
            while end > first + line {
                let tail = lips[end - 1];
                if (TAU + angle) - tail.0 <= turn {
                    along.push((tail.1, tail.2, tail.3));
                    end -= 1;
                } else {
                    break;
                }
            }
        }
        along.sort_by(|p, q| p.0.total_cmp(&q.0).then(p.1.total_cmp(&q.1)));
        let mut last: Option<(f64, f64)> = None;
        for (side, lo, hi) in along {
            match &mut last {
                Some((was, reach)) if *was == side && lo <= *reach + tol => *reach = reach.max(hi),
                _ => {
                    open.push((angle, side));
                    last = Some((side, hi));
                }
            }
        }
        first += line;
    }
    if open.is_empty() || !near {
        return joined || meeting.is_some();
    }
    let planes: Vec<(&Frame, f64)> = onto
        .iter()
        .filter_map(|&at| match faces.get(at) {
            Some(Face {
                surface: Surface::Plane { frame },
                same_sense,
                ..
            }) => Some((frame, if *same_sense { 1.0 } else { -1.0 })),
            _ => None,
        })
        .collect();
    let mut cove_open = false;
    if let Some(&(first, _)) = planes.first() {
        let cove = planes.len() == onto.len()
            && planes.iter().all(|&(plane, outward)| {
                dot(plane.axis, first.axis).abs() >= 1.0 - 1e-9
                    && dot(sub(plane.origin, first.origin), first.axis).abs() <= tol
                    && dot(sub(frame.origin, plane.origin), plane.axis) * outward < -tol
            });
        if cove && exit.is_none() {
            return false;
        }
        cove_open = cove;
    }
    // Each open edge starts a gap in the bore's wall (its face on the far side, going round) or
    // ends one. Gaps from openings at different places along the bore can overlap or nest, so the
    // wall covers only the turns outside every gap.
    open.sort_by(|a, b| a.0.total_cmp(&b.0).then(b.1.total_cmp(&a.1)));
    let mut depth = 0i64;
    let mut deepest = 0i64;
    for &(_, side) in &open {
        depth += if side > 0.0 { -1 } else { 1 };
        deepest = deepest.min(depth);
    }
    if depth != 0 {
        return false;
    }
    let mut depth = -deepest;
    let mut covered = 0.0;
    let mut out = exit.is_none();
    let mut gaps: Vec<(f64, f64)> = Vec::new();
    for (i, &(angle, side)) in open.iter().enumerate() {
        let Some(&(next, _)) = open.get((i + 1) % open.len()) else {
            return false;
        };
        depth += if side > 0.0 { -1 } else { 1 };
        let turn = (next - angle).rem_euclid(TAU);
        if depth == 0 {
            covered += turn;
        } else {
            gaps.push((angle, turn));
            if exit.is_some_and(|exit| (exit - angle).rem_euclid(TAU) < turn) {
                out = true;
            }
        }
    }
    // It comes out only if nothing of the part lies beyond the gap across the hole's whole width:
    // a closed slot or channel the bore opens into has a floor across it, even one with a smaller
    // hole through it. Lines that leave the bore through its wall do not come out there.
    let beyond = line.is_some_and(|(point, ray, _, hole)| {
        let Some(wide) = unit(cross(ray, axis)) else {
            return true;
        };
        let deep = cross(ray, wide);
        let mut cached_planes: Option<Vec<PlanarPoly<'_>>> = None;
        (0..=16).any(|k| {
            let (turned, reach) = if k == 0 {
                (0.0, 0.0)
            } else {
                (
                    TAU * f64::from(k % 8) / 8.0,
                    if k > 8 { 0.95 } else { 0.5 } * hole,
                )
            };
            let offset = add(
                scale(wide, reach * turned.cos()),
                scale(deep, reach * turned.sin()),
            );
            leave(add(point, offset), k == 0).is_some_and(|(angle, from)| {
                if !gaps
                    .iter()
                    .any(|&(at, turn)| (angle - at).rem_euclid(TAU) < turn)
                {
                    return false;
                }
                let polys = cached_planes.get_or_insert_with(|| build_planar_polys(faces));
                blocked_cached(polys, from, ray, tol)
            })
        })
    });
    !(out && !beyond && (cove_open || covered <= 1.25 * std::f64::consts::PI))
}

struct PlanarPoly<'a> {
    frame: &'a Frame,
    min_u: f64,
    max_u: f64,
    min_v: f64,
    max_v: f64,
    rings: Vec<Vec<(f64, f64)>>,
}

fn build_planar_polys(faces: &[Face]) -> Vec<PlanarPoly<'_>> {
    let mut polys = Vec::new();
    for face in faces {
        let Surface::Plane { frame } = &face.surface else {
            continue;
        };
        let (mut min_u, mut max_u) = (f64::INFINITY, f64::NEG_INFINITY);
        let (mut min_v, mut max_v) = (f64::INFINITY, f64::NEG_INFINITY);
        let mut rings = Vec::with_capacity(face.loops.len());
        for steps in &face.loops {
            let mut ring = Vec::with_capacity(steps.len());
            for step in steps {
                match &step.curve {
                    Curve::Circle {
                        frame: circle,
                        radius,
                    } => {
                        let start = circle.angle(step.from);
                        let swept = sweep(circle, step.from, step.to, step.with_curve);
                        let sense = if step.with_curve { 1.0 } else { -1.0 };
                        for k in 0..16 {
                            let p = sub(
                                circle.at(start + sense * swept * k as f64 / 16.0, *radius),
                                frame.origin,
                            );
                            let (pu, pv) = (dot(p, frame.x), dot(p, frame.y));
                            min_u = min_u.min(pu);
                            max_u = max_u.max(pu);
                            min_v = min_v.min(pv);
                            max_v = max_v.max(pv);
                            ring.push((pu, pv));
                        }
                    }
                    _ => {
                        let p = sub(step.from, frame.origin);
                        let (pu, pv) = (dot(p, frame.x), dot(p, frame.y));
                        min_u = min_u.min(pu);
                        max_u = max_u.max(pu);
                        min_v = min_v.min(pv);
                        max_v = max_v.max(pv);
                        ring.push((pu, pv));
                    }
                }
            }
            rings.push(ring);
        }
        polys.push(PlanarPoly {
            frame,
            min_u,
            max_u,
            min_v,
            max_v,
            rings,
        });
    }
    polys
}

/// Whether the ray from `from` along `ray` meets a pre-tessellated flat face.
fn blocked_cached(polys: &[PlanarPoly<'_>], from: Vec3, ray: Vec3, tol: f64) -> bool {
    polys.iter().any(|poly| {
        let frame = poly.frame;
        let facing = dot(ray, frame.axis);
        if facing.abs() <= 1e-12 {
            return false;
        }
        let s = dot(sub(frame.origin, from), frame.axis) / facing;
        if s < -tol {
            return false;
        }
        let hit = sub(add(from, scale(ray, s)), frame.origin);
        let (u, v) = (dot(hit, frame.x), dot(hit, frame.y));
        if u < poly.min_u || u > poly.max_u || v < poly.min_v || v > poly.max_v {
            return false;
        }
        let mut inside = false;
        for ring in &poly.rings {
            for (i, &(au, av)) in ring.iter().enumerate() {
                let Some(&(bu, bv)) = ring.get((i + 1) % ring.len()) else {
                    continue;
                };
                if (av > v) != (bv > v) && u < au + (v - av) * (bu - au) / (bv - av) {
                    inside = !inside;
                }
            }
        }
        inside
    })
}

fn features(model: &Model) -> Vec<Feature> {
    let edges = edge_faces(model);
    let mut found: Vec<Cylinder> = Vec::new();
    for (solid, at, face) in model.solids.iter().enumerate().flat_map(|(solid, faces)| {
        faces
            .iter()
            .enumerate()
            .map(move |(at, face)| (solid, at, face))
    }) {
        let Surface::Cylinder { frame, radius } = &face.surface else {
            continue;
        };
        let direction = canonical_direction(frame.axis);
        let point = closest_to_origin(frame.origin, direction);
        let heights: Vec<f64> = face
            .loops
            .iter()
            .flatten()
            .flat_map(|step| [step.from, step.to])
            .map(|p| dot(sub(p, point), direction))
            .collect();
        let low = heights.iter().copied().fold(f64::INFINITY, f64::min);
        let high = heights.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        // Where another feature crosses, the window's edges are curves the exact integrals
        // don't cover; such a face counts no area, and is whole only if its rims close.
        let area = face_integrals(face, frame.origin).map_or(0.0, |(area, _)| area);
        if high - low <= 0.0 {
            continue;
        }
        let kind = if face.same_sense {
            FeatureKind::Boss
        } else {
            FeatureKind::Hole
        };
        let size = radius.max(1.0);
        let rims = face
            .loops
            .iter()
            .flatten()
            .filter_map(|step| match &step.curve {
                Curve::Circle {
                    frame: rim,
                    radius: r,
                } if (r - radius).abs() <= 1e-9 * size
                    && norm(cross(sub(rim.origin, point), direction)) <= 1e-7 * size =>
                {
                    Some((
                        dot(sub(rim.origin, point), direction),
                        sweep(rim, step.from, step.to, step.with_curve),
                    ))
                }
                _ => None,
            })
            .collect();
        let mut cylinder = Cylinder {
            solid,
            kind,
            radius: *radius,
            point,
            direction,
            low,
            high,
            area,
            rims,
            faces: vec![at],
        };
        // Faces of one cylinder that meet or overlap along its axis are one feature.
        while let Some(at) = found.iter().position(|c| c.joins(&cylinder)) {
            cylinder.absorb(found.swap_remove(at));
        }
        found.push(cylinder);
    }
    // A hole cut in two by a bigger one crossing it, or by two others, is still one hole: its
    // pieces line up and both open into the same crossing hole.
    while let Some((a, b)) = bridged(model, &found, &edges) {
        let other = found.swap_remove(b.max(a));
        if let Some(cylinder) = found.get_mut(a.min(b)) {
            cylinder.absorb(other);
        }
    }
    let mut features: Vec<Feature> = found
        .into_iter()
        .filter(Cylinder::is_whole)
        .map(|c| {
            let open_ends = (c.kind == FeatureKind::Hole)
                .then(|| closed_ends(model, &edges, &c).map(|closed| !closed));
            let name = match c.kind {
                FeatureKind::Hole => "hole",
                FeatureKind::Boss => "boss",
            };
            let key = format!(
                "{name}|{}|{},{},{}|{},{},{}|{},{}",
                tidy(2.0 * c.radius),
                tidy(c.point[0]),
                tidy(c.point[1]),
                tidy(c.point[2]),
                tidy(c.direction[0]),
                tidy(c.direction[1]),
                tidy(c.direction[2]),
                tidy(c.low),
                tidy(c.high),
            );
            let digest = Digest::of(key.as_bytes());
            Feature {
                id: format!("{name}-{}", &digest.as_str()[..8]),
                kind: c.kind,
                diameter_mm: 2.0 * c.radius,
                length_mm: c.high - c.low,
                through: open_ends.map(|[low, high]| low && high),
                axis_origin_mm: add(c.point, scale(c.direction, c.low)),
                axis_direction: c.direction,
                open_ends,
            }
        })
        .collect();
    features.sort_by(|a, b| a.id.cmp(&b.id));
    features
}

/// Which ends of a hole faces close, the lower along its axis first. A hole with a closed
/// end is blind. What closes one is a flat or radiused floor, a drill
/// point or a ball end. They start at the hole's own circle at that end, lie wholly inside
/// the bore beyond it, on the hole's own solid, and every other edge they have joins
/// another of them, or a hole crossing from the side (a cross-drilled point stays closed).
fn closed_ends(
    model: &Model,
    edges: &[HashMap<u64, Vec<usize>>],
    cylinder: &Cylinder,
) -> [bool; 2] {
    let size = cylinder.radius.max(1.0);
    let tol = 1e-7 * size;
    let on_axis = |p: Vec3| norm(cross(sub(p, cylinder.point), cylinder.direction));
    let height = |p: Vec3| dot(sub(p, cylinder.point), cylinder.direction);
    let solid = cylinder.solid;
    let (Some(faces), Some(map)) = (model.solids.get(solid), edges.get(solid)) else {
        return [false; 2];
    };
    let closes = |end: f64, beyond: f64| {
        let rim = |curve: &Curve| match curve {
            Curve::Circle { frame, radius } => {
                (radius - cylinder.radius).abs() <= 1e-9 * size
                    && on_axis(frame.origin) <= tol
                    && (height(frame.origin) - end).abs() <= tol
            }
            _ => false,
        };
        let cap = |face: &Face| {
            !matches!(face.surface, Surface::Cylinder { .. })
                && face
                    .loops
                    .iter()
                    .flatten()
                    .flat_map(|s| [s.from, s.to])
                    .all(|p| {
                        on_axis(p) <= cylinder.radius + tol && (height(p) - end) * beyond >= -tol
                    })
        };
        let mut caps: Vec<usize> = Vec::new();
        for &cyl_face_idx in &cylinder.faces {
            let Some(cyl_face) = faces.get(cyl_face_idx) else {
                continue;
            };
            for step in cyl_face.loops.iter().flatten() {
                if !rim(&step.curve) {
                    continue;
                }
                for &at in map.get(&step.edge).into_iter().flatten() {
                    if !caps.contains(&at)
                        && faces.get(at).is_some_and(|face| {
                            cap(face) && face.loops.iter().flatten().any(|s| rim(&s.curve))
                        })
                    {
                        caps.push(at);
                    }
                }
            }
        }
        if caps.is_empty() {
            // An unsewn export gives the floor its own copy of the rim edge, so
            // no face shares an edge id with the bore: look at every face.
            caps = faces
                .iter()
                .enumerate()
                .filter(|(_, face)| {
                    cap(face) && face.loops.iter().flatten().any(|step| rim(&step.curve))
                })
                .map(|(at, _)| at)
                .collect();
        }
        if caps.is_empty() {
            return false;
        }
        let mut next = 0;
        while let Some(&at) = caps.get(next) {
            next += 1;
            let Some(face) = faces.get(at) else {
                return false;
            };
            for step in face.loops.iter().flatten().filter(|step| !rim(&step.curve)) {
                for &other in map
                    .get(&step.edge)
                    .into_iter()
                    .flatten()
                    .filter(|&&o| o != at)
                {
                    if caps.contains(&other) {
                        continue;
                    }
                    match faces.get(other) {
                        Some(f) if cap(f) => caps.push(other),
                        Some(_)
                            if crossing_cylinder(
                                model,
                                edges,
                                solid,
                                at,
                                step.edge,
                                (cylinder.point, cylinder.direction, cylinder.radius),
                            ) => {}
                        _ => return false,
                    }
                }
            }
        }
        true
    };
    [closes(cylinder.low, -1.0), closes(cylinder.high, 1.0)]
}

/// Chords per full turn when an arc is walked as a polygon.
const ARC_CHORDS: f64 = 64.0;

fn polygon(steps: &[Step]) -> Vec<Vec3> {
    let mut points = Vec::new();
    for step in steps {
        points.push(step.from);
        if let Curve::Circle { frame, radius } = &step.curve {
            let start = frame.angle(step.from);
            let swept = sweep(frame, step.from, step.to, step.with_curve);
            let sense = if step.with_curve { 1.0 } else { -1.0 };
            let chords = (ARC_CHORDS * swept / TAU).ceil().max(1.0) as usize;
            for k in 1..chords {
                let angle = start + sense * swept * k as f64 / chords as f64;
                points.push(frame.at(angle, *radius));
            }
        }
    }
    points
}

/// Two in-plane axes for a normal, the same for a normal and its opposite.
fn in_plane_axes(normal: Vec3) -> (Vec3, Vec3) {
    let n = canonical_direction(normal);
    let reference = if n[2].abs() > 0.9 {
        [1.0, 0.0, 0.0]
    } else {
        [0.0, 0.0, 1.0]
    };
    let u = unit(cross(reference, n)).unwrap_or([1.0, 0.0, 0.0]);
    (u, cross(n, u))
}

/// Rounds to 0.1 um and removes negative zero, so equal positions give equal text.
fn tidy(value: f64) -> String {
    let rounded = (value * 1e4).round() / 1e4 + 0.0;
    format!("{rounded:.4}")
}

fn canonical_direction(direction: Vec3) -> Vec3 {
    let first = direction
        .iter()
        .copied()
        .find(|c| c.abs() > 1e-9)
        .unwrap_or(1.0);
    if first < 0.0 {
        scale(direction, -1.0)
    } else {
        direction
    }
}

fn closest_to_origin(point: Vec3, direction: Vec3) -> Vec3 {
    sub(point, scale(direction, dot(point, direction)))
}

/// Every edge once, as a polyline, for drawing.
pub fn polylines(model: &Model) -> Vec<Vec<Vec3>> {
    let mut seen = std::collections::BTreeSet::new();
    let mut lines = Vec::new();
    for step in model
        .solids
        .iter()
        .flatten()
        .flat_map(|face| face.loops.iter().flatten())
    {
        if !seen.insert(step.edge) {
            continue;
        }
        match &step.curve {
            Curve::Circle { frame, radius } => {
                let (start, end) = if step.with_curve {
                    (step.from, step.to)
                } else {
                    (step.to, step.from)
                };
                let a0 = frame.angle(start);
                let swept = sweep(frame, start, end, true);
                let segments = ((swept / TAU) * 72.0).ceil().max(2.0) as usize;
                lines.push(
                    (0..=segments)
                        .map(|i| frame.at(a0 + swept * i as f64 / segments as f64, *radius))
                        .collect(),
                );
            }
            _ => lines.push(vec![step.from, step.to]),
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use harness_core::geometry::SectionKind;
    use std::f64::consts::PI;

    fn frame(origin: Vec3, axis: Vec3) -> Frame {
        let (x, y) = in_plane_axes(axis);
        Frame { origin, axis, x, y }
    }

    /// A flat face with its outward normal along `normal`, bounded by straight edges.
    fn flat(corners: &[Vec3], normal: Vec3) -> Face {
        let steps = (0..corners.len())
            .map(|i| Step {
                edge: 0,
                from: corners[i],
                to: corners[(i + 1) % corners.len()],
                curve: Curve::Line {
                    direction: [1.0, 0.0, 0.0],
                },
                with_curve: true,
                forward: true,
            })
            .collect();
        Face {
            surface: Surface::Plane {
                frame: frame(corners[0], normal),
            },
            same_sense: true,
            loops: vec![steps],
        }
    }

    fn rect(x0: f64, x1: f64, y0: f64, y1: f64, z: f64, up: bool) -> Face {
        let n = if up { 1.0 } else { -1.0 };
        flat(
            &[[x0, y0, z], [x1, y0, z], [x1, y1, z], [x0, y1, z]],
            [0.0, 0.0, n],
        )
    }

    fn sections(faces: Vec<Face>) -> Vec<ThinSection> {
        thin_sections(&Model {
            unit: LengthUnit::Millimetre,
            solids: vec![faces],
        })
    }

    #[test]
    fn a_round_plate_bounded_by_one_circular_edge_is_a_floor() {
        let cap = |z: f64, up: bool| {
            let axis = [0.0, 0.0, if up { 1.0 } else { -1.0 }];
            let circle = frame([0.0, 0.0, z], axis);
            let start = circle.at(0.0, 15.0);
            Face {
                surface: Surface::Plane { frame: circle },
                same_sense: true,
                loops: vec![vec![Step {
                    edge: 0,
                    from: start,
                    to: start,
                    curve: Curve::Circle {
                        frame: circle,
                        radius: 15.0,
                    },
                    with_curve: true,
                    forward: true,
                }]],
            }
        };
        let found = sections(vec![cap(2.0, true), cap(0.0, false)]);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].kind, SectionKind::Floor);
        assert!((found[0].thickness_mm - 2.0).abs() < 1e-12);
        // The largest rectangle inside a 30 mm circle is a 21.2 mm square.
        assert!(found[0].span_mm[1] > 20.0, "{found:?}");
    }

    #[test]
    fn a_floor_beside_an_open_slot_is_centred_on_material() {
        // A 2 mm U-shaped plate: 60 x 60 with a 20 mm slot from x = 20 to 40 up to y = 50.
        let u = |z: f64, up: bool| {
            let mut corners = vec![
                [0.0, 0.0, z],
                [20.0, 0.0, z],
                [20.0, 50.0, z],
                [40.0, 50.0, z],
                [40.0, 0.0, z],
                [60.0, 0.0, z],
                [60.0, 60.0, z],
                [0.0, 60.0, z],
            ];
            if !up {
                corners.reverse();
            }
            flat(&corners, [0.0, 0.0, if up { 1.0 } else { -1.0 }])
        };
        let found = sections(vec![u(2.0, true), u(0.0, false)]);
        assert!(found.len() >= 2, "{found:?}");
        for section in &found {
            let [x, y, z] = section.centre_mm;
            assert!(!(20.0..=40.0).contains(&x) || y > 50.0, "{found:?}");
            assert_eq!(z, 1.0);
        }
        // Mostly slot: no floor.
        let slot = |z: f64, up: bool| {
            let mut corners = vec![
                [0.0, 0.0, z],
                [5.0, 0.0, z],
                [5.0, 55.0, z],
                [55.0, 55.0, z],
                [55.0, 0.0, z],
                [60.0, 0.0, z],
                [60.0, 60.0, z],
                [0.0, 60.0, z],
            ];
            if !up {
                corners.reverse();
            }
            flat(&corners, [0.0, 0.0, if up { 1.0 } else { -1.0 }])
        };
        // Mostly slot: the 5 mm arms are strips held at one end, measured along their length,
        // and the bar joining them, held by nothing else, is a loose bar along its length.
        let found = sections(vec![slot(2.0, true), slot(0.0, false)]);
        let (arms, bars): (Vec<_>, Vec<_>) = found.iter().partition(|s| s.span_mm[0] == 55.0);
        assert_eq!((arms.len(), bars.len()), (2, 1), "{found:?}");
        for arm in &arms {
            assert_eq!(arm.span_mm, [55.0, 5.0], "{arms:?}");
            assert_eq!(
                arm.attached.iter().flatten().filter(|&&a| a).count(),
                1,
                "{arms:?}"
            );
        }
        assert_eq!(bars[0].span_mm, [60.0, 5.0]);
        assert!(!bars[0].attached.iter().flatten().any(|&a| a), "{bars:?}");
    }

    #[test]
    fn a_perforated_plate_on_a_regular_pitch_is_still_a_floor() {
        // 90 x 90 x 2 with 81 square 6 mm holes on a 10 mm pitch, centred at 5, 15, ...
        let plate = |z: f64, up: bool| {
            let mut face = rect(0.0, 90.0, 0.0, 90.0, z, up);
            let mut holes = Vec::new();
            for i in 0..9 {
                for j in 0..9 {
                    let (x, y) = (5.0 + 10.0 * i as f64, 5.0 + 10.0 * j as f64);
                    let hole = rect(x - 3.0, x + 3.0, y - 3.0, y + 3.0, z, !up);
                    holes.extend(hole.loops);
                }
            }
            face.loops.extend(holes);
            face
        };
        let found = sections(vec![plate(2.0, true), plate(0.0, false)]);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].span_mm, [90.0, 90.0]);
        let [x, y, _] = found[0].centre_mm;
        let in_hole = |c: f64| ((c - 5.0).rem_euclid(10.0) - 5.0).abs() > 2.0;
        assert!(!(in_hole(x) && in_hole(y)), "{found:?}");
        // The middle itself sits in the centre hole; patches are placed from it.
        assert_eq!(found[0].middle_mm, Some([45.0, 45.0, 1.0]));
    }

    /// Two opposed faces at x = x0 (outward -x) and x = x1 (outward +x) over y and z ranges.
    fn slab_x(x0: f64, x1: f64, y: (f64, f64), z: (f64, f64)) -> Vec<Face> {
        let side = |x: f64, n: f64| {
            flat(
                &[[x, y.0, z.0], [x, y.1, z.0], [x, y.1, z.1], [x, y.0, z.1]],
                [n, 0.0, 0.0],
            )
        };
        vec![side(x0, -1.0), side(x1, 1.0)]
    }

    #[test]
    fn an_l_plate_and_a_frame_are_split_into_rectangles() {
        let l = |z: f64, up: bool| {
            let mut corners = vec![
                [0.0, 0.0, z],
                [100.0, 0.0, z],
                [100.0, 30.0, z],
                [30.0, 30.0, z],
                [30.0, 100.0, z],
                [0.0, 100.0, z],
            ];
            if !up {
                corners.reverse();
            }
            flat(&corners, [0.0, 0.0, if up { 1.0 } else { -1.0 }])
        };
        let mut spans: Vec<[f64; 2]> = sections(vec![l(1.0, true), l(0.0, false)])
            .iter()
            .map(|s| s.span_mm)
            .collect();
        spans.sort_by(|a, b| b[0].total_cmp(&a[0]));
        assert_eq!(spans, vec![[100.0, 30.0], [70.0, 30.0]]);

        let frame_face = |z: f64, up: bool| {
            let mut face = rect(0.0, 100.0, 0.0, 100.0, z, up);
            face.loops
                .extend(rect(10.0, 90.0, 10.0, 90.0, z, !up).loops);
            face
        };
        let found = sections(vec![frame_face(1.0, true), frame_face(0.0, false)]);
        assert_eq!(found.len(), 4, "{found:?}");
        assert!(found.iter().all(|s| s.span_mm[1] == 10.0), "{found:?}");
    }

    #[test]
    fn a_floor_with_shallow_grooves_stays_one_piece_at_its_thinnest() {
        let mut faces = vec![rect(0.0, 80.0, 0.0, 80.0, 0.0, false)];
        for (x0, x1) in [(0.0, 20.0), (21.0, 59.0), (60.0, 80.0)] {
            faces.push(rect(x0, x1, 0.0, 80.0, 1.0, true));
        }
        for x0 in [20.0, 59.0] {
            faces.push(rect(x0, x0 + 1.0, 0.0, 80.0, 0.7, true));
        }
        let found = sections(faces);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].span_mm, [80.0, 80.0]);
        assert!((found[0].thickness_mm - 0.7).abs() < 1e-12);
    }

    #[test]
    fn a_floor_with_an_off_centre_deep_groove_sits_on_the_face_it_shares() {
        let mut faces = vec![rect(0.0, 80.0, 0.0, 80.0, 0.0, false)];
        for (x0, x1) in [(0.0, 20.0), (21.0, 80.0)] {
            faces.push(rect(x0, x1, 0.0, 80.0, 2.0, true));
        }
        faces.push(rect(20.0, 21.0, 0.0, 80.0, 0.8, true));
        let found = sections(faces);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!((found[0].thickness_mm - 0.8).abs() < 1e-12, "{found:?}");
        // Half the web's thickness above the shared bottom face, though the centre is on the full floor.
        assert!((found[0].centre_mm[2] - 0.4).abs() < 1e-9, "{found:?}");
        assert!(found[0].centre_mm[0] > 21.0, "{found:?}");
    }

    #[test]
    fn a_slanted_plate_is_centred_on_its_reach() {
        let tri = |z: f64, up: bool| {
            let mut corners = vec![[0.0, 0.0, z], [40.0, 0.0, z], [0.0, 40.0, z]];
            if !up {
                corners.reverse();
            }
            flat(&corners, [0.0, 0.0, if up { 1.0 } else { -1.0 }])
        };
        let found = sections(vec![tri(2.0, true), tri(0.0, false)]);
        let Some(largest) = found
            .iter()
            .max_by(|a, b| a.span_mm[1].total_cmp(&b.span_mm[1]))
        else {
            panic!("no section");
        };
        let Some(middle) = largest.middle_mm else {
            panic!("no middle");
        };
        // Each span runs from the plate's square corner, centred on the middle.
        for (span, direction) in largest.span_mm.iter().zip(largest.span_directions) {
            let along: f64 = middle.iter().zip(direction).map(|(m, d)| m * d).sum();
            assert!((along.abs() - span / 2.0).abs() < 1e-9, "{largest:?}");
        }
    }

    #[test]
    fn a_fin_on_a_narrow_shoulder_is_held_at_its_foot() {
        // A 2 mm fin standing on the flat top of a round base, only 0.5 mm wider each side.
        let mut faces = slab_x(0.0, 2.0, (0.0, 5.0), (0.0, 40.0));
        faces.push(rect(-0.5, 2.5, 0.0, 5.0, 0.0, true));
        let found = sections(faces);
        let walls: Vec<_> = found
            .iter()
            .filter(|s| s.kind == SectionKind::Wall)
            .collect();
        assert_eq!(walls.len(), 1, "{found:?}");
        assert_eq!(
            walls[0].attached.iter().flatten().filter(|&&a| a).count(),
            1,
            "{walls:?}"
        );
    }

    #[test]
    fn a_grooved_fin_is_held_by_a_shoulder_on_its_thick_side() {
        // A 2.8 mm fin with a 0.8 mm deep groove across it, on a round base that leaves
        // a 1 mm shoulder only on the grooved side.
        let side = |x: f64, z: (f64, f64), n: f64| {
            flat(
                &[[x, 0.0, z.0], [x, 30.0, z.0], [x, 30.0, z.1], [x, 0.0, z.1]],
                [n, 0.0, 0.0],
            )
        };
        let faces = vec![
            side(0.0, (0.0, 40.0), -1.0),
            side(2.8, (0.0, 20.0), 1.0),
            side(2.0, (20.0, 21.0), 1.0),
            side(2.8, (21.0, 40.0), 1.0),
            rect(2.8, 3.8, 0.0, 30.0, 0.0, true),
        ];
        let found = sections(faces);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!((found[0].thickness_mm - 2.0).abs() < 1e-12, "{found:?}");
        assert!(found[0].attached.iter().flatten().any(|&a| a), "{found:?}");
    }

    #[test]
    fn a_triangular_plate_is_sampled_inside_its_slanted_edge() {
        let tri = |z: f64, up: bool| {
            let mut corners = vec![[0.0, 0.0, z], [10.0, 0.0, z], [0.0, 10.0, z]];
            if !up {
                corners.reverse();
            }
            flat(&corners, [0.0, 0.0, if up { 1.0 } else { -1.0 }])
        };
        let found = sections(vec![tri(1.0, true), tri(0.0, false)]);
        assert!(!found.is_empty(), "{found:?}");
        assert!(found.iter().all(|s| s.thickness_mm == 1.0));
    }

    #[test]
    fn crowded_grid_lines_are_thinned_but_isolated_ones_kept() {
        let mut values: Vec<f64> = (0..300).map(|k| k as f64 / 30.0).collect();
        values.extend([295.0, 300.0]);
        let lines = sections::spread(values);
        assert!(lines.len() <= 129, "{}", lines.len());
        assert!(lines.contains(&295.0) && lines.contains(&300.0));
        assert!(lines.windows(2).all(|w| w[0] < w[1]));
    }

    #[test]
    fn a_small_tab_on_a_plate_is_checked_on_its_own() {
        let plate = |z: f64, up: bool| {
            let mut corners = vec![
                [0.0, 0.0, z],
                [100.0, 0.0, z],
                [100.0, 40.0, z],
                [120.0, 40.0, z],
                [120.0, 45.0, z],
                [100.0, 45.0, z],
                [100.0, 100.0, z],
                [0.0, 100.0, z],
            ];
            if !up {
                corners.reverse();
            }
            flat(&corners, [0.0, 0.0, if up { 1.0 } else { -1.0 }])
        };
        let found = sections(vec![plate(2.0, true), plate(0.0, false)]);
        let tab = found.iter().find(|s| s.span_mm == [20.0, 5.0]);
        assert!(tab.is_some(), "{found:?}");
    }

    #[test]
    fn a_fin_is_measured_from_the_edge_it_stands_on() {
        // 2 mm thick, 5 mm wide, 40 mm tall, on a 40 mm thick base below z = 0.
        let fin = slab_x(0.0, 2.0, (0.0, 5.0), (0.0, 40.0));
        let mut on_base = fin.clone();
        on_base.extend(slab_x(-20.0, 20.0, (0.0, 5.0), (-10.0, 0.0)));
        let found = sections(on_base);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].kind, SectionKind::Wall);
        assert_eq!(found[0].span_mm, [40.0, 5.0]);
        assert_eq!(found[0].span_directions[0].map(f64::abs), [0.0, 0.0, 1.0]);
        assert_eq!(
            found[0].attached.iter().flatten().filter(|&&a| a).count(),
            1
        );
        // Held nowhere, it is a loose bar, measured along its length.
        let loose = sections(fin);
        assert_eq!(loose.len(), 1, "{loose:?}");
        assert!(!loose[0].attached.iter().flatten().any(|&a| a), "{loose:?}");
        // At most 1 mm thick, it is reported whatever its size.
        assert_eq!(sections(slab_x(0.0, 0.3, (0.0, 20.0), (0.0, 0.8))).len(), 1);
    }

    #[test]
    fn equally_near_faces_pair_with_the_widest_overlap_whatever_their_order() {
        let narrow = rect(0.0, 5.0, 0.0, 100.0, 0.0, false);
        let wide = rect(5.0, 100.0, 0.0, 100.0, 0.0, false);
        let top = rect(0.0, 100.0, 0.0, 100.0, 2.0, true);
        let one = sections(vec![top.clone(), narrow.clone(), wide.clone()]);
        let other = sections(vec![top, wide, narrow]);
        assert_eq!(one, other);
        assert_eq!(one.len(), 1, "{one:?}");
        assert_eq!(one[0].span_mm, [100.0, 100.0]);
    }

    #[test]
    fn seamless_two_loop_centered_cylinder_measures_exact_area_volume_and_feature() {
        let radius = 10.0;
        let cyl_frame = frame([0.0, 0.0, 0.0], [0.0, 0.0, 1.0]);
        let bot = frame([0.0, 0.0, -5.0], [0.0, 0.0, 1.0]);
        let top = frame([0.0, 0.0, 5.0], [0.0, 0.0, 1.0]);
        let p_bot = bot.at(0.0, radius);
        let p_top = top.at(0.0, radius);
        let lateral = Face {
            surface: Surface::Cylinder {
                frame: cyl_frame,
                radius,
            },
            same_sense: true,
            loops: vec![
                vec![Step {
                    edge: 1,
                    from: p_bot,
                    to: p_bot,
                    curve: Curve::Circle { frame: bot, radius },
                    with_curve: true,
                    forward: true,
                }],
                vec![Step {
                    edge: 2,
                    from: p_top,
                    to: p_top,
                    curve: Curve::Circle { frame: top, radius },
                    with_curve: false,
                    forward: false,
                }],
            ],
        };
        let cap_bot = Face {
            surface: Surface::Plane { frame: bot },
            same_sense: false,
            loops: vec![vec![Step {
                edge: 1,
                from: p_bot,
                to: p_bot,
                curve: Curve::Circle { frame: bot, radius },
                with_curve: false,
                forward: false,
            }]],
        };
        let cap_top = Face {
            surface: Surface::Plane { frame: top },
            same_sense: true,
            loops: vec![vec![Step {
                edge: 2,
                from: p_top,
                to: p_top,
                curve: Curve::Circle { frame: top, radius },
                with_curve: true,
                forward: true,
            }]],
        };
        let model = Model {
            unit: LengthUnit::Millimetre,
            solids: vec![vec![lateral, cap_bot, cap_top]],
        };
        let report = inspect(&model);
        assert!(report.valid, "{:?}", report.findings);
        let m = report.measurements.unwrap();
        let expected_area = TAU * radius * 10.0 + 2.0 * std::f64::consts::PI * radius * radius;
        let expected_vol = std::f64::consts::PI * radius * radius * 10.0;
        assert!(
            (m.area_mm2 - expected_area).abs() < 1e-9,
            "{} vs {expected_area}",
            m.area_mm2
        );
        assert!(
            (m.volume_mm3 - expected_vol).abs() < 1e-9,
            "{} vs {expected_vol}",
            m.volume_mm3
        );
        assert_eq!(report.features.len(), 1);
        assert_eq!(report.features[0].kind, FeatureKind::Boss);
        assert!((report.features[0].diameter_mm - 20.0).abs() < 1e-9);
        assert!((report.features[0].length_mm - 10.0).abs() < 1e-9);
    }

    #[test]
    fn planar_face_with_hole_and_island_sums_signed_loop_areas() {
        let mut face = rect(0.0, 20.0, 0.0, 20.0, 5.0, true); // CCW: +400
        let hole = flat(
            &[
                [2.0, 2.0, 5.0],
                [2.0, 18.0, 5.0],
                [18.0, 18.0, 5.0],
                [18.0, 2.0, 5.0],
            ],
            [0.0, 0.0, 1.0],
        ); // CW: -256
        let island = rect(6.0, 14.0, 6.0, 14.0, 5.0, true); // CCW: +64
        face.loops.push(hole.loops[0].clone());
        face.loops.push(island.loops[0].clone());
        let (area, flux) = face_integrals(&face, [0.0, 0.0, 0.0]).unwrap();
        assert!((area - 208.0).abs() < 1e-9, "got {area}");
        assert!((flux - 208.0 * 5.0).abs() < 1e-9, "got {flux}");
    }

    #[test]
    fn a_rim_split_into_arcs_still_goes_all_the_way_round_but_a_cove_does_not() {
        let radius = 2.0;
        let axis = frame([0.0, 0.0, 0.0], [1.0, 0.0, 0.0]);
        let rim = frame([-10.0, 0.0, 0.0], [1.0, 0.0, 0.0]);
        let arc = |edge: u64, from: f64, to: f64| Step {
            edge,
            from: rim.at(from, radius),
            to: rim.at(to, radius),
            curve: Curve::Circle { frame: rim, radius },
            with_curve: true,
            forward: true,
        };
        let bore = |loops: Vec<Vec<Step>>| Face {
            surface: Surface::Cylinder {
                frame: axis,
                radius,
            },
            same_sense: false,
            loops,
        };
        let round = |faces: &[Face]| {
            let mut map: HashMap<u64, Vec<usize>> = HashMap::new();
            for (at, face) in faces.iter().enumerate() {
                for step in face.loops.iter().flatten() {
                    map.entry(step.edge).or_default().push(at);
                }
            }
            round_all_the_way(faces, &map, 0, &axis, radius, None)
        };
        let seam = Step {
            edge: 9,
            from: rim.at(PI, radius),
            to: [10.0, 0.0, -radius],
            curve: Curve::Line {
                direction: [1.0, 0.0, 0.0],
            },
            with_curve: true,
            forward: true,
        };
        let whole = [bore(vec![vec![arc(1, 0.0, TAU)]])];
        let halves = [bore(vec![vec![arc(1, 0.0, PI), arc(2, PI, TAU)]])];
        let split_faces = [
            bore(vec![vec![arc(1, 0.0, PI), seam.clone()]]),
            bore(vec![vec![arc(2, PI, TAU), seam.clone()]]),
        ];
        let cove = [bore(vec![vec![arc(1, 0.0, PI)]])];
        let cove_and_another_bore = [
            bore(vec![vec![arc(1, 0.0, PI)]]),
            bore(vec![vec![arc(5, 0.0, TAU)]]),
        ];
        assert!(round(&whole));
        assert!(round(&halves));
        assert!(round(&split_faces));
        assert!(!round(&cove));
        assert!(!round(&cove_and_another_bore));
    }

    #[test]
    fn a_keyway_lip_split_into_edges_along_one_line_is_one_lip() {
        let radius = 2.0;
        let gap = 0.3;
        let axis = frame([0.0, 0.0, 0.0], [1.0, 0.0, 0.0]);
        let rim = |x: f64| frame([x, 0.0, 0.0], [1.0, 0.0, 0.0]);
        let arc = |edge: u64, x: f64, from: f64, to: f64, with_curve: bool| Step {
            edge,
            from: rim(x).at(from, radius),
            to: rim(x).at(to, radius),
            curve: Curve::Circle {
                frame: rim(x),
                radius,
            },
            with_curve,
            forward: true,
        };
        let line = |edge: u64, angle: f64, from: f64, to: f64| Step {
            edge,
            from: rim(from).at(angle, radius),
            to: rim(to).at(angle, radius),
            curve: Curve::Line {
                direction: [1.0, 0.0, 0.0],
            },
            with_curve: from < to,
            forward: true,
        };
        let wall = |angle: f64, steps: Vec<Step>| Face {
            surface: Surface::Plane {
                frame: frame(rim(0.0).at(angle, radius), [0.0, -angle.sin(), angle.cos()]),
            },
            same_sense: true,
            loops: vec![steps],
        };
        let keyed = |lip: Vec<Step>| {
            let mut bore = vec![
                arc(1, 10.0, gap, TAU - gap, true),
                line(2, TAU - gap, 10.0, -10.0),
                arc(3, -10.0, TAU - gap, gap, false),
            ];
            bore.extend(lip.iter().cloned());
            vec![
                Face {
                    surface: Surface::Cylinder {
                        frame: axis,
                        radius,
                    },
                    same_sense: false,
                    loops: vec![bore],
                },
                wall(TAU - gap, vec![line(2, TAU - gap, 10.0, -10.0)]),
                wall(gap, lip),
            ]
        };
        let round = |faces: &[Face]| {
            let mut map: HashMap<u64, Vec<usize>> = HashMap::new();
            for (at, face) in faces.iter().enumerate() {
                for step in face.loops.iter().flatten() {
                    map.entry(step.edge).or_default().push(at);
                }
            }
            round_all_the_way(faces, &map, 0, &axis, radius, None)
        };
        assert!(round(&keyed(vec![line(4, gap, -10.0, 10.0)])));
        assert!(round(&keyed(vec![
            line(4, gap, -10.0, 0.0),
            line(5, gap, 0.0, 10.0)
        ])));
    }

    #[test]
    fn coaxial_through_and_blind_holes_are_distinguished_by_height_and_solid() {
        let radius = 5.0;
        let cyl = |z0: f64, z1: f64, edge_base: u64| {
            let bot = frame([0.0, 0.0, z0], [0.0, 0.0, 1.0]);
            let top = frame([0.0, 0.0, z1], [0.0, 0.0, 1.0]);
            let pb = bot.at(0.0, radius);
            let pt = top.at(0.0, radius);
            Face {
                surface: Surface::Cylinder {
                    frame: frame([0.0, 0.0, 0.0], [0.0, 0.0, 1.0]),
                    radius,
                },
                same_sense: false,
                loops: vec![
                    vec![Step {
                        edge: edge_base,
                        from: pb,
                        to: pb,
                        curve: Curve::Circle { frame: bot, radius },
                        with_curve: false,
                        forward: false,
                    }],
                    vec![Step {
                        edge: edge_base + 1,
                        from: pt,
                        to: pt,
                        curve: Curve::Circle { frame: top, radius },
                        with_curve: true,
                        forward: true,
                    }],
                ],
            }
        };
        let floor_at = |z: f64, edge: u64| {
            let f = frame([0.0, 0.0, z], [0.0, 0.0, 1.0]);
            let p = f.at(0.0, radius);
            Face {
                surface: Surface::Plane { frame: f },
                same_sense: true,
                loops: vec![vec![Step {
                    edge,
                    from: p,
                    to: p,
                    curve: Curve::Circle { frame: f, radius },
                    with_curve: true,
                    forward: true,
                }]],
            }
        };
        // Solid 1 has a blind hole z=[0,10] (floor at z=0) AND a coaxial through-hole z=[20,30].
        // Solid 2 has a coaxial through-hole z=[0,10] with no floor in Solid 2.
        let model = Model {
            unit: LengthUnit::Millimetre,
            solids: vec![
                vec![cyl(0.0, 10.0, 1), floor_at(0.0, 1), cyl(20.0, 30.0, 3)],
                vec![cyl(0.0, 10.0, 5)],
            ],
        };
        let found = features(&model);
        assert_eq!(found.len(), 3, "{found:?}");
        let blind = found
            .iter()
            .filter(|f| f.through == Some(false))
            .collect::<Vec<_>>();
        let through = found
            .iter()
            .filter(|f| f.through == Some(true))
            .collect::<Vec<_>>();
        assert_eq!(blind.len(), 1, "{found:?}");
        assert_eq!(through.len(), 2, "{found:?}");
    }

    #[test]
    fn sliver_arc_sweep_does_not_explode_to_full_circle() {
        let f = frame([0.0, 0.0, 0.0], [0.0, 0.0, 1.0]);
        let r = 1e6;
        let a = 1e-10;
        let from = f.at(0.0, r);
        let to = f.at(a, r);
        let swept = sweep(&f, from, to, true);
        assert!(
            (swept - a).abs() < 1e-15,
            "expected tiny arc {a}, got {swept}"
        );
    }

    #[test]
    fn inverted_second_solid_fails_validation_even_when_total_volume_is_positive() {
        let cube = |x0: f64, size: f64, outward: bool| -> Vec<Face> {
            let x1 = x0 + size;
            let s = |v: bool| if outward { v } else { !v };
            vec![
                rect(x0, x1, 0.0, size, 0.0, s(false)),
                rect(x0, x1, 0.0, size, size, s(true)),
                flat(
                    &[
                        [x0, 0.0, 0.0],
                        [x0, size, 0.0],
                        [x0, size, size],
                        [x0, 0.0, size],
                    ],
                    [if outward { -1.0 } else { 1.0 }, 0.0, 0.0],
                ),
                flat(
                    &[
                        [x1, 0.0, 0.0],
                        [x1, size, 0.0],
                        [x1, size, size],
                        [x1, 0.0, size],
                    ],
                    [if outward { 1.0 } else { -1.0 }, 0.0, 0.0],
                ),
                flat(
                    &[
                        [x0, 0.0, 0.0],
                        [x1, 0.0, 0.0],
                        [x1, 0.0, size],
                        [x0, 0.0, size],
                    ],
                    [0.0, if outward { -1.0 } else { 1.0 }, 0.0],
                ),
                flat(
                    &[
                        [x0, size, 0.0],
                        [x1, size, 0.0],
                        [x1, size, size],
                        [x0, size, size],
                    ],
                    [0.0, if outward { 1.0 } else { -1.0 }, 0.0],
                ),
            ]
        };
        let model = Model {
            unit: LengthUnit::Millimetre,
            solids: vec![cube(0.0, 10.0, true), cube(20.0, 2.0, false)],
        };
        let report = inspect(&model);
        assert!(!report.valid);
        assert!(
            report
                .findings
                .iter()
                .any(|f| f.contains("Solid 2") && f.contains("inwards")),
            "{:?}",
            report.findings
        );
    }

    #[test]
    fn far_from_origin_solid_volume_stays_accurate_without_cancellation() {
        let offset = 1.0e6;
        let size = 10.0;
        let (x0, x1) = (offset, offset + size);
        let (y0, y1) = (offset, offset + size);
        let (z0, z1) = (offset, offset + size);
        // Assign proper shared edge IDs (1..=12) with opposite orientation on each pair of faces.
        let corners = [
            [x0, y0, z0], // 0
            [x1, y0, z0], // 1
            [x1, y1, z0], // 2
            [x0, y1, z0], // 3
            [x0, y0, z1], // 4
            [x1, y0, z1], // 5
            [x1, y1, z1], // 6
            [x0, y1, z1], // 7
        ];
        let mut edge_ids: HashMap<(usize, usize), u64> = HashMap::new();
        let mut next_edge = 1u64;
        let mut make_face = |verts: [usize; 4], normal: Vec3| -> Face {
            let mut steps = Vec::with_capacity(4);
            for i in 0..4 {
                let a = verts[i];
                let b = verts[(i + 1) % 4];
                let (key, forward) = if a < b {
                    ((a, b), true)
                } else {
                    ((b, a), false)
                };
                let edge = *edge_ids.entry(key).or_insert_with(|| {
                    let id = next_edge;
                    next_edge += 1;
                    id
                });
                let pa = corners[a];
                let pb = corners[b];
                steps.push(Step {
                    edge,
                    from: pa,
                    to: pb,
                    curve: Curve::Line {
                        direction: unit(sub(pb, pa)).unwrap(),
                    },
                    with_curve: true,
                    forward,
                });
            }
            Face {
                surface: Surface::Plane {
                    frame: frame(corners[verts[0]], normal),
                },
                same_sense: true,
                loops: vec![steps],
            }
        };
        let cube = vec![
            make_face([0, 3, 2, 1], [0.0, 0.0, -1.0]),
            make_face([4, 5, 6, 7], [0.0, 0.0, 1.0]),
            make_face([0, 4, 7, 3], [-1.0, 0.0, 0.0]),
            make_face([1, 2, 6, 5], [1.0, 0.0, 0.0]),
            make_face([0, 1, 5, 4], [0.0, -1.0, 0.0]),
            make_face([3, 7, 6, 2], [0.0, 1.0, 0.0]),
        ];
        let model = Model {
            unit: LengthUnit::Millimetre,
            solids: vec![cube],
        };
        let report = inspect(&model);
        assert!(report.valid, "{:?}", report.findings);
        let vol = report.measurements.expect("measurements").volume_mm3;
        assert!(
            (vol - 1000.0).abs() < 1e-6,
            "expected 1000.0 mm^3 at 1e6 mm offset, got {vol}"
        );
    }

    #[test]
    fn cyclic_surface_curve_is_rejected_without_stack_overflow() {
        let step_text = "\
ISO-10303-21;
HEADER;
FILE_DESCRIPTION((''),'2;1');
FILE_NAME('cyclic.step','2026-01-01T00:00:00',(''),(''),'','','');
FILE_SCHEMA(('AUTOMOTIVE_DESIGN'));
ENDSEC;
DATA;
#1 = (LENGTH_UNIT() NAMED_UNIT(*) SI_UNIT(.MILLI.,.METRE.));
#2 = CARTESIAN_POINT('',(0.,0.,0.));
#3 = CARTESIAN_POINT('',(10.,0.,0.));
#4 = DIRECTION('',(0.,0.,1.));
#5 = DIRECTION('',(1.,0.,0.));
#6 = AXIS2_PLACEMENT_3D('',#2,#4,#5);
#7 = PLANE('',#6);
#8 = VERTEX_POINT('',#2);
#9 = VERTEX_POINT('',#3);
#10 = SURFACE_CURVE('',#10,(),.PCURVE_S1.);
#11 = EDGE_CURVE('',#8,#9,#10,.T.);
#12 = ORIENTED_EDGE('',*,*,#11,.T.);
#13 = EDGE_LOOP('',(#12));
#14 = FACE_OUTER_BOUND('',#13,.T.);
#15 = ADVANCED_FACE('',(#14),#7,.T.);
#16 = CLOSED_SHELL('',(#15));
#17 = MANIFOLD_SOLID_BREP('',#16);
ENDSEC;
END-ISO-10303-21;
";
        let err = read(step_text.as_bytes(), None).expect_err("cyclic curve must fail cleanly");
        let msg = err.to_string();
        assert!(
            msg.contains("depth") || msg.contains("cycle"),
            "unexpected error: {msg}"
        );
    }
}
