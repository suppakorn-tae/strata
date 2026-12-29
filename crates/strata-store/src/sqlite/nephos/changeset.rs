//! Apply Nephos session changesets without silently dropping replicated writes.

use crate::StoreError;
use fallible_streaming_iterator::FallibleStreamingIterator;
use rusqlite::{
    Connection,
    session::{ChangesetIter, ConflictAction},
};
use std::{collections::HashMap, io};

pub(super) fn apply(connection: &Connection, changeset: &[u8]) -> Result<(), StoreError> {
    if changeset.is_empty() {
        return Ok(());
    }
    if changeset[0] != b'T' {
        return Err(invalid("expected a SQLite session changeset"));
    }

    // SQLite treats a missing table or incompatible primary key as a warning.
    // Advancing store_applied in that case would permanently lose the write.
    let source: &mut dyn io::Read = &mut &changeset[..];
    let mut rows = ChangesetIter::start_strm(&source)?;
    let mut target_keys = HashMap::<String, Vec<u8>>::new();
    let mut read_key = connection
        .prepare("SELECT pk FROM pragma_table_xinfo(?1, 'main') WHERE hidden = 0 ORDER BY cid")?;
    while let Some(row) = rows.next()? {
        let operation = row.op()?;
        let table = operation.table_name();
        if table.eq_ignore_ascii_case("store_applied") || table.starts_with("sqlite_") {
            return Err(invalid("changeset targets SQLite or Raft bookkeeping"));
        }
        if !target_keys.contains_key(table) {
            let key = read_key
                .query_map([table], |column| column.get(0))?
                .collect::<Result<Vec<u8>, _>>()?;
            target_keys.insert(table.to_owned(), key);
        }
        let key = row.pk()?;
        let target_key = &target_keys[table];
        if !target_key.starts_with(key) || target_key[key.len()..].iter().any(|pk| *pk != 0) {
            return Err(invalid(
                "changeset table is incompatible with the local schema",
            ));
        }
    }

    connection.apply_strm(&mut &changeset[..], None::<fn(&str) -> bool>, |_, _| {
        ConflictAction::SQLITE_CHANGESET_ABORT
    })?;
    Ok(())
}

fn invalid(message: &'static str) -> StoreError {
    StoreError::Database(Box::new(io::Error::new(
        io::ErrorKind::InvalidData,
        message,
    )))
}
