use db::prelude::*;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
struct Metadata {
    label: Option<String>,
}

#[derive(db::Model)]
#[table(name = "documents")]
struct Document {
    #[column(primary_key)]
    id: i64,
    #[column(json)]
    metadata: Option<Metadata>,
}

/// Checks generated JSON bindings and decoding compile without a SQLx dependency.
pub async fn insert_absent_metadata(pool: &mut db::DbPool) -> Result<(), db::DbError> {
    let table = Document::table();
    let rows = [Document {
        id: 1,
        metadata: None,
    }];
    db::from(&table).insert_many(&rows).exec(pool).await?;
    db::from(&table)
        .filter(table.metadata.is_null())
        .one::<Document>()
        .exec(pool)
        .await?;
    Ok(())
}
