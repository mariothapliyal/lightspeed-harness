//! Controller-independent machine kinematics. Linear travel translates the
//! declared head or table chain in the machine base frame. Rotary axes and pivots are specified in
//! that frame at home; a per-setup work offset locates the part frame.

mod machine;
mod math;
mod solver;
pub mod stock;
pub use stock::verify;
mod tool;
mod work_offset;

pub use machine::{
    Layout, LinearAxis, MachineProfile, ProfileError, RotaryAxis, RotaryEnvelope, RotaryKind,
    RotaryLoad, Side, Travel, Workpiece, WorkpieceError, WorkpieceViolation,
};
pub use math::Vec3;
pub use solver::{
    Branch, InverseOptions, InverseResult, JointDelta, JointPose, LimitViolation, Machine,
    NearestError, PoseMismatch, RejectedSolution, Solution, SolveError, StepLimits, ToolPose,
};
pub use tool::{
    ControlPoint, Cutter, PlacedTool, ProfilePoint, ToolAssembly, ToolError, ToolSegment,
    ToolSettings,
};
pub use work_offset::{WorkOffset, WorkOffsetError};
