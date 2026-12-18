use mool as db;
use mool::Model;
use mool::mock::{DbCallKind, MockDbSession, PlannedCall, PlannedResponse, StatementMatcher};
use mool::queries::ParamSource;

#[cfg(any(feature = "postgres", feature = "sqlite"))]
use mool::backend::IgnoreConflictsExt;
#[cfg(any(feature = "mysql", feature = "mariadb"))]
use mool::backend::IgnoreErrorsExt;
#[cfg(any(feature = "postgres", feature = "mysql"))]
use mool::backend::LockWaitExt;
#[cfg(any(feature = "postgres", feature = "sqlite"))]
use mool::backend::ReturningExt;
#[cfg(any(feature = "postgres", feature = "mysql", feature = "mariadb"))]
use mool::backend::RowLockExt;
#[cfg(feature = "postgres")]
use mool::backend::{DistinctOnExt, PostgresUnnestExt};

#[derive(Debug, Clone, db::Model)]
#[table(name = "backend_posts")]
struct BackendPost {
    id: i64,
    title: String,
    published: bool,
}

#[cfg(any(feature = "postgres", feature = "sqlite"))]
#[derive(Debug, Clone, db::Record)]
#[table(name = "backend_posts")]
struct BackendPostSummary {
    id: i64,
    title: String,
}

#[derive(Debug, Clone, db::Record)]
struct BackendPostPatch {
    title: String,
    published: bool,
}

#[derive(Debug, Clone, db::Record)]
#[table(name = "backend_posts")]
struct BackendAggregateProjection {
    count_all: i64,
    count_id: i64,
    row_number: i64,
}

#[derive(Clone, Copy)]
enum BackendOrdering {
    TitleThenId,
}

impl db::Sortable for BackendOrdering {
    type Model = BackendPost;

    fn apply_sort(&self, sort: db::SortBuilder<Self::Model>) -> db::SortBuilder<Self::Model> {
        let title = sort.title.asc();
        let id = sort.id.desc();
        match self {
            Self::TitleThenId => sort.sort(title).sort(id),
        }
    }
}

struct CompletePagination;

impl db::Pageable for CompletePagination {
    fn apply_page(&self, page: db::PaginationBuilder) -> db::PaginationBuilder {
        page.page(2).per_page(3)
    }
}

struct MissingPageSize;

impl db::Pageable for MissingPageSize {
    fn apply_page(&self, page: db::PaginationBuilder) -> db::PaginationBuilder {
        page.page(2)
    }
}

struct MissingPageNumber;

impl db::Pageable for MissingPageNumber {
    fn apply_page(&self, page: db::PaginationBuilder) -> db::PaginationBuilder {
        page.per_page(3)
    }
}

#[derive(Debug, Clone, db::Model)]
#[table(
    name = "backend_memberships",
    primary_key(columns = ["tenant_id", "user_id"])
)]
struct BackendMembership {
    tenant_id: i64,
    user_id: i64,
    role: String,
}

#[derive(Debug, Clone, db::Model)]
#[table(name = "backend_tags")]
struct BackendTag {
    id: i64,
}

#[derive(Debug, Clone, db::Model)]
#[table(
    name = "backend_post_tags",
    primary_key(columns = ["post_id", "tag_id"])
)]
struct BackendPostTag {
    post_id: i64,
    tag_id: i64,
}

struct BackendPostTags;

impl db::ManyToMany for BackendPostTags {
    type From = BackendPost;
    type Through = BackendPostTag;
    type To = BackendTag;

    const NAME: &'static str = "tags";

    fn from_through() -> db::ReferenceMeta {
        db::ReferenceMeta {
            logical_name: "post_tag",
            table_name: "backend_post_tags",
            table_schema: None,
            columns: &[db::JoinColumn {
                from: "backend_posts.id",
                to: "post_id",
            }],
            join_type: db::JoinType::Inner,
        }
    }

    fn through_to() -> db::ReferenceMeta {
        db::ReferenceMeta {
            logical_name: "tag",
            table_name: "backend_tags",
            table_schema: None,
            columns: &[db::JoinColumn {
                from: "tag_id",
                to: "id",
            }],
            join_type: db::JoinType::Inner,
        }
    }
}

#[derive(Clone)]
struct RepeatedArgument {
    value: db::Expr<i64>,
}

impl db::DbExpression<i64> for RepeatedArgument {
    fn args(&self) -> db::FunctionArgs {
        db::FunctionArgs::new((&self.value,))
    }

    fn render(&self, ctx: &mut db::ExprRenderCtx<'_>) -> Result<(), db::QueryError> {
        ctx.push_sql("(");
        ctx.push_arg(0)?;
        ctx.push_sql(" + ");
        ctx.push_arg(0)?;
        ctx.push_sql(")");
        Ok(())
    }
}

#[cfg(feature = "postgres")]
const REPEATED_VAR_SQL: &str = "SELECT backend_posts.id, backend_posts.title, backend_posts.published FROM backend_posts WHERE ((backend_posts.id = $1) OR (backend_posts.id > $1))";
#[cfg(any(feature = "sqlite", feature = "mysql", feature = "mariadb"))]
const REPEATED_VAR_SQL: &str = "SELECT backend_posts.id, backend_posts.title, backend_posts.published FROM backend_posts WHERE ((backend_posts.id = ?) OR (backend_posts.id > ?))";

