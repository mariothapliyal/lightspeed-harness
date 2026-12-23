//! Sourcing and cost: what a bought-in item must be, what suppliers offer,
//! and what a product revision costs.
//!
//! An offer records only what a listing states, with a stored capture of the
//! listing as its evidence. Code compares its attributes with the catalogue
//! item's. A cost never hides a missing or provisional price. See
//! `docs/19-product-development.md`.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::canonical;
use crate::error::{Error, Result};
use crate::ids::{ActorId, CatalogueId, Digest, ProductId};
use crate::product::{Decimal, Item, ProductState, Quantity, Route, Unit};
use crate::result::ToolResult;
use crate::shop::{round_ratio, QuoteContent, DAY_MS, MICRO};
use crate::state::{nonblank, TenantState, MAX_FIELD_LEN};

/// The currency every cost is reported in.
pub const BASE_CURRENCY: &str = "NZD";
/// Maximum number of attributes on a catalogue item or an offer.
pub const MAX_ATTRIBUTES: usize = 64;
/// Maximum number of build quantities in one cost roll-up.
pub const MAX_BUILD_QUANTITIES: usize = 16;
/// Maximum number of approvers a sourcing policy names.
pub const MAX_APPROVERS: usize = 256;
/// Maximum number of exchange rates a sourcing policy declares. Only the
/// two-decimal currencies other than the base may have one today.
pub const MAX_EXCHANGE_RATES: usize = 64;
/// Currencies with 100 minor units to the unit. A price's minor units are
/// converted as hundredths, so only these may have an exchange rate until
/// the minor-unit exponent of other currencies is recorded.
pub const TWO_DECIMAL_CURRENCIES: [&str; 10] = [
    "NZD", "AUD", "USD", "EUR", "GBP", "CAD", "SGD", "CNY", "HKD", "CHF",
];

/// Whether a price in `currency` counts hundredths.
pub(crate) fn two_decimal(currency: &str) -> bool {
    TWO_DECIMAL_CURRENCIES.contains(&currency)
}

/// One stated property: words, or a number that always carries its unit.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum AttrValue {
    Measure { value: Decimal, unit: String },
    Text { text: String },
}

impl AttrValue {
    fn validate(&self, key: &str) -> Result<()> {
        let empty = match self {
            Self::Measure { unit, .. } => unit.trim().is_empty(),
            Self::Text { text } => text.trim().is_empty(),
        };
        if empty {
            return Err(Error::invalid(
                "attribute",
                format!("{key} has an empty unit or text"),
            ));
        }
        Ok(())
    }

    /// Words compare without regard to case or spacing. Numbers compare
    /// exactly, in the same unit.
    fn matches(&self, stated: &Self) -> bool {
        let tidy = |text: &str| {
            text.split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .to_lowercase()
        };
        match (self, stated) {
            (Self::Text { text: a }, Self::Text { text: b }) => tidy(a) == tidy(b),
            (Self::Measure { value: a, unit: x }, Self::Measure { value: b, unit: y }) => {
                a == b && tidy(x) == tidy(y)
            }
            _ => false,
        }
    }
}

fn check_attributes(attributes: &BTreeMap<String, AttrValue>) -> Result<()> {
    if crate::rules::over(attributes.len(), MAX_ATTRIBUTES) {
        return Err(Error::invalid(
            "attributes",
            format!("more than {MAX_ATTRIBUTES} are given"),
        ));
    }
    for (key, value) in attributes {
        if key.trim().is_empty() {
            return Err(Error::invalid("attribute", "a name is empty"));
        }
        value.validate(key)?;
        let written = match value {
            AttrValue::Measure { unit, .. } => unit,
            AttrValue::Text { text } => text,
        };
        for (what, text) in [("attribute name", key), ("attribute value", written)] {
            if crate::rules::over(text.len(), MAX_FIELD_LEN) {
                return Err(Error::invalid(
                    what,
                    format!("exceeds maximum length of {MAX_FIELD_LEN} bytes"),
                ));
            }
        }
    }
    Ok(())
}

/// What a bought-in item must be. It says what is needed, not where to buy it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CatalogueItem {
    pub name: String,
    /// The kind of item, such as `screw` or `bearing`.
    pub class: String,
    /// A standard it is made to, such as `ISO 4762`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub standard: Option<String>,
    pub attributes: BTreeMap<String, AttrValue>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogueRecord {
    pub content: CatalogueItem,
    /// Chosen over an equivalent. Only an approver sets it.
    pub preferred: bool,
}

/// An exchange rate, as a claim with its source and date.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FxRate {
    pub nzd_per_unit: Decimal,
    pub source: String,
    pub as_of: String,
}

/// The tenant's declared rules for sourcing. Nothing here has a default.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourcingPolicy {
    /// How long a recorded offer may be used before it is stale.
    pub offer_validity_days: u32,
    pub gst_basis_points: u32,
    /// The people who may approve an alternate or mark an item preferred.
    pub approvers: BTreeSet<ActorId>,
    /// Rates for offers priced in another currency, by currency code.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub fx: BTreeMap<String, FxRate>,
}

impl SourcingPolicy {
    pub fn id(&self) -> Result<Digest> {
        canonical::digest(self)
    }

    fn validate(&self) -> Result<()> {
        if self.offer_validity_days == 0 {
            return Err(Error::invalid("offer validity", "it is zero days"));
        }
        if self.gst_basis_points > 10_000 {
            return Err(Error::invalid("GST rate", "it is more than 100%"));
        }
        if self.approvers.is_empty() {
            return Err(Error::invalid(
                "approvers",
                "name at least one person who may approve alternates",
            ));
        }
        if crate::rules::over(self.approvers.len(), MAX_APPROVERS) {
            return Err(Error::invalid(
                "approvers",
                format!(
                    "{} are named; a policy names at most {MAX_APPROVERS}",
                    self.approvers.len()
                ),
            ));
        }
        if crate::rules::over(self.fx.len(), MAX_EXCHANGE_RATES) {
            return Err(Error::invalid(
                "exchange rates",
                format!(
                    "{} are declared; a policy declares at most {MAX_EXCHANGE_RATES}",
                    self.fx.len()
                ),
            ));
        }
        for (currency, rate) in &self.fx {
            check_currency(currency)?;
            if !two_decimal(currency) {
                return Err(Error::invalid(
                    "exchange rate",
                    format!(
                        "{currency} is not a currency with 100 minor units to the unit that the cost roll-up can convert ({}); a price in it would be costed wrong",
                        TWO_DECIMAL_CURRENCIES.join(", ")
                    ),
                ));
            }
            if currency == BASE_CURRENCY || rate.nzd_per_unit.micro() == 0 {
                return Err(Error::invalid(
                    "exchange rate",
                    format!("{currency} needs a rate above zero and is not {BASE_CURRENCY}"),
                ));
            }
            nonblank("exchange rate source", &rate.source)?;
            nonblank("exchange rate date", &rate.as_of)?;
        }
        Ok(())
    }
}

