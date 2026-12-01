#![cfg(any(
    feature = "postgres",
    feature = "mysql",
    feature = "sqlite",
    feature = "mariadb"
))]
use db::prelude::*;
use db::queries::{ModelTable, Subquery};
use mool as db;

#[derive(Clone, Debug, db::Model)]
#[table(name = "lateral_categories")]
pub struct Category {
    id: i64,
    parent_id: Option<i64>,
    created_at: i64,
}

#[derive(Debug, db::Record)]
pub struct CategoryWithLatestChild {
    #[column(flatten)]
    category: Category,
    #[column(lateral = latest_child)]
    pub latest_child: Option<Category>,
}

fn latest_child(parent: &ModelTable<Category>) -> Subquery<Category> {
    let child = Category::table();
    db::from(&child)
        .filter(child.parent_id.eq(parent.id.as_nullable()))
        .sort(child.created_at.desc())
        .sort(child.id.desc())
        .slice::<Category>(0, 1)
        .subquery()
}

/// Unsupported backends reject the category query before acquiring any connection.
#[cfg(any(feature = "sqlite", feature = "mariadb"))]
#[test]
fn category_lateral_rejected_during_planning() {
    let categories = Category::table();
    assert!(matches!(
        db::from(&categories)
            .all::<CategoryWithLatestChild>()
            .plan(),
        Err(db::QueryError::Unsupported {
            feature: "lateral projections",
            ..
        })
    ));
    assert!(db::from(&categories).all::<Category>().plan().is_ok());
}

#[cfg(any(feature = "postgres", feature = "mysql"))]
mod native {
    use super::*;
    use std::cell::Cell;
    thread_local! { static CALLS: Cell<usize> = const { Cell::new(0) }; }

    #[derive(Debug, db::Record)]
    #[table(name = "lateral_categories")]
    struct NullableRow {
        parent_id: Option<i64>,
    }

    fn null_child(parent: &ModelTable<Category>) -> Subquery<NullableRow> {
        let child = Category::table();
        db::from(&child)
            .filter(child.id.eq(&parent.id))
            .filter(child.parent_id.is_null())
            .all::<NullableRow>()
            .subquery()
    }

    #[derive(Debug, db::Record)]
    struct WithNullable {
        #[column(flatten)]
        category: Category,
        #[column(lateral = null_child)]
        matched: Option<NullableRow>,
        tail: i64,
    }

    #[derive(Debug, db::Record)]
    #[table(name = "lateral_categories")]
    struct Stats {
        total: i64,
    }

    fn stats(parent: &ModelTable<Category>) -> Subquery<Stats> {
        CALLS.set(CALLS.get() + 1);
        let child = Category::table();
        let min = db::var::<i64>();
        db::from(&child)
            .filter(child.parent_id.eq(parent.id.as_nullable()))
            .filter(child.id.gt(&min))
            .bind(&min, 0)
            .all::<Stats>()
            .set(&db::out::<Stats>().total, db::funcs::count_all())
            .subquery()
    }

    #[derive(Debug, db::Record)]
    struct WithStats {
        #[column(flatten)]
        category: Category,
        #[column(lateral = stats)]
        stats: Stats,
    }

    fn children(parent: &ModelTable<Category>) -> Subquery<Category> {
        let child = Category::table();
        db::from(&child)
            .filter(child.parent_id.eq(parent.id.as_nullable()))
            .sort(child.id.asc())
            .all::<Category>()
            .subquery()
    }

    #[derive(Debug, db::Record)]
    struct Required {
        #[column(flatten)]
        category: Category,
        #[column(lateral = children)]
        child: Category,
    }

    #[derive(Debug, db::Record)]
    struct RelatedPair {
        #[column(flatten)]
        child: Category,
        #[column(reference(on(from = "parent_id", to = "id")))]
        ancestor: Category,
    }
    fn pair(parent: &ModelTable<Category>) -> Subquery<RelatedPair> {
        let c = Category::table();
        db::from(&c)
            .filter(c.parent_id.eq(parent.id.as_nullable()))
            .sort(c.id.desc())
            .slice::<RelatedPair>(0, 1)
            .subquery()
    }
    #[derive(Debug, db::Record)]
    struct WithPair {
        #[column(flatten)]
        category: Category,
        #[column(lateral = pair)]
        pair: Option<RelatedPair>,
    }

    struct Other;
    impl db::TablePrefix for Other {
        const PREFIX: &'static str = "other_";
    }

    thread_local! { static SAVED: std::cell::RefCell<Option<db::queries::Column<i64>>> = const {std::cell::RefCell::new(None)}; }
    fn escaping(parent: &ModelTable<Category>) -> Subquery<Category> {
        let root = Category::table();
        let previous = SAVED.replace(Some(parent.id.clone()));
        let mut query = db::from(&root);
        if let Some(other) = previous {
            query = query.sort(other.asc());
        }
        query.all::<Category>().subquery()
    }
    #[derive(Debug, db::Record)]
    #[allow(dead_code)] // A planning-only fixture; intentionally never decoded.
    struct ScopeProbe {
        #[column(flatten)]
        category: Category,
        #[column(lateral = escaping)]
        child: Option<Category>,
    }
    /// A provider cannot reuse an outer column from an earlier planning pass.
    #[test]
    fn escaped_outer_sort_is_rejected() {
        SAVED.take();
        let plan = || db::from(&Category::table()).all::<ScopeProbe>().plan();
        assert!(plan().is_ok());
        assert!(
            matches!(plan(), Err(db::QueryError::InvalidProjection(reason)) if reason.contains("outside its lateral provider"))
        );
        SAVED.take();
    }

