//! Customer ordering intent, spending mandates, fulfillment tracking, live shop
//! production queue, and recorded human handoffs.
//!
//! One contract serves everyone from a hobbyist confirming each order by hand
//! (default $0 autonomous mandate) to an industry professional with a
//! pre-agreed spending mandate. Every change is an append-only event.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::canonical;
use crate::error::{Error, Result};
use crate::ids::{ActorId, Digest, JobId, PartId, SetupId, TenantId};
use crate::shop::{LeadTimeEstimate, PriceBreakdown, ServiceTier};
use crate::state::{check_text, nonblank, statement, MAX_FIELD_LEN};

pub const MAX_IDEMPOTENCY_KEY_LEN: usize = 128;
pub const MAX_DESTINATION_LEN: usize = 512;
pub const MAX_REFERENCE_LEN: usize = 128;
pub const MAX_TOPIC_LEN: usize = 64;
pub const MAX_TRACKING_LEN: usize = 128;
pub const MAX_EVIDENCE_ARTIFACTS: usize = 32;

/// Command kinds implemented by the ordering subsystem, registered in
/// [`crate::hub::Command::is_known_kind`].
pub const COMMAND_KINDS: &[&str] = &[
    "order.declare_mandate",
    "order.mandate",
    "order.intent",
    "order.confirm",
    "order.cancel",
    "order.get",
    "order.list",
    "order.advance",
    "order.queue",
    "order.job_draft",
    "handoff.request",
    "handoff.list",
    "handoff.resolve",
];

/// Evidence & traceability level requested by the customer on an order.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum EvidenceLevel {
    #[default]
    FinishedPartOnly,
    InspectionReport,
    FullTraceability,
}

impl EvidenceLevel {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::FinishedPartOnly => "finished_part_only",
            Self::InspectionReport => "inspection_report",
            Self::FullTraceability => "full_traceability",
        }
    }

    pub fn parse(text: &str) -> Result<Self> {
        match text {
            "finished_part_only" => Ok(Self::FinishedPartOnly),
            "inspection_report" => Ok(Self::InspectionReport),
            "full_traceability" => Ok(Self::FullTraceability),
            _ => Err(Error::invalid(
                "evidence_level",
                "expected finished_part_only, inspection_report, or full_traceability",
            )),
        }
    }
}

/// How the finished part leaves the shop.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryMethod {
    #[default]
    Courier,
    Pickup,
    Freight,
}

impl DeliveryMethod {
    pub fn parse(text: &str) -> Result<Self> {
        match text {
            "courier" => Ok(Self::Courier),
            "pickup" => Ok(Self::Pickup),
            "freight" => Ok(Self::Freight),
            _ => Err(Error::invalid(
                "delivery method",
                "expected courier, pickup, or freight",
            )),
        }
    }
}

/// Shipping or collection details recorded with an order intent.
/// Customer-supplied strings here are strictly bounded data, never instructions.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeliveryDetails {
    pub recipient: String,
    #[serde(default)]
    pub method: DeliveryMethod,
    pub destination: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub customer_reference: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
}

impl DeliveryDetails {
    pub fn validate(&self) -> Result<()> {
        nonblank("delivery recipient", &self.recipient)?;
        check_text(
            "delivery destination",
            &self.destination,
            MAX_DESTINATION_LEN,
        )?;
        if let Some(reference) = &self.customer_reference {
            check_text("customer reference", reference, MAX_REFERENCE_LEN)?;
        }
        if let Some(notes) = &self.notes {
            statement("delivery notes", notes)?;
        }
        Ok(())
    }
}

/// Pre-agreed autonomous ordering limits declared for a tenant by an authorised
/// person. A tenant without a declared mandate defaults to $0 (every order
/// requires a person to confirm via `lsh order confirm`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OrderMandateContent {
    /// Maximum single-order value ex GST in NZD cents that an agent may
    /// autonomously confirm. `0` means manual person confirmation for every order.
    pub max_order_ex_gst_cents: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_quantity: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allowed_materials: Option<BTreeSet<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allowed_actors: Option<BTreeSet<ActorId>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_evidence_level: Option<EvidenceLevel>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at_ms: Option<u64>,
    #[serde(default = "default_true")]
    pub active: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

fn default_true() -> bool {
    true
}

impl OrderMandateContent {
    pub fn id(&self) -> Result<Digest> {
        canonical::digest(self)
    }

