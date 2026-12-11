//! Life and wear of one physical cutter, kept on its serial so they follow it
//! from one assembly to the next.

use serde::{Deserialize, Serialize};

use super::{positive, SerialRecord, ToolingState};
use crate::error::{Error, Result};
use crate::ids::{ActorId, CutterSerial};
use crate::research::Number;
use crate::state::statement;

/// Where a cutter stands. Only a person changes it, with a reason.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolStatus {
    #[default]
    InService,
    Worn,
    Broken,
    Retired,
}

impl ToolStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::InService => "in_service",
            Self::Worn => "worn",
            Self::Broken => "broken",
            Self::Retired => "retired",
        }
    }

    /// The statuses a cutter may move to from this one.
    pub fn may_become(self) -> &'static [ToolStatus] {
        match self {
            Self::InService => &[Self::Worn, Self::Broken, Self::Retired],
            Self::Worn => &[Self::InService, Self::Broken, Self::Retired],
            Self::Broken => &[Self::Retired],
            Self::Retired => &[],
        }
    }
}

/// A declared life limit. A later one replaces it; both stay recorded.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LifeLimit {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minutes: Option<Number>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count: Option<u32>,
    pub reason: String,
    pub by: ActorId,
    pub at_ms: u64,
}

/// Cutting time or a count of uses (holes, parts) recorded against a cutter.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Use {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minutes: Option<Number>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    pub by: ActorId,
    pub at_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatusChange {
    pub status: ToolStatus,
    pub reason: String,
    pub by: ActorId,
    pub at_ms: u64,
}

impl SerialRecord {
    pub fn status(&self) -> ToolStatus {
        self.statuses
            .last()
            .map_or(ToolStatus::InService, |change| change.status)
    }

    pub fn life_limit(&self) -> Option<&LifeLimit> {
        self.life.last()
    }

    pub fn used_minutes(&self) -> f64 {
        self.uses
            .iter()
            .filter_map(|used| used.minutes)
            .map(Number::get)
            // Folded from +0.0: an empty f64 `sum` is -0.0, which reads as "-0".
            .fold(0.0, |total, minutes| total + minutes)
    }

    pub fn used_count(&self) -> u64 {
        self.uses
            .iter()
            .filter_map(|used| used.count)
            .map(u64::from)
            .sum()
    }

    /// Each declared limit the cutter has reached, in words.
    pub fn over_life(&self) -> Vec<String> {
        self.over_life_after(0.0, 0)
    }

    /// As [`Self::over_life`], with `more_minutes` and `more_count` more use.
    pub fn over_life_after(&self, more_minutes: f64, more_count: u64) -> Vec<String> {
        let mut out = Vec::new();
        let Some(limit) = self.life_limit() else {
            return out;
        };
        if let Some(limit) = limit.minutes.map(Number::get) {
            let used = self.used_minutes() + more_minutes;
            if used >= limit {
                out.push(format!(
                    "{used} of {limit} minutes used, at or over its life limit"
                ));
            }
        }
        if let Some(limit) = limit.count {
            let used = self.used_count() + more_count;
            if used >= u64::from(limit) {
                out.push(format!("{used} of {limit} uses, at or over its life limit"));
            }
        }
        out
    }
}

fn check_amounts(what: &'static str, minutes: Option<Number>, count: Option<u32>) -> Result<()> {
    if minutes.is_none() && count.is_none() {
        return Err(Error::invalid(what, "give minutes, a count, or both"));
    }
    if let Some(minutes) = minutes {
        positive(what, minutes)?;
    }
    if count == Some(0) {
        return Err(Error::invalid(what, "a count must be at least 1"));
    }
    Ok(())
}

impl ToolingState {
    /// Refuses a cutter that is not in service for `doing` (such as "loaded").
    pub(super) fn check_in_service(&self, serial: &CutterSerial, doing: &str) -> Result<()> {
        let status = self.serial(serial)?.status();
        if status != ToolStatus::InService {
            return Err(Error::invalid(
                "cutter",
                format!(
                    "{serial} is {}; only an in-service cutter can be {doing}",
                    status.as_str()
                ),
            ));
        }
        Ok(())
    }

    pub(super) fn check_life(
        &self,
        serial: &CutterSerial,
        minutes: Option<Number>,
        count: Option<u32>,
        reason: &str,
    ) -> Result<()> {
        self.serial(serial)?;
        check_amounts("life limit", minutes, count)?;
        statement("life limit reason", reason)
    }

    pub(super) fn check_use(
        &self,
        serial: &CutterSerial,
        minutes: Option<Number>,
        count: Option<u32>,
        note: Option<&str>,
    ) -> Result<()> {
        self.serial(serial)?;
        check_amounts("use", minutes, count)?;
        note.map_or(Ok(()), |note| statement("use note", note))
    }

    pub(super) fn check_status(
        &self,
        serial: &CutterSerial,
        status: ToolStatus,
        reason: &str,
    ) -> Result<()> {
        let current = self.serial(serial)?.status();
        if !current.may_become().contains(&status) {
            let allowed: Vec<&str> = current.may_become().iter().map(|s| s.as_str()).collect();
            return Err(Error::invalid(
                "status change",
                format!(
                    "{serial} is {} and may become {}, not {}",
                    current.as_str(),
                    if allowed.is_empty() {
                        "nothing else".to_owned()
                    } else {
                        allowed.join(" or ")
                    },
                    status.as_str()
                ),
            ));
        }
        statement("status reason", reason)
    }

    pub(super) fn serial_mut(&mut self, serial: &CutterSerial) -> Result<&mut SerialRecord> {
        self.serials
            .get_mut(serial)
            .ok_or_else(|| Error::not_found("cutter serial", serial))
    }
}