    #[derive(Debug, db::Record)]
    #[allow(dead_code)]
    struct WithNestedProvider {
        #[column(flatten)]
        category: Category,
        #[column(lateral = nested)]
        nested: Option<CategoryWithLatestChild>,
    }
    fn nested(_: &ModelTable<Category>) -> Subquery<CategoryWithLatestChild> {
        db::from(&Category::table())
            .all::<CategoryWithLatestChild>()
            .subquery()
    }
    /// Nested lateral scan layouts are rejected instead of silently dropping presence slots.
    #[test]
    fn nested_lateral_is_rejected() {
        assert!(matches!(
            db::from(&Category::table())
                .all::<WithNestedProvider>()
                .plan(),
            Err(db::QueryError::InvalidProjection(_))
        ));
    }

    /// Each planning pass builds the provider once and yields stable SQL and bind metadata.
    #[test]
    fn plans_are_deterministic_and_bound_once() {
        CALLS.set(0);
        let plan = || {
            let c = Category::table();
            db::from(&c)
                .filter(c.id.gt(db::val(0_i64)))
                .all::<WithStats>()
                .plan()
                .unwrap()
        };
        let a = plan();
        let b = plan();
        assert_eq!(CALLS.get(), 2);
        assert_eq!(a.sql, b.sql);
        assert_eq!(a.total_bind_count, 2);
        assert_eq!(
            a.params.keys().collect::<Vec<_>>(),
            b.params.keys().collect::<Vec<_>>()
        );
    }

    /// Verifies per-parent selection, tie breaking, prefixes, and materialized scan slots.
    #[sqlx::test]
    #[ignore = "requires the native SQLx integration database"]
    async fn category_with_latest_child(pool: db::backend::Pool) {
        let mut session = db::DbPool::from_pool(pool);
        for sql in [
            "CREATE TABLE lateral_categories (id BIGINT PRIMARY KEY, parent_id BIGINT, created_at BIGINT NOT NULL)",
            "INSERT INTO lateral_categories VALUES (1,NULL,0),(2,NULL,0),(3,1,10),(4,1,10),(5,1,5),(6,2,3)",
            "CREATE TABLE other_lateral_categories (id BIGINT PRIMARY KEY, parent_id BIGINT, created_at BIGINT NOT NULL)",
            "INSERT INTO other_lateral_categories VALUES (1,NULL,500),(2,NULL,600)",
        ] {
            session.execute(db::Statement::raw(sql)).await.unwrap();
        }
        let c = Category::table();
        let q = || {
            db::from(&c)
                .sort(c.id.asc())
                .all::<CategoryWithLatestChild>()
        };
        let rows = q().exec(&mut session).await.unwrap();
        let ids = |rows: Vec<CategoryWithLatestChild>| {
            rows.into_iter()
                .map(|r| (r.category.id, r.latest_child.map(|c| c.id)))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            ids(rows),
            [
                (1, Some(4)),
                (2, Some(6)),
                (3, None),
                (4, None),
                (5, None),
                (6, None)
            ]
        );
        let derived = q().subquery();
        let result = db::from(&derived)
            .filter(derived.cols().latest_child.id.eq(db::val(4_i64)))
            .all::<CategoryWithLatestChild>()
            .exec(&mut session)
            .await
            .unwrap();
        assert_eq!(ids(result), [(1, Some(4))]);
        let outer = Other::table::<Category>();
        assert_eq!(
            ids(db::from(&outer)
                .sort(outer.id.asc())
                .all::<CategoryWithLatestChild>()
                .exec(&mut session)
                .await
                .unwrap()),
            [(1, Some(4)), (2, Some(6))]
        );

        let nullable = db::from(&c)
            .sort(c.id.asc())
            .all::<WithNullable>()
            .set(&db::out::<WithNullable>().tail, db::val(77_i64))
            .exec(&mut session)
            .await
            .unwrap();
        assert_eq!(
            nullable[0].matched.as_ref().map(|r| r.parent_id),
            Some(None)
        );
        assert!(nullable[2].matched.is_none());
        assert!(nullable.iter().all(|r| r.tail == 77));
        let stats = db::from(&c)
            .filter(c.id.lt(db::val(4_i64)))
            .sort(c.id.asc())
            .all::<WithStats>()
            .exec(&mut session)
            .await
            .unwrap();
        assert_eq!(
            stats
                .iter()
                .map(|r| (r.category.id, r.stats.total))
                .collect::<Vec<_>>(),
            [(1, 3), (2, 1), (3, 0)]
        );
        let required = db::from(&c)
            .sort(c.id.asc())
            .slice::<Required>(1, 2)
            .exec(&mut session)
            .await
            .unwrap();
        assert_eq!(
            required.iter().map(|r| r.category.id).collect::<Vec<_>>(),
            [1, 1]
        );
        assert!(
            required
                .iter()
                .all(|r| r.child.parent_id == Some(r.category.id))
        );
        let pairs = db::from(&c)
            .filter(c.id.eq(db::val(1_i64)))
            .one::<WithPair>()
            .exec(&mut session)
            .await
            .unwrap();
        let p = pairs.pair.unwrap();
        assert_eq!((p.child.id, p.ancestor.id), (5, 1));
    }
}