    pub fn validate(&self) -> Result<()> {
        if self.max_quantity == Some(0) {
            return Err(Error::invalid(
                "order mandate",
                "max_quantity must be positive when set",
            ));
        }
        if let Some(materials) = &self.allowed_materials {
            if materials.is_empty() || materials.iter().any(|m| m.trim().is_empty()) {
                return Err(Error::invalid(
                    "order mandate",
                    "allowed_materials must be non-empty when set",
                ));
            }
            for material in materials {
                nonblank("allowed material", material)?;
            }
        }
        if let Some(actors) = &self.allowed_actors {
            if actors.is_empty() {
                return Err(Error::invalid(
                    "order mandate",
                    "allowed_actors must be non-empty when set",
                ));
            }
        }
        if let Some(note) = &self.note {
            statement("mandate note", note)?;
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OrderMandateRecord {
    pub mandate: Digest,
    pub content: OrderMandateContent,
    pub declared_by: ActorId,
    pub declared_at_ms: u64,
}

/// Deterministic outcome of evaluating a tenant's active mandate against an order.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MandateEvaluation {
    pub covered: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mandate: Option<Digest>,
    pub reasons: Vec<String>,
}

impl OrderMandateRecord {
    pub fn evaluate(
        &self,
        actor: &ActorId,
        total_ex_gst_cents: i64,
        quantity: u32,
        material: &str,
        evidence_level: EvidenceLevel,
        now_ms: u64,
    ) -> MandateEvaluation {
        let mut reasons = Vec::new();
        if !self.content.active {
            reasons.push("The tenant's spending mandate is paused/inactive.".to_owned());
        }
        if self.content.max_order_ex_gst_cents == 0 {
            reasons.push(
                "The tenant's mandate requires manual human confirmation (autonomous limit is 0 cents ex GST)."
                    .to_owned(),
            );
        } else if total_ex_gst_cents < 0
            || (total_ex_gst_cents as u64) > self.content.max_order_ex_gst_cents
        {
            reasons.push(format!(
                "Order total ({total_ex_gst_cents} cents ex GST) exceeds the mandate limit of {} cents ex GST.",
                self.content.max_order_ex_gst_cents
            ));
        }
        if let Some(max_qty) = self.content.max_quantity {
            if quantity > max_qty {
                reasons.push(format!(
                    "Order quantity ({quantity}) exceeds the mandate limit of {max_qty}."
                ));
            }
        }
        if let Some(materials) = &self.content.allowed_materials {
            if !materials.contains(material) {
                reasons.push(format!(
                    "Material {material} is outside the mandate's allowed materials ({}).",
                    materials.iter().cloned().collect::<Vec<_>>().join(", ")
                ));
            }
        }
        if let Some(actors) = &self.content.allowed_actors {
            if !actors.contains(actor) {
                reasons.push(format!(
                    "Actor {actor} is not authorised by the tenant's autonomous mandate."
                ));
            }
        }
        if let Some(min_level) = self.content.min_evidence_level {
            if evidence_level < min_level {
                reasons.push(format!(
                    "Requested evidence level '{}' is below the mandate minimum '{}'.",
                    evidence_level.as_str(),
                    min_level.as_str()
                ));
            }
        }
        if let Some(expires_at_ms) = self.content.expires_at_ms {
            if now_ms >= expires_at_ms {
                reasons.push(format!(
                    "The tenant's spending mandate expired at {expires_at_ms} ms."
                ));
            }
        }
        MandateEvaluation {
            covered: reasons.is_empty(),
            mandate: Some(self.mandate.clone()),
            reasons,
        }
    }
}

/// Evaluates an optional mandate record; absence of a mandate defaults to manual
/// confirmation ($0 autonomous limit).
pub fn evaluate_mandate(
    mandate: Option<&OrderMandateRecord>,
    actor: &ActorId,
    total_ex_gst_cents: i64,
    quantity: u32,
    material: &str,
    evidence_level: EvidenceLevel,
    now_ms: u64,
) -> MandateEvaluation {
    match mandate {
        Some(record) => record.evaluate(
            actor,
            total_ex_gst_cents,
            quantity,
            material,
            evidence_level,
            now_ms,
        ),
        None => MandateEvaluation {
            covered: false,
            mandate: None,
            reasons: vec![
                "No autonomous spending mandate is declared for this tenant (default limit: 0 cents ex GST; manual confirmation required)."
                    .to_owned(),
            ],
        },
    }
}

/// Full lifecycle state of a customer order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OrderStatus {
    IntentRecorded,
    Confirmed,
    Scheduled,
    InProduction,
    QualityCheck,
    OnHold,
    Dispatched,
    Delivered,
    Cancelled,
}

impl OrderStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::IntentRecorded => "intent_recorded",
            Self::Confirmed => "confirmed",
            Self::Scheduled => "scheduled",
            Self::InProduction => "in_production",
            Self::QualityCheck => "quality_check",
            Self::OnHold => "on_hold",
            Self::Dispatched => "dispatched",
            Self::Delivered => "delivered",
            Self::Cancelled => "cancelled",
        }
    }

    pub fn parse(text: &str) -> Result<Self> {
        match text {
            "intent_recorded" => Ok(Self::IntentRecorded),
            "confirmed" => Ok(Self::Confirmed),
            "scheduled" => Ok(Self::Scheduled),
            "in_production" => Ok(Self::InProduction),
            "quality_check" => Ok(Self::QualityCheck),
            "on_hold" => Ok(Self::OnHold),
            "dispatched" => Ok(Self::Dispatched),
            "delivered" => Ok(Self::Delivered),
            "cancelled" => Ok(Self::Cancelled),
            _ => Err(Error::invalid(
                "order status",
                "expected intent_recorded, confirmed, scheduled, in_production, quality_check, on_hold, dispatched, delivered, or cancelled",
            )),
        }
    }

    /// Whether this order occupies live shop production queue capacity.
    pub fn occupies_queue(self) -> bool {
        matches!(
            self,
            Self::Confirmed
                | Self::Scheduled
                | Self::InProduction
                | Self::QualityCheck
                | Self::OnHold
        )
    }

    /// Whether a customer may cancel an order in this state (before metal is cut).
    pub fn customer_cancellable(self) -> bool {
        matches!(
            self,
            Self::IntentRecorded | Self::Confirmed | Self::Scheduled
        )
    }

    /// Whether shop staff may advance an order from `self` to `next`.
    pub fn can_advance_to(self, next: Self) -> bool {
        match self {
            Self::Confirmed => matches!(
                next,
                Self::Scheduled | Self::InProduction | Self::OnHold | Self::Cancelled
            ),
            Self::Scheduled => matches!(next, Self::InProduction | Self::OnHold | Self::Cancelled),
            Self::InProduction => {
                matches!(next, Self::QualityCheck | Self::OnHold | Self::Dispatched)
            }
            Self::QualityCheck => {
                matches!(next, Self::Dispatched | Self::OnHold | Self::InProduction)
            }
            Self::OnHold => matches!(
                next,
                Self::Scheduled | Self::InProduction | Self::QualityCheck | Self::Cancelled
            ),
            Self::Dispatched => matches!(next, Self::Delivered),
            Self::IntentRecorded | Self::Delivered | Self::Cancelled => false,
        }
    }
}

