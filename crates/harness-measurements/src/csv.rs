use crate::error::ReadError;
use crate::report::{declare, finite, unit, validate_metrology, Metric, MetricKind, Parsed};
use crate::unit::Unit;

struct Record {
    line: usize,
    fields: Vec<String>,
}

struct RawCsv {
    records: Vec<Record>,
    kind: Option<MetricKind>,
    notes: Vec<String>,
}

fn error(line: usize, reason: impl Into<String>) -> ReadError {
    ReadError::Csv {
        line,
        reason: reason.into(),
    }
}

/// Splits RFC 4180 text into records. Blank lines are skipped. Before the
/// header row a line that starts with `#` is a comment; `# kind: simulated`
/// declares the kind, and other non-empty comments are kept in `notes`.
/// After the header such a line is refused, because skipping it could drop
/// a reading whose name starts with `#`.
fn records(text: &str) -> Result<RawCsv, ReadError> {
    let mut records = Vec::new();
    let mut kind = None;
    let mut notes = Vec::new();
    let mut chars = text.chars().peekable();
    let mut line = 1;
    while chars.peek().is_some() {
        let start = line;
        if chars.peek() == Some(&'#') {
            if !records.is_empty() {
                return Err(error(
                    line,
                    "line starts with `#` after the header row: comments go above the header, \
                     and a name that starts with `#` must be quoted",
                ));
            }
            let mut comment = String::new();
            while let Some(c) = chars.next() {
                if c == '\r' {
                    if chars.peek() == Some(&'\n') {
                        chars.next();
                        break;
                    }
                    return Err(error(line, "carriage return without a line feed"));
                }
                if c == '\n' {
                    break;
                }
                comment.push(c);
            }
            line += 1;
            let body = comment.strip_prefix('#').unwrap_or(&comment).trim();
            if let Some((key, value)) = body.split_once(':') {
                if key.trim().eq_ignore_ascii_case("kind") {
                    declare(&mut kind, MetricKind::parse(value)?)?;
                    continue;
                }
            }
            if !body.is_empty() {
                notes.push(body.to_string());
            }
            continue;
        }
        let mut fields = Vec::new();
        let mut field = String::new();
        let mut quoted = false;
        let mut was_quoted = false;
        loop {
            match chars.next() {
                None if quoted => return Err(error(start, "quoted field is never closed")),
                None => break,
                Some('"') if quoted => {
                    if chars.peek() == Some(&'"') {
                        chars.next();
                        field.push('"');
                    } else {
                        quoted = false;
                        while matches!(chars.peek(), Some(' ' | '\t')) {
                            chars.next();
                        }
                        if !matches!(chars.peek(), None | Some(',' | '\n' | '\r')) {
                            return Err(error(line, "text follows a closing quote"));
                        }
                    }
                }
                Some(c) if quoted => {
                    if c == '\n' {
                        line += 1;
                    }
                    field.push(c);
                }
                Some('"') if !was_quoted && field.chars().all(|c| c == ' ' || c == '\t') => {
                    field.clear();
                    quoted = true;
                    was_quoted = true;
                }
                Some('"') => return Err(error(line, "quote inside an unquoted field")),
                Some(',') => {
                    fields.push(std::mem::take(&mut field));
                    was_quoted = false;
                }
                Some('\r') if chars.peek() == Some(&'\n') => {}
                Some('\r') => return Err(error(line, "carriage return without a line feed")),
                Some('\n') => {
                    line += 1;
                    break;
                }
                Some(c) => field.push(c),
            }
        }
        fields.push(field);
        let blank = fields.len() == 1 && fields[0].trim().is_empty() && !was_quoted;
        if !blank {
            records.push(Record {
                line: start,
                fields: fields
                    .into_iter()
                    .map(|field| field.trim().to_string())
                    .collect(),
            });
        }
    }
    Ok(RawCsv {
        records,
        kind,
        notes,
    })
}

fn number(name: &str, location: &str, text: &str) -> Result<f64, ReadError> {
    let bad = || ReadError::BadValue {
        name: name.to_string(),
        location: location.to_string(),
        text: text.to_string(),
    };
    // `f64::from_str` also reads "inf" and "nan"; `finite` refuses those.
    let value: f64 = text.parse().map_err(|_| bad())?;
    finite(name, location, value, text)
}