fn check_currency(code: &str) -> Result<()> {
    if code.len() == 3 && code.bytes().all(|b| b.is_ascii_uppercase()) {
        Ok(())
    } else {
        Err(Error::invalid(
            "currency",
            format!("{code} is not a three-letter code such as NZD"),
        ))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Gst {
    Included,
    Excluded,
}

/// A price as the listing states it, in the smallest unit of its currency.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Price {
    pub minor_units: u64,
    pub currency: String,
    pub gst: Gst,
}

/// What the caller states about a listing. Anything the listing does not
/// state is left out, never filled in.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OfferSpec {
    pub item: Item,
    pub supplier: String,
    pub url: String,
    /// The price of one pack.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub price: Option<Price>,
    /// How much one pack holds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pack: Option<Quantity>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lead_time_days: Option<u32>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub attributes: BTreeMap<String, AttrValue>,
}

/// An offer with the capture of its listing. Its identifier is its hash, so a
/// changed link, price or attribute is a new offer and no approval carries over.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OfferContent {
    pub spec: OfferSpec,
    /// The stored copy of the listing as it was seen.
    pub capture: Digest,
}

impl OfferContent {
    pub fn id(&self) -> Result<Digest> {
        canonical::digest(self)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rejection {
    pub by: ActorId,
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OfferRecord {
    pub content: OfferContent,
    pub recorded_by: ActorId,
    pub recorded_at_ms: u64,
    /// Who approved it as an alternate.
    pub approved_by: Option<ActorId>,
    pub rejected: Option<Rejection>,
}

/// A provisional cost from a person or agent, with its reasoning.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Estimate {
    pub item: Item,
    /// The amount the cost is for, such as one item or 1000 mm.
    pub per: Quantity,
    pub cents_ex_gst: u64,
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EstimateRecord {
    pub content: Estimate,
    pub by: ActorId,
    pub at_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "sourcing", rename_all = "snake_case")]
pub enum SourcingEvent {
    CatalogueItemAdded {
        item: CatalogueId,
        content: CatalogueItem,
    },
    CataloguePreferenceSet {
        item: CatalogueId,
        preferred: bool,
    },
    PolicyDeclared {
        content: SourcingPolicy,
    },
    OfferRecorded {
        offer: Digest,
        content: OfferContent,
    },
    AlternateApproved {
        offer: Digest,
    },
    OfferRejected {
        offer: Digest,
        reason: String,
    },
    EstimateRecorded {
        content: Estimate,
    },
}

impl SourcingEvent {
    /// The stored file this record relies on.
    pub fn artifact(&self) -> Option<&Digest> {
        match self {
            Self::OfferRecorded { content, .. } => Some(&content.capture),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(tag = "kind", content = "arguments", rename_all = "snake_case")]
pub enum SourcingCommand {
    AddCatalogueItem {
        item: CatalogueId,
        content: CatalogueItem,
    },
    /// Marks or unmarks a catalogue item as preferred.
    Prefer {
        item: CatalogueId,
        preferred: bool,
    },
    DeclarePolicy {
        content: SourcingPolicy,
    },
    /// Records a supplier's listing together with a capture of it.
    RecordOffer {
        spec: OfferSpec,
        #[serde(serialize_with = "canonical::serialize_bytes_digest")]
        capture: Vec<u8>,
        capture_media_type: String,
    },
    /// A named approver accepts an offer that does not fully match.
    ApproveAlternate {
        offer: Digest,
    },
    RejectOffer {
        offer: Digest,
        reason: String,
    },
    /// Reads one offer with its attribute comparison and status.
    ShowOffer {
        offer: Digest,
    },
    /// Lists every offer recorded for an item.
    ListOffers {
        item: Item,
    },
    RecordEstimate {
        content: Estimate,
    },
    /// Costs a product revision at each build quantity.
    RollUp {
        revision: Digest,
        quantities: Vec<u32>,
    },
}

/// What a command may know besides the tenant's records.
pub struct Env<'a> {
    pub now_ms: u64,
    pub actor: &'a ActorId,
    /// The run this command is linked to, if any.
    pub run: Option<&'a crate::ids::RunId>,
    /// Quotes that are valid now, by identifier.
    pub valid_quotes: Vec<(&'a Digest, &'a QuoteContent)>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourcingState {
    pub catalogue: BTreeMap<CatalogueId, CatalogueRecord>,
    pub policy: Option<SourcingPolicy>,
    pub offers: BTreeMap<Digest, OfferRecord>,
    /// The latest estimate for each item.
    pub estimates: Vec<EstimateRecord>,
    /// The people with a registered signing key, copied from the tenant's
    /// keys whenever they change (decision 0004). Rebuilt by replay.
    #[serde(skip)]
    pub(crate) keyed: BTreeSet<ActorId>,
    /// Whether the tenant's people sign: from the first key registered on.
    #[serde(skip)]
    pub(crate) signing: bool,
}

/// Cents as a plain decimal number of dollars, such as `1500.00`, for files.
pub(crate) fn dollars(cents: u64) -> String {
    format!("{}.{:02}", cents / 100, cents % 100)
}

/// Cents as dollars for people to read, with thousands separators: `$1,500.00`.
/// An amount ex GST, with the amount incl GST at `basis_points` alongside:
/// "$10.00 ex GST ($11.50 incl GST)".
pub(crate) fn ex_incl_text(cents_ex_gst: u64, basis_points: u32) -> String {
    match amount(u128::from(cents_ex_gst), Gst::Excluded, basis_points) {
        Some(both) => format!(
            "{} ex GST ({} incl GST)",
            dollars_text(both.ex_gst_cents),
            dollars_text(both.incl_gst_cents)
        ),
        None => format!("{} ex GST", dollars_text(cents_ex_gst)),
    }
}

/// An amount ex GST, with GST at `basis_points` added.
pub(crate) fn incl_gst(cents_ex_gst: u64, basis_points: u32) -> Option<u64> {
    amount(u128::from(cents_ex_gst), Gst::Excluded, basis_points).map(|both| both.incl_gst_cents)
}

pub(crate) fn dollars_text(cents: u64) -> String {
    let plain = dollars(cents);
    let (whole, fraction) = plain.split_once('.').unwrap_or((plain.as_str(), "00"));
    let mut grouped = String::new();
    for (index, digit) in whole.chars().enumerate() {
        if index > 0 && (whole.len() - index) % 3 == 0 {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    format!("${grouped}.{fraction}")
}

/// An amount in NZD cents: ex GST first, with GST and incl GST alongside.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Amount {
    pub ex_gst_cents: u64,
    pub gst_cents: u64,
    pub incl_gst_cents: u64,
}

impl Amount {
    fn add(self, other: Self) -> Option<Self> {
        Some(Self {
            ex_gst_cents: self.ex_gst_cents.checked_add(other.ex_gst_cents)?,
            gst_cents: self.gst_cents.checked_add(other.gst_cents)?,
            incl_gst_cents: self.incl_gst_cents.checked_add(other.incl_gst_cents)?,
        })
    }
}

/// Splits an NZD amount into ex GST, GST and incl GST at `basis_points`.
fn amount(nzd_cents: u128, gst: Gst, basis_points: u32) -> Option<Amount> {
    let rate = u128::from(basis_points);
    let (ex, incl) = match gst {
        Gst::Included => (
            round_ratio(nzd_cents.checked_mul(10_000)?, 10_000 + rate)?,
            nzd_cents,
        ),
        Gst::Excluded => {
            let tax = round_ratio(nzd_cents.checked_mul(rate)?, 10_000)?;
            (nzd_cents, nzd_cents.checked_add(tax)?)
        }
    };
    Some(Amount {
        ex_gst_cents: u64::try_from(ex).ok()?,
        gst_cents: u64::try_from(incl.checked_sub(ex)?).ok()?,
        incl_gst_cents: u64::try_from(incl).ok()?,
    })
}

/// How one attribute of an offer compares with the catalogue item.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Match,
    Mismatch,
    NotStated,
}

/// What one flattened line costs at one build quantity.
pub(crate) struct LineCost {
    pub(crate) basis: &'static str,
    pub(crate) to_buy: Option<Amount>,
    pub(crate) consumed: Option<Amount>,
    pub(crate) stale: bool,
    pub(crate) supplier: Option<String>,
    pub(crate) lead_time_days: Option<u32>,
    pub(crate) detail: Value,
    pub(crate) missing: Option<String>,
    /// The offer or quote it was costed from.
    pub(crate) offer: Option<Digest>,
    pub(crate) quote: Option<Digest>,
}

impl LineCost {
    fn none(reason: String) -> Self {
        Self {
            basis: "none",
            to_buy: None,
            consumed: None,
            stale: false,
            supplier: None,
            lead_time_days: None,
            detail: Value::Null,
            missing: Some(reason),
            offer: None,
            quote: None,
        }
    }
}

impl SourcingState {
    pub fn is_empty(&self) -> bool {
        self.catalogue.is_empty()
            && self.policy.is_none()
            && self.offers.is_empty()
            && self.estimates.is_empty()
    }

    pub(crate) fn policy(&self) -> Result<&SourcingPolicy> {
        self.policy.as_ref().ok_or_else(|| {
            Error::invalid(
                "sourcing policy",
                "none is declared; declare the offer validity period, GST rate and approvers first",
            )
        })
    }

    fn offer(&self, offer: &Digest) -> Result<&OfferRecord> {
        self.offers
            .get(offer)
            .ok_or_else(|| Error::not_found("offer", offer))
    }

    /// An offer or estimate is for something that exists and can be bought.
    fn check_item(&self, item: &Item, products: &ProductState, tenant: &TenantState) -> Result<()> {
        products.require_usable(item, tenant)?;
        match item {
            Item::ProductRevision(_) => Err(Error::invalid(
                "item",
                "a sub-assembly is costed from its own lines; price those instead",
            )),
            Item::Catalogue(_) | Item::PartRevision(_) | Item::External(_) => Ok(()),
        }
    }

    /// Checks that `record` is allowed, before it is written and on replay.
    pub fn check(
        &self,
        record: &SourcingEvent,
        products: &ProductState,
        tenant: &TenantState,
    ) -> Result<()> {
        match record {
            SourcingEvent::CatalogueItemAdded { item, content } => {
                if self.catalogue.contains_key(item) {
                    return Err(Error::invalid(
                        "catalogue id",
                        format!("catalogue item {item} already exists; a changed specification is a new item"),
                    ));
                }
                nonblank("catalogue item name", &content.name)?;
                nonblank("catalogue item class", &content.class)?;
                if let Some(standard) = &content.standard {
                    nonblank("standard", standard)?;
                }
                check_attributes(&content.attributes)
            }
            SourcingEvent::CataloguePreferenceSet { item, preferred } => {
                let record = self
                    .catalogue
                    .get(item)
                    .ok_or_else(|| Error::not_found("catalogue item", item))?;
                if record.preferred == *preferred {
                    return Err(Error::invalid(
                        "catalogue item",
                        format!("{item} already has that preference"),
                    ));
                }
                Ok(())
            }
            SourcingEvent::PolicyDeclared { content } => {
                if self.policy.as_ref() == Some(content) {
                    return Err(Error::invalid("sourcing policy", "already current"));
                }
                content.validate()
            }
            SourcingEvent::OfferRecorded { offer, content } => {
                if &content.id()? != offer {
                    return Err(Error::invalid(
                        "offer",
                        "its identifier is not the hash of its contents",
                    ));
                }
                if self.offers.contains_key(offer) {
                    return Err(Error::invalid(
                        "offer",
                        format!("an identical offer {offer} is already recorded"),
                    ));
                }
                self.policy()?;
                let spec = &content.spec;
                self.check_item(&spec.item, products, tenant)?;
                if content.capture == Digest::of(&[]) {
                    return Err(Error::invalid(
                        "listing capture",
                        "the capture is empty; store a copy of the listing as it was seen",
                    ));
                }
                if !tenant.artifacts.contains_key(&content.capture) {
                    return Err(Error::not_found("listing capture", &content.capture));
                }
                nonblank("supplier", &spec.supplier)?;
                nonblank("offer link", &spec.url)?;
                if !(spec.url.starts_with("https://") || spec.url.starts_with("http://")) {
                    return Err(Error::invalid(
                        "offer link",
                        "it must start with https:// or http://",
                    ));
                }
                if let Some(price) = &spec.price {
                    check_currency(&price.currency)?;
                    if price.minor_units == 0 {
                        return Err(Error::invalid(
                            "price",
                            "it is zero; leave the price out if the listing does not state one",
                        ));
                    }
                }
                if let Some(pack) = &spec.pack {
                    if pack.value.micro() == 0 {
                        return Err(Error::invalid(
                            "pack size",
                            "it is zero; leave it out if the listing does not state one",
                        ));
                    }
                }
                check_attributes(&spec.attributes)
            }
            SourcingEvent::AlternateApproved { offer } => {
                let record = self.offer(offer)?;
                if record.rejected.is_some() {
                    return Err(Error::invalid("offer", format!("{offer} was rejected")));
                }
                if record.approved_by.is_some() {
                    return Err(Error::invalid(
                        "offer",
                        format!("{offer} is already approved"),
                    ));
                }
                if self.full_match(&record.content.spec) {
                    return Err(Error::invalid(
                        "offer",
                        format!("{offer} matches its catalogue item fully and needs no approval"),
                    ));
                }
                Ok(())
            }
            SourcingEvent::OfferRejected { offer, reason } => {
                if self.offer(offer)?.rejected.is_some() {
                    return Err(Error::invalid(
                        "offer",
                        format!("{offer} is already rejected"),
                    ));
                }
                nonblank("reason", reason)
            }
            SourcingEvent::EstimateRecorded { content } => {
                self.check_item(&content.item, products, tenant)?;
                if content.per.value.micro() == 0 {
                    return Err(Error::invalid("estimate", "the amount it is for is zero"));
                }
                if content.cents_ex_gst == 0 {
                    return Err(Error::invalid(
                        "estimate",
                        "the estimate is zero; a line is never estimated as free, so give a cost above zero",
                    ));
                }
                nonblank("estimate reason", &content.reason)
            }
        }
    }

    pub fn apply(&mut self, record: &SourcingEvent, actor: &ActorId, at_ms: u64) {
        match record {
            SourcingEvent::CatalogueItemAdded { item, content } => {
                self.catalogue.insert(
                    item.clone(),
                    CatalogueRecord {
                        content: content.clone(),
                        preferred: false,
                    },
                );
            }
            SourcingEvent::CataloguePreferenceSet { item, preferred } => {
                if let Some(record) = self.catalogue.get_mut(item) {
                    record.preferred = *preferred;
                }
            }
            SourcingEvent::PolicyDeclared { content } => self.policy = Some(content.clone()),
            SourcingEvent::OfferRecorded { offer, content } => {
                self.offers.insert(
                    offer.clone(),
                    OfferRecord {
                        content: content.clone(),
                        recorded_by: actor.clone(),
                        recorded_at_ms: at_ms,
                        approved_by: None,
                        rejected: None,
                    },
                );
            }
            SourcingEvent::AlternateApproved { offer } => {
                if let Some(record) = self.offers.get_mut(offer) {
                    record.approved_by = Some(actor.clone());
                }
            }
            SourcingEvent::OfferRejected { offer, reason } => {
                if let Some(record) = self.offers.get_mut(offer) {
                    record.rejected = Some(Rejection {
                        by: actor.clone(),
                        reason: reason.clone(),
                    });
                }
            }
            SourcingEvent::EstimateRecorded { content } => {
                self.estimates
                    .retain(|record| record.content.item != content.item);
                self.estimates.push(EstimateRecord {
                    content: content.clone(),
                    by: actor.clone(),
                    at_ms,
                });
            }
        }
    }

    /// Each wanted attribute against what the offer states. An offer for an
    /// exact part revision or file has nothing to compare.
    pub fn compare(&self, spec: &OfferSpec) -> BTreeMap<String, Verdict> {
        let Item::Catalogue(id) = &spec.item else {
            return BTreeMap::new();
        };
        let Some(wanted) = self.catalogue.get(id) else {
            return BTreeMap::new();
        };
        wanted
            .content
            .attributes
            .iter()
            .map(|(key, want)| {
                let verdict = match spec.attributes.get(key) {
                    None => Verdict::NotStated,
                    Some(stated) if want.matches(stated) => Verdict::Match,
                    Some(_) => Verdict::Mismatch,
                };
                (key.clone(), verdict)
            })
            .collect()
    }

    /// Whether every wanted attribute is stated and agrees. A catalogue item
    /// with no attributes gives code nothing to compare, so a person decides.
    /// The same answer as every verdict of `compare` being a match, without
    /// building the map.
    fn full_match(&self, spec: &OfferSpec) -> bool {
        let Item::Catalogue(id) = &spec.item else {
            return true;
        };
        let Some(wanted) = self.catalogue.get(id) else {
            return false;
        };
        let attributes = &wanted.content.attributes;
        !attributes.is_empty()
            && attributes.iter().all(|(key, want)| {
                spec.attributes
                    .get(key)
                    .is_some_and(|stated| want.matches(stated))
            })
    }

    fn expires_at_ms(&self, record: &OfferRecord) -> Option<u64> {
        let days = u64::from(self.policy.as_ref()?.offer_validity_days);
        record.recorded_at_ms.checked_add(days.checked_mul(DAY_MS)?)
    }

    pub(crate) fn is_stale(&self, record: &OfferRecord, now_ms: u64) -> bool {
        self.expires_at_ms(record)
            .is_none_or(|expires| now_ms >= expires)
    }

    /// An offer's standing: rejected, usable as a match, usable as an approved
    /// alternate, or waiting for a named approver.
    pub(crate) fn standing(&self, record: &OfferRecord) -> &'static str {
        if record.rejected.is_some() {
            "rejected"
        } else if self.full_match(&record.content.spec) {
            "match"
        } else if record.approved_by.is_some() {
            "approved_alternate"
        } else {
            "alternate_needs_approval"
        }
    }

    fn offer_view(&self, offer: &Digest, record: &OfferRecord, now_ms: u64) -> Value {
        json!({
            "offer": offer,
            "content": record.content,
            "recorded_by": record.recorded_by,
            "recorded_at_ms": record.recorded_at_ms,
            "expires_at_ms": self.expires_at_ms(record),
            "stale": self.is_stale(record, now_ms),
            "comparison": self.compare(&record.content.spec),
            "standing": self.standing(record),
            "approved_by": record.approved_by,
            "rejected": record.rejected,
        })
    }

    /// Whether `actor` is a named person in the sourcing policy; false when
    /// no policy is declared.
    /// Whether `actor` acts as a named person: declared an approver and,
    /// once the tenant's people sign, holding a key. Otherwise an unsigned
    /// caller could act in the name of an approver who has none.
    pub(crate) fn is_approver(&self, actor: &ActorId) -> bool {
        self.is_declared(actor) && !self.needs_key(actor)
    }

    /// Whether `actor` is declared an approver, with or without a key.
    pub(crate) fn is_declared(&self, actor: &ActorId) -> bool {
        self.policy
            .as_ref()
            .is_some_and(|policy| policy.approvers.contains(actor))
    }

    /// Whether `actor` lacks the key the tenant's approvers sign with.
    fn needs_key(&self, actor: &ActorId) -> bool {
        self.signing && !self.keyed.contains(actor)
    }

    pub(crate) fn require_approver(&self, actor: &ActorId, action: &str) -> Result<()> {
        if !self.policy()?.approvers.contains(actor) {
            return Err(Error::invalid(
                "approver",
                format!("{actor} is not a declared approver, so cannot {action}; ask a person named in the sourcing policy"),
            ));
        }
        if self.needs_key(actor) {
            return Err(Error::invalid(
                "approver",
                format!("{actor} is a declared approver with no signing key, and the approvers here sign their acts, so {actor} cannot {action} until an approver who has a key admits theirs (lsh person register-key --person {actor})"),
            ));
        }
        Ok(())
    }

    /// Works out what a command will record and what it replies.
    pub fn plan(
        &self,
        command: SourcingCommand,
        products: &ProductState,
        tenant: &TenantState,
        env: &Env<'_>,
    ) -> Result<(Option<SourcingEvent>, ToolResult)> {
        match command {
            SourcingCommand::AddCatalogueItem { item, content } => {
                let result = ToolResult::success(format!("Added catalogue item {item}."))
                    .meta("catalogue_item", item.as_str())
                    .next("Use it as a line item, and record offers for it with offer.record.");
                Ok((
                    Some(SourcingEvent::CatalogueItemAdded { item, content }),
                    result,
                ))
            }
            SourcingCommand::Prefer { item, preferred } => {
                let result = ToolResult::success(format!(
                    "Catalogue item {item} is {} preferred.",
                    if preferred { "now" } else { "no longer" }
                ));
                Ok((
                    Some(SourcingEvent::CataloguePreferenceSet { item, preferred }),
                    result,
                ))
            }
            SourcingCommand::DeclarePolicy { content } => {
                let had: BTreeSet<&ActorId> = self
                    .policy
                    .iter()
                    .flat_map(|policy| &policy.approvers)
                    .collect();
                let has: BTreeSet<&ActorId> = content.approvers.iter().collect();
                let names = |people: Vec<&&ActorId>| {
                    let names: Vec<&str> = people.iter().map(|person| person.as_str()).collect();
                    names.join(", ")
                };
                let mut summary = format!(
                    "Declared the sourcing policy. Its approvers are {}.",
                    names(has.iter().collect())
                );
                let (new, gone) = (
                    names(has.difference(&had).collect()),
                    names(had.difference(&has).collect()),
                );
                if !new.is_empty() {
                    summary.push_str(&format!(" New: {new}."));
                }
                if !gone.is_empty() {
                    summary.push_str(&format!(" No longer: {gone}."));
                }
                let result = ToolResult::success(summary).meta("policy", content.id()?.as_str());
                Ok((Some(SourcingEvent::PolicyDeclared { content }), result))
            }
            SourcingCommand::RecordOffer { spec, capture, .. } => {
                let content = OfferContent {
                    spec,
                    capture: Digest::of(&capture),
                };
                let offer = content.id()?;
                let comparison = self.compare(&content.spec);
                let full = self.full_match(&content.spec);
                let mut result = ToolResult::success(format!(
                    "Recorded offer {offer} from {}: {}.",
                    content.spec.supplier,
                    if full {
                        "it matches and may be used"
                    } else {
                        "it is an alternate and is left out of every cost until a named approver accepts it"
                    }
                ))
                .artifact(content.capture.clone())
                .meta("offer", offer.as_str())
                .meta("comparison", json!(comparison))
                .meta("standing", if full { "match" } else { "alternate_needs_approval" });
                for (what, stated) in [
                    ("price", content.spec.price.is_some()),
                    ("pack size", content.spec.pack.is_some()),
                    ("lead time", content.spec.lead_time_days.is_some()),
                ] {
                    if !stated {
                        result
                            .findings
                            .push(format!("The listing's {what} is not stated."));
                    }
                }
                if !full {
                    result = result.next(
                        "A named approver other than the recorder may accept it with offer.approve_alternate, or anyone may reject it with a reason.",
                    );
                }
                Ok((
                    Some(SourcingEvent::OfferRecorded { offer, content }),
                    result,
                ))
            }
            SourcingCommand::ApproveAlternate { offer } => {
                self.offer(&offer)?;
                let result =
                    ToolResult::success(format!("Approved offer {offer} as an alternate."))
                        .meta("offer", offer.as_str());
                Ok((Some(SourcingEvent::AlternateApproved { offer }), result))
            }
            SourcingCommand::RejectOffer { offer, reason } => {
                let result = ToolResult::success(format!("Rejected offer {offer}."))
                    .meta("offer", offer.as_str());
                Ok((Some(SourcingEvent::OfferRejected { offer, reason }), result))
            }
            SourcingCommand::ShowOffer { offer } => {
                let record = self.offer(&offer)?;
                let view = self.offer_view(&offer, record, env.now_ms);
                let mut result = ToolResult::success(format!(
                    "Offer {offer} from {} is {}.",
                    record.content.spec.supplier,
                    self.standing(record)
                ));
                if let Value::Object(fields) = view {
                    result.metadata.extend(fields);
                }
                Ok((None, result))
            }
            SourcingCommand::ListOffers { item } => {
                let offers: Vec<Value> = self
                    .offers
                    .iter()
                    .filter(|(_, record)| record.content.spec.item == item)
                    .map(|(offer, record)| self.offer_view(offer, record, env.now_ms))
                    .collect();
                Ok((
                    None,
                    ToolResult::success(format!("Found {} offer(s) for the item.", offers.len()))
                        .meta("item", json!(item))
                        .meta("offers", offers),
                ))
            }
            SourcingCommand::RecordEstimate { content } => {
                let result = ToolResult::success(
                    "Recorded the estimate. A cost that uses it is labelled estimated and is not complete.",
                );
                Ok((Some(SourcingEvent::EstimateRecorded { content }), result))
            }
            SourcingCommand::RollUp {
                revision,
                quantities,
            } => Ok((
                None,
                self.roll_up(&revision, &quantities, products, tenant, env)?
                    .into_result(),
            )),
        }
    }

    /// The offer to cost a line from: not rejected, a match or an approved
    /// alternate, with a price and a pack size in the line's unit. A current
    /// offer beats a stale one; then the lowest cost to buy wins.
    pub(crate) fn offered(
        &self,
        item: &Item,
        need_micro: u128,
        unit: Unit,
        policy: &SourcingPolicy,
        now_ms: u64,
    ) -> std::result::Result<LineCost, String> {
        let mut best: Option<(bool, u64, &Digest, LineCost)> = None;
        let mut reasons = BTreeSet::new();
        for (offer, record) in &self.offers {
            let spec = &record.content.spec;
            if &spec.item != item {
                continue;
            }
            let standing = self.standing(record);
            match standing {
                "rejected" => {
                    reasons.insert("an offer was rejected".to_owned());
                    continue;
                }
                "alternate_needs_approval" => {
                    reasons.insert("an alternate waits for a named approver".to_owned());
                    continue;
                }
                _ => {}
            }
            let (Some(price), Some(pack)) = (&spec.price, &spec.pack) else {
                reasons.insert("an offer states no price or no pack size".to_owned());
                continue;
            };
            if pack.unit != unit {
                reasons.insert(format!(
                    "an offer's pack is in {}, not {}",
                    pack.unit.as_str(),
                    unit.as_str()
                ));
                continue;
            }
            let fx = policy.fx.get(&price.currency);
            let rate = if price.currency == BASE_CURRENCY {
                MICRO
            } else if let Some(rate) = fx {
                u128::from(rate.nzd_per_unit.micro())
            } else if !two_decimal(&price.currency) {
                reasons.insert(format!(
                    "no exchange rate can be declared for {} yet: the cost roll-up converts prices as hundredths, so only currencies with 100 minor units to the unit may have one ({})",
                    price.currency,
                    TWO_DECIMAL_CURRENCIES.join(", ")
                ));
                continue;
            } else {
                reasons.insert(format!(
                    "no exchange rate is declared for {}",
                    price.currency
                ));
                continue;
            };
            let pack_micro = u128::from(pack.value.micro());
            let packs = need_micro.div_ceil(pack_micro);
            let unit_price = u128::from(price.minor_units);
            let nzd = |minor: Option<u128>| {
                amount(
                    round_ratio(minor?.checked_mul(rate)?, MICRO)?,
                    price.gst,
                    policy.gst_basis_points,
                )
            };
            let to_buy = nzd(packs.checked_mul(unit_price));
            let consumed = nzd(unit_price
                .checked_mul(need_micro)
                .and_then(|total| round_ratio(total, pack_micro)));
            let (Some(to_buy), Some(consumed)) = (to_buy, consumed) else {
                reasons.insert("an offer's cost is too large to hold".to_owned());
                continue;
            };
            let stale = self.is_stale(record, now_ms);
            let rank = (stale, to_buy.ex_gst_cents, offer);
            if best
                .as_ref()
                .is_none_or(|(s, cost, digest, _)| rank < (*s, *cost, *digest))
            {
                let cost = LineCost {
                    basis: "offered",
                    to_buy: Some(to_buy),
                    consumed: Some(consumed),
                    stale,
                    supplier: Some(spec.supplier.clone()),
                    lead_time_days: spec.lead_time_days,
                    detail: json!({
                        "offer": offer,
                        "supplier": spec.supplier,
                        "standing": standing,
                        "packs": u64::try_from(packs).ok(),
                        "pack": pack,
                        "pack_price": price,
                        "nzd_per_unit": (price.currency != BASE_CURRENCY).then_some(fx),
                    }),
                    missing: stale
                        .then(|| "its offer is past the declared validity period".to_owned()),
                    offer: Some(offer.clone()),
                    quote: None,
                };
                best = Some((stale, to_buy.ex_gst_cents, offer, cost));
            }
        }
        best.map(|(_, _, _, cost)| cost).ok_or_else(|| {
            if reasons.is_empty() {
                "no offer is recorded".to_owned()
            } else {
                reasons.into_iter().collect::<Vec<_>>().join("; ")
            }
        })
    }

    /// `superseded`: a newer revision of the part is recorded, so the hub
    /// will not quote this one; it only changes what the reason says.
    fn quoted(
        item: &Item,
        need_micro: u128,
        unit: Unit,
        env: &Env<'_>,
        superseded: bool,
    ) -> std::result::Result<LineCost, String> {
        let Item::PartRevision(revision) = item else {
            return Err("only a part revision can be made in house".to_owned());
        };
        let count = (unit == Unit::Each && need_micro.is_multiple_of(MICRO))
            .then(|| u32::try_from(need_micro / MICRO).ok())
            .flatten()
            .ok_or("a made part is quoted as a whole number of items")?;
        let best = env
            .valid_quotes
            .iter()
            .filter(|(_, quote)| &quote.revision == revision && quote.price.quantity == count)
            .min_by_key(|(digest, quote)| (quote.price.total.ex_gst_cents, *digest));
        let Some((digest, quote)) = best else {
            return Err(if superseded {
                format!(
                    "no valid quote for a quantity of {count}, and part revision {revision} is superseded, so the hub will not quote it; move the product to the latest part revision with product.update"
                )
            } else {
                format!(
                    "no valid quote for a quantity of {count}; run request_quote for this revision with --quantity {count}"
                )
            });
        };
        let total = quote.price.total;
        let cents = |value: i64| {
            u64::try_from(value).map_err(|_| "its quote holds a negative amount".to_owned())
        };
        let cost = Amount {
            ex_gst_cents: cents(total.ex_gst_cents)?,
            gst_cents: cents(total.gst_cents)?,
            incl_gst_cents: cents(total.incl_gst_cents)?,
        };
        Ok(LineCost {
            basis: "quoted",
            to_buy: Some(cost),
            consumed: Some(cost),
            stale: false,
            supplier: None,
            lead_time_days: None,
            detail: json!({
                "quote": digest,
                "profile": quote.profile_name,
                "price_book": quote.price_book,
                "expires_at_ms": quote.expires_at_ms,
            }),
            missing: None,
            offer: None,
            quote: Some((*digest).clone()),
        })
    }

    fn estimated(
        &self,
        item: &Item,
        need_micro: u128,
        unit: Unit,
        policy: &SourcingPolicy,
    ) -> Option<LineCost> {
        let record = self
            .estimates
            .iter()
            .find(|record| &record.content.item == item && record.content.per.unit == unit)?;
        let per = u128::from(record.content.per.value.micro());
        let cents = round_ratio(
            u128::from(record.content.cents_ex_gst).checked_mul(need_micro)?,
            per,
        )?;
        let cost = amount(cents, Gst::Excluded, policy.gst_basis_points)?;
        Some(LineCost {
            basis: "estimated",
            to_buy: Some(cost),
            consumed: Some(cost),
            stale: false,
            supplier: None,
            lead_time_days: None,
            detail: json!({ "estimate": record }),
            missing: Some("its cost is an estimate, not a quote or an offer".to_owned()),
            offer: None,
            quote: None,
        })
    }

    // `superseded` only words a reason; folding it into another argument
    // would hide that.
    #[allow(clippy::too_many_arguments)]
    fn line_cost(
        &self,
        item: &Item,
        route: Route,
        need_micro: u128,
        unit: Unit,
        policy: &SourcingPolicy,
        env: &Env<'_>,
        superseded: bool,
    ) -> LineCost {
        let firm = match route {
            Route::Make => Self::quoted(item, need_micro, unit, env, superseded),
            Route::Buy | Route::BuyCustom => {
                self.offered(item, need_micro, unit, policy, env.now_ms)
            }
        };
        match firm {
            Ok(cost) => cost,
            Err(reason) => self
                .estimated(item, need_micro, unit, policy)
                .unwrap_or_else(|| LineCost::none(reason)),
        }
    }

    /// The roll-up at one build quantity: that build and what it read.
    pub(crate) fn cost_at(
        &self,
        revision: &Digest,
        quantity: u32,
        products: &ProductState,
        tenant: &TenantState,
        env: &Env<'_>,
    ) -> Result<(BuildCost, RollUpBound)> {
        let rolled = self.roll_up(revision, &[quantity], products, tenant, env)?;
        let build = rolled
            .builds
            .into_iter()
            .next()
            .ok_or_else(|| Error::invalid("cost", "the roll-up returned no build"))?;
        Ok((build, rolled.bound))
    }

    /// The offers and quotes the roll-up of `revision` at one build
    /// quantity would use now: the same choice `roll_up` makes, line by line
    /// through `line_cost`, without describing the lines.
    pub(crate) fn picks_at(
        &self,
        revision: &Digest,
        quantity: u32,
        products: &ProductState,
        env: &Env<'_>,
    ) -> Result<(BTreeSet<Digest>, BTreeSet<Digest>)> {
        let policy = self.policy()?;
        let mut offers = BTreeSet::new();
        let mut quotes = BTreeSet::new();
        for (item, route, line) in &products.flatten(revision)? {
            let need = u128::from(line.value.micro())
                .checked_mul(u128::from(quantity))
                .ok_or_else(|| Error::invalid("cost", "a total is too large to hold"))?;
            // Whether a part is superseded changes only a reason, not the pick.
            let cost = self.line_cost(item, *route, need, line.unit, policy, env, false);
            offers.extend(cost.offer);
            quotes.extend(cost.quote);
        }
        Ok((offers, quotes))
    }

    pub(crate) fn roll_up(
        &self,
        revision: &Digest,
        quantities: &[u32],
        products: &ProductState,
        tenant: &TenantState,
        env: &Env<'_>,
    ) -> Result<RollUp> {
        let policy = self.policy()?;
        if quantities.is_empty()
            || quantities.len() > MAX_BUILD_QUANTITIES
            || quantities.contains(&0)
        {
            return Err(Error::invalid(
                "build quantities",
                format!("give 1 to {MAX_BUILD_QUANTITIES} quantities, each above zero"),
            ));
        }
        let content = products.revision(revision)?;
        let flat = products.flatten(revision)?;
        let too_large = || Error::invalid("cost", "a total is too large to hold");
        let mut builds = Vec::new();
        let mut all_complete = true;
        let mut offers_used = BTreeSet::new();
        let mut quotes_used = BTreeSet::new();
        for &build in quantities {
            let mut lines = Vec::new();
            let mut subtotals: BTreeMap<&'static str, Amount> = BTreeMap::new();
            let mut to_buy = Amount::default();
            let mut consumed = Amount::default();
            let mut missing = Vec::new();
            let (mut unpriced, mut stale, mut estimated) = (0u32, 0u32, 0u32);
            let mut suppliers: BTreeMap<String, (u32, Amount)> = BTreeMap::new();
            let mut longest: Option<u32> = None;
            let mut lead_not_stated = Vec::new();
            for (item, route, quantity) in &flat {
                let need = u128::from(quantity.value.micro())
                    .checked_mul(u128::from(build))
                    .ok_or_else(too_large)?;
                let superseded =
                    matches!(item, Item::PartRevision(part) if tenant.is_superseded(part));
                let cost =
                    self.line_cost(item, *route, need, quantity.unit, policy, env, superseded);
                let described = products.describe(item, tenant);
                let label = ProductState::label(&described, item);
                if let Some(reason) = &cost.missing {
                    missing.push(format!("{label}: {reason}"));
                }
                match cost.basis {
                    "none" => unpriced += 1,
                    "estimated" => estimated += 1,
                    _ => {}
                }
                if cost.stale {
                    stale += 1;
                }
                if let (Some(buy), Some(used)) = (cost.to_buy, cost.consumed) {
                    let slot = subtotals.entry(cost.basis).or_default();
                    *slot = slot.add(buy).ok_or_else(too_large)?;
                    to_buy = to_buy.add(buy).ok_or_else(too_large)?;
                    consumed = consumed.add(used).ok_or_else(too_large)?;
                    if let Some(supplier) = &cost.supplier {
                        let slot = suppliers.entry(supplier.clone()).or_default();
                        slot.0 += 1;
                        slot.1 = slot.1.add(buy).ok_or_else(too_large)?;
                    }
                }
                match cost.lead_time_days {
                    Some(days) => longest = Some(longest.map_or(days, |known| known.max(days))),
                    None => lead_not_stated.push(label),
                }
                offers_used.extend(cost.offer.clone());
                quotes_used.extend(cost.quote.clone());
                lines.push(CostedLine {
                    item: item.clone(),
                    described,
                    route: *route,
                    need,
                    unit: quantity.unit,
                    cost,
                });
            }
            let complete = unpriced == 0 && estimated == 0 && stale == 0;
            all_complete &= complete;
            builds.push(BuildCost {
                build_quantity: build,
                complete,
                lines,
                subtotals_to_buy: subtotals,
                priced_to_buy: to_buy,
                priced_consumed: consumed,
                unpriced_lines: unpriced,
                estimated_lines: estimated,
                stale_lines: stale,
                missing,
                by_supplier: suppliers,
                longest_stated_days: longest,
                lead_not_stated,
            });
        }
        Ok(RollUp {
            product: content.product.clone(),
            revision: revision.clone(),
            complete: all_complete,
            builds,
            bound: RollUpBound {
                sourcing_policy: policy.id()?,
                offers: offers_used,
                quotes: quotes_used,
            },
        })
    }
}

/// One flattened line of a cost roll-up: the item's description, what one
/// build needs of it and what it costs.
pub(crate) struct CostedLine {
    pub(crate) item: Item,
    pub(crate) described: Value,
    pub(crate) route: Route,
    /// Millionths of the unit.
    pub(crate) need: u128,
    pub(crate) unit: Unit,
    pub(crate) cost: LineCost,
}

/// A cost roll-up at one build quantity.
pub(crate) struct BuildCost {
    pub(crate) build_quantity: u32,
    /// No line is unpriced, estimated or stale.
    pub(crate) complete: bool,
    pub(crate) lines: Vec<CostedLine>,
    pub(crate) subtotals_to_buy: BTreeMap<&'static str, Amount>,
    pub(crate) priced_to_buy: Amount,
    pub(crate) priced_consumed: Amount,
    pub(crate) unpriced_lines: u32,
    pub(crate) estimated_lines: u32,
    pub(crate) stale_lines: u32,
    /// "label: reason" for each line with no price.
    pub(crate) missing: Vec<String>,
    /// Lines and the amount to buy, by supplier.
    pub(crate) by_supplier: BTreeMap<String, (u32, Amount)>,
    pub(crate) longest_stated_days: Option<u32>,
    /// The labels of the lines that state no lead time.
    pub(crate) lead_not_stated: Vec<String>,
}

/// What a cost roll-up used.
pub(crate) struct RollUpBound {
    pub(crate) sourcing_policy: Digest,
    pub(crate) offers: BTreeSet<Digest>,
    pub(crate) quotes: BTreeSet<Digest>,
}

/// A cost roll-up of one product revision at one or more build quantities.
pub(crate) struct RollUp {
    pub(crate) product: ProductId,
    pub(crate) revision: Digest,
    /// Every build's total is complete.
    pub(crate) complete: bool,
    pub(crate) builds: Vec<BuildCost>,
    pub(crate) bound: RollUpBound,
}

impl RollUp {
    /// The reply the hub gives for a cost roll-up.
    pub(crate) fn into_result(self) -> ToolResult {
        let RollUp {
            product,
            revision,
            complete: all_complete,
            builds,
            bound,
        } = self;
        let count = builds.len();
        let builds: Vec<Value> = builds
            .into_iter()
            .map(|build| {
                let lines: Vec<Value> = build
                    .lines
                    .into_iter()
                    .map(|line| {
                        let CostedLine {
                            item: _,
                            described: mut entry,
                            route,
                            need,
                            unit,
                            cost,
                        } = line;
                        entry["route"] = json!(route);
                        entry["need"] =
                            json!({ "value": crate::product::micro_text(need), "unit": unit });
                        entry["basis"] = json!(cost.basis);
                        entry["to_buy"] = json!(cost.to_buy);
                        entry["consumed"] = json!(cost.consumed);
                        entry["stale"] = json!(cost.stale);
                        entry["lead_time_days"] = json!(cost.lead_time_days);
                        entry["source"] = cost.detail;
                        if let Some(reason) = &cost.missing {
                            entry["missing"] = json!(reason);
                        }
                        entry
                    })
                    .collect();
                json!({
                    "build_quantity": build.build_quantity,
                    "complete": build.complete,
                    "lines": lines,
                    "subtotals_to_buy": build.subtotals_to_buy,
                    "priced_to_buy": build.priced_to_buy,
                    "priced_consumed": build.priced_consumed,
                    "unpriced_lines": build.unpriced_lines,
                    "estimated_lines": build.estimated_lines,
                    "stale_lines": build.stale_lines,
                    "missing": build.missing,
                    "by_supplier": build.by_supplier
                        .into_iter()
                        .map(|(supplier, (lines, to_buy))| json!({ "supplier": supplier, "lines": lines, "to_buy": to_buy }))
                        .collect::<Vec<_>>(),
                    "lead_time": { "longest_stated_days": build.longest_stated_days, "not_stated": build.lead_not_stated },
                })
            })
            .collect();
        let mut result = ToolResult::success(format!(
            "Costed product {product} revision {revision} at {count} build quantit{}: {}.",
            if count == 1 { "y" } else { "ies" },
            if all_complete {
                "every total is complete"
            } else {
                "at least one total is incomplete"
            }
        ))
        .meta("product", product.as_str())
        .meta("product_revision", revision.as_str())
        .meta("currency", BASE_CURRENCY)
        .meta("complete", all_complete)
        .meta("builds", builds)
        .meta(
            "bound_to",
            json!({
                "product_revision": revision,
                "sourcing_policy": bound.sourcing_policy,
                "offers": bound.offers,
                "quotes": bound.quotes,
            }),
        )
        .meta(
            "assumptions",
            json!([
                "Amounts are NZD cents: ex GST first, then GST and incl GST.",
                "A priced total sums only the lines that have a price; it is the product's cost only when complete is true.",
                "To buy counts whole packs. Consumed counts only what the build uses.",
                "An offer priced without GST has GST added at the declared rate. Freight and duty are not included unless they are lines.",
            ]),
        );
        if !all_complete {
            result.findings.push(
                "At least one total is incomplete: a line has no price, an estimate or a stale offer."
                    .to_owned(),
            );
            result = result.next("Read each build's missing list, then record offers, request quotes or get an alternate approved.");
        }
        result
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn dollars_for_people_have_thousands_separators() {
        assert_eq!(dollars_text(0), "$0.00");
        assert_eq!(dollars_text(33752), "$337.52");
        assert_eq!(dollars_text(150_000), "$1,500.00");
        assert_eq!(dollars_text(123_456_789), "$1,234,567.89");
        assert_eq!(dollars(150_000), "1500.00");
    }

    #[test]
    fn gst_is_split_out_of_an_inclusive_price_and_added_to_an_exclusive_one() {
        // $11.50 including 15% GST is $10.00 plus $1.50.
        assert_eq!(
            amount(1150, Gst::Included, 1500).unwrap(),
            Amount {
                ex_gst_cents: 1000,
                gst_cents: 150,
                incl_gst_cents: 1150
            }
        );
        assert_eq!(
            amount(1000, Gst::Excluded, 1500).unwrap(),
            Amount {
                ex_gst_cents: 1000,
                gst_cents: 150,
                incl_gst_cents: 1150
            }
        );
        // Rounded to the nearest cent: 999 / 1.15 = 868.69...
        assert_eq!(amount(999, Gst::Included, 1500).unwrap().ex_gst_cents, 869);
    }

    #[test]
    fn a_number_needs_a_unit_and_words_compare_loosely() {
        assert!(serde_json::from_str::<AttrValue>(r#"{"value":"5"}"#).is_err());
        let five_mm: AttrValue = serde_json::from_str(r#"{"value":5,"unit":"mm"}"#).unwrap();
        let five_mm_text: AttrValue =
            serde_json::from_str(r#"{"value":"5.0","unit":"MM"}"#).unwrap();
        let five_in: AttrValue = serde_json::from_str(r#"{"value":5,"unit":"in"}"#).unwrap();
        assert!(five_mm.matches(&five_mm_text));
        assert!(!five_mm.matches(&five_in));
        let a2: AttrValue = serde_json::from_str(r#"{"text":"A2-70"}"#).unwrap();
        let spaced: AttrValue = serde_json::from_str(r#"{"text":"  a2-70 "}"#).unwrap();
        assert!(a2.matches(&spaced));
        assert!(!a2.matches(&five_mm));
    }
}