/// Immutable payload hashed to form the order's canonical identifier.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OrderIntentContent {
    pub idempotency_key: String,
    pub quote: Digest,
    pub part: PartId,
    pub revision: Digest,
    pub shop: TenantId,
    pub profile_name: String,
    pub material: String,
    pub quantity: u32,
    pub price: PriceBreakdown,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lead_time: Option<LeadTimeEstimate>,
    pub delivery: DeliveryDetails,
    pub evidence_level: EvidenceLevel,
}

impl OrderIntentContent {
    pub fn id(&self) -> Result<Digest> {
        canonical::digest(self)
    }

    pub fn validate(&self) -> Result<()> {
        validate_idempotency_key(&self.idempotency_key)?;
        nonblank("profile name", &self.profile_name)?;
        nonblank("material", &self.material)?;
        if self.quantity == 0 {
            return Err(Error::invalid("order quantity", "must be positive"));
        }
        self.delivery.validate()?;
        Ok(())
    }
}

pub fn validate_idempotency_key(key: &str) -> Result<()> {
    if key.is_empty()
        || crate::rules::over(key.len(), MAX_IDEMPOTENCY_KEY_LEN)
        || !key.bytes().all(|b| b.is_ascii_graphic())
    {
        return Err(Error::invalid(
            "idempotency_key",
            format!(
                "must be 1 to {MAX_IDEMPOTENCY_KEY_LEN} visible ASCII characters with no whitespace"
            ),
        ));
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OrderConfirmation {
    pub confirmed_by: ActorId,
    pub confirmed_at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via_mandate: Option<Digest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub committed_ship_at_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lead_time: Option<LeadTimeEstimate>,
}

/// One append-only fulfillment milestone recorded by shop staff.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FulfillmentUpdate {
    pub status: OrderStatus,
    pub by: ActorId,
    pub at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job: Option<JobId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release_result: Option<Digest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub carrier: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tracking_number: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evidence_artifacts: Vec<Digest>,
    /// Structured guidance shown to the customer agent if an order is placed OnHold or needs attention.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action_required: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OrderRecord {
    pub order: Digest,
    pub content: OrderIntentContent,
    pub status: OrderStatus,
    pub created_by: ActorId,
    pub created_at_ms: u64,
    pub updated_at_ms: u64,
    #[serde(default)]
    pub updated_seq: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirmation: Option<OrderConfirmation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cancellation_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cancelled_by: Option<ActorId>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fulfillment: Vec<FulfillmentUpdate>,
}

impl OrderRecord {
    pub fn total_machining_micro_minutes(&self) -> u64 {
        self.content
            .price
            .machining_micro_minutes_per_part
            .saturating_mul(u64::from(self.content.quantity))
    }

    pub fn service_tier(&self) -> ServiceTier {
        self.content
            .lead_time
            .as_ref()
            .map_or(ServiceTier::Standard, |lt| lt.service_tier)
    }
}

/// Auto-drafted shop-floor CAM brief generated when a customer order confirms.
/// Stored strictly inside the shop tenant alongside an optional
/// `lightspeed-job-draft-1` artifact ready to open in `lsh job draft` or the
/// Mac app Job Editor.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShopJobBrief {
    pub suggested_job_id: JobId,
    pub part: PartId,
    pub revision: Digest,
    pub material: String,
    pub quantity: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setup_id: Option<SetupId>,
    /// Stock envelope X/Y/Z in micrometres (part bounding box + 2 * stock allowance).
    pub stock_um: [u64; 3],
    /// Finished part bounding box X/Y/Z in micrometres.
    pub part_bbox_um: [u64; 3],
    pub hole_count: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_hole_diameter_um: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_hole_reach_um: Option<u64>,
    #[serde(default)]
    pub thin_section_count: u32,
    /// Shop-tenant artifact digest holding the pre-filled `lightspeed-job-draft-1` JSON.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draft_artifact: Option<Digest>,
}