fn optional_number(
    name: &str,
    location: &str,
    row: &Record,
    col: Option<usize>,
) -> Result<Option<f64>, ReadError> {
    let Some(at) = col else { return Ok(None) };
    let text = &row.fields[at];
    if text.is_empty() {
        Ok(None)
    } else {
        Ok(Some(number(name, location, text)?))
    }
}

fn optional_text(row: &Record, col: Option<usize>) -> Option<String> {
    col.map(|at| row.fields[at].clone())
        .filter(|text| !text.is_empty())
}

fn column(header: &[String], names: &[&str]) -> Option<usize> {
    header
        .iter()
        .position(|field| names.iter().any(|name| field.eq_ignore_ascii_case(name)))
}

fn nonempty_name(name: &str, location: &str) -> Result<String, ReadError> {
    if name.is_empty() {
        Err(ReadError::EmptyName {
            location: location.to_string(),
        })
    } else {
        Ok(name.to_string())
    }
}

/// One metric per row: `name` (or `metric`), `value`, `unit`, and optionally
/// `sample`, `kind`, `uncertainty`, `nominal`, `upper_tol`, `lower_tol`,
/// `feature` and `datum`. Other columns are ignored.
fn long(
    header: &Record,
    rows: &[Record],
    columns: (usize, usize, usize),
    kind: &mut Option<MetricKind>,
) -> Result<Vec<Metric>, ReadError> {
    let (name_at, value_at, unit_at) = columns;
    for names in [
        &["name", "metric"][..],
        &["value"],
        &["unit"],
        &["sample"],
        &["kind"],
        &["uncertainty"],
        &["nominal"],
        &["upper_tol"],
        &["lower_tol"],
        &["feature"],
        &["datum"],
    ] {
        let matching: Vec<&str> = header
            .fields
            .iter()
            .filter(|field| names.iter().any(|name| field.eq_ignore_ascii_case(name)))
            .map(String::as_str)
            .collect();
        if matching.len() > 1 {
            return Err(error(
                header.line,
                format!("more than one {} column: {}", names[0], matching.join(", ")),
            ));
        }
    }
    let sample_at = column(&header.fields, &["sample"]);
    let kind_at = column(&header.fields, &["kind"]);
    let uncertainty_at = column(&header.fields, &["uncertainty"]);
    let nominal_at = column(&header.fields, &["nominal"]);
    let upper_tol_at = column(&header.fields, &["upper_tol"]);
    let lower_tol_at = column(&header.fields, &["lower_tol"]);
    let feature_at = column(&header.fields, &["feature"]);
    let datum_at = column(&header.fields, &["datum"]);
    let mut metrics = Vec::new();
    for row in rows {
        if row.fields.len() != header.fields.len() {
            return Err(error(
                row.line,
                format!(
                    "{} fields where the header has {}",
                    row.fields.len(),
                    header.fields.len()
                ),
            ));
        }
        let location = format!("line {}", row.line);
        let name = nonempty_name(&row.fields[name_at], &location)?;
        let value = number(&name, &location, &row.fields[value_at])?;
        let unit = unit(&name, &location, &row.fields[unit_at])?;
        if let Some(at) = kind_at {
            declare(kind, MetricKind::parse(&row.fields[at])?)?;
        }
        let sample = optional_text(row, sample_at);
        let uncertainty = optional_number(&name, &location, row, uncertainty_at)?;
        let nominal = optional_number(&name, &location, row, nominal_at)?;
        let upper_tol = optional_number(&name, &location, row, upper_tol_at)?;
        let lower_tol = optional_number(&name, &location, row, lower_tol_at)?;
        validate_metrology(&name, &location, uncertainty, lower_tol, upper_tol)?;
        let feature = optional_text(row, feature_at);
        let datum = optional_text(row, datum_at);
        metrics.push(Metric {
            name,
            value,
            unit,
            sample,
            location,
            uncertainty,
            nominal,
            upper_tol,
            lower_tol,
            feature,
            datum,
        });
    }
    Ok(metrics)
}