#[cfg(feature = "postgres")]
const UPSERT_SQL: &str = "INSERT INTO backend_posts (title, published) VALUES ($1, $2) ON CONFLICT (title) DO UPDATE SET published = EXCLUDED.published";
#[cfg(feature = "sqlite")]
const UPSERT_SQL: &str = "INSERT INTO backend_posts (title, published) VALUES (?, ?) ON CONFLICT (title) DO UPDATE SET published = EXCLUDED.published";
#[cfg(any(feature = "mysql", feature = "mariadb"))]
const UPSERT_SQL: &str = "INSERT INTO backend_posts (title, published) VALUES (?, ?) ON DUPLICATE KEY UPDATE published = VALUES(published)";

#[cfg(feature = "postgres")]
const RAW_SQL: &str = "SELECT * FROM backend_posts WHERE id = $1 OR id = $1";
#[cfg(any(feature = "sqlite", feature = "mysql", feature = "mariadb"))]
const RAW_SQL: &str = "SELECT * FROM backend_posts WHERE id = ? OR id = ?";

#[cfg(feature = "postgres")]
const PREDICATE_SQL: &str = "SELECT backend_posts.id, backend_posts.title, backend_posts.published FROM backend_posts WHERE (((backend_posts.id BETWEEN $1 AND $2) AND (backend_posts.title IS NOT NULL)) AND backend_posts.id NOT IN ($3, $4))";
#[cfg(any(feature = "sqlite", feature = "mysql", feature = "mariadb"))]
const PREDICATE_SQL: &str = "SELECT backend_posts.id, backend_posts.title, backend_posts.published FROM backend_posts WHERE (((backend_posts.id BETWEEN ? AND ?) AND (backend_posts.title IS NOT NULL)) AND backend_posts.id NOT IN (?, ?))";

#[cfg(feature = "postgres")]
const CAST_SQL: &str =
    "SELECT CAST((backend_posts.id + $1) AS DOUBLE PRECISION) FROM backend_posts LIMIT 1";
#[cfg(feature = "sqlite")]
const CAST_SQL: &str = "SELECT CAST((backend_posts.id + ?) AS REAL) FROM backend_posts LIMIT 1";
#[cfg(any(feature = "mysql", feature = "mariadb"))]
const CAST_SQL: &str = "SELECT CAST((backend_posts.id + ?) AS DOUBLE) FROM backend_posts LIMIT 1";

#[cfg(feature = "postgres")]
const MANY_TO_MANY_UPDATE_SQL: &str = "UPDATE backend_posts SET title = $1, published = $2 WHERE (id = $3) AND EXISTS (SELECT 1 FROM backend_post_tags post_tag JOIN backend_tags tag ON tag.id = post_tag.tag_id WHERE post_tag.post_id = backend_posts.id AND (tag.id = $4))";
#[cfg(any(feature = "sqlite", feature = "mysql", feature = "mariadb"))]
const MANY_TO_MANY_UPDATE_SQL: &str = "UPDATE backend_posts SET title = ?, published = ? WHERE (id = ?) AND EXISTS (SELECT 1 FROM backend_post_tags post_tag JOIN backend_tags tag ON tag.id = post_tag.tag_id WHERE post_tag.post_id = backend_posts.id AND (tag.id = ?))";

#[cfg(feature = "postgres")]
const MANY_TO_MANY_DELETE_SQL: &str = "DELETE FROM backend_posts WHERE (id = $1) AND EXISTS (SELECT 1 FROM backend_post_tags post_tag JOIN backend_tags tag ON tag.id = post_tag.tag_id WHERE post_tag.post_id = backend_posts.id AND (tag.id = $2))";
#[cfg(any(feature = "sqlite", feature = "mysql", feature = "mariadb"))]
const MANY_TO_MANY_DELETE_SQL: &str = "DELETE FROM backend_posts WHERE (id = ?) AND EXISTS (SELECT 1 FROM backend_post_tags post_tag JOIN backend_tags tag ON tag.id = post_tag.tag_id WHERE post_tag.post_id = backend_posts.id AND (tag.id = ?))";

#[cfg(feature = "postgres")]
const MANY_TO_MANY_NONE_DELETE_SQL: &str = "DELETE FROM backend_posts WHERE (id = $1) AND NOT EXISTS (SELECT 1 FROM backend_post_tags post_tag JOIN backend_tags tag ON tag.id = post_tag.tag_id WHERE post_tag.post_id = backend_posts.id)";
#[cfg(any(feature = "sqlite", feature = "mysql", feature = "mariadb"))]
const MANY_TO_MANY_NONE_DELETE_SQL: &str = "DELETE FROM backend_posts WHERE (id = ?) AND NOT EXISTS (SELECT 1 FROM backend_post_tags post_tag JOIN backend_tags tag ON tag.id = post_tag.tag_id WHERE post_tag.post_id = backend_posts.id)";

#[cfg(any(feature = "postgres", feature = "sqlite"))]
const RANDOM_ORDER_SQL: &str = "SELECT backend_posts.id, backend_posts.title, backend_posts.published FROM backend_posts ORDER BY RANDOM() ASC";
#[cfg(any(feature = "mysql", feature = "mariadb"))]
const RANDOM_ORDER_SQL: &str = "SELECT backend_posts.id, backend_posts.title, backend_posts.published FROM backend_posts ORDER BY RAND() ASC";

