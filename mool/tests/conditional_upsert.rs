#![cfg(any(feature = "postgres", feature = "sqlite"))]

use mool as db;
use mool::prelude::*;

#[derive(Clone, Debug, PartialEq, db::Model)]
#[table(name = "mool_revisions")]
struct Revision {
    #[column(primary_key)]
    id: i64,
    revision: i64,
}

#[derive(db::Model)]
#[table(name = "other_revisions")]
struct OtherRevision {
    #[column(primary_key)]
    revision: i64,
}

fn row(id: i64, revision: i64) -> Revision {
    Revision { id, revision }
}

/// Verifies named binds and both guards are retained after upgrading to an owned batch.
#[test]
fn conditional_upsert_renders_typed_guards_and_bind_order() {
    let table = Revision::table();
    let minimum = db::var::<i64>().named("minimum");
    let plan = db::from(&table)
        .bind(&minimum, 10)
        .upsert_many(&[row(1, 11)], &table.id)
        .update_only(&table.revision)
        .update_if(table.revision.lt(db::excluded(&table.revision)))
        .into_owned()
        .update_if(db::excluded(&table.revision).gt(minimum))
        .single_statement()
        .plan()
        .expect("compile conditional upsert");
    #[cfg(feature = "postgres")]
    let (first, second, third) = ("$1", "$2", "$3");
    #[cfg(feature = "sqlite")]
    let (first, second, third) = ("?", "?", "?");
    assert_eq!(
        plan.sql,
        format!(
            "INSERT INTO mool_revisions (id, revision) VALUES ({first}, {second}) ON CONFLICT (id) DO UPDATE SET revision = EXCLUDED.revision WHERE ((mool_revisions.revision < EXCLUDED.revision) AND (EXCLUDED.revision > {third}))"
        )
    );
    assert_eq!(plan.prebound_count, 2);
    assert_eq!(plan.total_bind_count, 3);
}

/// Rejects candidate columns outside a guard and columns owned by a different table.
#[test]
fn conditional_upsert_validates_expression_ownership() {
    let table = Revision::table();
    let other = OtherRevision::table();
    let other_revision = other.revision.clone();
    let rows = [row(1, 11)];
    for predicate in [
        table.revision.lt(db::excluded(&other_revision)),
        other_revision.lt(db::excluded(&table.revision)),
    ] {
        assert!(
            db::from(&table)
                .upsert_many(&rows, &table.id)
                .update_if(predicate)
                .plan()
                .is_err()
        );
    }
    assert!(
        db::from(&table)
            .filter(table.revision.lt(db::excluded(&table.revision)))
            .all::<Revision>()
            .plan()
            .is_err()
    );
}

/// Preserves a variable bound by the guard's nested query across every chunk.
#[test]
fn guard_collects_nested_bindings() {
    let table = Revision::table();
    let minimum = db::var::<i64>().named("minimum");
    let candidates = db::from(&table)
        .filter(table.revision.gt(&minimum))
        .bind(&minimum, 3)
        .all::<Revision>()
        .subquery();
    let guard = table.id.in_(candidates.pick(&candidates.cols().id));
    let rows = [row(1, 5), row(2, 4)];
    let plans = db::from(&table)
        .returning::<Revision>()
        .upsert_many(&rows, &table.id)
        .update_if(guard.clone())
        .batch_size(1)
        .plans()
        .expect("bind on nested query");
    assert_eq!(plans.statements().len(), 2);
    for statement in plans.statements() {
        assert_eq!(statement.plan().total_bind_count, 3);
    }
    #[cfg(feature = "postgres")]
    {
        let plan = db::from(&table)
            .upsert_many(&rows, &table.id)
            .using_unnest()
            .update_if(guard)
            .plan()
            .expect("nested UNNEST bind");
        assert_eq!(plan.total_bind_count, 3);
    }
}

/// Guards cannot reference CTEs which the insert statement does not declare.
#[test]
fn guard_rejects_unregistered_ctes() {
    let table = Revision::table();
    let cte = db::from(&table).all::<Revision>().cte_as("unregistered");
    let error = db::from(&table)
        .upsert_many(&[row(1, 5)], &table.id)
        .update_if(table.id.in_(cte.pick(&cte.cols().id)))
        .plan()
        .expect_err("cannot render a dangling CTE");
    assert!(
        matches!(error, db::QueryError::BindError(reason) if reason.contains("not registered"))
    );
}

/// A foreign column in an empty IN list is still invalid even though SQL folds it to FALSE.
#[test]
fn guard_checks_owners_before_constant_folding() {
    let table = Revision::table();
    let other = OtherRevision::table();
    assert!(
        db::from(&table)
            .upsert_many(&[row(1, 5)], &table.id)
            .update_if(other.revision.in_values([]))
            .plan()
            .is_err()
    );
}