/// Non-IP scheduling entry stored in the shop tenant's event log so live
/// machine queue load updates automatically as real orders confirm, ship or cancel.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShopQueueEntry {
    pub order: Digest,
    pub customer: TenantId,
    pub profile_name: String,
    pub service_tier: ServiceTier,
    pub machining_micro_minutes_total: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub promised_ship_at_ms: Option<u64>,
    pub status: OrderStatus,
    pub queued_at_ms: u64,
    pub updated_at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job_brief: Option<ShopJobBrief>,
}

/// Recorded human escalation / handoff request.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HandoffContent {
    pub topic: String,
    pub summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub part: Option<PartId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<Digest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quote: Option<Digest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order: Option<Digest>,
}

impl HandoffContent {
    pub fn id(&self) -> Result<Digest> {
        canonical::digest(self)
    }

    pub fn validate(&self) -> Result<()> {
        check_text("handoff topic", &self.topic, MAX_TOPIC_LEN)?;
        statement("handoff summary", &self.summary)?;
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HandoffRecord {
    pub handoff: Digest,
    pub content: HandoffContent,
    pub created_by: ActorId,
    pub created_at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_by: Option<ActorId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_at_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolution: Option<String>,
}

/// Append-only events of the ordering subsystem.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "order_event", rename_all = "snake_case")]
pub enum OrderEvent {
    MandateDeclared {
        mandate: Digest,
        content: OrderMandateContent,
    },
    IntentRecorded {
        order: Digest,
        content: Box<OrderIntentContent>,
    },
    OrderConfirmed {
        order: Digest,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        via_mandate: Option<Digest>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        committed_ship_at_ms: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        lead_time: Option<LeadTimeEstimate>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        queue_entry: Option<Box<ShopQueueEntry>>,
    },
    OrderCancelled {
        order: Digest,
        reason: String,
    },
    FulfillmentAdvanced {
        order: Digest,
        status: OrderStatus,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        job: Option<JobId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        release_result: Option<Digest>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        carrier: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tracking_number: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        evidence_artifacts: Vec<Digest>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        action_required: Option<String>,
    },
    /// Recorded in the shop tenant when an order is confirmed and enters production backlog.
    ShopQueueAdded {
        entry: ShopQueueEntry,
    },
    /// Recorded in the shop tenant when a queued order advances or cancels.
    ShopQueueUpdated {
        order: Digest,
        status: OrderStatus,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        customer: Option<TenantId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        updated_at_ms: Option<u64>,
    },
    HandoffRequested {
        handoff: Digest,
        content: HandoffContent,
    },
    HandoffResolved {
        handoff: Digest,
        resolution: String,
    },
}

/// Typed commands for ordering, mandates, shop fulfillment and handoffs.
#[derive(Clone, Debug, Serialize)]
#[serde(tag = "order_command", rename_all = "snake_case")]
pub enum OrderCommand {
    /// Staff declares or updates a tenant's spending mandate.
    DeclareMandate { content: OrderMandateContent },
    /// Read the tenant's active spending mandate.
    GetMandate,
    /// Customer (or staff) records ordering intent for a valid quote, idempotently.
    RecordIntent {
        quote: Digest,
        idempotency_key: String,
        delivery: DeliveryDetails,
        evidence_level: EvidenceLevel,
    },
    /// Confirm a recorded order intent (autonomously under mandate via gateway, or directly as staff via CLI).
    Confirm { order: Digest },
    /// Cancel an order before production begins (or by staff while on hold).
    Cancel { order: Digest, reason: String },
    /// Read one order's full status, price, lead time, fulfillment history and tracking.
    Get { order: Digest },
    /// List orders in this tenant with optional part, status, and change cursor filters.
    List {
        part: Option<PartId>,
        status: Option<OrderStatus>,
        cursor: Option<String>,
    },
    /// Staff advances a confirmed order through shop production milestones.
    Advance {
        order: Digest,
        status: OrderStatus,
        note: Option<String>,
        job: Option<JobId>,
        release_result: Option<Digest>,
        carrier: Option<String>,
        tracking_number: Option<String>,
        evidence_artifacts: Vec<Digest>,
        action_required: Option<String>,
    },
    /// Staff reads the shop's live production queue and committed backlog by profile.
    ShopQueue,
    /// Staff reads the auto-drafted CAM job brief and `lightspeed-job-draft-1`
    /// artifact prepared for a confirmed order.
    JobDraft {
        order: Digest,
        customer: Option<TenantId>,
    },
    /// Customer or agent records a structured human handoff / escalation request.
    RequestHandoff { content: HandoffContent },
    /// List recorded handoffs in this tenant.
    ListHandoffs { open_only: bool },
    /// Staff records resolution of a human handoff.
    ResolveHandoff { handoff: Digest, resolution: String },
}

impl OrderCommand {
    pub fn kind(&self) -> &'static str {
        match self {
            Self::DeclareMandate { .. } => "order.declare_mandate",
            Self::GetMandate => "order.mandate",
            Self::RecordIntent { .. } => "order.intent",
            Self::Confirm { .. } => "order.confirm",
            Self::Cancel { .. } => "order.cancel",
            Self::Get { .. } => "order.get",
            Self::List { .. } => "order.list",
            Self::Advance { .. } => "order.advance",
            Self::ShopQueue => "order.queue",
            Self::JobDraft { .. } => "order.job_draft",
            Self::RequestHandoff { .. } => "handoff.request",
            Self::ListHandoffs { .. } => "handoff.list",
            Self::ResolveHandoff { .. } => "handoff.resolve",
        }
    }

    pub fn is_read_only(&self) -> bool {
        matches!(
            self,
            Self::GetMandate
                | Self::Get { .. }
                | Self::List { .. }
                | Self::ShopQueue
                | Self::JobDraft { .. }
                | Self::ListHandoffs { .. }
        )
    }

    pub fn reads_shop(&self) -> bool {
        matches!(self, Self::RecordIntent { .. } | Self::Confirm { .. })
    }
}

/// Replayable per-tenant state for orders, mandates, shop queue and handoffs.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OrderState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mandate: Option<OrderMandateRecord>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub orders: BTreeMap<Digest, OrderRecord>,
    /// Deterministic index from `idempotency_key` to `order` digest.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub idempotency_keys: BTreeMap<String, Digest>,
    /// Active and historical production queue entries (populated in the shop tenant).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub shop_queue: BTreeMap<TenantId, BTreeMap<Digest, ShopQueueEntry>>,
    /// Immutable queue records committed with customer confirmation.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub queue_intents: BTreeMap<Digest, ShopQueueEntry>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub handoffs: BTreeMap<Digest, HandoffRecord>,
}

