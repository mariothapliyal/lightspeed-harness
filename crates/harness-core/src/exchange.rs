//! Exchange formats for a product's bill of materials: cad-to-bom's
//! `bom.toml`, CSV and Markdown tables.
//!
//! These are formats at the edge. Internal records keep their own schema.
//! An import reports every value it refused. The one value it fills in, the
//! class `part` of a new catalogue item whose row names none, it reports. See
//! `docs/19-product-development.md`.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::error::{Error, Result};
use crate::ids::{CatalogueId, Digest, ProductId};
use crate::product::{
    Decimal, Designator, Item, Line, ProductEvent, ProductRevisionContent, ProductState, Quantity,
    Route, Unit, MAX_LINES,
};
use crate::result::ToolResult;
use crate::sourcing::{
    dollars, two_decimal, Amount, AttrValue, CatalogueItem, Env, Gst, SourcingEvent, BASE_CURRENCY,
};
use crate::state::{TenantState, MAX_FIELD_LEN};

/// Unit suffixes a `bom.toml` spec key may end in, such as `bore_mm`.
const SPEC_UNITS: [&str; 16] = [
    "mm", "cm", "m", "in", "g", "kg", "ml", "l", "v", "a", "w", "nm", "deg", "rpm", "hz", "kw",
];

/// One row of an imported parts list, as the file states it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportRow {
    /// Where the row came from, for reports: `parts[3]`, `row 5` (CSV) or
    /// `line 12` (Markdown, the line of the file).
    pub at: String,
    pub id: Option<String>,
    pub name: String,
    pub class: Option<String>,
    /// A standard the item is made to, from a bom.toml `standard`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub standard: Option<String>,
    /// The quantity exactly as written.
    pub quantity: String,
    pub unit: Option<String>,
    pub attributes: BTreeMap<String, AttrValue>,
    pub note: Option<String>,
    /// An exact item by kind and hash, from a harness export.
    pub kind: Option<String>,
    pub reference: Option<String>,
    pub designator: Option<String>,
    pub route: Option<String>,
    /// Supplier links the file carries. They are reported, not imported.
    pub links: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportDoc {
    pub rows: Vec<ImportRow>,
    /// Things the file holds that have no place in a product revision yet.
    pub not_imported: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Format {
    Csv,
    Markdown,
    BomToml,
}

fn bad(reason: impl Into<String>) -> Error {
    Error::invalid("import file", reason)
}

/// A quantity as a file writes it: a bare whole number counts items; a
/// number with a known unit is converted exactly. Anything else is refused.
pub fn parse_quantity(text: &str, unit: Option<&str>) -> std::result::Result<Quantity, String> {
    let text = text.trim();
    let (number, written) = match unit.map(str::trim).filter(|unit| !unit.is_empty()) {
        Some(unit) => (text, unit.to_owned()),
        None => {
            let split = text
                .find(|c: char| !(c.is_ascii_digit() || c == '.'))
                .unwrap_or(text.len());
            let (number, rest) = text.split_at(split);
            (number.trim(), rest.trim().to_owned())
        }
    };
    let refuse = || format!("quantity {text:?} is not a number with a unit");
    let value = Decimal::parse(number).map_err(|_| refuse())?;
    let (unit, scale) = match written.to_lowercase().as_str() {
        "" | "each" | "ea" | "pcs" | "pc" | "x" => (Unit::Each, 1),
        "mm" => (Unit::Mm, 1),
        "cm" => (Unit::Mm, 10),
        "m" => (Unit::Mm, 1000),
        "g" => (Unit::G, 1),
        "kg" => (Unit::G, 1000),
        "ml" => (Unit::Ml, 1),
        "l" => (Unit::Ml, 1000),
        _ => return Err(refuse()),
    };
    let micro = value.micro().checked_mul(scale).ok_or_else(refuse)?;
    if micro == 0 {
        return Err(format!("quantity {text:?} is zero"));
    }
    let value = Decimal::from_micro(micro);
    if unit == Unit::Each && value.whole().is_none() {
        return Err(format!("quantity {text:?} counts a fraction of an item"));
    }
    Ok(Quantity { value, unit })
}

/// Lowercase letters, digits and dashes from any text, for an identifier.
/// `None` when the text holds no letter or digit.
pub fn slug(text: &str) -> Option<CatalogueId> {
    CatalogueId::parse(&crate::ids::slug(text, 64)).ok()
}

/// Whether a bare TOML number for `value` reads back as the same value: a
/// reader holds a number with a fraction as a double, about 15 significant
/// digits, so a longer one is written in the long form.
fn reads_back_as_float(value: &Decimal) -> bool {
    let text = value.to_string();
    if !text.contains('.') {
        return true;
    }
    text.parse::<f64>()
        .ok()
        .and_then(|number| Decimal::parse(&number.to_string()).ok())
        .as_ref()
        == Some(value)
}

fn toml_text(value: &toml::Value) -> Option<String> {
    match value {
        toml::Value::String(text) => Some(text.clone()),
        toml::Value::Integer(number) => Some(number.to_string()),
        toml::Value::Float(number) => Some(number.to_string()),
        toml::Value::Boolean(flag) => Some(flag.to_string()),
        _ => None,
    }
}

/// A spec key such as `bore_mm = 8`, or an inline table such as
/// `torque = { value = "1.2", unit = "N·m" }`, is a number with its unit.
/// Any other value is kept as the words written.
fn spec_attribute(key: &str, value: &toml::Value) -> Option<(String, AttrValue)> {
    if let toml::Value::Table(table) = value {
        let (Some(number), Some(toml::Value::String(unit)), 2) = (
            table.get("value").and_then(toml_text),
            table.get("unit"),
            table.len(),
        ) else {
            return None;
        };
        let value = Decimal::parse(&number).ok()?;
        return Some((
            key.to_owned(),
            AttrValue::Measure {
                value,
                unit: unit.clone(),
            },
        ));
    }
    let text = toml_text(value)?;
    let number = matches!(value, toml::Value::Integer(_) | toml::Value::Float(_));
    if let Some((name, unit)) = key.rsplit_once('_') {
        if number && !name.is_empty() && SPEC_UNITS.contains(&unit) {
            if let Ok(value) = Decimal::parse(&text) {
                return Some((
                    name.to_owned(),
                    AttrValue::Measure {
                        value,
                        unit: unit.to_owned(),
                    },
                ));
            }
        }
    }
    Some((key.to_owned(), AttrValue::Text { text }))
}

/// Reads cad-to-bom's `bom.toml`. Bought parts become rows. Printed parts and
/// supplier links are listed as not imported.
pub fn parse_bom_toml(text: &str) -> Result<ImportDoc> {
    let root: toml::Table = text
        .parse()
        .map_err(|error| bad(format!("is not valid TOML: {error}")))?;
    let mut doc = ImportDoc::default();
    let parts = match root.get("parts") {
        Some(toml::Value::Array(parts)) => parts.as_slice(),
        Some(_) => return Err(bad("`parts` is not a list of tables")),
        None => &[],
    };
    for (index, part) in parts.iter().enumerate() {
        let at = format!("parts[{}]", index + 1);
        let table = part
            .as_table()
            .ok_or_else(|| bad(format!("{at} is not a table")))?;
        let text_of = |key: &str| table.get(key).and_then(toml_text);
        let mut row = ImportRow {
            at,
            id: text_of("id"),
            name: text_of("name").unwrap_or_default(),
            class: text_of("section"),
            standard: text_of("standard"),
            quantity: text_of("qty").unwrap_or_default(),
            note: text_of("notes"),
            ..ImportRow::default()
        };
        if let Some(toml::Value::Table(specs)) = table.get("specs") {
            for (key, value) in specs {
                match spec_attribute(key, value) {
                    Some((name, _)) if row.attributes.contains_key(&name) => {
                        doc.not_imported.push(format!(
                            "{}: spec {key} names attribute {name}, which an earlier key already gave",
                            row.at
                        ));
                    }
                    Some((name, attribute)) => {
                        row.attributes.insert(name, attribute);
                    }
                    None => doc
                        .not_imported
                        .push(format!("{}: spec {key} is not a number or text", row.at)),
                }
            }
        }
        if let Some(toml::Value::Array(links)) = table.get("links") {
            row.links = links
                .iter()
                .filter_map(|link| link.get("url").and_then(toml_text))
                .collect();
        }
        doc.rows.push(row);
    }
    if let Some(toml::Value::Array(printed)) = root.get("printed") {
        doc.not_imported.push(format!(
            "{} printed entr{}: a printed part is a file; add each as a part revision",
            printed.len(),
            if printed.len() == 1 { "y" } else { "ies" }
        ));
    }
    Ok(doc)
}

/// Splits CSV text into rows of fields. Quoted fields may hold commas,
/// doubled quotes and line breaks.
fn csv_rows(text: &str) -> Result<Vec<Vec<String>>> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if quoted {
            match c {
                '"' if chars.peek() == Some(&'"') => {
                    chars.next();
                    field.push('"');
                }
                '"' => quoted = false,
                other => field.push(other),
            }
            continue;
        }
        match c {
            '"' if field.is_empty() => quoted = true,
            ',' => row.push(std::mem::take(&mut field)),
            // "\r\n" ends a row at its "\n"; a lone "\r" (an old Mac line
            // end) ends one too.
            '\r' if chars.peek() == Some(&'\n') => {}
            '\r' | '\n' => {
                row.push(std::mem::take(&mut field));
                rows.push(std::mem::take(&mut row));
            }
            other => field.push(other),
        }
    }
    if quoted {
        return Err(bad("a quoted CSV field is never closed"));
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    rows.retain(|row| row.iter().any(|field| !field.trim().is_empty()));
    for field in rows.iter_mut().flatten() {
        if let Some(rest) = field.strip_prefix('\'') {
            if rest.starts_with(FORMULA_START) || rest.starts_with('\'') {
                *field = rest.to_owned();
            }
        }
    }
    Ok(rows)
}

