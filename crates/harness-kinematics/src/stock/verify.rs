//! Collision and protected-target checks for joint-linear motion against
//! declared geometry and limits.

mod collision;
mod limits;

use std::collections::HashSet;

use thiserror::Error;

use super::{kinematic::JointMotion, Stock, VerifiedCutEnd, MAX_SWEEP_STEPS};
use crate::{JointPose, Machine, Side, SolveError, ToolAssembly, Vec3, WorkOffset, Workpiece};

pub use super::kinematic::BodyFrame;
use collision::Replay;
pub use collision::{Contact, Obstacle, ToolMember};
pub use limits::LimitFinding;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoveKind {
    Traverse,
    Cut,
}

/// Execution mode, independent of whether material removal is requested.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MotionMode {
    Rapid,
    Feed,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CuttingLimits {
    pub max_feed_mm_min: f64,
    pub max_plunge_mm_min: f64,
}

#[derive(Debug, Clone, Copy)]
pub struct JointMove<'a> {
    pub start: &'a JointPose,
    pub end: &'a JointPose,
    /// Elapsed seconds, not a controller-specific feed word.
    pub duration_s: f64,
    pub kind: MoveKind,
    pub mode: MotionMode,
}

/// A closed box in its attachment's home coordinates, except Part boxes,
/// whose coordinates are relative to the work offset. Declare an envelope
/// containing the body, including its position and geometry uncertainty.
#[derive(Debug, Clone, Copy)]
pub struct Body<'a> {
    pub id: &'a str,
    pub frame: BodyFrame,
    pub min_mm: Vec3,
    pub max_mm: Vec3,
    /// True only for an intentional stock contact, such as a jaw or table.
    /// In the part frame this also permits contact with, but not penetration
    /// of, the protected target's outer envelope.
    pub allow_stock_contact: bool,
}

#[derive(Debug)]
pub struct VerificationSetup<'a> {
    pub machine: &'a Machine,
    pub tool: &'a ToolAssembly,
    pub work_offset: &'a WorkOffset,
    pub bodies: &'a [Body<'a>],
    /// Intentional body contacts only (for instance, mounted fixture to table).
    pub allowed_contacts: &'a [(&'a str, &'a str)],
    /// One entry in profile rotary order; required for axes declaring load limits.
    pub rotary_workpieces: &'a [Option<Workpiece>],
    /// Protected target material in part coordinates. This may be inset by a
    /// declared machining tolerance. Tool contact with the protected region blocks.
    pub target: &'a Stock,
    /// Required for cuts. Values are job declarations, not machine defaults.
    pub cutting_limits: Option<CuttingLimits>,
    /// Number of full-motion interval enclosures (1–1024).
    pub subdivisions: u32,
}

#[derive(Debug, Error, PartialEq)]
pub enum VerificationError {
    #[error(transparent)]
    Kinematics(#[from] SolveError),
    #[error("verification requires a finite, positive move duration")]
    Duration,
    #[error("verification requires 1 to {MAX_SWEEP_STEPS} sweep subdivisions")]
    Subdivisions,
    #[error("invalid or duplicate body declaration {0:?}")]
    Body(String),
    #[error("allowed body contact must name two different declared bodies: {0:?}, {1:?}")]
    AllowedContact(String, String),
    #[error("declare one optional workpiece per rotary axis in profile order")]
    WorkpieceCount,
    #[error("stock and target grids must agree to compare remaining material")]
    TargetGrid,
    #[error("only a rapid traverse can be checked as the box its joints span")]
    BoxMove,
}

/// A witness uses the inner material/tool bounds and a pose on the move.
/// Otherwise an overlap of outer bounds is possible and still blocks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Evidence {
    Witnessed,
    Possible,
}

#[derive(Debug)]
pub struct MoveReport {
    pub scope: VerificationScope,
    pub limits: Vec<LimitFinding>,
    pub contacts: Vec<Contact>,
    /// In part coordinates. Present only when the move has no findings.
    pub next_stock: Option<Stock>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
/// Grid coverage only, not a finish-tolerance, net-shape or release certification.
pub enum VerificationScope {
    /// No shared target refinement; close clearances can remain unresolved.
    UnrefinedGrid,
    /// Stock and target share a grid constructed with local target refinement.
    TargetRefinedGrid,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TargetDifference {
    pub missing: Option<Evidence>,
    pub leftover: Option<Evidence>,
}

#[derive(Debug)]
pub struct InPlaceMoveReport {
    pub scope: VerificationScope,
    pub limits: Vec<LimitFinding>,
    pub contacts: Vec<Contact>,
    /// True when the move had no findings and `stock` was advanced in place.
    /// False when findings were produced and `stock` was restored unchanged.
    pub applied: bool,
}

/// Reusable prepared verifier for replaying a sequence of moves against a
/// mutable [`Stock`] without cloning the grid or re-validating static setup on
/// every move.
pub struct VerificationSession<'a> {
    setup: &'a VerificationSetup<'a>,
    frame: crate::work_offset::PartFrame,
    prepared: collision::PreparedCollision,
    undo: Vec<(usize, super::Material)>,
    last_verified_pose: Option<JointPose>,
    cached_scope: Option<(u64, VerificationScope)>,
}

impl<'a> VerificationSession<'a> {
    /// Verifies one move and advances `stock` in place when clear. If any
    /// limit or contact finding occurs, `stock` is rolled back to its exact
    /// pre-move state and `applied` is `false`.
    pub fn verify_move_in_place(
        &mut self,
        movement: JointMove<'_>,
        stock: &mut Stock,
    ) -> Result<InPlaceMoveReport, VerificationError> {
        self.verify_in_place(movement, stock, false)
    }