impl OrderState {
    pub fn is_empty(&self) -> bool {
        self.mandate.is_none()
            && self.orders.is_empty()
            && self.idempotency_keys.is_empty()
            && self.shop_queue.is_empty()
            && self.queue_intents.is_empty()
            && self.handoffs.is_empty()
    }

    /// Total committed machining load (in micro-minutes) currently occupying `profile_name`.
    pub fn active_queue_micro_minutes(&self, profile_name: &str) -> u64 {
        self.queue_entries()
            .filter(|entry| entry.profile_name == profile_name && entry.status.occupies_queue())
            .fold(0_u64, |acc, entry| {
                acc.saturating_add(entry.machining_micro_minutes_total)
            })
    }

    /// Active queue load summed by machine profile name (in micro-minutes).
    pub fn active_queue_by_profile(&self) -> BTreeMap<String, u64> {
        let mut by_profile = BTreeMap::new();
        for entry in self.queue_entries() {
            if entry.status.occupies_queue() {
                let slot = by_profile
                    .entry(entry.profile_name.clone())
                    .or_insert(0_u64);
                *slot = slot.saturating_add(entry.machining_micro_minutes_total);
            }
        }
        by_profile
    }

    pub fn queue_entries(&self) -> impl Iterator<Item = &ShopQueueEntry> {
        self.shop_queue.values().flat_map(BTreeMap::values)
    }