/// What a spreadsheet reads as the start of a formula when it begins a cell.
const FORMULA_START: [char; 6] = ['=', '+', '-', '@', '\t', '\r'];

/// The cells of one Markdown table line. One leading and one trailing pipe
/// are taken off, so an empty first or last cell keeps its column.
fn markdown_cells(line: &str) -> Vec<String> {
    let escaped = line.replace("\\|", "\u{1}");
    let inner = escaped.strip_prefix('|').unwrap_or(&escaped);
    let inner = inner.strip_suffix('|').unwrap_or(inner);
    inner
        .split('|')
        .map(|cell| cell.trim().replace('\u{1}', "|"))
        .collect()
}

/// The first Markdown table's header and rows, then the rows of every later
/// table with the same columns, without their rule lines, each with where it
/// is in the file. A later table with other columns is reported as not imported.
fn markdown_rows(text: &str) -> (Vec<(String, Vec<String>)>, Vec<String>) {
    let mut tables: Vec<Vec<(String, Vec<String>)>> = Vec::new();
    let mut in_table = false;
    for (number, line) in text.lines().map(str::trim).enumerate() {
        if !line.starts_with('|') {
            in_table = false;
            continue;
        }
        if !in_table {
            tables.push(Vec::new());
            in_table = true;
        }
        let cells = markdown_cells(line);
        if let Some(table) = tables.last_mut() {
            let rule = table.len() == 1
                && cells
                    .iter()
                    .all(|cell| !cell.is_empty() && cell.chars().all(|c| c == '-' || c == ':'));
            if !rule {
                table.push((format!("line {}", number + 1), cells));
            }
        }
    }
    let columns = |row: Option<&(String, Vec<String>)>| -> Vec<String> {
        row.into_iter()
            .flat_map(|(_, cells)| cells)
            .map(|cell| cell.to_lowercase())
            .collect()
    };
    let mut tables = tables.into_iter();
    let mut rows = tables.next().unwrap_or_default();
    let header = columns(rows.first());
    let mut not_imported = Vec::new();
    for table in tables {
        if columns(table.first()) == header {
            rows.extend(table.into_iter().skip(1));
        } else {
            not_imported.push(format!(
                "{} line(s) of a later table whose columns differ from the first table's",
                table.len()
            ));
        }
    }
    (rows, not_imported)
}