/// Splits a `name [unit]` header into its two parts.
fn bracketed(field: &str) -> Option<(&str, &str)> {
    let inner = field.strip_suffix(']')?;
    let (name, unit) = inner.rsplit_once('[')?;
    Some((name.trim(), unit.trim()))
}

/// One metric per column, headed `name [unit]`, and one sample per row. A
/// column headed `sample` labels the rows; without it, rows of a multi-row
/// file are numbered from 1. An empty cell means no reading for that sample.
fn wide(header: &Record, rows: &[Record]) -> Result<Vec<Metric>, ReadError> {
    let mut columns: Vec<Option<(String, Unit)>> = Vec::new();
    let mut sample_at = None;
    for (index, field) in header.fields.iter().enumerate() {
        let location = format!("line {}, column {}", header.line, index + 1);
        if field.eq_ignore_ascii_case("sample") && sample_at.is_none() {
            sample_at = Some(index);
            columns.push(None);
            continue;
        }
        let Some((name, symbol)) = bracketed(field) else {
            return Err(error(
                header.line,
                format!("column `{field}` has no unit; head it `{field} [unit]`"),
            ));
        };
        let name = nonempty_name(name, &location)?;
        let unit = unit(&name, &location, symbol)?;
        columns.push(Some((name, unit)));
    }
    let mut metrics = Vec::new();
    for (number_in_file, row) in rows.iter().enumerate() {
        if row.fields.len() != columns.len() {
            return Err(error(
                row.line,
                format!(
                    "{} fields where the header has {}",
                    row.fields.len(),
                    columns.len()
                ),
            ));
        }
        let sample = match sample_at {
            Some(at) if row.fields[at].is_empty() => {
                return Err(error(row.line, "sample label is empty"))
            }
            Some(at) => Some(row.fields[at].clone()),
            None if rows.len() > 1 => Some((number_in_file + 1).to_string()),
            None => None,
        };
        for (index, column) in columns.iter().enumerate() {
            let Some((name, unit)) = column else { continue };
            let cell = &row.fields[index];
            if cell.is_empty() {
                continue;
            }
            let location = format!("line {}, column {}", row.line, index + 1);
            metrics.push(Metric {
                name: name.clone(),
                value: number(name, &location, cell)?,
                unit: *unit,
                sample: sample.clone(),
                location,
                uncertainty: None,
                nominal: None,
                upper_tol: None,
                lower_tol: None,
                feature: None,
                datum: None,
            });
        }
    }
    Ok(metrics)
}

pub(crate) fn parse(text: &str) -> Result<Parsed, ReadError> {
    let RawCsv {
        records,
        mut kind,
        notes,
    } = records(text)?;
    let Some((header, rows)) = records.split_first() else {
        return Err(ReadError::Empty);
    };
    let long_columns = (
        column(&header.fields, &["name", "metric"]),
        column(&header.fields, &["value"]),
        column(&header.fields, &["unit"]),
    );
    let metrics = match long_columns {
        (Some(name), Some(value), Some(unit)) => {
            long(header, rows, (name, value, unit), &mut kind)?
        }
        _ if header.fields.iter().any(|field| bracketed(field).is_some()) => wide(header, rows)?,
        _ => return Err(ReadError::UnrecognisedLayout),
    };
    Ok(Parsed {
        kind,
        metrics,
        notes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A quoted field keeps its text as written, as on main: a bare carriage
    /// return is part of the text, and a line break inside quotes keeps its CR.
    #[test]
    fn a_quoted_field_keeps_carriage_returns_as_written() {
        let fields = |text: &str| -> Vec<Vec<String>> {
            records(text)
                .unwrap()
                .records
                .into_iter()
                .map(|record| record.fields)
                .collect()
        };
        let bare = "name,value,unit,note\nwidth,10,mm,\"a\rb\"\n";
        assert_eq!(fields(bare)[1][3], "a\rb");
        assert!(parse(bare).is_ok());

        let crlf = "name,value,unit,note\r\nwidth,10,mm,\"a\r\nb\"\r\n";
        assert_eq!(fields(crlf)[1][3], "a\r\nb");
        assert!(parse(crlf).is_ok());
    }
}
