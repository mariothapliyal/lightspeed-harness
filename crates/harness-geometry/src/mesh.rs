//! Triangle meshes read from STL. A mesh carries no unit, so the revision
//! must declare one.
//!
//! Measurement here is the independent second method: volume by summing
//! signed tetrahedra, area by summing triangles. It shares no code with the
//! exact method in [`crate::brep`].

use std::collections::HashMap;

use harness_core::geometry::Measurements;
use harness_core::{Error, LengthUnit, Result};

use crate::vector::{cross, dot, include, norm, scale, sub, Vec3};

pub struct Mesh {
    pub unit: LengthUnit,
    /// Vertices in millimetres.
    pub vertices: Vec<Vec3>,
    pub triangles: Vec<[usize; 3]>,
}

pub fn read(bytes: &[u8], declared: Option<LengthUnit>) -> Result<Mesh> {
    let unit = declared.ok_or_else(|| {
        Error::invalid(
            "STL file",
            "STL carries no unit; declare one for this role on the revision",
        )
    })?;
    let corners = if looks_ascii(bytes) {
        ascii(bytes)?
    } else {
        binary(bytes)?
    };
    if corners.is_empty() {
        return Err(Error::invalid("STL file", "it has no triangles"));
    }
    // Weld corners that are written with identical coordinates, canonicalizing -0.0 to +0.0.
    let mut index: HashMap<[u32; 3], usize> = HashMap::new();
    let mut vertices = Vec::new();
    let mut triangles = Vec::new();
    for triangle in corners.as_chunks::<3>().0 {
        let mut ids = [0; 3];
        for (slot, corner) in ids.iter_mut().zip(triangle) {
            let canon = [
                if corner[0] == 0.0 { 0.0f32 } else { corner[0] },
                if corner[1] == 0.0 { 0.0f32 } else { corner[1] },
                if corner[2] == 0.0 { 0.0f32 } else { corner[2] },
            ];
            let key = [canon[0].to_bits(), canon[1].to_bits(), canon[2].to_bits()];
            *slot = *index.entry(key).or_insert_with(|| {
                vertices.push(scale(
                    [
                        f64::from(canon[0]),
                        f64::from(canon[1]),
                        f64::from(canon[2]),
                    ],
                    unit.mm_per_unit(),
                ));
                vertices.len() - 1
            });
        }
        triangles.push(ids);
    }
    Ok(Mesh {
        unit,
        vertices,
        triangles,
    })
}

fn looks_ascii(bytes: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(bytes) else {
        return false;
    };
    let trimmed = text.strip_prefix('\u{FEFF}').unwrap_or(text).trim_start();
    let starts_solid = trimmed
        .get(..5)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("solid"))
        && trimmed
            .as_bytes()
            .get(5)
            .is_none_or(|b| b.is_ascii_whitespace());
    if !starts_solid {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    lower.contains("facet") || lower.contains("endsolid")
}

fn binary(bytes: &[u8]) -> Result<Vec<[f32; 3]>> {
    let count = bytes
        .get(80..84)
        .and_then(|b| b.try_into().ok())
        .map(u32::from_le_bytes)
        .ok_or_else(|| Error::invalid("STL file", "it is too short"))? as usize;
    let expected = count
        .checked_mul(50)
        .and_then(|n| n.checked_add(84))
        .ok_or_else(|| Error::invalid("STL file", format!("triangle count {count} overflows")))?;
    if bytes.len() != expected {
        return Err(Error::invalid(
            "STL file",
            format!(
                "it says {count} triangles but is {} bytes long",
                bytes.len()
            ),
        ));
    }
    let capacity = count
        .checked_mul(3)
        .ok_or_else(|| Error::invalid("STL file", format!("triangle count {count} overflows")))?;
    let mut corners = Vec::with_capacity(capacity);
    for record in bytes[84..].as_chunks::<50>().0 {
        for corner in 0..3 {
            let mut point = [0.0f32; 3];
            for (axis, slot) in point.iter_mut().enumerate() {
                let at = 12 + corner * 12 + axis * 4;
                let raw: [u8; 4] = record[at..at + 4]
                    .try_into()
                    .map_err(|_| Error::invalid("STL file", "a triangle is cut short"))?;
                *slot = f32::from_le_bytes(raw);
            }
            if point.iter().any(|v| !v.is_finite()) {
                return Err(Error::invalid("STL file", "a coordinate is not finite"));
            }
            corners.push(point);
        }
    }
    Ok(corners)
}