/// Turns a header row and its data rows, each with where it is in the file,
/// into import rows, by column name.
fn table_rows(rows: Vec<(String, Vec<String>)>) -> Result<ImportDoc> {
    let mut rows = rows.into_iter();
    let raw = rows.next().ok_or_else(|| bad("holds no table"))?.1;
    let header: Vec<String> = raw.iter().map(|cell| cell.trim().to_lowercase()).collect();
    let read = std::cell::RefCell::new(BTreeSet::new());
    // The first of `names`, in that order of preference, that the header holds.
    let column = |names: &[&str]| {
        let found = names
            .iter()
            .find_map(|name| header.iter().position(|cell| cell == name));
        read.borrow_mut().extend(found);
        found
    };
    let name = column(&["name", "description", "part", "item"])
        .ok_or_else(|| bad("has no Name or Part column"))?;
    let quantity =
        column(&["quantity", "qty"]).ok_or_else(|| bad("has no Quantity or Qty column"))?;
    let (unit, note, id) = (
        column(&["unit", "units"]),
        column(&["note", "notes"]),
        column(&["id"]),
    );
    let (kind, reference) = (column(&["kind"]), column(&["reference"]));
    let (designator, route, class) = (
        column(&["designator"]),
        column(&["route"]),
        column(&["class", "section"]),
    );
    let mut doc = ImportDoc::default();
    let read = read.into_inner();
    for (at, title) in raw.iter().enumerate() {
        if !read.contains(&at) && !title.trim().is_empty() {
            doc.not_imported.push(format!(
                "column {:?}: the importer does not read it",
                title.trim()
            ));
        }
    }
    for (at, cells) in rows {
        let cell = |at: Option<usize>| {
            at.and_then(|at| cells.get(at))
                .map(|cell| cell.trim().to_owned())
                .filter(|cell| !cell.is_empty())
        };
        doc.rows.push(ImportRow {
            at,
            id: cell(id),
            name: cell(Some(name)).unwrap_or_default(),
            class: cell(class),
            quantity: cell(Some(quantity)).unwrap_or_default(),
            unit: cell(unit),
            note: cell(note),
            kind: cell(kind),
            reference: cell(reference),
            designator: cell(designator),
            route: cell(route),
            ..ImportRow::default()
        });
    }
    Ok(doc)
}

pub fn parse_csv(text: &str) -> Result<ImportDoc> {
    let rows = csv_rows(text)?
        .into_iter()
        .enumerate()
        .map(|(index, cells)| (format!("row {}", index + 1), cells))
        .collect();
    table_rows(rows)
}

pub fn parse_markdown(text: &str) -> Result<ImportDoc> {
    let (rows, not_imported) = markdown_rows(text);
    let mut doc = table_rows(rows)?;
    doc.not_imported.extend(not_imported);
    Ok(doc)
}

/// Reads a parts list. A byte-order mark at the start, as spreadsheets
/// write when saving UTF-8, is not part of the first column's name.
pub fn parse(format: Format, text: &str) -> Result<ImportDoc> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    match format {
        Format::Csv => parse_csv(text),
        Format::Markdown => parse_markdown(text),
        Format::BomToml => parse_bom_toml(text),
    }
}

/// One CSV cell. Text that a spreadsheet would run as a formula, or that
/// starts with a quote mark itself, is written after a quote mark, which an
/// import of the harness's CSV takes off again.
fn csv_field(field: &str) -> String {
    let guarded;
    let field = if field.starts_with(FORMULA_START) || field.starts_with('\'') {
        guarded = format!("'{field}");
        guarded.as_str()
    } else {
        field
    };
    if field.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", field.replace('"', "\"\""))
    } else {
        field.to_owned()
    }
}