/// Verifies the selected backend owns placeholder reuse and bind ordering.
#[test]
fn selected_backend_renders_typed_variables() {
    let posts = BackendPost::table();
    let id = db::var::<i64>().named("id");
    let plan = db::from(&posts)
        .filter(posts.id.eq(&id).or(posts.id.gt(&id)))
        .bind(&id, 7_i64)
        .all::<BackendPost>()
        .plan()
        .expect("valid selected-backend query");

    assert_eq!(plan.sql, REPEATED_VAR_SQL);
    let parameter = plan.params.get("id").expect("named parameter");
    assert_eq!(parameter.source, ParamSource::Var);
    #[cfg(feature = "postgres")]
    assert_eq!(parameter.occurrences, vec![1, 1]);
    #[cfg(any(feature = "sqlite", feature = "mysql", feature = "mariadb"))]
    assert_eq!(parameter.occurrences, vec![1, 2]);
}

/// Verifies aggregate star syntax and ordinary zero-argument functions render distinctly.
#[test]
fn selected_backend_renders_aggregate_argument_syntax() {
    let posts = BackendPost::table();
    let out = db::out::<BackendAggregateProjection>();
    let window = db::funcs::window().order_by(posts.id.asc());
    let plan = db::from(&posts)
        .all::<BackendAggregateProjection>()
        .set(&out.count_all, db::funcs::count_all())
        .set(&out.count_id, db::funcs::count(posts.id.clone()))
        .set(&out.row_number, db::funcs::row_number().over(window))
        .plan()
        .expect("valid aggregate projection");

    assert_eq!(
        plan.sql,
        "SELECT COUNT(*) AS count_all, COUNT(backend_posts.id) AS count_id, ROW_NUMBER() OVER (ORDER BY backend_posts.id ASC) AS row_number FROM backend_posts"
    );
}

/// Verifies many-to-many authorization predicates render as correlated update and delete filters.
#[test]
fn selected_backend_renders_many_to_many_mutation_predicates() {
    let posts = BackendPost::table();
    let patch = BackendPostPatch {
        title: "resolved".to_string(),
        published: true,
    };
    let matching_tag =
        || db::many_to_many::<BackendPostTags>(&posts).any(|tag| tag.id.eq(db::val(9_i64)));

    let update = db::from(&posts)
        .filter(posts.id.eq(db::val(7_i64)))
        .filter(matching_tag())
        .update(&patch)
        .plan()
        .expect("many-to-many update plan");
    assert_eq!(update.sql, MANY_TO_MANY_UPDATE_SQL);
    assert_eq!(update.prebound_count, 2);
    assert_eq!(update.dynamic_bind_count, 2);

    let delete = db::from(&posts)
        .filter(posts.id.eq(db::val(7_i64)))
        .filter(matching_tag())
        .delete()
        .plan()
        .expect("many-to-many delete plan");
    assert_eq!(delete.sql, MANY_TO_MANY_DELETE_SQL);
    assert_eq!(delete.prebound_count, 0);
    assert_eq!(delete.dynamic_bind_count, 2);

    let none = db::from(&posts)
        .filter(posts.id.eq(db::val(7_i64)))
        .filter(db::many_to_many::<BackendPostTags>(&posts).none())
        .delete()
        .plan()
        .expect("many-to-many negated delete plan");
    assert_eq!(none.sql, MANY_TO_MANY_NONE_DELETE_SQL);
}

/// Verifies repeated custom-expression children follow backend placeholder semantics.
#[test]
fn selected_backend_renders_repeated_custom_arguments() {
    let posts = BackendPost::table();
    let expression = db::queries::funcs::custom(RepeatedArgument {
        value: db::val(7_i64),
    });
    let plan = db::from(&posts)
        .scalar(expression)
        .plan()
        .expect("repeated custom argument");

    #[cfg(feature = "postgres")]
    assert_eq!(plan.sql, "SELECT ($1 + $1) FROM backend_posts LIMIT 1");
    #[cfg(any(feature = "sqlite", feature = "mysql", feature = "mariadb"))]
    assert_eq!(plan.sql, "SELECT (? + ?) FROM backend_posts LIMIT 1");
    #[cfg(feature = "postgres")]
    assert_eq!(plan.total_bind_count, 1);
    #[cfg(any(feature = "sqlite", feature = "mysql", feature = "mariadb"))]
    assert_eq!(plan.total_bind_count, 2);
    #[cfg(feature = "postgres")]
    assert_eq!(
        plan.params
            .get("__typed_1")
            .expect("generated parameter")
            .occurrences,
        vec![1, 1]
    );
    #[cfg(any(feature = "sqlite", feature = "mysql", feature = "mariadb"))]
    assert_eq!(
        plan.params
            .values()
            .flat_map(|parameter| parameter.occurrences.iter().copied())
            .collect::<Vec<_>>(),
        vec![1, 2]
    );
}

/// Verifies application-owned sort inputs append typed ordering expressions.
#[test]
fn selected_backend_composes_direct_and_typed_sorting() {
    let posts = BackendPost::table();
    let plan = db::from(&posts)
        .sort(posts.published.desc())
        .sort_with(&BackendOrdering::TitleThenId)
        .all::<BackendPost>()
        .plan()
        .expect("valid typed ordering");

    assert_eq!(
        plan.sql,
        "SELECT backend_posts.id, backend_posts.title, backend_posts.published FROM backend_posts ORDER BY backend_posts.published DESC, backend_posts.title ASC, backend_posts.id DESC"
    );
    assert_eq!(plan.prebound_count, 0);
    assert_eq!(plan.dynamic_bind_count, 0);
    assert_eq!(plan.total_bind_count, 0);
}

/// Verifies queries without sort input omit ORDER BY entirely.
#[test]
fn selected_backend_omits_ordering_without_sort_input() {
    let posts = BackendPost::table();
    let plan = db::from(&posts)
        .all::<BackendPost>()
        .plan()
        .expect("valid unordered query");

    assert!(!plan.sql.contains(" ORDER BY "));
    assert_eq!(plan.total_bind_count, 0);
}