fn ascii(bytes: &[u8]) -> Result<Vec<[f32; 3]>> {
    let text =
        std::str::from_utf8(bytes).map_err(|_| Error::invalid("STL file", "it is not text"))?;
    let text = text.strip_prefix('\u{FEFF}').unwrap_or(text);
    let mut corners = Vec::new();
    for line in text.lines() {
        let mut words = line.split_whitespace();
        if !words
            .next()
            .is_some_and(|word| word.eq_ignore_ascii_case("vertex"))
        {
            continue;
        }
        let mut point = [0.0f32; 3];
        for slot in &mut point {
            *slot = words
                .next()
                .and_then(|word| word.parse::<f32>().ok())
                .filter(|v| v.is_finite())
                .ok_or_else(|| Error::invalid("STL file", format!("bad vertex line {line:?}")))?;
        }
        corners.push(point);
    }
    if corners.len() % 3 != 0 {
        return Err(Error::invalid(
            "STL file",
            "a triangle has fewer than three vertices",
        ));
    }
    Ok(corners)
}

pub struct Inspection {
    pub valid: bool,
    pub findings: Vec<String>,
    pub measurements: Measurements,
}

pub fn inspect(mesh: &Mesh) -> Inspection {
    let mut findings = Vec::new();
    let mut volume = 0.0;
    let mut area = 0.0;
    let (mut min, mut max) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
    let mut degenerate = 0;
    let mut edges: HashMap<(usize, usize), i32> = HashMap::new();
    let mut uses: HashMap<(usize, usize), u32> = HashMap::new();
    let origin = mesh.vertices.first().copied().unwrap_or([0.0; 3]);
    for &[a, b, c] in &mesh.triangles {
        let (pa, pb, pc) = (mesh.vertices[a], mesh.vertices[b], mesh.vertices[c]);
        let normal = cross(sub(pb, pa), sub(pc, pa));
        let twice_area = norm(normal);
        if twice_area <= 1e-12 || a == b || b == c || a == c {
            degenerate += 1;
        }
        area += twice_area / 2.0;
        let (sa, sb, sc) = (sub(pa, origin), sub(pb, origin), sub(pc, origin));
        volume += dot(sa, cross(sb, sc)) / 6.0;
        for p in [pa, pb, pc] {
            include(&mut min, &mut max, p);
        }
        for (from, to) in [(a, b), (b, c), (c, a)] {
            if from == to {
                continue;
            }
            let key = (from.min(to), from.max(to));
            *edges.entry(key).or_default() += if from < to { 1 } else { -1 };
            *uses.entry(key).or_default() += 1;
        }
    }
    if degenerate > 0 {
        findings.push(format!("{degenerate} triangles have no area."));
    }
    let open = uses.values().filter(|&&count| count != 2).count();
    if open > 0 {
        findings.push(format!(
            "{open} edges are not shared by exactly two triangles, so the mesh is not closed."
        ));
    }
    let flipped = edges
        .iter()
        .filter(|(key, &balance)| uses.get(key) == Some(&2) && balance != 0)
        .count();
    if flipped > 0 {
        findings.push(format!(
            "{flipped} edges join triangles that face opposite ways."
        ));
    }
    if volume <= 0.0 {
        findings.push(format!(
            "The enclosed volume is {volume:.6} mm3; the triangles may face inwards."
        ));
    }
    Inspection {
        valid: findings.is_empty(),
        findings,
        measurements: Measurements {
            volume_mm3: volume,
            area_mm2: area,
            bbox_min_mm: min,
            bbox_max_mm: max,
        },
    }
}

/// Edges between triangles that meet at more than 20 degrees, and open
/// edges, as line segments for drawing.
pub fn sharp_edges(mesh: &Mesh) -> Vec<Vec<Vec3>> {
    let normal = |t: &[usize; 3]| {
        let [a, b, c] = t.map(|i| mesh.vertices[i]);
        crate::vector::unit(cross(sub(b, a), sub(c, a))).unwrap_or([0.0; 3])
    };
    let mut faces: HashMap<(usize, usize), Vec<Vec3>> = HashMap::new();
    for triangle in &mesh.triangles {
        let n = normal(triangle);
        for (from, to) in [(0, 1), (1, 2), (2, 0)] {
            let (a, b) = (triangle[from], triangle[to]);
            faces.entry((a.min(b), a.max(b))).or_default().push(n);
        }
    }
    let threshold = 20f64.to_radians().cos();
    let mut keys: Vec<_> = faces
        .iter()
        .filter(|(_, normals)| normals.len() != 2 || dot(normals[0], normals[1]) < threshold)
        .map(|(key, _)| *key)
        .collect();
    keys.sort_unstable();
    keys.into_iter()
        .map(|(a, b)| vec![mesh.vertices[a], mesh.vertices[b]])
        .collect()
}
