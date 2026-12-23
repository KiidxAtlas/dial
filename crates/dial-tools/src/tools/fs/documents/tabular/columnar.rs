//! Apache Parquet and Arrow IPC (Feather v2) files: schema, file metadata and a page of rows.
//! Rows are selected with `:rows=O+N` (zero-based offset, default `0+100`) and rendered as an
//! aligned table; nulls show as `NULL`.

use super::table_view;
use arrow_array::{Array, RecordBatch, RecordBatchReader};
use arrow_cast::display::{ArrayFormatter, FormatOptions};
use arrow_schema::Schema;
use parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder;
use std::{
    fmt::Write as _,
    io::{Seek, Write},
};

#[cfg(test)]
mod tests;

/// Characters kept from one cell value.
const MAX_CELL: usize = 2_000;

fn rows(member: Option<&str>) -> Result<(usize, usize), String> {
    if member == Some("profile") {
        return Ok((0, table_view::PROFILE_ROWS));
    }
    table_view::window(member)
}

fn spool(bytes: &[u8]) -> Result<std::fs::File, String> {
    let mut file = tempfile::tempfile().map_err(|e| format!("creating parser input: {e}"))?;
    file.write_all(bytes)
        .and_then(|()| file.rewind())
        .map_err(|e| format!("writing parser input: {e}"))?;
    Ok(file)
}

pub(in crate::tools::fs::documents) fn parquet(
    bytes: &[u8],
    member: Option<&str>,
) -> Result<String, String> {
    let (offset, count) = rows(member)?;
    let builder = ParquetRecordBatchReaderBuilder::try_new(spool(bytes)?)
        .map_err(|e| format!("invalid Parquet file: {e}"))?;
    if member == Some("profile") {
        let reader = builder
            .with_limit(count)
            .build()
            .map_err(|e| e.to_string())?;
        return profile("Parquet", reader);
    }
    let metadata = builder.metadata().clone();
    let file = metadata.file_metadata();
    let total = usize::try_from(file.num_rows()).unwrap_or(0);
    let mut out = format!(
        "Parquet: {total} rows; {} row groups; format version {}",
        metadata.num_row_groups(),
        file.version()
    );
    if let Some(by) = file.created_by() {
        let _ = write!(out, "; created by {by}");
    }
    out.push('\n');
    if let Some(group) = metadata.row_groups().first()
        && let Some(column) = group.columns().first()
    {
        let _ = writeln!(
            out,
            "Compression (first column chunk): {:?}",
            column.compression()
        );
    }
    let fields = builder.schema().clone();
    schema(&mut out, &fields);
    if let Some(pairs) = file.key_value_metadata() {
        let keys: Vec<&str> = pairs.iter().map(|kv| kv.key.as_str()).collect();
        let _ = writeln!(out, "Key-value metadata keys: {}", keys.join(", "));
    }
    let reader = builder
        .with_offset(offset)
        .with_limit(count)
        .build()
        .map_err(|e| format!("reading Parquet rows: {e}"))?;
    let batches = reader
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("reading Parquet rows: {e}"))?;
    page(&mut out, &fields, &batches, 0, count, offset, total)?;
    Ok(out)
}

pub(in crate::tools::fs::documents) fn arrow(
    bytes: &[u8],
    member: Option<&str>,
) -> Result<String, String> {
    let (offset, count) = rows(member)?;
    let (label, reader): (&str, Box<dyn RecordBatchReader>) =
        match arrow_ipc::reader::FileReader::try_new(spool(bytes)?, None) {
            Ok(reader) => ("Arrow IPC file", Box::new(reader)),
            Err(_) => (
                "Arrow IPC stream",
                Box::new(
                    arrow_ipc::reader::StreamReader::try_new(spool(bytes)?, None)
                        .map_err(|e| format!("invalid Arrow IPC data: {e}"))?,
                ),
            ),
        };
    if member == Some("profile") {
        return profile(label, reader);
    }
    let schema_ref = reader.schema();
    let batches = reader
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("reading Arrow batches: {e}"))?;
    let total: usize = batches.iter().map(RecordBatch::num_rows).sum();
    let mut out = format!("{label}: {total} rows; {} record batches\n", batches.len());
    schema(&mut out, &schema_ref);
    page(
        &mut out,
        &schema_ref,
        &batches,
        offset,
        count,
        offset,
        total,
    )?;
    Ok(out)
}

fn profile(label: &str, reader: impl RecordBatchReader) -> Result<String, String> {
    let schema = reader.schema();
    let width = schema.fields().len().min(table_view::PROFILE_COLUMNS);
    let mut columns: Vec<_> = (0..width).map(|_| table_view::Column::default()).collect();
    let options = FormatOptions::default();
    let mut sampled = 0;
    for batch in reader {
        let batch = batch.map_err(|e| e.to_string())?;
        let take = batch.num_rows().min(table_view::PROFILE_ROWS - sampled);
        for (column, array) in columns.iter_mut().zip(batch.columns()) {
            let formatter =
                ArrayFormatter::try_new(array.as_ref(), &options).map_err(|e| e.to_string())?;
            for row in 0..take {
                if array.is_null(row) {
                    column.count("null");
                } else {
                    column.lexical(&formatter.value(row).to_string());
                }
            }
        }
        sampled += take;
        if sampled == table_view::PROFILE_ROWS {
            break;
        }
    }
    let mut out = table_view::profile_header(label, sampled);
    let _ = writeln!(
        out,
        "Trimmed display types (not schema); {} fields",
        schema.fields().len()
    );
    for (column, field) in columns.into_iter().zip(schema.fields()) {
        column.report(&mut out, field.name(), sampled);
    }
    Ok(out)
}

fn schema(out: &mut String, schema: &Schema) {
    let _ = writeln!(out, "Schema ({} columns):", schema.fields().len());
    for field in schema.fields() {
        let _ = writeln!(
            out,
            "  {}: {}{}",
            field.name(),
            field.data_type(),
            if field.is_nullable() {
                ""
            } else {
                " (not null)"
            }
        );
    }
}

/// Renders rows `skip..skip+count` of `batches` as a table led by the absolute row index.
/// `first` is the absolute index of the first rendered row.
fn page(
    out: &mut String,
    fields: &Schema,
    batches: &[RecordBatch],
    mut skip: usize,
    count: usize,
    first: usize,
    total: usize,
) -> Result<(), String> {
    let options = FormatOptions::default().with_null("NULL");
    let header: Vec<String> = std::iter::once("#".to_owned())
        .chain(fields.fields().iter().map(|f| table_view::cell(f.name())))
        .collect();
    let mut rows = Vec::new();
    for batch in batches {
        if rows.len() == count {
            break;
        }
        if skip >= batch.num_rows() {
            skip -= batch.num_rows();
            continue;
        }
        let formatters = batch
            .columns()
            .iter()
            .map(|column| ArrayFormatter::try_new(column.as_ref(), &options))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("formatting rows: {e}"))?;
        for row in skip..batch.num_rows() {
            if rows.len() == count {
                break;
            }
            let mut cells = vec![(first + rows.len()).to_string()];
            for (index, formatter) in formatters.iter().enumerate() {
                let text = if batch.column(index).is_null(row) {
                    "NULL".to_owned()
                } else {
                    formatter.value(row).to_string()
                };
                cells.push(table_view::cell(
                    &text.chars().take(MAX_CELL).collect::<String>(),
                ));
            }
            rows.push(cells);
        }
        skip = 0;
    }
    table_view::page(out, &header, &rows, first, count, total);
    Ok(())
}