/// Verifies random ordering renders the selected backend's trusted function.
#[test]
fn selected_backend_renders_random_ordering() {
    let posts = BackendPost::table();
    let plan = db::from(&posts)
        .sort(db::random_order())
        .all::<BackendPost>()
        .plan()
        .expect("valid random ordering");

    assert_eq!(plan.sql, RANDOM_ORDER_SQL);
    assert_eq!(plan.prebound_count, 0);
    assert_eq!(plan.dynamic_bind_count, 0);
    assert_eq!(plan.total_bind_count, 0);
}

/// Verifies incomplete pageable input fails before any session call is issued.
#[tokio::test]
async fn selected_backend_rejects_incomplete_pageable_before_execution() {
    let posts = BackendPost::table();
    let mut session = MockDbSession::new();
    let error = db::from(&posts)
        .page_with::<BackendPost>(&MissingPageSize, &mut session)
        .await
        .expect_err("missing page size must fail");

    assert!(matches!(
        error,
        db::DbError::QuerySet(db::QueryError::Pagination(
            db::PaginationError::MissingPageSize
        ))
    ));
    assert!(session.recorded.is_empty());

    let mut session = MockDbSession::new();
    let error = db::from(&posts)
        .page_with::<BackendPost>(&MissingPageNumber, &mut session)
        .await
        .expect_err("missing page number must fail");
    assert!(matches!(
        error,
        db::DbError::QuerySet(db::QueryError::Pagination(
            db::PaginationError::MissingPageNumber
        ))
    ));
    assert!(session.recorded.is_empty());

    let mut session = MockDbSession::new();
    let error = db::from(&posts)
        .page::<BackendPost>(
            db::Pagination {
                page: usize::MAX,
                per_page: 2,
            },
            &mut session,
        )
        .await
        .expect_err("overflow must fail before execution");
    assert!(matches!(
        error,
        db::DbError::QuerySet(db::QueryError::Pagination(
            db::PaginationError::OutOfRange { .. }
        ))
    ));
    assert!(session.recorded.is_empty());
}

/// Verifies direct and trait-based pagination use the existing page terminal semantics.
#[tokio::test]
async fn selected_backend_executes_direct_and_typed_pagination() {
    let posts = BackendPost::table();
    let mut session = MockDbSession::new();
    session.plan(PlannedCall {
        kind: DbCallKind::FetchScalar,
        matcher: StatementMatcher::Any,
        response: PlannedResponse::OkAny(Box::new(1_i64)),
    });
    session.plan(PlannedCall {
        kind: DbCallKind::FetchAll,
        matcher: StatementMatcher::Any,
        response: PlannedResponse::OkAnyVec(Box::new(vec![BackendPost {
            id: 1,
            title: "one".to_string(),
            published: true,
        }])),
    });

    let direct = db::from(&posts)
        .page::<BackendPost>(
            db::Pagination {
                page: 0,
                per_page: 0,
            },
            &mut session,
        )
        .await
        .expect("zero values normalize to one");
    assert_eq!(direct.page, 1);
    assert_eq!(direct.per_page, 1);
    assert_eq!(session.recorded.len(), 2);
    assert_eq!(
        session.recorded[0].stmt.sql(),
        "SELECT COUNT(*) FROM backend_posts"
    );
    assert_eq!(
        session.recorded[1].stmt.sql(),
        "SELECT backend_posts.id, backend_posts.title, backend_posts.published FROM backend_posts LIMIT 1 OFFSET 0"
    );

    let mut session = MockDbSession::new();
    session.plan(PlannedCall {
        kind: DbCallKind::FetchScalar,
        matcher: StatementMatcher::Any,
        response: PlannedResponse::OkAny(Box::new(1_i64)),
    });
    session.plan(PlannedCall {
        kind: DbCallKind::FetchAll,
        matcher: StatementMatcher::Any,
        response: PlannedResponse::OkAnyVec(Box::new(vec![BackendPost {
            id: 1,
            title: "one".to_string(),
            published: true,
        }])),
    });

    let typed = db::from(&posts)
        .page_with::<BackendPost>(&CompletePagination, &mut session)
        .await
        .expect("complete typed pagination");
    assert_eq!(typed.page, 2);
    assert_eq!(typed.per_page, 3);
    assert_eq!(session.recorded.len(), 2);
    assert_eq!(
        session.recorded[0].stmt.sql(),
        "SELECT COUNT(*) FROM backend_posts"
    );
    assert_eq!(
        session.recorded[1].stmt.sql(),
        "SELECT backend_posts.id, backend_posts.title, backend_posts.published FROM backend_posts LIMIT 3 OFFSET 3"
    );
}

/// Verifies upsert syntax is delegated to the selected backend renderer.
#[test]
fn selected_backend_renders_upsert() {
    let posts = BackendPost::table();
    let patch = BackendPostPatch {
        title: "typed".to_string(),
        published: true,
    };
    let rows = [patch];
    let plan = db::from(&posts)
        .upsert_many(&rows, [&posts.title])
        .plan()
        .expect("valid selected-backend upsert");

    assert_eq!(plan.sql, UPSERT_SQL);
    assert_eq!(plan.total_bind_count, 2);
}

