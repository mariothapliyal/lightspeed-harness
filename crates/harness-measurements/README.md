# harness-measurements

Reads a measurement or simulation report (CSV or JSON) into named metric values with units, so the numbers of an R&D trial come from a file instead of being typed.

```rust
use harness_measurements::{read_path, MetricKind, ReadOptions, Unit};

let report = read_path(path, ReadOptions::expecting(MetricKind::Measured))?;
let seconds = report.value_in("cycle_time", Unit::Second)?;
```

A `Report` holds its kind (`measured` or `simulated`), the SHA-256 of the file's bytes (the digest the artifact store files it under), any file-level notes and a list of metrics. Each `Metric` has a name, a value, a unit, an optional sample label, optional metrology metadata (`uncertainty`, `nominal`, `upper_tol`, `lower_tol`, `feature`, `datum`) and the place in the file it was read from.

The crate only reads files. It does not write to the hub, and nothing in the harness calls it yet.

## Accepted files

**CSV, long form**: one metric per row. Columns `name` (or `metric`), `value` and `unit`; optional `sample`, `kind`, `uncertainty`, `nominal`, `upper_tol`, `lower_tol`, `feature` and `datum`; other columns are ignored.

```csv
# kind: measured
metric,value,unit,note
bore_diameter,12.007,mm,"nominal 12, H7"
cycle_time,4.5,min,
```

**CSV, wide form**: one metric per column headed `name [unit]`, one sample per row. A `sample` column labels the rows; without it, rows of a multi-row file are numbered from 1. An empty cell is no reading.

```csv
sample,cycle_time [s],peak_spindle_load [%]
adaptive_6mm,312.5,64
adaptive_8mm,281.0,81
```

**JSON**: `metrics` is a list of `{"name", "value", "unit", "sample"?}` or a map from name to `{"value", "unit"}`, with optional metrology fields (`uncertainty`, `nominal`, `upper_tol`, `lower_tol`, `feature`, `datum`). Top-level `kind` is optional when the caller states it, and optional `notes` (string or list of strings) are preserved on the `Report`.

```json
{"kind": "simulated", "metrics": [{"name": "cycle_time", "value": 312.5, "unit": "s"}]}
```

In CSV, lines starting with `#` above the header row are comments: `# kind: measured` or `# kind: simulated` declares the kind, and other non-empty comments are preserved in `Report::notes`. Metrics are returned in file order in every format. Files are UTF-8 and at most 16 MiB.

## What is refused

A reader returns an error, never a guessed value, when:

- a metric has no unit or a unit outside the list below;
- a value is not a finite number (text, `nan`, `inf`, a decimal comma, a number in a JSON string);
- the same metric and sample appear twice;
- neither the file nor the caller says whether it is measured or simulated, or they disagree, or one file holds both;
- a CSV row has a different number of fields from the header, or its quoting is broken;
- a long-form CSV has two `name`/`metric`, `value`, `unit`, `sample`, `kind`, `uncertainty`, `nominal`, `upper_tol`, `lower_tol`, `feature` or `datum` columns, or a JSON object repeats a key;
- a CSV line (including a `#` comment line) ends in a carriage return without a line feed;
- a CSV line below the header row starts with `#` (comments go above the header; quote a name that starts with `#`);
- `uncertainty` is negative or `lower_tol > upper_tol`;
- the file has no metrics, or the extension is not `.csv` or `.json`.

## Units

Symbols are case-sensitive. Values convert only within one row of this table.

| Quantity | Units |
|---|---|
| Length | `mm`, `um` (`µm`, `micron`), `m`, `in` (`inch`), `uin` (`µin`, `microinch`) |
| Time | `s` (`sec`), `ms`, `min`, `h` (`hr`) |
| Linear speed | `mm/min`, `m/min`, `mm/s`, `in/min` (`ipm`), `sfm` (`SFM`, `ft/min`) |
| Feed per revolution | `mm/rev`, `in/rev` |
| Feed per tooth | `mm/tooth`, `in/tooth` |
| Rotational speed | `rpm` (`RPM`, `rev/min`, `1/min`) |
| Force | `N`, `kN`, `lbf` |
| Torque | `Nm` (`N.m`, `N·m`, `N*m`) |
| Power | `W`, `kW`, `hp` (`HP`) |
| Temperature | `degC` (`°C`, `C`), `degF` (`°F`, `F`), `K` |
| Angle | `deg` (`°`), `rad`, `mrad` |
| Stress / pressure | `Pa`, `kPa`, `MPa`, `GPa`, `N/mm2` (`N/mm^2`, `N/mm²`) |
| Frequency | `Hz` (`1/s`), `kHz` |
| Area | `mm2` (`mm^2`, `mm²`), `cm2` (`cm^2`, `cm²`), `m2` (`m^2`, `m²`) |
| Stiffness | `N/mm` |
| Current | `A` |
| Voltage | `V` |
| Volume | `mm3`, `cm3` |
| Removal rate | `mm3/min`, `cm3/min` |
| Mass | `g`, `kg` |
| Ratio | `1` (`ratio`), `%` (`percent`) |
| Count | `count` |
