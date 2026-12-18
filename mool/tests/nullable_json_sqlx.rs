use mool as db;
use mool::prelude::*;
use serde_json::{Value, json};

#[derive(Clone, Debug, PartialEq, db::Model)]
#[table(name = "mool_nullable_json")]
struct JsonRow {
    #[column(primary_key)]
    id: i64,
    #[column(json)]
    payload: Option<Value>,
}

#[derive(db::Record, db::ManagedRecord)]
struct JsonPatch {
    #[column(json)]
    payload: Option<Value>,
}

/// Keeps SQL NULL, JSON null and the JSON string "null" distinct in managed records.
#[test]
fn managed_nullable_json_preserves_null_kinds() {
    let cell = |payload| {
        db::ManagedRecord::managed_values(&JsonPatch { payload })
            .expect("managed JSON")
            .remove("payload")
            .expect("payload column")
    };
    assert!(cell(None).is_null());
    assert_eq!(cell(Some(Value::Null)), db::ManagedValue::json_null());
    assert_eq!(
        cell(Some(json!("null"))).as_legacy(),
        Some(&json!(r#""null""#))
    );
}

/// Checks that the schema adapter preserves typed JSON through Gaman's row serializer.
#[cfg(any(feature = "postgres", feature = "sqlite"))]
#[test]
fn managed_json_survives_schema_registration() {
    #[derive(db::Model, db::ManagedRecord)]
    #[table(name = "managed_documents")]
    struct Document {
        #[column(primary_key)]
        id: i64,
        #[column(type = "json")]
        payload: Option<Value>,
    }

    let schema = db::schema()
        .model::<Document>()
        .managed_rows::<Document>([
            Document {
                id: 1,
                payload: None,
            },
            Document {
                id: 2,
                payload: Some(Value::Null),
            },
            Document {
                id: 3,
                payload: Some(json!("null")),
            },
        ])
        .build()
        .expect("valid managed JSON");
    let rows = &schema.managed_rows["managed_documents"].rows;
    let payload = |id: i64| {
        &rows
            .iter()
            .find(|row| row.values["id"].as_legacy() == Some(&json!(id)))
            .expect("managed row")
            .values["payload"]
    };
    assert!(payload(1).is_null());
    assert_eq!(payload(2), &db::ManagedValue::json_null());
    assert_eq!(payload(3).as_legacy(), Some(&json!(r#""null""#)));
}

#[derive(Debug, PartialEq, serde::Deserialize, serde::Serialize)]
struct TypedPayload {
    nested: Option<String>,
}

#[derive(Debug, db::Record)]
struct TypedJsonProjection {
    #[column(json)]
    payload: Option<TypedPayload>,
}

/// Verifies SQL NULL and JSON null stay distinct across generated binds and decoders.
#[sqlx::test]
#[ignore = "run through scripts/integration-tests.sh"]
async fn nullable_json_preserves_sql_null(pool: db::backend::Pool) -> Result<(), db::DbError> {
    #[cfg(feature = "postgres")]
    let ty = "JSONB";
    #[cfg(not(feature = "postgres"))]
    let ty = "JSON";
    let mut session = db::DbPool::from_pool(pool);
    session
        .execute(
            db::query(&format!(
                "CREATE TABLE mool_nullable_json (id BIGINT NOT NULL PRIMARY KEY, payload {ty})"
            ))
            .to_statement()?,
        )
        .await?;
    let table = JsonRow::table();
    let rows = [
        JsonRow {
            id: 1,
            payload: None,
        },
        JsonRow {
            id: 2,
            payload: Some(Value::Null),
        },
        JsonRow {
            id: 3,
            payload: Some(json!({"nested": null})),
        },
    ];
    db::from(&table)
        .insert_many(&rows)
        .exec(&mut session)
        .await?;
    let null = db::from(&table)
        .filter(table.payload.is_null())
        .one::<JsonRow>()
        .exec(&mut session)
        .await?;
    assert_eq!(null, rows[0]);
    assert_eq!(
        db::from(&table)
            .sort(table.id.asc())
            .all::<JsonRow>()
            .exec(&mut session)
            .await?,
        rows
    );
    let reordered = db::sqlx::query("SELECT payload, id FROM mool_nullable_json ORDER BY id")
        .fetch_all(session.as_sqlx())
        .await
        .and_then(|raw| {
            raw.iter()
                .map(<JsonRow as db::Record>::record_scan_unordered)
                .collect::<Result<Vec<_>, _>>()
        })
        .map_err(|error| db::DbError::from_sqlx(db::DbOperation::FetchAll, error))?;
    assert_eq!(reordered, rows);
    let typed = session
        .fetch_all::<TypedJsonProjection>(
            db::query("SELECT payload FROM mool_nullable_json WHERE id IN (1, 3) ORDER BY id")
                .to_statement()?,
        )
        .await?;
    assert_eq!(typed[0].payload, None);
    assert_eq!(typed[1].payload, Some(TypedPayload { nested: None }));
    let invalid = session
        .fetch_all::<TypedJsonProjection>(
            db::query("SELECT payload FROM mool_nullable_json WHERE id = 2").to_statement()?,
        )
        .await;
    assert!(
        invalid.is_err(),
        "JSON null does not deserialize as a struct"
    );

    db::from(&table)
        .filter(table.id.eq(db::val(3_i64)))
        .update(&JsonPatch { payload: None })
        .exec(&mut session)
        .await?;
    assert_eq!(
        db::from(&table)
            .filter(table.payload.is_null())
            .count()
            .exec(&mut session)
            .await?,
        2
    );

    #[cfg(feature = "postgres")]
    {
        db::from(&table)
            .upsert_many(&rows, &table.id)
            .using_unnest()
            .exec(&mut session)
            .await?;
        assert_eq!(
            db::from(&table)
                .sort(table.id.asc())
                .all::<JsonRow>()
                .exec(&mut session)
                .await?,
            rows
        );
        assert_eq!(
            db::from(&table)
                .filter(table.payload.is_null())
                .count()
                .exec(&mut session)
                .await?,
            1
        );
    }
    Ok(())
}