/// Verifies runtime dialect capability failures retain machine-readable context.
#[cfg(feature = "mariadb")]
#[test]
fn mariadb_reports_structured_unsupported_json_features() {
    let posts = BackendPost::table();
    let error = db::from(&posts)
        .filter(db::funcs::json::exists(
            db::funcs::json::value(serde_json::json!({ "published": true })),
            "published",
        ))
        .all::<BackendPost>()
        .plan()
        .expect_err("MariaDB JSON path expressions are not implemented");

    match error {
        db::QueryError::Unsupported { dialect, feature } => {
            assert_eq!(dialect, "mariadb");
            assert_eq!(feature, "JSON path existence");
        }
        other => panic!("expected unsupported dialect feature, got {other}"),
    }
}

/// Verifies explicit batch sizing produces inspectable plans with stable row ranges.
#[test]
fn selected_backend_exposes_ordered_batch_plans() {
    let posts = BackendPost::table();
    let rows = [
        BackendPostPatch {
            title: "one".to_string(),
            published: true,
        },
        BackendPostPatch {
            title: "two".to_string(),
            published: false,
        },
        BackendPostPatch {
            title: "three".to_string(),
            published: true,
        },
    ];
    let operation = db::from(&posts).insert_many(&rows).batch_size(2);
    let plans = operation.plans().expect("valid split batch plans");

    assert_eq!(plans.statements().len(), 2);
    assert_eq!(plans.statements()[0].rows(), 0..2);
    assert_eq!(plans.statements()[0].plan().total_bind_count, 4);
    assert_eq!(plans.statements()[1].rows(), 2..3);
    assert_eq!(plans.statements()[1].plan().total_bind_count, 2);
    assert_eq!(
        operation
            .plan()
            .expect_err("split operation has no single plan")
            .to_string(),
        "batch operation requires 2 SQL statements; use plans() to inspect them"
    );
}

/// Verifies incompatible and zero-sized batch policies fail before execution.
#[test]
fn selected_backend_rejects_invalid_batch_policies() {
    let posts = BackendPost::table();
    let rows = [BackendPostPatch {
        title: "one".to_string(),
        published: true,
    }];

    assert_eq!(db::backend::max_batch_rows(0), None);
    assert_eq!(
        db::backend::max_batch_rows(db::backend::PARAMETER_LIMIT + 1),
        None
    );
    assert_eq!(
        db::from(&posts)
            .insert_many(&rows)
            .batch_size(0)
            .plans()
            .expect_err("zero batch size")
            .to_string(),
        "batch size must be greater than zero, got 0"
    );
    assert!(
        db::from(&posts)
            .insert_many(&rows)
            .batch_size(1)
            .single_statement()
            .plans()
            .expect_err("conflicting batch policies")
            .to_string()
            .contains("batch_size")
    );
}

/// Verifies targeted conflict ignoring cannot silently become untargeted.
#[cfg(any(feature = "postgres", feature = "sqlite"))]
#[test]
fn selected_backend_rejects_empty_conflict_target() {
    let posts = BackendPost::table();
    let rows = [BackendPostPatch {
        title: "one".to_string(),
        published: true,
    }];
    let error = db::from(&posts)
        .insert_many(&rows)
        .ignore_conflicts_on(Vec::<db::queries::ColumnRef>::new())
        .plan()
        .expect_err("empty targeted conflict policy");

    assert_eq!(
        error.to_string(),
        "bind error: ignore_conflicts_on requires at least one column"
    );
}

/// Verifies selective upserts use heterogeneous typed column sets and stable bind metadata.
#[test]
fn selected_backend_renders_selective_upsert() {
    let posts = BackendPost::table();
    let rows = [BackendPostPatch {
        title: "typed".to_string(),
        published: true,
    }];
    let plan = db::from(&posts)
        .upsert_many(&rows, &posts.title)
        .update_only(&posts.published)
        .plan()
        .expect("valid selective upsert");

    assert_eq!(plan.sql, UPSERT_SQL);
    assert_eq!(plan.prebound_count, 2);
    assert_eq!(plan.dynamic_bind_count, 0);
}

/// Verifies exact conflict ignoring composes with a typed composite target.
#[cfg(any(feature = "postgres", feature = "sqlite"))]
#[test]
fn selected_backend_renders_targeted_conflict_ignore() {
    let posts = BackendPost::table();
    let rows = [BackendPostPatch {
        title: "typed".to_string(),
        published: true,
    }];
    let plan = db::from(&posts)
        .insert_many(&rows)
        .ignore_conflicts_on((&posts.title, &posts.published))
        .plan()
        .expect("valid targeted conflict ignore");

    #[cfg(feature = "postgres")]
    assert_eq!(
        plan.sql,
        "INSERT INTO backend_posts (title, published) VALUES ($1, $2) ON CONFLICT (title, published) DO NOTHING"
    );
    #[cfg(feature = "sqlite")]
    assert_eq!(
        plan.sql,
        "INSERT INTO backend_posts (title, published) VALUES (?, ?) ON CONFLICT (title, published) DO NOTHING"
    );
    assert_eq!(plan.total_bind_count, 2);
}

/// Verifies MySQL-family broad error ignoring is explicit in generated SQL.
#[cfg(any(feature = "mysql", feature = "mariadb"))]
#[test]
fn selected_backend_renders_insert_ignore() {
    let posts = BackendPost::table();
    let rows = [BackendPostPatch {
        title: "typed".to_string(),
        published: true,
    }];
    let plan = db::from(&posts)
        .insert_many(&rows)
        .ignore_errors()
        .plan()
        .expect("valid INSERT IGNORE");

    assert_eq!(
        plan.sql,
        "INSERT IGNORE INTO backend_posts (title, published) VALUES (?, ?)"
    );
    assert_eq!(plan.total_bind_count, 2);
}