fn render_table(format: Format, header: &[&str], rows: &[Vec<String>]) -> String {
    let mut out = String::new();
    match format {
        Format::Markdown => {
            let cell = |text: &str| text.replace('|', "\\|").replace(['\n', '\r'], " ");
            out.push_str(&format!("| {} |\n", header.join(" | ")));
            out.push_str(&format!("|{}\n", "---|".repeat(header.len())));
            for row in rows {
                let cells: Vec<String> = row.iter().map(|field| cell(field)).collect();
                out.push_str(&format!("| {} |\n", cells.join(" | ")));
            }
        }
        _ => {
            out.push_str(&header.join(","));
            out.push('\n');
            for row in rows {
                let cells: Vec<String> = row.iter().map(|field| csv_field(field)).collect();
                out.push_str(&cells.join(","));
                out.push('\n');
            }
        }
    }
    out
}

fn toml_string(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => out.push_str(&format!("\\u{:04X}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn kind_and_reference(item: &Item) -> (&'static str, String) {
    let kind = match item {
        Item::PartRevision(_) => "part_revision",
        Item::ProductRevision(_) => "product_revision",
        Item::External(_) => "external",
        Item::Catalogue(_) => "catalogue",
    };
    (kind, item.reference())
}

fn text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

impl ProductState {
    /// Adds a file's rows to a product: catalogue items that do not exist
    /// yet, and one product revision with the new lines.
    pub(crate) fn plan_import(
        &self,
        product: ProductId,
        doc: ImportDoc,
        tenant: &TenantState,
    ) -> Result<(Vec<ProductEvent>, ToolResult)> {
        let record = self.product(&product)?;
        if doc.rows.len() > MAX_LINES {
            return Err(Error::invalid(
                "import file",
                format!("has more than {MAX_LINES} rows"),
            ));
        }
        let parent = record.revisions.last().cloned();
        let mut lines: Vec<Line> = match &parent {
            Some(parent) => self
                .revisions
                .get(parent)
                .map(|c| c.lines.clone())
                .unwrap_or_default(),
            None => Vec::new(),
        };
        let mut used: BTreeSet<Designator> =
            lines.iter().map(|line| line.designator.clone()).collect();
        // The lines the revision already holds. A row for one of their items
        // is refused, so the same file imported again adds nothing; two rows
        // of the file may name one item, as a revision may hold it twice.
        let carried = lines.len();
        let mut next_number = 1u32;
        let mut events = Vec::new();
        let mut adding: BTreeMap<CatalogueId, CatalogueItem> = BTreeMap::new();
        let (mut imported, mut refused, mut reused, mut links) =
            (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        let mut classed_part = BTreeSet::new();
        for row in &doc.rows {
            let mut reusing = None;
            // A new catalogue item is added only once its row is accepted.
            let mut new_item = None;
            let mut refuse = |reason: String| {
                refused.push(json!({ "at": row.at, "name": row.name, "reason": reason }))
            };
            let quantity = match parse_quantity(&row.quantity, row.unit.as_deref()) {
                Ok(quantity) => quantity,
                Err(reason) => {
                    refuse(reason);
                    continue;
                }
            };
            let item = match (row.kind.as_deref(), row.reference.as_deref()) {
                (
                    Some(kind @ ("part_revision" | "product_revision" | "external")),
                    Some(reference),
                ) => {
                    let Ok(digest) = Digest::parse(reference) else {
                        refuse(format!("reference {reference:?} is not a hash"));
                        continue;
                    };
                    let (item, known) = match kind {
                        "part_revision" => (
                            Item::PartRevision(digest.clone()),
                            tenant.revisions.contains_key(&digest),
                        ),
                        "product_revision" => (
                            Item::ProductRevision(digest.clone()),
                            self.revisions.contains_key(&digest),
                        ),
                        _ => (
                            Item::External(digest.clone()),
                            tenant.artifacts.contains_key(&digest),
                        ),
                    };
                    if !known {
                        refuse(format!("{kind} {digest} was not found"));
                        continue;
                    }
                    item
                }
                (Some(kind), _) if kind != "catalogue" => {
                    refuse(format!(
                        "kind {kind:?} is not known, or its reference is missing"
                    ));
                    continue;
                }
                _ => {
                    // A stated reference or id is the catalogue id as
                    // written; only a free-text name is turned into one.
                    let id = match (row.kind.as_deref(), &row.reference, &row.id) {
                        (Some(_), Some(reference), _) => match CatalogueId::parse(reference) {
                            Ok(id) => Some(id),
                            Err(error) => {
                                refuse(format!("reference {reference:?}: {error}"));
                                continue;
                            }
                        },
                        (_, Some(stated), _) | (_, None, Some(stated)) => {
                            CatalogueId::parse(stated).ok().or_else(|| slug(stated))
                        }
                        (_, None, None) => slug(&row.name),
                    };
                    let Some(id) = id else {
                        refuse("it has no name to make an identifier from".to_owned());
                        continue;
                    };
                    if row.name.trim().is_empty() {
                        refuse("it has no name".to_owned());
                        continue;
                    }
                    let content = CatalogueItem {
                        name: row.name.trim().to_owned(),
                        class: row.class.clone().unwrap_or_else(|| "part".to_owned()),
                        standard: row.standard.clone(),
                        attributes: row.attributes.clone(),
                    };
                    let existing = self
                        .sourcing
                        .catalogue
                        .get(&id)
                        .map(|record| &record.content);
                    // A table carries no attributes, so the name, and the
                    // class and standard where the row states them, are what
                    // it can agree on.
                    let agrees = |known: &CatalogueItem| {
                        known.name == content.name
                            && row.class.as_ref().is_none_or(|class| class == &known.class)
                            && row
                                .standard
                                .as_ref()
                                .is_none_or(|standard| known.standard.as_ref() == Some(standard))
                    };
                    match (existing, adding.get(&id)) {
                        (Some(known), _)
                            if known == &content
                                || (content.attributes.is_empty() && agrees(known)) =>
                        {
                            reusing = Some(id.to_string());
                        }
                        (Some(_), _) => {
                            refuse(format!(
                                "catalogue item {id} exists with a different specification"
                            ));
                            continue;
                        }
                        // Added by an earlier row of this file: a second line of
                        // the same item, when the rows agree on it.
                        (None, Some(known)) if known == &content => {}
                        (None, Some(_)) => {
                            refuse(format!(
                                "catalogue item {id} appears more than once in the file with different specifications"
                            ));
                            continue;
                        }
                        (None, None) => {
                            let added = SourcingEvent::CatalogueItemAdded {
                                item: id.clone(),
                                content,
                            };
                            if let Err(error) = self.sourcing.check(&added, self, tenant) {
                                refuse(error.to_string());
                                continue;
                            }
                            if let SourcingEvent::CatalogueItemAdded { item, content } = added {
                                new_item = Some((item, content));
                            }
                        }
                    }
                    Item::Catalogue(id)
                }
            };
            if let Some(line) = lines.iter().take(carried).find(|line| line.item == item) {
                refuse(format!("the item is already line {}", line.designator));
                continue;
            }
            let designator = match row.designator.as_deref() {
                Some(stated) => match Designator::parse(stated) {
                    Ok(designator) if !used.contains(&designator) => designator,
                    Ok(designator) => {
                        refuse(format!("designator {designator} is already used"));
                        continue;
                    }
                    Err(error) => {
                        refuse(error.to_string());
                        continue;
                    }
                },
                None => loop {
                    let candidate = Designator::parse(&format!("B{next_number:03}"))?;
                    next_number += 1;
                    if !used.contains(&candidate) {
                        break candidate;
                    }
                },
            };
            let route = match row.route.as_deref() {
                None if matches!(item, Item::Catalogue(_)) => Route::Buy,
                None => Route::Make,
                Some(stated) => match serde_json::from_value(Value::String(stated.to_owned())) {
                    Ok(route) => route,
                    Err(_) => {
                        refuse(format!("route {stated:?} is not make, buy or buy_custom"));
                        continue;
                    }
                },
            };
            let line = Line {
                designator,
                item,
                quantity,
                route,
                note: row.note.clone().filter(|note| !note.trim().is_empty()),
                placements: Vec::new(),
            };
            // The checks the revision gets as a whole, row by row, so one bad
            // row is refused alone. A new catalogue item is not stored yet,
            // so its line is not looked up.
            let checked = if lines.len() >= MAX_LINES {
                Err(Error::invalid(
                    "product revision",
                    format!("would have more than {MAX_LINES} lines; split it into sub-assemblies"),
                ))
            } else if line
                .note
                .as_deref()
                .is_some_and(|note| note.len() > MAX_FIELD_LEN)
            {
                Err(Error::invalid(
                    "line note",
                    format!("exceeds maximum length of {MAX_FIELD_LEN} bytes"),
                ))
            } else if matches!(line.item, Item::Catalogue(_)) {
                Ok(())
            } else {
                self.check_line(&line, &product, tenant)
            };
            if let Err(error) = checked {
                refuse(error.to_string());
                continue;
            }
            for link in &row.links {
                links.push(json!({ "at": row.at, "item": line.item.reference(), "url": link }));
            }
            reused.extend(reusing);
            used.insert(line.designator.clone());
            imported.push(json!({ "at": row.at, "designator": line.designator, "item": line.item, "quantity": line.quantity }));
            lines.push(line);
            if let Some((id, content)) = new_item {
                if row.class.is_none() {
                    classed_part.insert(id.clone());
                }
                adding.insert(id, content);
            }
        }
        if imported.is_empty() {
            let first = refused.first().map_or_else(
                || "the file has no rows".to_owned(),
                |entry| format!("{}: {}", text(&entry["at"]), text(&entry["reason"])),
            );
            return Err(Error::invalid(
                "import",
                format!(
                    "no row could be imported ({} refused; first, {first})",
                    refused.len()
                ),
            ));
        }
        let added: Vec<String> = adding.keys().map(ToString::to_string).collect();
        let given_part: Vec<String> = classed_part.iter().map(ToString::to_string).collect();
        for (item, content) in adding {
            events.push(ProductEvent::Sourcing {
                record: SourcingEvent::CatalogueItemAdded { item, content },
            });
        }
        lines.sort_by(|a, b| a.designator.cmp(&b.designator));
        let content = ProductRevisionContent {
            product: product.clone(),
            parent,
            lines,
        };
        let revision = content.id()?;
        events.push(ProductEvent::RevisionCreated {
            revision: revision.clone(),
            content,
        });
        let mut result = ToolResult::success(format!(
            "Imported {} line(s) into product {product} as revision {revision}; {} row(s) refused.",
            imported.len(),
            refused.len()
        ))
        .meta("product", product.as_str())
        .meta("product_revision", revision.as_str())
        .meta("imported", imported)
        .meta("catalogue_items_added", json!(added))
        .meta("catalogue_items_reused", json!(reused))
        .meta("catalogue_items_given_class_part", json!(given_part))
        .meta("links_not_imported", json!(links))
        .meta("not_imported", json!(doc.not_imported));
        for entry in &refused {
            result.findings.push(format!(
                "Refused {} ({}): {}.",
                text(&entry["at"]),
                text(&entry["name"]),
                text(&entry["reason"])
            ));
        }
        result = result.meta("refused", refused);
        if !given_part.is_empty() {
            result.findings.push(format!(
                "{} new catalogue item(s) had no class in the file and were given the class \"part\": {}.",
                given_part.len(),
                given_part.join(", ")
            ));
        }
        if !links.is_empty() {
            result.findings.push(format!(
                "{} supplier link(s) were not imported: an offer needs a capture of its listing. Record each with offer.record.",
                links.len()
            ));
        }
        for entry in &doc.not_imported {
            result.findings.push(format!("Not imported: {entry}."));
        }
        Ok((events, result))
    }

    /// Writes a product revision's bill of materials, or its cost at one
    /// build quantity, as text.
    pub(crate) fn plan_export(
        &self,
        revision: &Digest,
        format: Format,
        cost_at: Option<u32>,
        tenant: &TenantState,
        env: &Env<'_>,
    ) -> Result<ToolResult> {
        let content = self.revision(revision)?;
        let body =
            match (cost_at, format) {
                (Some(_), Format::BomToml) => return Err(Error::invalid(
                    "export",
                    "bom.toml holds a parts list, not a cost; export the cost as csv or markdown",
                )),
                (Some(build), _) => self.export_cost(revision, build, format, tenant, env)?,
                (None, Format::BomToml) => self.export_bom_toml(content, env),
                (None, _) => {
                    let rows: Vec<Vec<String>> = content
                        .lines
                        .iter()
                        .map(|line| {
                            let (kind, reference) = kind_and_reference(&line.item);
                            vec![
                                line.designator.to_string(),
                                kind.to_owned(),
                                reference,
                                text(&self.describe(&line.item, tenant)["name"]),
                                line.quantity.value.to_string(),
                                line.quantity.unit.as_str().to_owned(),
                                text(&json!(line.route)),
                                line.note.clone().unwrap_or_default(),
                            ]
                        })
                        .collect();
                    render_table(
                        format,
                        &[
                            "Designator",
                            "Kind",
                            "Reference",
                            "Name",
                            "Quantity",
                            "Unit",
                            "Route",
                            "Note",
                        ],
                        &rows,
                    )
                }
            };
        Ok(ToolResult::success(format!(
            "Exported product {} revision {revision} as {}.",
            content.product,
            text(&json!(format))
        ))
        .meta("product_revision", revision.as_str())
        .meta("format", json!(format))
        .meta("text", body))
    }

    fn export_cost(
        &self,
        revision: &Digest,
        build: u32,
        format: Format,
        tenant: &TenantState,
        env: &Env<'_>,
    ) -> Result<String> {
        let (build, _) = self.sourcing.cost_at(revision, build, self, tenant, env)?;
        let amounts = |amount: Option<Amount>| match amount {
            Some(amount) => {
                [amount.ex_gst_cents, amount.gst_cents, amount.incl_gst_cents].map(dollars)
            }
            None => [String::new(), String::new(), String::new()],
        };
        let mut rows = Vec::new();
        for line in &build.lines {
            let (kind, reference) = kind_and_reference(&line.item);
            let mut row = vec![
                text(&line.described["name"]),
                kind.to_owned(),
                reference,
                text(&json!(line.route)),
                crate::product::micro_text(line.need),
                line.unit.as_str().to_owned(),
                line.cost.basis.to_owned(),
            ];
            row.extend(amounts(line.cost.to_buy));
            row.extend(amounts(line.cost.consumed));
            row.push(text(&line.cost.detail["supplier"]));
            row.push(if line.cost.stale { "yes" } else { "no" }.to_owned());
            row.push(line.cost.missing.clone().unwrap_or_default());
            rows.push(row);
        }
        let complete = build.complete;
        let mut total = vec![
            format!(
                "Priced total ({})",
                if complete { "complete" } else { "INCOMPLETE" }
            ),
            String::new(),
            String::new(),
            String::new(),
            build.build_quantity.to_string(),
            "builds".to_owned(),
            String::new(),
        ];
        total.extend(amounts(Some(build.priced_to_buy)));
        total.extend(amounts(Some(build.priced_consumed)));
        total.extend([String::new(), String::new(), String::new()]);
        if !complete {
            if let Some(last) = total.last_mut() {
                *last = format!(
                    "{} unpriced, {} estimated, {} stale",
                    build.unpriced_lines, build.estimated_lines, build.stale_lines
                );
            }
        }
        rows.push(total);
        Ok(render_table(
            format,
            &[
                "Name",
                "Kind",
                "Reference",
                "Route",
                "Need",
                "Unit",
                "Basis",
                "To buy ex GST (NZD)",
                "To buy GST",
                "To buy incl GST",
                "Consumed ex GST (NZD)",
                "Consumed GST",
                "Consumed incl GST",
                "Supplier",
                "Stale",
                "Missing",
            ],
            &rows,
        ))
    }

    /// cad-to-bom's `bom.toml`: catalogue lines as parts, with usable offers
    /// as links. Lines it has no place for are written as comments.
    fn export_bom_toml(&self, content: &ProductRevisionContent, env: &Env<'_>) -> String {
        let mut out = String::new();
        let name = self
            .products
            .get(&content.product)
            .map_or("", |product| product.name.as_str());
        out.push_str(&format!(
            "title = {}\ncurrency = {}\n",
            toml_string(name),
            toml_string(BASE_CURRENCY)
        ));
        let mut left_out = Vec::new();
        for line in &content.lines {
            let Item::Catalogue(id) = &line.item else {
                let (kind, reference) = kind_and_reference(&line.item);
                left_out.push(format!(
                    "# {} {} {} x{} {}",
                    line.designator,
                    kind,
                    reference,
                    line.quantity.value,
                    line.quantity.unit.as_str()
                ));
                continue;
            };
            let Some(record) = self.sourcing.catalogue.get(id) else {
                continue;
            };
            out.push_str("\n[[parts]]\n");
            out.push_str(&format!("id = {}\n", toml_string(id.as_str())));
            out.push_str(&format!(
                "section = {}\n",
                toml_string(&record.content.class)
            ));
            out.push_str(&format!("name = {}\n", toml_string(&record.content.name)));
            if let Some(standard) = &record.content.standard {
                out.push_str(&format!("standard = {}\n", toml_string(standard)));
            }
            if line.quantity.unit == Unit::Each {
                out.push_str(&format!("qty = {}\n", line.quantity.value));
            } else {
                out.push_str(&format!(
                    "qty = {}\n",
                    toml_string(&format!(
                        "{} {}",
                        line.quantity.value,
                        line.quantity.unit.as_str()
                    ))
                ));
            }
            if let Some(note) = &line.note {
                out.push_str(&format!("notes = {}\n", toml_string(note)));
            }
            if !record.content.attributes.is_empty() {
                let specs: Vec<String> = record
                    .content
                    .attributes
                    .iter()
                    .map(|(key, value)| match value {
                        // A unit the suffixes cover is written as cad-to-bom
                        // writes it; any other is kept exactly as recorded.
                        // So is one whose suffixed key is the name of another
                        // attribute, or the key would be written twice.
                        AttrValue::Measure { value, unit }
                            if SPEC_UNITS.contains(&unit.as_str())
                                && reads_back_as_float(value)
                                && !record
                                    .content
                                    .attributes
                                    .contains_key(&format!("{key}_{unit}")) =>
                        {
                            format!("{} = {value}", toml_string(&format!("{key}_{unit}")))
                        }
                        AttrValue::Measure { value, unit } => format!(
                            "{} = {{ value = {}, unit = {} }}",
                            toml_string(key),
                            toml_string(&value.to_string()),
                            toml_string(unit)
                        ),
                        AttrValue::Text { text } => {
                            format!("{} = {}", toml_string(key), toml_string(text))
                        }
                    })
                    .collect();
                out.push_str(&format!("specs = {{ {} }}\n", specs.join(", ")));
            }
            for (_, offer) in self.sourcing.offers.iter().filter(|(_, offer)| {
                offer.content.spec.item == line.item
                    && matches!(
                        self.sourcing.standing(offer),
                        "match" | "approved_alternate"
                    )
                    && !self.sourcing.is_stale(offer, env.now_ms)
            }) {
                let spec = &offer.content.spec;
                out.push_str("\n[[parts.links]]\n");
                out.push_str(&format!(
                    "market = {}\nurl = {}\n",
                    toml_string(&spec.supplier),
                    toml_string(&spec.url)
                ));
                if let Some(price) = spec
                    .price
                    .as_ref()
                    .filter(|price| two_decimal(&price.currency))
                {
                    out.push_str(&format!(
                        "price = {}\ncurrency = {}\n",
                        dollars(price.minor_units),
                        toml_string(&price.currency)
                    ));
                    if price.gst == Gst::Excluded {
                        out.push_str("# price excludes GST\n");
                    }
                }
                if let Some(pack) = spec.pack.filter(|pack| pack.unit == Unit::Each) {
                    out.push_str(&format!("pack = {}\n", pack.value));
                }
            }
        }
        if !left_out.is_empty() {
            out.push_str(
                "\n# Lines with no place in bom.toml: designator, kind, reference, quantity.\n",
            );
            out.push_str(&left_out.join("\n"));
            out.push('\n');
        }
        out
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn a_csv_with_carriage_return_line_ends_reads_every_row() {
        for text in [
            "Name,Qty\rM5 screw,4\rM4 nut,2\r",
            "Name,Qty\r\nM5 screw,4\r\nM4 nut,2\r\n",
        ] {
            let doc = parse(Format::Csv, text).unwrap();
            let names: Vec<&str> = doc.rows.iter().map(|row| row.name.as_str()).collect();
            assert_eq!(names, ["M5 screw", "M4 nut"], "{text:?}");
        }
    }

    #[test]
    fn a_quantity_is_a_count_or_a_number_with_a_known_unit() {
        let q = |text: &str, unit: Option<&str>| parse_quantity(text, unit).unwrap();
        assert_eq!(
            (q("4", None).value.to_string(), q("4", None).unit),
            ("4".into(), Unit::Each)
        );
        assert_eq!(
            (q("1 m", None).value.to_string(), q("1 m", None).unit),
            ("1000".into(), Unit::Mm)
        );
        assert_eq!(q("2.5kg", None).value.to_string(), "2500");
        assert_eq!(
            (
                q("250", Some("ml")).value.to_string(),
                q("250", Some("ml")).unit
            ),
            ("250".into(), Unit::Ml)
        );
        for text in ["~60", "4 + 2", "about 60", "", "1.5", "3 boxes", "-2"] {
            assert!(parse_quantity(text, None).is_err(), "{text:?} was accepted");
        }
    }

    #[test]
    fn csv_fields_may_be_quoted() {
        let rows =
            csv_rows("Name,Qty\r\n\"Screw, M5 \"\"long\"\"\",4\n\n\"two\nlines\",1\n").unwrap();
        assert_eq!(rows[1], ["Screw, M5 \"long\"", "4"]);
        assert_eq!(rows[2], ["two\nlines", "1"]);
        assert_eq!(rows.len(), 3);
        assert!(csv_rows("\"open").is_err());
        assert_eq!(csv_field("a,b"), "\"a,b\"");
    }

    #[test]
    fn a_guarded_csv_cell_reads_back_as_written() {
        for text in ["=1+1", "-10 C rated", "'=already quoted", "'plain", "''"] {
            let rows = csv_rows(&format!("Note\n{}\n", csv_field(text))).unwrap();
            assert_eq!(rows[1], [text], "{text:?}");
        }
    }

    #[test]
    fn a_bom_toml_spec_key_with_a_unit_suffix_is_a_number_with_that_unit() {
        let doc = parse_bom_toml(
            r#"
title = "Snow blower"
[[parts]]
section = "drive"
name = "608-2RS bearing"
qty = 2
specs = { bore_mm = 8, od_mm = 22.0, seal = "2RS", teeth = 20 }
[[parts.links]]
market = "amazon.ca"
url = "https://example.com/bearing"
[[parts]]
name = "GT2 belt"
qty = "1 m"
[[printed]]
paths = ["STL/*.stl"]
"#,
        )
        .unwrap();
        assert_eq!(doc.rows.len(), 2);
        let bearing = &doc.rows[0];
        assert_eq!(bearing.class.as_deref(), Some("drive"));
        assert_eq!(bearing.quantity, "2");
        assert_eq!(
            bearing.attributes["bore"],
            AttrValue::Measure {
                value: Decimal::parse("8").unwrap(),
                unit: "mm".into()
            }
        );
        assert_eq!(
            bearing.attributes["od"],
            AttrValue::Measure {
                value: Decimal::parse("22").unwrap(),
                unit: "mm".into()
            }
        );
        assert_eq!(
            bearing.attributes["seal"],
            AttrValue::Text { text: "2RS".into() }
        );
        // A bare number has no unit to give it, so it stays as written.
        assert_eq!(
            bearing.attributes["teeth"],
            AttrValue::Text { text: "20".into() }
        );
        assert_eq!(bearing.links, ["https://example.com/bearing"]);
        assert_eq!(doc.rows[1].quantity, "1 m");
        assert_eq!(doc.not_imported.len(), 1);
        assert!(parse_bom_toml("parts = 3").is_err());
        assert!(parse_bom_toml("not toml [").is_err());
    }

    #[test]
    fn two_spec_keys_for_one_attribute_keep_the_first_and_report_the_other() {
        let doc = parse_bom_toml(
            "[[parts]]\nname = \"Bearing\"\nqty = 1\nspecs = { bore_mm = 8, bore_in = 0.315, bore = \"H7\" }\n",
        )
        .unwrap();
        // Keys are read in order: bore, bore_in, bore_mm.
        assert_eq!(
            doc.rows[0].attributes,
            BTreeMap::from([("bore".to_owned(), AttrValue::Text { text: "H7".into() })])
        );
        assert_eq!(doc.not_imported.len(), 2, "{:?}", doc.not_imported);
        assert!(
            doc.not_imported[0].contains("bore_in"),
            "{:?}",
            doc.not_imported
        );
    }

    #[test]
    fn a_markdown_table_reads_by_column_name() {
        let doc = parse_markdown("# BOM\n\n| Qty | Part | Notes |\n|---|---|---|\n| 4 | M5 \\| screw | zinc |\n| ~60 | Zip ties | |\n\nAfter.\n| 1 | ignored |\n").unwrap();
        assert_eq!(doc.rows.len(), 2);
        assert_eq!(doc.rows[0].name, "M5 | screw");
        assert_eq!(doc.rows[0].note.as_deref(), Some("zinc"));
        assert_eq!(doc.rows[1].quantity, "~60");
        // The line after the text is a table with other columns: reported.
        assert_eq!(doc.not_imported.len(), 1);
        assert!(parse_markdown("no table here").is_err());
        assert!(parse_markdown("| Part |\n|---|\n| x |\n").is_err());
    }

    #[test]
    fn a_markdown_row_is_reported_at_its_line_in_the_file() {
        let doc = parse_markdown(
            "# Parts\n\n| Qty | Part |\n|---|---|\n| 4 | Screw |\n\n## More\n\n| qty | part |\n|---|---|\n| 1 | Motor |\n",
        )
        .unwrap();
        let at: Vec<&str> = doc.rows.iter().map(|row| row.at.as_str()).collect();
        assert_eq!(at, ["line 5", "line 11"]);
    }

    #[test]
    fn a_slug_is_a_valid_identifier() {
        assert_eq!(
            slug("608-2RS Bearing (sealed)").unwrap().as_str(),
            "608-2rs-bearing-sealed"
        );
        assert!(slug("  ---  ").is_none());
        assert!(slug(&"x".repeat(200)).unwrap().as_str().len() <= 64);
    }
}