    pub fn queue_entry(&self, customer: &TenantId, order: &Digest) -> Option<&ShopQueueEntry> {
        self.shop_queue.get(customer)?.get(order)
    }

    fn queue_customer(&self, order: &Digest) -> Result<&TenantId> {
        let mut matches = self
            .shop_queue
            .iter()
            .filter(|(_, orders)| orders.contains_key(order));
        let (customer, _) = matches
            .next()
            .ok_or_else(|| Error::not_found("shop queue entry", order))?;
        if matches.next().is_some() {
            return Err(Error::invalid(
                "shop queue",
                format!("order {order} requires a customer tenant"),
            ));
        }
        Ok(customer)
    }

    pub fn check_limits(event: &OrderEvent) -> Result<()> {
        match event {
            OrderEvent::MandateDeclared { content, .. } => content.validate(),
            OrderEvent::IntentRecorded { content, .. } => content.validate(),
            OrderEvent::OrderConfirmed { .. } | OrderEvent::ShopQueueUpdated { .. } => Ok(()),
            OrderEvent::OrderCancelled { reason, .. } => statement("cancellation reason", reason),
            OrderEvent::FulfillmentAdvanced {
                note,
                carrier,
                tracking_number,
                evidence_artifacts,
                action_required,
                ..
            } => {
                if let Some(note) = note {
                    statement("fulfillment note", note)?;
                }
                if let Some(carrier) = carrier {
                    check_text("carrier", carrier, MAX_FIELD_LEN)?;
                }
                if let Some(tracking) = tracking_number {
                    check_text("tracking_number", tracking, MAX_TRACKING_LEN)?;
                }
                if evidence_artifacts.len() > MAX_EVIDENCE_ARTIFACTS {
                    return Err(Error::invalid(
                        "evidence_artifacts",
                        format!("at most {MAX_EVIDENCE_ARTIFACTS} artifacts per milestone"),
                    ));
                }
                if let Some(action) = action_required {
                    statement("action_required", action)?;
                }
                Ok(())
            }
            OrderEvent::ShopQueueAdded { entry } => nonblank("profile name", &entry.profile_name),
            OrderEvent::HandoffRequested { content, .. } => content.validate(),
            OrderEvent::HandoffResolved { resolution, .. } => {
                statement("handoff resolution", resolution)
            }
        }
    }

