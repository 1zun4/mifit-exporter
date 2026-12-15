use crate::client::{DailyReading, Reading, aggregate_daily};
use crate::error::Result;
use csv::Writer;
use serde::Serialize;
use std::fs;
use std::io::Write;
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Csv,
    Json,
}

pub fn write_csv<T: Serialize, W: Write>(out: W, rows: &[T]) -> Result<()> {
    let mut writer = Writer::from_writer(out);
    for row in rows {
        writer.serialize(row)?;
    }
    writer.flush()?;
    Ok(())
}

pub fn write_json<T: Serialize, W: Write>(mut out: W, rows: &[T]) -> Result<()> {
    serde_json::to_writer_pretty(&mut out, rows)?;
    out.write_all(b"\n")?;
    Ok(())
}

pub fn write_readings<W: Write>(
    out: W,
    readings: &[Reading],
    daily: bool,
    format: Format,
) -> Result<()> {
    match (daily, format) {
        (false, Format::Csv) => write_csv(out, readings),
        (true, Format::Csv) => {
            let daily_rows: Vec<DailyReading> = aggregate_daily(readings);
            write_csv(out, &daily_rows)
        }
        (false, Format::Json) => write_json(out, readings),
        (true, Format::Json) => {
            let daily_rows: Vec<DailyReading> = aggregate_daily(readings);
            write_json(out, &daily_rows)
        }
    }
}

pub fn export_dir(dir: &Path, readings: &[Reading], format: Format) -> Result<usize> {
    fs::create_dir_all(dir)?;
    let daily_rows = aggregate_daily(readings);
    match format {
        Format::Csv => {
            let mut raw_file = fs::File::create(dir.join("readings.csv"))?;
            write_csv(&mut raw_file, readings)?;
            let mut daily_file = fs::File::create(dir.join("scale.csv"))?;
            write_csv(&mut daily_file, &daily_rows)?;
        }
        Format::Json => {
            let mut raw_file = fs::File::create(dir.join("readings.json"))?;
            write_json(&mut raw_file, readings)?;
            let mut daily_file = fs::File::create(dir.join("scale.json"))?;
            write_json(&mut daily_file, &daily_rows)?;
        }
    }
    Ok(daily_rows.len())
}
