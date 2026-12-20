use serde_json::json;

use super::shop_commands::quote_status;
use super::{Context, Hub, Plan, Role};
use crate::error::{Error, Result};
use crate::event::EventKind;
use crate::ids::{Digest, TenantId};
use crate::order::{
    evaluate_mandate, validate_idempotency_key, OrderCommand, OrderEvent, OrderIntentContent,
    OrderRecord, OrderStatus, ShopQueueEntry,
};
use crate::result::ToolResult;
use crate::state::{statement, TenantState};

type ShopRef<'a> = Option<(&'a TenantId, &'a TenantState)>;

fn refused(summary: impl Into<String>, hint: &str) -> Plan {
    Plan::new(ToolResult::refusal(summary, hint))
}

fn format_nzd(ex_gst_cents: i64, incl_gst_cents: i64) -> String {
    let fmt = |c: i64| {
        let sign = if c < 0 { "-" } else { "" };
        let abs = c.unsigned_abs();
        format!("{sign}${}.{:02}", abs / 100, abs % 100)
    };
    format!(
        "{} ex GST ({} incl GST)",
        fmt(ex_gst_cents),
        fmt(incl_gst_cents)
    )
}

fn order_summary_json(record: &OrderRecord) -> Result<serde_json::Value> {
    let latest = record.fulfillment.last();
    Ok(json!({
        "order": record.order,
        "idempotency_key": record.content.idempotency_key,
        "quote": record.content.quote,
        "part": record.content.part,
        "revision": record.content.revision,
        "profile_name": record.content.profile_name,
        "material": record.content.material,
        "quantity": record.content.quantity,
        "status": record.status,
        "evidence_level": record.content.evidence_level,
        "price": record.content.price,
        "lead_time": record.content.lead_time,
        "created_at_ms": record.created_at_ms,
        "updated_at_ms": record.updated_at_ms,
        "confirmed_at_ms": record.confirmation.as_ref().map(|c| c.confirmed_at_ms),
        "committed_ship_at_ms": record.confirmation.as_ref().and_then(|c| c.committed_ship_at_ms),
        "tracking": latest.and_then(|u| u.tracking_number.as_ref().map(|t| json!({
            "carrier": u.carrier,
            "tracking_number": t,
            "at_ms": u.at_ms,
        }))),
        "action_required": latest.and_then(|u| u.action_required.as_deref()),
    }))
}

fn order_detail_result(summary: String, record: &OrderRecord) -> Result<ToolResult> {
    let mut result = ToolResult::success(summary)
        .meta("order", record.order.as_str())
        .meta("status", record.status.as_str())
        .meta("updated_at_ms", record.updated_at_ms)
        .meta("record", serde_json::to_value(record)?);
    if record.status == OrderStatus::OnHold {
        if let Some(action) = record
            .fulfillment
            .last()
            .and_then(|u| u.action_required.as_deref())
        {
            result.findings.push(format!("Order is on hold: {action}"));
            result = result.next(
                "Review the shop hold note, call handoff.request if clarification is needed, or cancel with order.cancel.",
            );
        }
    }
    Ok(result)
}

/// Optional shop-queue synchronization event to append to the shop tenant after
/// a customer order commits.
pub(super) enum ShopQueueSync {
    Add(ShopQueueEntry),
    Update { order: Digest, status: OrderStatus },
}

