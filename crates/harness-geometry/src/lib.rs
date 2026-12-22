//! The geometry worker: reads STEP and STL files, checks that they describe a
//! closed solid, measures them, finds holes and bosses, and draws them.
//!
//! STEP files are measured exactly from their boundary representation. STL
//! meshes are measured by an independent method, so a mesh export of the same
//! model serves as a cross-check. The hub talks to this worker only through
//! [`harness_core::geometry::GeometryWorker`], so another kernel can replace it.

pub mod brep;
pub mod mesh;
pub mod render;
pub mod step;
pub mod vector;

use harness_core::geometry::{GeometryInput, GeometryReport, GeometryWorker};
use harness_core::{Error, Result};

pub const STEP_MEDIA_TYPES: &[&str] = &["model/step", "application/step", "application/p21"];
pub const STL_MEDIA_TYPES: &[&str] = &["model/stl", "application/sla", "model/x.stl-binary"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Format {
    Step,
    Stl,
}

fn format(input: &GeometryInput<'_>) -> Result<Format> {
    if STEP_MEDIA_TYPES.contains(&input.media_type) {
        Ok(Format::Step)
    } else if STL_MEDIA_TYPES.contains(&input.media_type) {
        Ok(Format::Stl)
    } else {
        Err(Error::invalid(
            "geometry file",
            format!(
                "media type {:?} is not read; use one of {} or {}",
                input.media_type,
                STEP_MEDIA_TYPES.join(", "),
                STL_MEDIA_TYPES.join(", ")
            ),
        ))
    }
}

/// The built-in geometry worker, in-process and without a CAD kernel.
#[derive(Clone, Copy, Debug, Default)]
pub struct LocalGeometryWorker;

impl GeometryWorker for LocalGeometryWorker {
    fn name(&self) -> &str {
        "harness-geometry"
    }

    fn version(&self) -> &str {
        // Names what a report holds, so one made before a kind of finding was
        // added is not taken as saying there is none.
        concat!(env!("CARGO_PKG_VERSION"), "+open-ends+inside-corners")
    }

    fn inspect(&self, input: &GeometryInput<'_>) -> Result<GeometryReport> {
        Ok(match format(input)? {
            Format::Step => {
                let model = brep::read(input.bytes, input.declared_unit)?;
                let inspection = brep::inspect(&model);
                GeometryReport {
                    method: "exact b-rep integration (divergence theorem)".to_owned(),
                    source_unit: model.unit,
                    valid: inspection.valid,
                    findings: inspection.findings,
                    measurements: inspection.measurements,
                    features: inspection.features,
                    thin_sections: inspection.thin_sections,
                    corners: inspection.corners,
                }
            }
            Format::Stl => {
                let mesh = mesh::read(input.bytes, input.declared_unit)?;
                let inspection = mesh::inspect(&mesh);
                let mut findings = inspection.findings;
                findings
                    .push("A mesh carries no features; they come from the exact model.".to_owned());
                GeometryReport {
                    method: "triangle mesh summation (signed tetrahedra)".to_owned(),
                    source_unit: mesh.unit,
                    valid: inspection.valid,
                    findings,
                    measurements: Some(inspection.measurements),
                    features: Vec::new(),
                    thin_sections: Vec::new(),
                    corners: Vec::new(),
                }
            }
        })
    }

    fn parse_step(&self, bytes: &[u8]) -> Result<()> {
        step::parse(bytes).map(|_| ())
    }

    fn render(&self, input: &GeometryInput<'_>) -> Result<Vec<u8>> {
        Ok(match format(input)? {
            Format::Step => {
                let model = brep::read(input.bytes, input.declared_unit)?;
                render::svg(&brep::polylines(&model), "STEP model, edges")
            }
            Format::Stl => {
                let mesh = mesh::read(input.bytes, input.declared_unit)?;
                render::svg(&mesh::sharp_edges(&mesh), "STL mesh, sharp edges")
            }
        })
    }
}
