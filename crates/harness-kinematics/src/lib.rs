//! Controller-independent machine kinematics. At home the part and machine
//! frames coincide. Linear travel translates the head chain in the machine
//! frame. Rotary axes and pivots are specified in that same frame at home.

mod machine;
mod math;
mod solver;
mod tool;

pub use machine::{Layout, LinearAxis, MachineProfile, ProfileError, RotaryAxis, Side, Travel};
pub use math::Vec3;
pub use solver::{
    choose_nearest, Branch, InverseOptions, InverseResult, JointPose, LimitViolation, Machine,
    PoseMismatch, RejectedSolution, Solution, SolveError, ToolPose,
};
pub use tool::{PlacedTool, ProfilePoint, ToolAssembly, ToolError, ToolSegment};
