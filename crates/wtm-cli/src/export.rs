//! `wtm history --json` and `--csv`: the recorded history for other programs.

use std::io::{self, Write};

use serde::Serialize;
use wtm_policy::{AppStats, Finding, MinuteRow};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Json,
    Csv,
}

/// A CSV column: its name and the value it takes from a row. The names are
/// the JSON ones, with nested values joined by an underscore.
type Column<T> = (&'static str, fn(&T) -> String);

const APP_COLUMNS: &[Column<AppStats>] = &[
    ("app", |s| s.app.clone()),
    ("minutes", |s| s.minutes.to_string()),
    ("cpu_avg", |s| s.cpu_avg.to_string()),
    ("cpu_p95", |s| s.cpu_p95.to_string()),
    ("cpu_peak", |s| s.cpu_peak.to_string()),
    ("gpu_avg", |s| s.gpu_avg.to_string()),
    ("gpu_p95", |s| s.gpu_p95.to_string()),
    ("mem_avg", |s| s.mem_avg.to_string()),
    ("mem_peak", |s| s.mem_peak.to_string()),
    ("mem_last", |s| s.mem_last.to_string()),
    ("mem_growth_per_hour", |s| s.mem_growth_per_hour.to_string()),
    ("mem_growth_fit", |s| s.mem_growth_fit.to_string()),
    ("cpu_core_seconds", |s| s.cpu_core_seconds.to_string()),
    ("handles_last", |s| s.handles_last.to_string()),
    ("handle_growth_per_hour", |s| {
        s.handle_growth_per_hour.to_string()
    }),
    ("handle_growth_fit", |s| s.handle_growth_fit.to_string()),
    ("threads_last", |s| s.threads_last.to_string()),
    ("thread_growth_per_hour", |s| {
        s.thread_growth_per_hour.to_string()
    }),
    ("thread_growth_fit", |s| s.thread_growth_fit.to_string()),
    ("net_rx", |s| s.net.rx.to_string()),
    ("net_tx", |s| s.net.tx.to_string()),
];

const MINUTE_COLUMNS: &[Column<MinuteRow>] = &[
    ("time", |r| time(r.minute)),
    ("minute", |r| r.minute.to_string()),
    ("cpu_avg", |r| r.cpu_avg.to_string()),
    ("cpu_peak", |r| r.cpu_peak.to_string()),
    ("gpu_avg", |r| r.gpu_avg.to_string()),
    ("mem_avg", |r| r.mem_avg.to_string()),
    ("mem_peak", |r| r.mem_peak.to_string()),
    ("processes", |r| r.processes.to_string()),
    ("handles_avg", |r| r.handles_avg.to_string()),
    ("threads_avg", |r| r.threads_avg.to_string()),
    ("net_rx", |r| r.net.rx.to_string()),
    ("net_tx", |r| r.net.tx.to_string()),
];

/// The UTC time of a minute since the Unix epoch, as ISO 8601.
fn time(minute: i64) -> String {
    minute
        .checked_mul(60)
        .and_then(|s| chrono::DateTime::from_timestamp(s, 0))
        .map(|t| t.format("%Y-%m-%dT%H:%M:%SZ").to_string())
        .unwrap_or_default()
}

/// Every app's summary; the findings are only in the JSON, since they are
/// a second table.
pub fn apps(
    format: Format,
    stats: &[AppStats],
    findings: &[Finding],
    out: &mut impl Write,
) -> io::Result<()> {
    #[derive(Serialize)]
    struct Report<'a> {
        apps: &'a [AppStats],
        findings: &'a [Finding],
    }
    match format {
        Format::Json => json(
            &Report {
                apps: stats,
                findings,
            },
            out,
        ),
        Format::Csv => csv(APP_COLUMNS, stats, out),
    }
}

/// One app's recorded minutes, oldest first.
pub fn minutes(
    format: Format,
    app: &str,
    rows: &[MinuteRow],
    out: &mut impl Write,
) -> io::Result<()> {
    #[derive(Serialize)]
    struct Minute<'a> {
        time: String,
        #[serde(flatten)]
        row: &'a MinuteRow,
    }
    #[derive(Serialize)]
    struct Series<'a> {
        app: &'a str,
        minutes: Vec<Minute<'a>>,
    }
    match format {
        Format::Json => {
            let minutes = rows
                .iter()
                .map(|row| Minute {
                    time: time(row.minute),
                    row,
                })
                .collect();
            json(&Series { app, minutes }, out)
        }
        Format::Csv => csv(MINUTE_COLUMNS, rows, out),
    }
}

fn json(value: &impl Serialize, out: &mut impl Write) -> io::Result<()> {
    serde_json::to_writer_pretty(&mut *out, value)?;
    writeln!(out)
}