impl Hub {
    /// Executes an ordering command that may synchronize the shop's live
    /// production queue under dual tenant locks (`lock_pair`), keeping
    /// cross-tenant locking deadlock-free and atomic with quoting.
    pub(super) fn run_order_command(
        &self,
        context: &Context,
        command: OrderCommand,
        via_gateway: bool,
    ) -> Result<ToolResult> {
        let syncs_shop = matches!(
            command,
            OrderCommand::Confirm { .. }
                | OrderCommand::Cancel { .. }
                | OrderCommand::Advance { .. }
        );
        if !syncs_shop || self.shop.is_none() {
            return self.run_planned(context, super::Command::Order(command), via_gateway);
        }
        let Some(shop) = self.shop.as_ref() else {
            return self.run_planned(context, super::Command::Order(command), via_gateway);
        };
        if shop == &context.tenant {
            return self.run_planned(context, super::Command::Order(command), via_gateway);
        }

        // Acquire both tenant file locks in deterministic lexicographical order.
        let (customer_lock, shop_lock) = self.lock_pair(&context.tenant, shop)?;
        let shop_snapshot = {
            let shop_slot = self.slot(shop)?;
            let mut cached = Self::lock(&shop_slot)?;
            self.loaded(&mut cached, shop)?.clone()
        };
        let at_ms = self.clock.now_ms();
        let customer_slot = self.slot(&context.tenant)?;
        let (result, queue_sync) = {
            let mut cached = Self::lock(&customer_slot)?;
            let state = self.loaded(&mut cached, &context.tenant)?;
            if via_gateway
                && context.role == Role::Staff
                && state.products.sourcing.is_approver(&context.actor)
            {
                return Ok(Self::gateway_approver_refusal(
                    &context.tenant,
                    &context.actor,
                ));
            }
            let (plan, queue_sync) = self.plan_order_with_sync(
                context,
                state,
                Some((shop, &shop_snapshot)),
                command,
                at_ms,
                via_gateway,
            )?;
            if plan.kinds.is_empty() {
                return Ok(plan.result);
            }
            let result = self.commit_plan(&mut cached, context, &customer_lock, at_ms, plan)?;
            (result, queue_sync)
        };
        // Synchronize the shop's non-IP production queue while still holding the shop lock.
        if let (Some(sync), Some(shop_writer)) = (queue_sync, shop_lock.as_ref()) {
            let shop_slot = self.slot(shop)?;
            let mut cached = Self::lock(&shop_slot)?;
            let shop_state = self.loaded(&mut cached, shop)?;
            let event = match sync {
                ShopQueueSync::Add(entry) => {
                    if shop_state.orders.shop_queue.contains_key(&entry.order) {
                        None
                    } else {
                        Some(EventKind::Order {
                            record: OrderEvent::ShopQueueAdded { entry },
                        })
                    }
                }
                ShopQueueSync::Update { order, status } => {
                    if shop_state.orders.shop_queue.contains_key(&order) {
                        Some(EventKind::Order {
                            record: OrderEvent::ShopQueueUpdated { order, status },
                        })
                    } else {
                        None
                    }
                }
            };
            if let Some(kind) = event {
                let shop_ctx = Context {
                    tenant: shop.clone(),
                    actor: context.actor.clone(),
                    role: Role::Staff,
                    run: None,
                };
                let shop_plan = Plan::new(ToolResult::success("")).event(kind);
                let _ = self.commit_plan(&mut cached, &shop_ctx, shop_writer, at_ms, shop_plan)?;
            }
        }
        Ok(result)
    }

    pub(super) fn plan_order(
        &self,
        context: &Context,
        state: &TenantState,
        shop: ShopRef<'_>,
        command: OrderCommand,
        now_ms: u64,
        via_gateway: bool,
    ) -> Result<Plan> {
        let (mut plan, queue_sync) =
            self.plan_order_with_sync(context, state, shop, command, now_ms, via_gateway)?;
        // When the shop is the same tenant (single-tenant setup), record queue sync inline.
        if let Some(sync) = queue_sync {
            if shop.is_some_and(|(shop_id, _)| shop_id == &context.tenant) {
                match sync {
                    ShopQueueSync::Add(entry) => {
                        if !state.orders.shop_queue.contains_key(&entry.order) {
                            plan = plan.event(EventKind::Order {
                                record: OrderEvent::ShopQueueAdded { entry },
                            });
                        }
                    }
                    ShopQueueSync::Update { order, status } => {
                        if state.orders.shop_queue.contains_key(&order) {
                            plan = plan.event(EventKind::Order {
                                record: OrderEvent::ShopQueueUpdated { order, status },
                            });
                        }
                    }
                }
            }
        }
        Ok(plan)
    }

