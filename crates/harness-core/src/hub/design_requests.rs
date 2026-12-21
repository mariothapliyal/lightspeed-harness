use serde_json::json;

use super::{Context, Hub, Plan};
use crate::design::{DesignRequestDecision, DesignRequestInput, DesignRequestStatus};
use crate::error::{Error, Result};
use crate::event::EventKind;
use crate::ids::{Digest, PartId};
use crate::result::ToolResult;
use crate::state::TenantState;

impl Hub {
    pub(super) fn plan_design_request(
        &self,
        context: &Context,
        state: &TenantState,
        content: Box<DesignRequestInput>,
    ) -> Result<Plan> {
        let request_id = crate::canonical::digest(&(&context.tenant, state.seq + 1))?;
        Ok(Plan::new(
            ToolResult::success(format!(
                "Filed design request {request_id} for {}.",
                content.part
            ))
            .meta("request_id", request_id.as_str())
            .meta("part", content.part.as_str())
            .meta("revision", content.revision.as_str())
            .meta("status", json!(DesignRequestStatus::Open)),
        )
        .event(EventKind::DesignRequestCreated {
            request_id,
            tenant: context.tenant.clone(),
            content,
        }))
    }

    pub(super) fn plan_design_requests(
        &self,
        state: &TenantState,
        part: Option<&PartId>,
        status: Option<DesignRequestStatus>,
    ) -> Result<Plan> {
        if let Some(part) = part {
            if !state.parts.contains_key(part) {
                return Err(Error::not_found("part", part));
            }
        }
        let requests: Vec<_> = state
            .design_requests
            .values()
            .filter(|request| {
                part.is_none_or(|part| &request.content.part == part)
                    && status.is_none_or(|status| request.status == status)
            })
            .collect();
        Ok(Plan::new(
            ToolResult::success(format!("Read {} design request(s).", requests.len()))
                .meta("requests", json!(requests)),
        ))
    }

    pub(super) fn plan_close_design_request(
        &self,
        request_id: Digest,
        status: DesignRequestDecision,
        note: Option<String>,
        proposal: Option<Digest>,
    ) -> Plan {
        let verb = match status {
            DesignRequestDecision::Resolved => "Resolved",
            DesignRequestDecision::Dismissed => "Dismissed",
        };
        Plan::new(
            ToolResult::success(format!("{verb} design request {request_id}."))
                .meta("request_id", request_id.as_str())
                .meta("status", json!(status)),
        )
        .event(EventKind::DesignRequestClosed {
            request_id,
            status,
            note,
            proposal,
        })
    }
}