/// An UNNEST array consumes one parameter per column, plus all guard parameters.
#[cfg(feature = "postgres")]
#[test]
fn unnest_guard_respects_the_statement_parameter_limit() {
    let table = Revision::table();
    let limit = db::backend::PARAMETER_LIMIT;
    let rows = [row(1, 3), row(2, 4)];
    let plan = |count: usize| {
        db::from(&table)
            .upsert_many(&rows, &table.id)
            .using_unnest()
            .update_if(table.revision.in_values(0..count as i64))
            .plan()
    };
    assert_eq!(plan(limit - 2).expect("exact fit").total_bind_count, limit);
    assert!(
        matches!(plan(limit - 1), Err(db::QueryError::BatchTooLarge {
        required_parameters, parameter_limit, ..
    }) if required_parameters == limit + 1 && parameter_limit == limit)
    );
}

/// Verifies conditional upserts retain inserts and newer revisions, but omit skipped rows.
#[sqlx::test]
#[ignore = "run through scripts/integration-tests.sh"]
async fn conditional_upsert_skips_stale_revisions(
    pool: db::backend::Pool,
) -> Result<(), db::DbError> {
    let mut pool = db::DbPool::from_pool(pool);
    let table = Revision::table();
    pool.execute(db::query(
        "CREATE TABLE mool_revisions (id BIGINT NOT NULL PRIMARY KEY, revision BIGINT NOT NULL)"
    ).to_statement()?).await?;
    let seed = [row(1, 10), row(2, 20), row(3, 30)];
    db::from(&table)
        .upsert_many(&seed, &table.id)
        .exec(&mut pool)
        .await?;

    let incoming = [row(1, 11), row(2, 20), row(3, 29), row(4, 1)];
    let guard = || table.revision.lt(db::excluded(&table.revision));
    let mut tx = pool.begin().await?;
    let changed = db::from(&table)
        .returning::<Revision>()
        .upsert_many(&incoming, &table.id)
        .update_if(guard())
        .batch_size(2)
        .exec(&mut tx)
        .await?;
    assert_eq!(changed, [row(1, 11), row(4, 1)]);
    tx.rollback().await?;
    assert_eq!(
        db::from(&table)
            .sort(table.id.asc())
            .all::<Revision>()
            .exec(&mut pool)
            .await?,
        seed
    );

    let upsert = db::from(&table)
        .upsert_many(&incoming, &table.id)
        .update_if(guard());
    #[cfg(feature = "postgres")]
    let upsert = upsert.using_unnest().into_owned();
    assert_eq!(upsert.exec(&mut pool).await?, 2);
    assert_eq!(
        db::from(&table)
            .sort(table.id.asc())
            .all::<Revision>()
            .exec(&mut pool)
            .await?,
        [row(1, 11), row(2, 20), row(3, 30), row(4, 1)]
    );

    tokio::time::timeout(std::time::Duration::from_secs(20), competing_writers(&pool))
        .await
        .expect("writers must finish within the contention deadline")?;
    assert_eq!(
        db::from(&table)
            .filter(table.id.eq(db::val(1_i64)))
            .one::<Revision>()
            .exec(&mut pool)
            .await?,
        row(1, 12)
    );
    Ok(())
}

/// Establishes contention before releasing the transaction that holds the newer revision.
async fn competing_writers(pool: &db::DbPool) -> Result<(), db::DbError> {
    let table = Revision::table();
    let guard = || table.revision.lt(db::excluded(&table.revision));
    let mut higher = pool.begin().await?;
    let mut lower = pool.begin().await?;
    let latest = [row(1, 12)];
    let stale = [row(1, 11)];
    assert_eq!(
        db::from(&table)
            .upsert_many(&latest, &table.id)
            .update_if(guard())
            .exec(&mut higher)
            .await?,
        1
    );
    let write_stale = || {
        db::from(&table)
            .upsert_many(&stale, &table.id)
            .update_if(guard())
    };
    #[cfg(feature = "postgres")]
    {
        let pid = lower
            .fetch_scalar::<i32>(db::query("SELECT pg_backend_pid()").to_statement()?)
            .await?;
        let release = async {
            while !higher
                .fetch_scalar::<bool>(
                    db::query("SELECT pg_backend_pid() = ANY(pg_blocking_pids(:pid))")
                        .bind("pid", pid)
                        .to_statement()?,
                )
                .await?
            {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            higher.commit().await
        };
        let (ignored, ()) = tokio::try_join!(write_stale().exec(&mut lower), release)?;
        assert_eq!(ignored, 0);
    }
    #[cfg(feature = "sqlite")]
    {
        // SQLite has no blocking-PID view. Require a real writer collision
        // under the normal busy policy, then retry after the writer commits.
        let error = write_stale()
            .exec(&mut lower)
            .await
            .expect_err("writer must be blocked");
        if !matches!(error, db::DbError::Busy { .. } | db::DbError::Locked { .. }) {
            return Err(error);
        }
        higher.commit().await?;
        assert_eq!(write_stale().exec(&mut lower).await?, 0);
    }
    lower.commit().await
}
