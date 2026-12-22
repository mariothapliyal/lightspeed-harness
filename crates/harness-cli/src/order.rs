//! `lsh order`: spending mandates, ordering intent, confirmation, shop
//! fulfillment milestones, live production queue, and human handoffs.

use std::path::PathBuf;

use clap::Subcommand;
use harness_core::order::{
    DeliveryDetails, DeliveryMethod, EvidenceLevel, HandoffContent, OrderCommand,
    OrderMandateContent, OrderStatus,
};
use harness_core::{Command, Digest, JobId, PartId, TenantId};

use super::{read_bounded, Request, MAX_CONFIG_BYTES};

#[derive(Subcommand)]
pub(super) enum Action {
    /// Declare or update a tenant's autonomous spending mandate from a JSON file (staff only).
    DeclareMandate { file: PathBuf },
    /// Show the tenant's active spending mandate.
    Mandate,
    /// Record an idempotent ordering intent against a valid quote.
    Intent {
        quote: String,
        #[arg(long)]
        idempotency_key: String,
        #[arg(long)]
        recipient: String,
        #[arg(long)]
        destination: String,
        /// courier, pickup or freight.
        #[arg(long, default_value = "courier")]
        method: String,
        #[arg(long)]
        reference: Option<String>,
        #[arg(long)]
        notes: Option<String>,
        /// finished_part_only, inspection_report or full_traceability.
        #[arg(long, default_value = "finished_part_only")]
        evidence_level: String,
        /// Order the same quote again on purpose.
        #[arg(long)]
        repeat: bool,
    },
    /// Confirm a recorded order intent (named-person confirmation on the hub).
    Confirm { order: String },
    /// Cancel an order before production begins.
    Cancel {
        order: String,
        #[arg(long)]
        reason: String,
    },
    /// Show one order's full status, price, lead time, milestones and tracking.
    Show { order: String },
    /// List orders in this tenant.
    List {
        #[arg(long)]
        part: Option<String>,
        #[arg(long)]
        status: Option<String>,
        #[arg(long)]
        cursor: Option<String>,
    },
    /// Advance a confirmed order through shop production milestones (staff only).
    Advance {
        order: String,
        /// scheduled, in_production, quality_check, on_hold, dispatched or delivered.
        #[arg(long)]
        status: String,
        #[arg(long)]
        note: Option<String>,
        #[arg(long)]
        job: Option<String>,
        /// The released result of the job that made the parts, for an order with full traceability.
        #[arg(long)]
        release_result: Option<String>,
        #[arg(long)]
        carrier: Option<String>,
        #[arg(long)]
        tracking: Option<String>,
        /// A recorded file about the finished parts. It counts as the customer's evidence at quality_check and dispatched.
        #[arg(long = "evidence")]
        evidence_artifacts: Vec<String>,
        #[arg(long)]
        action_required: Option<String>,
        /// Why an order is dispatched without the evidence it asked for. The customer sees it.
        #[arg(long)]
        without_evidence: Option<String>,
    },
    /// Inspect the shop's live production queue and committed backlog by profile (staff only).
    Queue,
    /// List what waits for a person across every customer: open handoff requests and orders to confirm (staff only).
    Inbox,
    /// Read the auto-drafted CAM job brief and `lightspeed-job-draft-1` JSON for a confirmed order (staff only).
    JobDraft {
        order: String,
        /// Customer tenant, required if the order digest is shared.
        #[arg(long)]
        customer: Option<String>,
    },
    /// Record a structured human handoff request.
    Handoff {
        #[arg(long)]
        topic: String,
        #[arg(long)]
        summary: String,
        #[arg(long)]
        part: Option<String>,
        #[arg(long)]
        revision: Option<String>,
        #[arg(long)]
        quote: Option<String>,
        #[arg(long)]
        order: Option<String>,
    },
    /// List recorded human handoff requests.
    Handoffs {
        #[arg(long)]
        open_only: bool,
    },
    /// Record resolution of a human handoff (staff only).
    ResolveHandoff {
        handoff: String,
        #[arg(long)]
        resolution: String,
    },
}

pub(super) fn request(action: Action) -> harness_core::Result<Request> {
    let command = match action {
        Action::DeclareMandate { file } => {
            let content: OrderMandateContent =
                serde_json::from_slice(&read_bounded("order mandate", &file, MAX_CONFIG_BYTES)?)?;
            OrderCommand::DeclareMandate { content }
        }
        Action::Mandate => OrderCommand::GetMandate,
        Action::Intent {
            quote,
            idempotency_key,
            recipient,
            destination,
            method,
            reference,
            notes,
            evidence_level,
            repeat,
        } => OrderCommand::RecordIntent {
            quote: Digest::parse(&quote)?,
            idempotency_key,
            delivery: DeliveryDetails {
                recipient,
                method: DeliveryMethod::parse(&method)?,
                destination,
                customer_reference: reference,
                notes,
            },
            evidence_level: EvidenceLevel::parse(&evidence_level)?,
            repeat,
        },
        Action::Confirm { order } => OrderCommand::Confirm {
            order: Digest::parse(&order)?,
        },
        Action::Cancel { order, reason } => OrderCommand::Cancel {
            order: Digest::parse(&order)?,
            reason,
        },
        Action::Show { order } => OrderCommand::Get {
            order: Digest::parse(&order)?,
        },
        Action::List {
            part,
            status,
            cursor,
        } => OrderCommand::List {
            part: part.as_deref().map(PartId::parse).transpose()?,
            status: status.as_deref().map(OrderStatus::parse).transpose()?,
            cursor,
        },
        Action::Advance {
            order,
            status,
            note,
            job,
            release_result,
            carrier,
            tracking,
            evidence_artifacts,
            action_required,
            without_evidence,
        } => OrderCommand::Advance {
            order: Digest::parse(&order)?,
            status: OrderStatus::parse(&status)?,
            note,
            job: job.as_deref().map(JobId::parse).transpose()?,
            release_result: release_result.as_deref().map(Digest::parse).transpose()?,
            carrier,
            tracking_number: tracking,
            evidence_artifacts: evidence_artifacts
                .iter()
                .map(|d| Digest::parse(d))
                .collect::<harness_core::Result<Vec<_>>>()?,
            action_required,
            without_evidence,
        },
        Action::Queue => OrderCommand::ShopQueue,
        Action::Inbox => OrderCommand::ShopInbox,
        Action::JobDraft { order, customer } => OrderCommand::JobDraft {
            order: Digest::parse(&order)?,
            customer: customer.as_deref().map(TenantId::parse).transpose()?,
        },
        Action::Handoff {
            topic,
            summary,
            part,
            revision,
            quote,
            order,
        } => OrderCommand::RequestHandoff {
            content: HandoffContent {
                topic,
                summary,
                part: part.as_deref().map(PartId::parse).transpose()?,
                revision: revision.as_deref().map(Digest::parse).transpose()?,
                quote: quote.as_deref().map(Digest::parse).transpose()?,
                order: order.as_deref().map(Digest::parse).transpose()?,
                again: None,
            },
        },
        Action::Handoffs { open_only } => OrderCommand::ListHandoffs { open_only },
        Action::ResolveHandoff {
            handoff,
            resolution,
        } => OrderCommand::ResolveHandoff {
            handoff: Digest::parse(&handoff)?,
            resolution,
        },
    };
    Ok(Request::Command(Box::new(Command::Order(command))))
}