    pub fn check(
        &self,
        event: &OrderEvent,
        quotes: &BTreeMap<Digest, crate::shop::QuoteContent>,
    ) -> Result<()> {
        match event {
            OrderEvent::MandateDeclared { mandate, content } => {
                content.validate()?;
                if &content.id()? != mandate {
                    return Err(Error::invalid(
                        "order mandate",
                        "its identifier is not the hash of its contents",
                    ));
                }
            }
            OrderEvent::IntentRecorded { order, content } => {
                content.validate()?;
                if &content.id()? != order {
                    return Err(Error::invalid(
                        "order",
                        "its identifier is not the hash of its contents",
                    ));
                }
                if self.orders.contains_key(order) {
                    return Err(Error::invalid(
                        "order",
                        format!("order {order} is already recorded"),
                    ));
                }
                if let Some(existing) = self.idempotency_keys.get(&content.idempotency_key) {
                    return Err(Error::invalid(
                        "idempotency_key",
                        format!(
                            "idempotency_key {:?} is already bound to order {existing}",
                            content.idempotency_key
                        ),
                    ));
                }
                if !quotes.contains_key(&content.quote) {
                    return Err(Error::not_found("quote", &content.quote));
                }
            }
            OrderEvent::OrderConfirmed { order, .. } => {
                let record = self
                    .orders
                    .get(order)
                    .ok_or_else(|| Error::not_found("order", order))?;
                if record.status != OrderStatus::IntentRecorded {
                    return Err(Error::invalid(
                        "order",
                        format!(
                            "order {order} is {}, not intent_recorded",
                            record.status.as_str()
                        ),
                    ));
                }
            }
            OrderEvent::OrderCancelled { order, reason } => {
                statement("cancellation reason", reason)?;
                let record = self
                    .orders
                    .get(order)
                    .ok_or_else(|| Error::not_found("order", order))?;
                if matches!(
                    record.status,
                    OrderStatus::Dispatched | OrderStatus::Delivered | OrderStatus::Cancelled
                ) {
                    return Err(Error::invalid(
                        "order",
                        format!(
                            "order {order} is {} and cannot be cancelled",
                            record.status.as_str()
                        ),
                    ));
                }
            }
            OrderEvent::FulfillmentAdvanced { order, status, .. } => {
                let record = self
                    .orders
                    .get(order)
                    .ok_or_else(|| Error::not_found("order", order))?;
                if !record.status.can_advance_to(*status) {
                    return Err(Error::invalid(
                        "order status",
                        format!(
                            "order {order} cannot transition from {} to {}",
                            record.status.as_str(),
                            status.as_str()
                        ),
                    ));
                }
            }
            OrderEvent::ShopQueueAdded { entry } => {
                nonblank("profile name", &entry.profile_name)?;
                if self.queue_entry(&entry.customer, &entry.order).is_some() {
                    return Err(Error::invalid(
                        "shop queue",
                        format!("order {} is already queued", entry.order),
                    ));
                }
            }
            OrderEvent::ShopQueueUpdated {
                order, customer, ..
            } => {
                let customer = match customer.as_ref() {
                    Some(customer) => customer,
                    None => self.queue_customer(order)?,
                };
                if self.queue_entry(customer, order).is_none() {
                    return Err(Error::not_found("shop queue entry", order));
                }
            }
            OrderEvent::HandoffRequested { handoff, content } => {
                content.validate()?;
                if &content.id()? != handoff {
                    return Err(Error::invalid(
                        "handoff",
                        "its identifier is not the hash of its contents",
                    ));
                }
                if self.handoffs.contains_key(handoff) {
                    return Err(Error::invalid(
                        "handoff",
                        format!("handoff {handoff} is already recorded"),
                    ));
                }
            }
            OrderEvent::HandoffResolved {
                handoff,
                resolution,
            } => {
                statement("handoff resolution", resolution)?;
                let record = self
                    .handoffs
                    .get(handoff)
                    .ok_or_else(|| Error::not_found("handoff", handoff))?;
                if record.resolved_by.is_some() {
                    return Err(Error::invalid(
                        "handoff",
                        format!("handoff {handoff} is already resolved"),
                    ));
                }
            }
        }
        Ok(())
    }