/// Verifies model batch updates bind keys then selected values in row-major order.
#[test]
fn selected_backend_renders_batch_update() {
    let posts = BackendPost::table();
    let rows = [
        BackendPost {
            id: 1,
            title: "one".to_string(),
            published: true,
        },
        BackendPost {
            id: 2,
            title: "two".to_string(),
            published: false,
        },
    ];
    let plan = db::from(&posts)
        .update_many(&rows, (&posts.title, &posts.published))
        .plan()
        .expect("valid batch update");

    #[cfg(feature = "postgres")]
    assert_eq!(
        plan.sql,
        "UPDATE backend_posts AS __mool_target SET title = __mool_input.__mool_title, published = __mool_input.__mool_published FROM (VALUES ($1, $2, $3), ($4, $5, $6)) AS __mool_input (__mool_id, __mool_title, __mool_published) WHERE __mool_target.id = __mool_input.__mool_id"
    );
    #[cfg(feature = "sqlite")]
    assert_eq!(
        plan.sql,
        "WITH __mool_input (__mool_id, __mool_title, __mool_published) AS (VALUES (?, ?, ?), (?, ?, ?)) UPDATE backend_posts AS __mool_target SET title = __mool_input.__mool_title, published = __mool_input.__mool_published FROM __mool_input WHERE __mool_target.id = __mool_input.__mool_id"
    );
    #[cfg(any(feature = "mysql", feature = "mariadb"))]
    assert_eq!(
        plan.sql,
        "UPDATE backend_posts AS __mool_target JOIN (SELECT ? AS __mool_id, ? AS __mool_title, ? AS __mool_published UNION ALL SELECT ?, ?, ?) AS __mool_input ON __mool_target.id = __mool_input.__mool_id SET title = __mool_input.__mool_title, published = __mool_input.__mool_published"
    );
    assert_eq!(plan.prebound_count, 6);
    assert_eq!(plan.total_bind_count, 6);
}

/// Verifies duplicate model keys reject the complete batch before SQL execution.
#[test]
fn selected_backend_rejects_duplicate_batch_update_keys() {
    let posts = BackendPost::table();
    let rows = [
        BackendPost {
            id: 1,
            title: "one".to_string(),
            published: true,
        },
        BackendPost {
            id: 1,
            title: "duplicate".to_string(),
            published: false,
        },
    ];
    let error = db::from(&posts)
        .update_many(&rows, &posts.title)
        .batch_size(1)
        .plans()
        .expect_err("duplicate model keys");

    assert!(error.to_string().contains("duplicate primary key"));
}

/// Verifies a planning failure makes no session calls even when execution was requested.
#[tokio::test]
async fn selected_backend_stops_before_execution_on_duplicate_keys() {
    let posts = BackendPost::table();
    let rows = [
        BackendPost {
            id: 1,
            title: "one".to_string(),
            published: true,
        },
        BackendPost {
            id: 1,
            title: "duplicate".to_string(),
            published: false,
        },
    ];
    let mut session = MockDbSession::new();
    let error = db::from(&posts)
        .update_many(&rows, &posts.title)
        .batch_size(1)
        .exec(&mut session)
        .await
        .expect_err("duplicate keys fail before execution");

    assert!(error.to_string().contains("duplicate primary key"));
    assert!(session.recorded.is_empty());
}

/// Verifies batch updates match every component of a composite model key.
#[test]
fn selected_backend_renders_composite_key_batch_update() {
    let memberships = BackendMembership::table();
    let rows = [BackendMembership {
        tenant_id: 10,
        user_id: 20,
        role: "owner".to_string(),
    }];
    let plan = db::from(&memberships)
        .update_many(&rows, &memberships.role)
        .plan()
        .expect("valid composite-key batch update");

    assert!(plan.sql.contains(
        "__mool_target.tenant_id = __mool_input.__mool_tenant_id AND __mool_target.user_id = __mool_input.__mool_user_id"
    ));
    assert_eq!(plan.prebound_count, 3);
    assert_eq!(plan.total_bind_count, 3);
}

/// Verifies returning and additional scope filters compose with batch updates.
#[cfg(any(feature = "postgres", feature = "sqlite"))]
#[test]
fn selected_backend_composes_returning_filtered_batch_update() {
    let posts = BackendPost::table();
    let rows = [BackendPost {
        id: 1,
        title: "one".to_string(),
        published: true,
    }];
    let plan = db::from(&posts)
        .filter(posts.published.eq(db::val(false)))
        .returning::<BackendPostSummary>()
        .update_many(&rows, &posts.title)
        .plan()
        .expect("valid returning filtered batch update");

    assert!(plan.sql.contains(" AND (published = "));
    assert!(plan.sql.ends_with(" RETURNING id, title"));
    assert_eq!(plan.prebound_count, 2);
    assert_eq!(plan.dynamic_bind_count, 1);
    assert_eq!(plan.total_bind_count, 3);
}

/// Verifies PostgreSQL transposes ordinary records into one array bind per column.
#[cfg(feature = "postgres")]
#[test]
fn selected_backend_renders_postgres_unnest() {
    let posts = BackendPost::table();
    let rows = [
        BackendPostPatch {
            title: "one".to_string(),
            published: true,
        },
        BackendPostPatch {
            title: "two".to_string(),
            published: false,
        },
    ];
    let plan = db::from(&posts)
        .insert_many(&rows)
        .using_unnest()
        .ignore_conflicts_on(&posts.title)
        .plan()
        .expect("valid PostgreSQL UNNEST insert");

    assert_eq!(
        plan.sql,
        "INSERT INTO backend_posts (title, published) SELECT __mool_input.title, __mool_input.published FROM UNNEST($1, $2) AS __mool_input (title, published) ON CONFLICT (title) DO NOTHING"
    );
    assert_eq!(plan.prebound_count, 2);
    assert_eq!(plan.total_bind_count, 2);
}