/// Comma-separated with a header row (RFC 4180).
fn csv<T>(columns: &[Column<T>], rows: &[T], out: &mut impl Write) -> io::Result<()> {
    let mut line = |fields: Vec<String>| write!(out, "{}\r\n", fields.join(","));
    line(columns.iter().map(|(name, _)| (*name).to_owned()).collect())?;
    for row in rows {
        line(
            columns
                .iter()
                .map(|(_, value)| quoted(value(row)))
                .collect(),
        )?;
    }
    Ok(())
}

/// A field, in quotes when it would otherwise be read as several.
fn quoted(field: String) -> String {
    if field.contains([',', '"', '\r', '\n']) {
        format!("\"{}\"", field.replace('"', "\"\""))
    } else {
        field
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wtm_policy::{FindingKind, NetBytes};

    fn text(write: impl FnOnce(&mut Vec<u8>) -> io::Result<()>) -> String {
        let mut out = Vec::new();
        write(&mut out).unwrap();
        String::from_utf8(out).unwrap()
    }

    /// The names of a row's JSON values, nested ones joined as in the CSV.
    fn names(row: &impl Serialize) -> Vec<String> {
        let value = serde_json::to_value(row).unwrap();
        let mut names = Vec::new();
        for (name, value) in value.as_object().unwrap() {
            match value.as_object() {
                Some(nested) => names.extend(nested.keys().map(|k| format!("{name}_{k}"))),
                None => names.push(name.clone()),
            }
        }
        names.sort();
        names
    }

    fn column_names<T>(columns: &[Column<T>]) -> Vec<String> {
        let mut names: Vec<_> = columns.iter().map(|(n, _)| (*n).to_owned()).collect();
        names.sort();
        names
    }

    #[test]
    fn csv_has_every_recorded_value() {
        // A value added to the history must get a CSV column too.
        assert_eq!(column_names(APP_COLUMNS), names(&AppStats::default()));
        let mut minute = names(&MinuteRow::default());
        minute.push("time".into());
        minute.sort();
        assert_eq!(column_names(MINUTE_COLUMNS), minute);
    }

    #[test]
    fn apps_as_csv_quote_names_and_keep_plain_numbers() {
        let stats = [
            AppStats {
                app: "a, \"b\".exe".into(),
                minutes: 90,
                cpu_avg: 12.3,
                mem_avg: 5 << 30,
                net: NetBytes { rx: 7, tx: 8 },
                ..AppStats::default()
            },
            AppStats {
                app: "çalışma.exe".into(),
                ..AppStats::default()
            },
        ];
        let out = text(|o| apps(Format::Csv, &stats, &[], o));
        let lines: Vec<_> = out.split("\r\n").collect();
        assert_eq!(lines.len(), 4, "{out}");
        assert!(lines[0].starts_with("app,minutes,cpu_avg,"), "{out}");
        assert!(lines[0].ends_with(",net_rx,net_tx"), "{out}");
        assert!(
            lines[1].starts_with("\"a, \"\"b\"\".exe\",90,12.3,"),
            "{out}"
        );
        assert!(lines[1].contains(",5368709120,"), "{out}");
        assert!(lines[1].ends_with(",7,8"), "{out}");
        assert!(lines[2].starts_with("çalışma.exe,0,0,"), "{out}");
        assert_eq!(lines[3], "");
    }

    #[test]
    fn apps_as_json_include_the_findings() {
        let stats = [AppStats {
            app: "busy.exe".into(),
            cpu_avg: 12.3,
            ..AppStats::default()
        }];
        let findings = [Finding {
            app: "busy.exe".into(),
            kind: FindingKind::ChronicCpu,
            detail: "averages 12.3% CPU".into(),
        }];
        let out = text(|o| apps(Format::Json, &stats, &findings, o));
        // Not 12.300000190734863.
        assert!(out.contains("\"cpu_avg\": 12.3,"), "{out}");
        let value: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(value["apps"][0]["app"], "busy.exe");
        assert_eq!(value["findings"][0]["kind"], "ChronicCpu");
    }

    #[test]
    fn minutes_carry_a_readable_time() {
        // 2026-12-23 09:21 UTC.
        let rows = [MinuteRow {
            minute: 29_966_961,
            cpu_avg: 1.1,
            net: NetBytes { rx: 7, tx: 8 },
            ..MinuteRow::default()
        }];
        let out = text(|o| minutes(Format::Csv, "a.exe", &rows, o));
        assert!(
            out.contains("\r\n2026-12-23T09:21:00Z,29966961,1.1,"),
            "{out}"
        );
        let out = text(|o| minutes(Format::Json, "a.exe", &rows, o));
        let value: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(value["app"], "a.exe");
        assert_eq!(value["minutes"][0]["time"], "2026-12-23T09:21:00Z");
        assert_eq!(value["minutes"][0]["minute"], 29_966_961);
        assert_eq!(value["minutes"][0]["net"]["rx"], 7);
        assert!(out.contains("\"cpu_avg\": 1.1,"), "{out}");
        // Out of range: no time rather than a wrong one.
        assert_eq!(time(i64::MAX), "");
    }
}