    fn plan_order_with_sync(
        &self,
        context: &Context,
        state: &TenantState,
        shop: ShopRef<'_>,
        command: OrderCommand,
        now_ms: u64,
        via_gateway: bool,
    ) -> Result<(Plan, Option<ShopQueueSync>)> {
        match command {
            OrderCommand::DeclareMandate { content } => {
                if context.role != Role::Staff || via_gateway {
                    return Ok((
                        refused(
                            "Declaring a spending mandate is restricted to authorised staff on the hub.",
                            "Ask an authorised staff member to declare the mandate with lsh order declare-mandate.",
                        ),
                        None,
                    ));
                }
                content.validate()?;
                let mandate = content.id()?;
                let summary = if content.active && content.max_order_ex_gst_cents > 0 {
                    format!(
                        "Declared spending mandate {mandate}: autonomous confirmation up to {} cents ex GST.",
                        content.max_order_ex_gst_cents
                    )
                } else {
                    format!(
                        "Declared spending mandate {mandate}: manual person confirmation required for every order."
                    )
                };
                let plan = Plan::new(
                    ToolResult::success(summary)
                        .meta("mandate", mandate.as_str())
                        .meta("record", serde_json::to_value(&content)?),
                )
                .event(EventKind::Order {
                    record: OrderEvent::MandateDeclared { mandate, content },
                });
                Ok((plan, None))
            }
            OrderCommand::GetMandate => {
                let result = match &state.orders.mandate {
                    Some(record) => {
                        let expired = record
                            .content
                            .expires_at_ms
                            .is_some_and(|exp| now_ms >= exp);
                        let active_now = record.content.active
                            && !expired
                            && record.content.max_order_ex_gst_cents > 0;
                        let summary = if active_now {
                            format!(
                                "Active spending mandate {} allows autonomous confirmation up to {} cents ex GST.",
                                record.mandate.short(),
                                record.content.max_order_ex_gst_cents
                            )
                        } else {
                            "Manual confirmation required: autonomous confirmation is disabled, expired, or set to 0 cents ex GST.".to_owned()
                        };
                        ToolResult::success(summary)
                            .meta("autonomous_enabled", active_now)
                            .meta("expired", expired)
                            .meta("mandate", record.mandate.as_str())
                            .meta("record", serde_json::to_value(record)?)
                    }
                    None => ToolResult::success(
                        "No spending mandate is declared for this tenant (default limit: 0 cents ex GST; manual person confirmation required for every order).",
                    )
                    .meta("autonomous_enabled", false)
                    .meta("expired", false)
                    .meta("max_order_ex_gst_cents", 0_u64),
                };
                Ok((Plan::new(result), None))
            }
            OrderCommand::RecordIntent {
                quote,
                idempotency_key,
                delivery,
                evidence_level,
            } => {
                validate_idempotency_key(&idempotency_key)?;
                delivery.validate()?;
                // Idempotent retry check first!
                if let Some(existing_id) = state.orders.idempotency_keys.get(&idempotency_key) {
                    if let Some(existing) = state.orders.orders.get(existing_id) {
                        if existing.content.quote == quote
                            && existing.content.delivery == delivery
                            && existing.content.evidence_level == evidence_level
                        {
                            let eval = evaluate_mandate(
                                state.orders.mandate.as_ref(),
                                &context.actor,
                                existing.content.price.total.ex_gst_cents,
                                existing.content.quantity,
                                &existing.content.material,
                                existing.content.evidence_level,
                                now_ms,
                            );
                            let mut result = order_detail_result(
                                format!(
                                    "Idempotent replay: order {} already recorded for key {:?} (status: {}).",
                                    existing.order,
                                    idempotency_key,
                                    existing.status.as_str()
                                ),
                                existing,
                            )?
                            .meta("idempotent_replay", true)
                            .meta("mandate_evaluation", serde_json::to_value(&eval)?);
                            if existing.status == OrderStatus::IntentRecorded {
                                if eval.covered {
                                    result = result.next(
                                        "Covered by active spending mandate. Run order.confirm to place this order.",
                                    );
                                } else {
                                    result = result.next(
                                        "Not covered by an autonomous spending mandate. Run handoff.request to ask an authorised person to confirm this order.",
                                    );
                                }
                            }
                            return Ok((Plan::new(result), None));
                        }
                        return Ok((
                            refused(
                                format!(
                                    "Idempotency key {idempotency_key:?} is already bound to order {existing_id} with different quote, delivery or evidence details."
                                ),
                                "Use a new unique idempotency key for a different order, or call order.get to inspect the existing order.",
                            ),
                            None,
                        ));
                    }
                }
                let Some(quote_content) = state.quotes.get(&quote) else {
                    return Err(Error::not_found("quote", &quote));
                };
                let status = quote_status(state, shop, quote_content, now_ms)?;
                if status != "valid" {
                    return Ok((
                        refused(
                            format!("Quote {quote} is {status} and cannot be ordered."),
                            "Run quote.request on the part's latest checked revision to obtain a fresh valid quote.",
                        ),
                        None,
                    ));
                }
                let revision = state
                    .revisions
                    .get(&quote_content.revision)
                    .ok_or_else(|| Error::not_found("revision", &quote_content.revision))?;
                let material = revision
                    .material
                    .clone()
                    .ok_or_else(|| Error::invalid("revision", "it does not declare a material"))?;
                let content = OrderIntentContent {
                    idempotency_key,
                    quote: quote.clone(),
                    part: revision.part.clone(),
                    revision: quote_content.revision.clone(),
                    shop: quote_content.shop.clone(),
                    profile_name: quote_content.profile_name.clone(),
                    material: material.clone(),
                    quantity: quote_content.price.quantity,
                    price: quote_content.price.clone(),
                    lead_time: quote_content.lead_time.clone(),
                    delivery,
                    evidence_level,
                };
                content.validate()?;
                let order = content.id()?;
                let eval = evaluate_mandate(
                    state.orders.mandate.as_ref(),
                    &context.actor,
                    content.price.total.ex_gst_cents,
                    content.quantity,
                    &material,
                    evidence_level,
                    now_ms,
                );
                let price_text = format_nzd(
                    content.price.total.ex_gst_cents,
                    content.price.total.incl_gst_cents,
                );
                let lead_text = content.lead_time.as_ref().map_or_else(
                    || "lead time not declared".to_owned(),
                    |lt| format!("{} business day(s)", lt.total_business_days),
                );
                let mut result = ToolResult::success(format!(
                    "Recorded order intent {order} for quote {quote}: {price_text}, {lead_text}."
                ))
                .meta("order", order.as_str())
                .meta("status", OrderStatus::IntentRecorded.as_str())
                .meta("idempotent_replay", false)
                .meta("mandate_evaluation", serde_json::to_value(&eval)?)
                .meta("record", serde_json::to_value(&content)?);
                if eval.covered {
                    result = result.next(
                        "Covered by active spending mandate. Run order.confirm to place this order.",
                    );
                } else {
                    result.findings.extend(eval.reasons.clone());
                    result = result.next(
                        "Manual confirmation required. Run handoff.request so an authorised person can review and confirm this order.",
                    );
                }
                let plan = Plan::new(result).event(EventKind::Order {
                    record: OrderEvent::IntentRecorded {
                        order,
                        content: Box::new(content),
                    },
                });
                Ok((plan, None))
            }
            OrderCommand::Confirm { order } => {
                let record = state
                    .orders
                    .orders
                    .get(&order)
                    .ok_or_else(|| Error::not_found("order", &order))?;
                // Idempotent confirmation: if already confirmed (or beyond), return existing record.
                if record.status == OrderStatus::Confirmed {
                    let result = order_detail_result(
                        format!("Order {order} is already confirmed."),
                        record,
                    )?
                    .meta("idempotent_replay", true);
                    return Ok((Plan::new(result), None));
                }
                if record.status != OrderStatus::IntentRecorded {
                    return Ok((
                        refused(
                            format!(
                                "Order {order} is in status {} and cannot be confirmed.",
                                record.status.as_str()
                            ),
                            "Run order.get to inspect the current status of this order.",
                        ),
                        None,
                    ));
                }
                let Some(quote_content) = state.quotes.get(&record.content.quote) else {
                    return Err(Error::not_found("quote", &record.content.quote));
                };
                let qstatus = quote_status(state, shop, quote_content, now_ms)?;
                if qstatus != "valid" {
                    return Ok((
                        refused(
                            format!(
                                "Cannot confirm order {order}: bound quote {} is now {qstatus}.",
                                record.content.quote
                            ),
                            "Run quote.request on the latest revision and submit a new order.intent.",
                        ),
                        None,
                    ));
                }
                // Through the gateway (or as a customer), autonomous confirmation MUST be covered by a valid mandate.
                let via_mandate = if via_gateway || context.role != Role::Staff {
                    let eval = evaluate_mandate(
                        state.orders.mandate.as_ref(),
                        &context.actor,
                        record.content.price.total.ex_gst_cents,
                        record.content.quantity,
                        &record.content.material,
                        record.content.evidence_level,
                        now_ms,
                    );
                    if !eval.covered {
                        let mut refusal = ToolResult::refusal(
                            format!(
                                "Order {order} cannot be confirmed autonomously without a covering spending mandate."
                            ),
                            "Run handoff.request so an authorised person can review and confirm this order, or check mandate.get.",
                        )
                        .meta("order", order.as_str())
                        .meta("mandate_evaluation", serde_json::to_value(&eval)?);
                        refusal.findings = eval.reasons;
                        return Ok((Plan::new(refusal), None));
                    }
                    eval.mandate
                } else {
                    // Direct named-person confirmation via `lsh order confirm`.
                    None
                };
                let committed_ship_at_ms = record
                    .content
                    .lead_time
                    .as_ref()
                    .map(|lt| lt.estimated_ship_at_ms);
                let price_text = format_nzd(
                    record.content.price.total.ex_gst_cents,
                    record.content.price.total.incl_gst_cents,
                );
                let result = ToolResult::success(format!(
                    "Confirmed order {order}: {price_text}, queued for {}.",
                    record.content.profile_name
                ))
                .meta("order", order.as_str())
                .meta("status", OrderStatus::Confirmed.as_str())
                .meta("idempotent_replay", false)
                .meta("via_mandate", via_mandate.as_ref().map(Digest::as_str))
                .meta("committed_ship_at_ms", committed_ship_at_ms)
                .meta("price", serde_json::to_value(&record.content.price)?)
                .meta(
                    "lead_time",
                    serde_json::to_value(&record.content.lead_time)?,
                )
                .next("Run order.get to track production milestones and dispatch tracking.");
                let queue_entry = ShopQueueEntry {
                    order: order.clone(),
                    customer: context.tenant.clone(),
                    profile_name: record.content.profile_name.clone(),
                    service_tier: record.service_tier(),
                    machining_micro_minutes_total: record.total_machining_micro_minutes(),
                    promised_ship_at_ms: committed_ship_at_ms,
                    status: OrderStatus::Confirmed,
                    queued_at_ms: now_ms,
                    updated_at_ms: now_ms,
                };
                let plan = Plan::new(result).event(EventKind::Order {
                    record: OrderEvent::OrderConfirmed {
                        order,
                        via_mandate,
                        committed_ship_at_ms,
                    },
                });
                Ok((plan, Some(ShopQueueSync::Add(queue_entry))))
            }
            OrderCommand::Cancel { order, reason } => {
                statement("cancellation reason", &reason)?;
                let record = state
                    .orders
                    .orders
                    .get(&order)
                    .ok_or_else(|| Error::not_found("order", &order))?;
                if record.status == OrderStatus::Cancelled {
                    let result = order_detail_result(
                        format!("Order {order} is already cancelled."),
                        record,
                    )?
                    .meta("idempotent_replay", true);
                    return Ok((Plan::new(result), None));
                }
                if (via_gateway || context.role != Role::Staff)
                    && !record.status.customer_cancellable()
                {
                    return Ok((
                        refused(
                            format!(
                                "Order {order} is already in status {} and cannot be cancelled by a customer.",
                                record.status.as_str()
                            ),
                            "Run handoff.request to ask shop staff about stopping or changing an order in production.",
                        ),
                        None,
                    ));
                }
                if matches!(
                    record.status,
                    OrderStatus::Dispatched | OrderStatus::Delivered
                ) {
                    return Ok((
                        refused(
                            format!(
                                "Order {order} is {} and cannot be cancelled.",
                                record.status.as_str()
                            ),
                            "Run order.get to inspect shipment details.",
                        ),
                        None,
                    ));
                }
                let result = ToolResult::success(format!("Cancelled order {order}."))
                    .meta("order", order.as_str())
                    .meta("status", OrderStatus::Cancelled.as_str())
                    .meta("reason", reason.as_str());
                let sync = record
                    .status
                    .occupies_queue()
                    .then(|| ShopQueueSync::Update {
                        order: order.clone(),
                        status: OrderStatus::Cancelled,
                    });
                let plan = Plan::new(result).event(EventKind::Order {
                    record: OrderEvent::OrderCancelled { order, reason },
                });
                Ok((plan, sync))
            }
            OrderCommand::Get { order } => {
                let record = state
                    .orders
                    .orders
                    .get(&order)
                    .ok_or_else(|| Error::not_found("order", &order))?;
                let price_text = format_nzd(
                    record.content.price.total.ex_gst_cents,
                    record.content.price.total.incl_gst_cents,
                );
                let result = order_detail_result(
                    format!(
                        "Order {order} is {}: {} x {} ({price_text}).",
                        record.status.as_str(),
                        record.content.quantity,
                        record.content.part
                    ),
                    record,
                )?;
                Ok((Plan::new(result), None))
            }
            OrderCommand::List {
                part,
                status,
                updated_after_ms,
            } => {
                let mut rows = Vec::new();
                for record in state.orders.orders.values() {
                    if let Some(p) = &part {
                        if &record.content.part != p {
                            continue;
                        }
                    }
                    if let Some(s) = status {
                        if record.status != s {
                            continue;
                        }
                    }
                    if let Some(cursor) = updated_after_ms {
                        if record.updated_at_ms <= cursor {
                            continue;
                        }
                    }
                    rows.push(order_summary_json(record)?);
                }
                let result = ToolResult::success(format!("Found {} order(s).", rows.len()))
                    .meta("orders", rows)
                    .meta("as_of_ms", now_ms);
                Ok((Plan::new(result), None))
            }
            OrderCommand::Advance {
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
                if context.role != Role::Staff || via_gateway {
                    return Ok((
                        refused(
                            "Advancing order fulfillment is staff-only on the hub.",
                            "Ask shop staff to update fulfillment with lsh order advance.",
                        ),
                        None,
                    ));
                }
                let record = state
                    .orders
                    .orders
                    .get(&order)
                    .ok_or_else(|| Error::not_found("order", &order))?;
                if !record.status.can_advance_to(status) {
                    return Ok((
                        refused(
                            format!(
                                "Order {order} cannot transition from {} to {}.",
                                record.status.as_str(),
                                status.as_str()
                            ),
                            "Check the order's current status with lsh order show before advancing.",
                        ),
                        None,
                    ));
                }
                for digest in &evidence_artifacts {
                    if !state.artifacts.contains_key(digest) {
                        return Err(Error::not_found("evidence artifact", digest));
                    }
                }
                let event = OrderEvent::FulfillmentAdvanced {
                    order: order.clone(),
                    status,
                    note,
                    job,
                    release_result,
                    carrier: carrier.clone(),
                    tracking_number: tracking_number.clone(),
                    evidence_artifacts,
                    action_required,
                };
                crate::order::OrderState::check_limits(&event)?;
                let mut result = ToolResult::success(format!(
                    "Advanced order {order} from {} to {}.",
                    record.status.as_str(),
                    status.as_str()
                ))
                .meta("order", order.as_str())
                .meta("previous_status", record.status.as_str())
                .meta("status", status.as_str());
                if let Some(tracking) = tracking_number {
                    result = result.meta("tracking_number", tracking);
                }
                if let Some(carrier) = carrier {
                    result = result.meta("carrier", carrier);
                }
                let sync = Some(ShopQueueSync::Update { order, status });
                let plan = Plan::new(result).event(EventKind::Order { record: event });
                Ok((plan, sync))
            }
            OrderCommand::ShopQueue => {
                if context.role != Role::Staff {
                    return Ok((
                        refused(
                            "Reading the shop production queue is staff-only.",
                            "Ask shop staff to inspect the queue.",
                        ),
                        None,
                    ));
                }
                let active_entries: Vec<&ShopQueueEntry> = state
                    .orders
                    .shop_queue
                    .values()
                    .filter(|e| e.status.occupies_queue())
                    .collect();
                let by_profile = state.orders.active_queue_by_profile();
                let result = ToolResult::success(format!(
                    "Shop queue has {} active order(s) across {} machine profile(s).",
                    active_entries.len(),
                    by_profile.len()
                ))
                .meta("active_count", active_entries.len())
                .meta(
                    "active_micro_minutes_by_profile",
                    serde_json::to_value(&by_profile)?,
                )
                .meta("entries", serde_json::to_value(&active_entries)?);
                Ok((Plan::new(result), None))
            }
            OrderCommand::RequestHandoff { content } => {
                content.validate()?;
                if let Some(part) = &content.part {
                    if !state.parts.contains_key(part) {
                        return Err(Error::not_found("part", part));
                    }
                }
                if let Some(rev) = &content.revision {
                    if !state.revisions.contains_key(rev) {
                        return Err(Error::not_found("revision", rev));
                    }
                }
                if let Some(quote) = &content.quote {
                    if !state.quotes.contains_key(quote) {
                        return Err(Error::not_found("quote", quote));
                    }
                }
                if let Some(order) = &content.order {
                    if !state.orders.orders.contains_key(order) {
                        return Err(Error::not_found("order", order));
                    }
                }
                let handoff = content.id()?;
                if let Some(existing) = state.orders.handoffs.get(&handoff) {
                    let result =
                        ToolResult::success(format!("Handoff {handoff} is already recorded."))
                            .meta("handoff", handoff.as_str())
                            .meta("idempotent_replay", true)
                            .meta("record", serde_json::to_value(existing)?);
                    return Ok((Plan::new(result), None));
                }
                let result = ToolResult::success(format!(
                    "Recorded human handoff request {handoff} (topic: {}).",
                    content.topic
                ))
                .meta("handoff", handoff.as_str())
                .meta("idempotent_replay", false)
                .meta("record", serde_json::to_value(&content)?)
                .next("Wait for an authorised person to respond, or check handoff.list for resolution.");
                let plan = Plan::new(result).event(EventKind::Order {
                    record: OrderEvent::HandoffRequested { handoff, content },
                });
                Ok((plan, None))
            }
            OrderCommand::ListHandoffs { open_only } => {
                let rows: Vec<_> = state
                    .orders
                    .handoffs
                    .values()
                    .filter(|h| !open_only || h.resolved_by.is_none())
                    .collect();
                let result = ToolResult::success(format!("Found {} handoff(s).", rows.len()))
                    .meta("handoffs", serde_json::to_value(&rows)?);
                Ok((Plan::new(result), None))
            }
            OrderCommand::ResolveHandoff {
                handoff,
                resolution,
            } => {
                if context.role != Role::Staff || via_gateway {
                    return Ok((
                        refused(
                            "Resolving a handoff is restricted to authorised staff on the hub.",
                            "Ask staff to resolve it with lsh order resolve-handoff.",
                        ),
                        None,
                    ));
                }
                statement("handoff resolution", &resolution)?;
                let record = state
                    .orders
                    .handoffs
                    .get(&handoff)
                    .ok_or_else(|| Error::not_found("handoff", &handoff))?;
                if record.resolved_by.is_some() {
                    return Ok((
                        refused(
                            format!("Handoff {handoff} is already resolved."),
                            "List open handoffs with lsh order handoffs --open-only.",
                        ),
                        None,
                    ));
                }
                let result = ToolResult::success(format!("Resolved handoff {handoff}."))
                    .meta("handoff", handoff.as_str())
                    .meta("resolution", resolution.as_str());
                let plan = Plan::new(result).event(EventKind::Order {
                    record: OrderEvent::HandoffResolved {
                        handoff,
                        resolution,
                    },
                });
                Ok((plan, None))
            }
        }
    }
}