/// Verifies PostgreSQL `UNNEST` composes with selective upsert and returning.
#[cfg(feature = "postgres")]
#[test]
fn selected_backend_composes_returning_unnest_upsert() {
    let posts = BackendPost::table();
    let rows = [BackendPostPatch {
        title: "one".to_string(),
        published: true,
    }];
    let plan = db::from(&posts)
        .returning::<BackendPostSummary>()
        .upsert_many(&rows, &posts.title)
        .using_unnest()
        .update_only(&posts.published)
        .plan()
        .expect("valid returning PostgreSQL UNNEST upsert");

    assert_eq!(
        plan.sql,
        "INSERT INTO backend_posts (title, published) SELECT __mool_input.title, __mool_input.published FROM UNNEST($1, $2) AS __mool_input (title, published) ON CONFLICT (title) DO UPDATE SET published = EXCLUDED.published RETURNING id, title"
    );
    assert_eq!(plan.total_bind_count, 2);
}

/// Verifies batch execution chunks rows at the selected backend's parameter limit.
#[tokio::test]
async fn selected_backend_chunks_large_batch_execution() {
    use sqlx::Arguments as _;

    let posts = BackendPost::table();
    let chunk_rows = db::backend::max_batch_rows(2).expect("two bind columns");
    let rows = (0..=chunk_rows)
        .map(|index| BackendPostPatch {
            title: format!("post-{index}"),
            published: true,
        })
        .collect::<Vec<_>>();
    let mut session = MockDbSession::new();
    session.plan(PlannedCall {
        kind: DbCallKind::Execute,
        matcher: StatementMatcher::Predicate {
            description: "a full parameter-limit batch".to_string(),
            test: Box::new(|statement| {
                statement.arguments().len() == db::backend::PARAMETER_LIMIT / 2 * 2
            }),
        },
        response: PlannedResponse::OkU64(chunk_rows as u64),
    });
    session.plan(PlannedCall {
        kind: DbCallKind::Execute,
        matcher: StatementMatcher::Predicate {
            description: "the final one-row batch".to_string(),
            test: Box::new(|statement| statement.arguments().len() == 2),
        },
        response: PlannedResponse::OkU64(1),
    });

    let affected = db::from(&posts)
        .insert_many(&rows)
        .exec(&mut session)
        .await
        .expect("chunked batch execution");

    assert_eq!(affected, rows.len() as u64);
    assert_eq!(session.recorded.len(), 2);
}

/// Verifies automatic sizing reserves parameters used by batch-update filters.
#[test]
fn selected_backend_batch_sizing_reserves_filter_parameters() {
    let posts = BackendPost::table();
    let rows_without_overhead = db::backend::max_batch_rows(3).expect("three row parameters");
    let rows = (0..rows_without_overhead)
        .map(|index| BackendPost {
            id: index as i64,
            title: format!("post-{index}"),
            published: false,
        })
        .collect::<Vec<_>>();
    let plans = db::from(&posts)
        .filter(posts.published.eq(db::val(false)))
        .update_many(&rows, (&posts.title, &posts.published))
        .plans()
        .expect("filter-aware automatic batch sizing");

    assert_eq!(plans.statements().len(), 2);
    assert_eq!(plans.statements()[0].rows(), 0..rows_without_overhead - 1);
    assert_eq!(
        plans.statements()[0].plan().total_bind_count,
        db::backend::PARAMETER_LIMIT - 2
    );
    assert_eq!(
        plans.statements()[1].rows(),
        rows_without_overhead - 1..rows_without_overhead
    );
}

/// Verifies raw SQL placeholders follow the selected backend's binding model.
#[test]
fn selected_backend_resolves_raw_placeholders() {
    use sqlx::Arguments as _;

    let statement = db::query("SELECT * FROM backend_posts WHERE id = :id OR id = :id")
        .bind("id", 7_i64)
        .to_statement()
        .expect("valid selected-backend raw query");

    assert_eq!(statement.sql(), RAW_SQL);
    #[cfg(feature = "postgres")]
    assert_eq!(statement.arguments().len(), 1);
    #[cfg(any(feature = "sqlite", feature = "mysql", feature = "mariadb"))]
    assert_eq!(statement.arguments().len(), 2);
}

/// Verifies range, null, and negated-membership predicates render with stable bind order.
#[test]
fn selected_backend_renders_complete_predicates() {
    let posts = BackendPost::table();
    let predicate = posts
        .id
        .between(db::val(10_i64), db::val(20_i64))
        .and(posts.title.is_not_null())
        .and(posts.id.not_in_values([13_i64, 17_i64]));
    let plan = db::from(&posts)
        .filter(predicate)
        .all::<BackendPost>()
        .plan()
        .expect("valid selected-backend predicates");

    assert_eq!(plan.sql, PREDICATE_SQL);
    assert_eq!(plan.total_bind_count, 4);
}

