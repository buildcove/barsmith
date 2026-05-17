use std::fs::File;
use std::io::{self, Read, Write};
use std::path::Path;

use anyhow::{Context, Result};
use polars::prelude::*;
use polars_io::prelude::CsvReadOptions;
use sha2::{Digest, Sha256};

pub(super) fn sha256_file(path: &Path) -> Result<String> {
    let mut file = File::open(path)
        .with_context(|| format!("Unable to open {} for hashing", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 8192];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hex::encode(hasher.finalize()))
}

pub(super) fn sha256_dataframe_as_csv(df: &mut DataFrame) -> Result<String> {
    let sink = io::sink();
    let mut writer = HashingWriter::new(sink);
    CsvWriter::new(&mut writer)
        .include_header(true)
        .finish(df)
        .with_context(|| "Failed to hash engineered dataset")?;
    Ok(writer.finalize_hex())
}

pub(super) fn sha256_existing_csv_canonical_columns(path: &Path) -> Result<String> {
    let mut df = CsvReadOptions::default()
        .with_has_header(true)
        .with_ignore_errors(false)
        .try_into_reader_with_file_path(Some(path.to_path_buf()))
        .with_context(|| format!("Unable to initialize CSV reader for {}", path.display()))?
        .finish()
        .with_context(|| format!("Unable to read {} for canonical hashing", path.display()))?;
    sha256_dataframe_as_canonical_columns(&mut df)
}

pub(super) fn sha256_dataframe_as_canonical_columns(df: &mut DataFrame) -> Result<String> {
    let mut names: Vec<String> = df
        .get_column_names()
        .iter()
        .map(|name| name.to_string())
        .collect();
    names.sort();

    let columns: Vec<Column> = names
        .iter()
        .map(|name| {
            df.column(name)
                .with_context(|| format!("Missing column '{name}' while hashing dataframe"))
                .cloned()
        })
        .collect::<Result<Vec<_>>>()?;
    let mut canonical = DataFrame::new_infer_height(columns)
        .context("Failed to build canonical dataframe for hashing")?;
    sha256_dataframe_as_csv(&mut canonical)
}

struct HashingWriter<W: Write> {
    inner: W,
    hasher: Sha256,
}

impl<W: Write> HashingWriter<W> {
    fn new(inner: W) -> Self {
        Self {
            inner,
            hasher: Sha256::new(),
        }
    }

    fn finalize_hex(self) -> String {
        hex::encode(self.hasher.finalize())
    }
}

impl<W: Write> Write for HashingWriter<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.hasher.update(buf);
        self.inner.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}