    pub fn apply(
        &mut self,
        event: &OrderEvent,
        actor: &ActorId,
        at_ms: u64,
        seq: u64,
    ) -> Result<()> {
        match event {
            OrderEvent::MandateDeclared { mandate, content } => {
                self.mandate = Some(OrderMandateRecord {
                    mandate: mandate.clone(),
                    content: content.clone(),
                    declared_by: actor.clone(),
                    declared_at_ms: at_ms,
                });
            }
            OrderEvent::IntentRecorded { order, content } => {
                self.idempotency_keys
                    .insert(content.idempotency_key.clone(), order.clone());
                self.orders.insert(
                    order.clone(),
                    OrderRecord {
                        order: order.clone(),
                        content: content.as_ref().clone(),
                        status: OrderStatus::IntentRecorded,
                        created_by: actor.clone(),
                        created_at_ms: at_ms,
                        updated_at_ms: at_ms,
                        updated_seq: seq,
                        confirmation: None,
                        cancellation_reason: None,
                        cancelled_by: None,
                        fulfillment: Vec::new(),
                    },
                );
            }
            OrderEvent::OrderConfirmed {
                order,
                via_mandate,
                committed_ship_at_ms,
                lead_time,
                queue_entry,
            } => {
                if let Some(record) = self.orders.get_mut(order) {
                    record.status = OrderStatus::Confirmed;
                    record.updated_at_ms = at_ms;
                    record.updated_seq = seq;
                    record.confirmation = Some(OrderConfirmation {
                        confirmed_by: actor.clone(),
                        confirmed_at_ms: at_ms,
                        via_mandate: via_mandate.clone(),
                        committed_ship_at_ms: *committed_ship_at_ms,
                        lead_time: lead_time.clone(),
                    });
                }
                if let Some(entry) = queue_entry {
                    self.queue_intents
                        .insert(order.clone(), entry.as_ref().clone());
                }
            }
            OrderEvent::OrderCancelled { order, reason } => {
                if let Some(record) = self.orders.get_mut(order) {
                    record.status = OrderStatus::Cancelled;
                    record.updated_at_ms = at_ms;
                    record.updated_seq = seq;
                    record.cancellation_reason = Some(reason.clone());
                    record.cancelled_by = Some(actor.clone());
                }
            }
            OrderEvent::FulfillmentAdvanced {
                order,
                status,
                note,
                job,
                release_result,
                carrier,
                tracking_number,
                evidence_artifacts,
                action_required,
            } => {
                if let Some(record) = self.orders.get_mut(order) {
                    record.status = *status;
                    record.updated_at_ms = at_ms;
                    record.updated_seq = seq;
                    record.fulfillment.push(FulfillmentUpdate {
                        status: *status,
                        by: actor.clone(),
                        at_ms,
                        note: note.clone(),
                        job: job.clone(),
                        release_result: release_result.clone(),
                        carrier: carrier.clone(),
                        tracking_number: tracking_number.clone(),
                        evidence_artifacts: evidence_artifacts.clone(),
                        action_required: action_required.clone(),
                    });
                }
            }
            OrderEvent::ShopQueueAdded { entry } => {
                self.shop_queue
                    .entry(entry.customer.clone())
                    .or_default()
                    .insert(entry.order.clone(), entry.clone());
            }
            OrderEvent::ShopQueueUpdated {
                order,
                status,
                customer,
                updated_at_ms,
            } => {
                let customer = match customer {
                    Some(customer) => customer.clone(),
                    None => self.queue_customer(order)?.clone(),
                };
                if let Some(entry) = self
                    .shop_queue
                    .get_mut(&customer)
                    .and_then(|queue| queue.get_mut(order))
                {
                    entry.status = *status;
                    entry.updated_at_ms = updated_at_ms.unwrap_or(at_ms);
                }
            }
            OrderEvent::HandoffRequested { handoff, content } => {
                self.handoffs.insert(
                    handoff.clone(),
                    HandoffRecord {
                        handoff: handoff.clone(),
                        content: content.clone(),
                        created_by: actor.clone(),
                        created_at_ms: at_ms,
                        resolved_by: None,
                        resolved_at_ms: None,
                        resolution: None,
                    },
                );
            }
            OrderEvent::HandoffResolved {
                handoff,
                resolution,
            } => {
                if let Some(record) = self.handoffs.get_mut(handoff) {
                    record.resolved_by = Some(actor.clone());
                    record.resolved_at_ms = Some(at_ms);
                    record.resolution = Some(resolution.clone());
                }
            }
        }
        Ok(())
    }
}