    /// Verifies a rapid traverse whose joints each go from start to end at
    /// their own pace, as a controller's uncoordinated rapid does: the tool
    /// may be anywhere in the box the joints span, whatever the order. The
    /// move is checked as one enclosure of that whole box, with only its two
    /// ends as witnesses, so a contact anywhere else in the box is
    /// `Possible`. A retract out of the last cut is allowed only when one
    /// linear joint moves. Refuses a feed move or a cut.
    pub fn verify_box_move_in_place(
        &mut self,
        movement: JointMove<'_>,
        stock: &mut Stock,
    ) -> Result<InPlaceMoveReport, VerificationError> {
        if movement.mode != MotionMode::Rapid || movement.kind != MoveKind::Traverse {
            return Err(VerificationError::BoxMove);
        }
        self.verify_in_place(movement, stock, true)
    }

    fn verify_in_place(
        &mut self,
        movement: JointMove<'_>,
        stock: &mut Stock,
        whole_box: bool,
    ) -> Result<InPlaceMoveReport, VerificationError> {
        if !movement.duration_s.is_finite() || movement.duration_s <= 0.0 {
            return Err(VerificationError::Duration);
        }
        if self.last_verified_pose.as_ref() != Some(movement.start) {
            self.setup
                .machine
                .forward(movement.start, self.setup.tool, self.setup.work_offset)?;
        }
        if movement.end != movement.start {
            self.setup
                .machine
                .forward(movement.end, self.setup.tool, self.setup.work_offset)?;
        }
        self.last_verified_pose = Some(movement.end.clone());

        let motion = JointMotion {
            machine: self.setup.machine,
            tool: self.setup.tool,
            frame: &self.frame,
            start: movement.start,
            end: movement.end,
        };
        let limits = limits::check(self.setup, &movement, &motion);
        let kind = if movement.mode == MotionMode::Rapid {
            MoveKind::Traverse
        } else {
            movement.kind
        };
        let moving_joints = movement
            .start
            .linear_mm
            .iter()
            .zip(&movement.end.linear_mm)
            .filter(|(a, b)| a != b)
            .count();
        let allow_retract = kind == MoveKind::Traverse
            && movement.kind == MoveKind::Traverse
            && (!whole_box || (moving_joints <= 1 && !motion.has_rotary_motion()));
        let subdivisions = if whole_box {
            1
        } else {
            self.setup.subdivisions
        };
        self.undo.clear();
        let replay = match kind {
            MoveKind::Cut => Replay::Cut {
                stock,
                undo: Some(&mut self.undo),
            },
            MoveKind::Traverse => Replay::Traverse(stock),
        };
        let contacts = self.prepared.check(
            self.setup,
            &motion,
            allow_retract,
            subdivisions,
            replay,
            true,
        );
        let applied = limits.is_empty() && contacts.is_empty();
        if applied {
            stock.last_verified_cut = (kind == MoveKind::Cut).then(|| {
                Box::new(VerifiedCutEnd {
                    profile: self.setup.machine.profile().clone(),
                    tool: self.setup.tool.clone(),
                    work_offset: *self.setup.work_offset,
                    joints: movement.end.clone(),
                })
            });
        } else if !self.undo.is_empty() {
            stock.rollback(&self.undo);
        }
        let scope = match self.cached_scope {
            Some((id, scope)) if id == stock.grid_id => scope,
            _ => {
                let scope = if stock.uniform_volume.is_none()
                    && self.setup.target.uniform_volume.is_none()
                    && stock.axes == self.setup.target.axes
                {
                    VerificationScope::TargetRefinedGrid
                } else {
                    VerificationScope::UnrefinedGrid
                };
                self.cached_scope = Some((stock.grid_id, scope));
                scope
            }
        };
        Ok(InPlaceMoveReport {
            scope,
            limits,
            contacts,
            applied,
        })
    }
}

impl<'a> VerificationSetup<'a> {
    /// Validates static setup declarations and precomputes tool shapes, body
    /// bounds, and allowed-contact pairs for replaying many moves in place.
    pub fn prepare(&'a self) -> Result<VerificationSession<'a>, VerificationError> {
        self.validate_setup()?;
        let frame = self.work_offset.frame().map_err(SolveError::from)?;
        let prepared = collision::PreparedCollision::new(self);
        Ok(VerificationSession {
            setup: self,
            frame,
            prepared,
            undo: Vec::new(),
            last_verified_pose: None,
            cached_scope: None,
        })
    }

    /// Verifies one move without changing the input stock. Replay a sequence
    /// by passing the previous report's next stock, stopping at any finding.
    pub fn verify_move(
        &self,
        movement: JointMove<'_>,
        stock: &Stock,
    ) -> Result<MoveReport, VerificationError> {
        self.validate(&movement)?;
        let frame = self.work_offset.frame().map_err(SolveError::from)?;
        let motion = JointMotion {
            machine: self.machine,
            tool: self.tool,
            frame: &frame,
            start: movement.start,
            end: movement.end,
        };
        let limits = limits::check(self, &movement, &motion);
        let kind = if movement.mode == MotionMode::Rapid {
            MoveKind::Traverse
        } else {
            movement.kind
        };
        let allow_retract = kind == MoveKind::Traverse && movement.kind == MoveKind::Traverse;
        let (contacts, replayed) = collision::check(self, &motion, kind, allow_retract, stock);
        let next_stock = (limits.is_empty() && contacts.is_empty()).then(|| {
            let mut next = replayed.unwrap_or_else(|| stock.clone());
            next.last_verified_cut = (kind == MoveKind::Cut).then(|| {
                Box::new(VerifiedCutEnd {
                    profile: self.machine.profile().clone(),
                    tool: self.tool.clone(),
                    work_offset: *self.work_offset,
                    joints: movement.end.clone(),
                })
            });
            next
        });
        Ok(MoveReport {
            scope: if stock.uniform_volume.is_none()
                && self.target.uniform_volume.is_none()
                && stock.axes == self.target.axes
            {
                VerificationScope::TargetRefinedGrid
            } else {
                VerificationScope::UnrefinedGrid
            },
            limits,
            contacts,
            next_stock,
        })
    }

    /// Compare the replay result to a registered target on the same grid.
    /// Grid-level diagnostics only; even a clear comparison does not certify
    /// finished shape or machining tolerance.
    pub fn compare_target(&self, stock: &Stock) -> Result<TargetDifference, VerificationError> {
        if self.target.axes != stock.axes {
            return Err(VerificationError::TargetGrid);
        }
        let one_sided = |actual: &Stock, expected: &Stock| {
            use super::Material::{Certain, Empty};
            let mut evidence = None;
            for (&a, &b) in actual.cells.iter().zip(&expected.cells) {
                match (a, b) {
                    (Certain, Empty) => return Some(Evidence::Witnessed),
                    (a, b) if a != Empty && b != Certain => evidence = Some(Evidence::Possible),
                    _ => (),
                }
            }
            evidence
        };
        Ok(TargetDifference {
            missing: one_sided(self.target, stock),
            leftover: one_sided(stock, self.target),
        })
    }

    fn validate_setup(&self) -> Result<(), VerificationError> {
        if !(1..=MAX_SWEEP_STEPS).contains(&self.subdivisions) {
            return Err(VerificationError::Subdivisions);
        }
        let rotary = &self.machine.profile().rotary;
        if self.rotary_workpieces.len() != rotary.len() {
            return Err(VerificationError::WorkpieceCount);
        }
        let mut ids = HashSet::new();
        for body in self.bodies {
            let valid_frame = match body.frame {
                BodyFrame::Table(i) => rotary.get(i).is_some_and(|a| a.side == Side::Table),
                BodyFrame::Head(i) => rotary.get(i).is_some_and(|a| a.side == Side::Head),
                _ => true,
            };
            let [x, y, z] = super::components(body.max_mm - body.min_mm);
            if !valid_frame
                || body.id.trim().is_empty()
                || !ids.insert(body.id)
                || !body.min_mm.is_finite()
                || !body.max_mm.is_finite()
                || ![x, y, z].into_iter().all(|d| d.is_finite() && d > 0.0)
            {
                return Err(VerificationError::Body(body.id.to_owned()));
            }
        }
        for &(a, b) in self.allowed_contacts {
            if a == b || !ids.contains(a) || !ids.contains(b) {
                return Err(VerificationError::AllowedContact(
                    a.to_owned(),
                    b.to_owned(),
                ));
            }
        }
        Ok(())
    }

    fn validate(&self, movement: &JointMove<'_>) -> Result<(), VerificationError> {
        if !movement.duration_s.is_finite() || movement.duration_s <= 0.0 {
            return Err(VerificationError::Duration);
        }
        self.validate_setup()?;
        self.machine
            .forward(movement.start, self.tool, self.work_offset)?;
        self.machine
            .forward(movement.end, self.tool, self.work_offset)?;
        Ok(())
    }
}