/// Verifies arithmetic and typed casts use backend-safe target names.
#[test]
fn selected_backend_renders_arithmetic_casts() {
    let posts = BackendPost::table();
    let expression = db::funcs::cast::<i64, f64>(posts.id.plus(db::val(1_i64)));
    let plan = db::from(&posts)
        .scalar(expression)
        .plan()
        .expect("valid typed cast");

    assert_eq!(plan.sql, CAST_SQL);
    assert_eq!(plan.total_bind_count, 1);
}

/// Verifies empty membership lists use deterministic boolean semantics instead of invalid SQL.
#[test]
fn selected_backend_renders_empty_membership_lists() {
    let posts = BackendPost::table();
    let empty: Vec<i64> = Vec::new();
    let in_plan = db::from(&posts)
        .filter(posts.id.in_values(empty.clone()))
        .all::<BackendPost>()
        .plan()
        .expect("empty IN list has false semantics");
    let not_in_plan = db::from(&posts)
        .filter(posts.id.not_in_values(empty))
        .all::<BackendPost>()
        .plan()
        .expect("empty NOT IN list has true semantics");

    assert!(in_plan.sql.ends_with(" WHERE FALSE"));
    assert!(not_in_plan.sql.ends_with(" WHERE TRUE"));
    assert_eq!(in_plan.total_bind_count, 0);
    assert_eq!(not_in_plan.total_bind_count, 0);
}

/// Verifies `DISTINCT` is part of deterministic row-selection SQL.
#[test]
fn selected_backend_renders_distinct_rows() {
    let posts = BackendPost::table();
    let plan = db::from(&posts)
        .distinct()
        .all::<BackendPost>()
        .plan()
        .expect("valid distinct query");

    assert!(plan.sql.starts_with("SELECT DISTINCT "));
}

/// Verifies row-only `DISTINCT` cannot be silently ignored by aggregate terminals.
#[test]
fn selected_backend_rejects_distinct_count() {
    let posts = BackendPost::table();
    let error = db::from(&posts)
        .distinct()
        .count()
        .plan()
        .expect_err("count cannot ignore distinct");

    assert_eq!(
        error.to_string(),
        "query modifier 'distinct' is not valid for aggregate terminals"
    );
}

/// Verifies PostgreSQL exposes typed `DISTINCT ON` rendering only in its build.
#[cfg(feature = "postgres")]
#[test]
fn selected_backend_renders_postgres_distinct_on() {
    let posts = BackendPost::table();
    let plan = db::from(&posts)
        .distinct_on(posts.title.clone())
        .sort(posts.title.asc())
        .all::<BackendPost>()
        .plan()
        .expect("valid PostgreSQL distinct-on query");

    assert_eq!(
        plan.sql,
        "SELECT DISTINCT ON (backend_posts.title) backend_posts.id, backend_posts.title, backend_posts.published FROM backend_posts ORDER BY backend_posts.title ASC"
    );
}

/// Verifies row-lock syntax is rendered only by lock-capable backend builds.
#[cfg(any(feature = "postgres", feature = "mysql"))]
#[test]
fn selected_backend_renders_row_lock_wait_policy() {
    let posts = BackendPost::table();
    let plan = db::from(&posts)
        .for_update()
        .skip_locked()
        .all::<BackendPost>()
        .plan()
        .expect("valid row lock");

    assert!(plan.sql.ends_with(" FOR UPDATE SKIP LOCKED"));
}

/// Verifies MariaDB uses its shared-lock syntax.
#[cfg(feature = "mariadb")]
#[test]
fn selected_backend_renders_mariadb_shared_lock() {
    let posts = BackendPost::table();
    let plan = db::from(&posts)
        .for_share()
        .all::<BackendPost>()
        .plan()
        .expect("valid MariaDB shared lock");

    assert!(plan.sql.ends_with(" LOCK IN SHARE MODE"));
}

/// Verifies wait modifiers cannot be planned without a row lock.
#[cfg(any(feature = "postgres", feature = "mysql"))]
#[test]
fn selected_backend_rejects_lock_wait_without_lock() {
    let posts = BackendPost::table();
    let error = db::from(&posts)
        .nowait()
        .all::<BackendPost>()
        .plan()
        .expect_err("wait modifier requires a lock");

    assert_eq!(
        error.to_string(),
        "invalid row lock: a wait modifier requires a row lock"
    );
}

/// Verifies aggregate terminals reject row locks instead of omitting them.
#[cfg(any(feature = "postgres", feature = "mysql", feature = "mariadb"))]
#[test]
fn selected_backend_rejects_row_lock_count() {
    let posts = BackendPost::table();
    let error = db::from(&posts)
        .for_update()
        .count()
        .plan()
        .expect_err("count cannot use a row lock");

    assert_eq!(
        error.to_string(),
        "query modifier 'row lock' is not valid for aggregate terminals"
    );
}

/// Verifies `RETURNING` renders only when the selected backend exports the capability trait.
#[cfg(any(feature = "postgres", feature = "sqlite"))]
#[test]
fn selected_backend_renders_returning() {
    let posts = BackendPost::table();
    let patch = BackendPostPatch {
        title: "typed".to_string(),
        published: true,
    };
    let plan = db::from(&posts)
        .returning::<BackendPostSummary>()
        .insert(&patch)
        .plan()
        .expect("valid selected-backend returning insert");

    #[cfg(feature = "postgres")]
    assert_eq!(
        plan.sql,
        "INSERT INTO backend_posts (title, published) VALUES ($1, $2) RETURNING id, title"
    );
    #[cfg(feature = "sqlite")]
    assert_eq!(
        plan.sql,
        "INSERT INTO backend_posts (title, published) VALUES (?, ?) RETURNING id, title"
    );
}
