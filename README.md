# Mool

[![Crates.io](https://img.shields.io/crates/v/mool.svg)](https://crates.io/crates/mool)
[![Docs.rs](https://docs.rs/mool/badge.svg)](https://docs.rs/mool)
[![License](https://img.shields.io/crates/l/mool.svg)](https://github.com/vivsh/mool)

Mool, pronounced `mool`, means root or source.

Mool is a typed SQL data mapper for Rust and SQLx. It turns Rust models and
schema SQL into deterministic, reviewable migrations while keeping application
queries explicit, typed, and dialect-correct.

## Built for Typed SQL and Automatic Migrations

Mool brings three application-facing guarantees to SQLx projects:

| Strength | What it means in practice |
| --- | --- |
| Typed SQL API | Table handles, columns, values, projections, filters, and relations are generated from Rust types instead of repeated strings. |
| Compile-time dialect safety | Select one backend feature and only its valid query extensions exist. PostgreSQL-only SQL cannot accidentally enter a SQLite or MySQL build. |
| Migration generation | Rust `Model` schema metadata and authored schema SQL define desired state; changed state is diffed into deterministic migration files for review and execution. |

The result is a practical middle ground: direct SQL control, SQLx compatibility,
and a migration workflow that stays close to the application's Rust types.

## Why Mool

Plain SQL remains excellent for one-off statements and carefully tuned queries.
Mool is for the rest: application queries that repeatedly need reliable column
names, bind ordering, row mapping, filters, relations, migrations, and
testable SQL plans.

It is ORM-like where that saves work, but it is not an active-record ORM.
Models do not own a connection or save themselves. You write the operation,
Mool provides the typed metadata, builder, and SQLx execution path.

## Install

Select at most one database backend for query execution:

```toml
mool = { version = "0.2", features = ["postgres"] }
# or: "sqlite", "mysql", "mariadb"
```

Mool also compiles without a backend for memory-only framework modes. Migration
registration and schema metadata remain available, along with compatibility
`DbConf`, `DbError`, `DbPool`, and `backend::{Pool, Database, ...}` types. The
backendless `DbPool` is inert: an empty default configuration is accepted, while
a configured database URL returns a structured capability error. Query builders,
sessions, SQLx access, and selected-dialect schema helpers require one backend.

Common optional features:

```toml
mool = { version = "0.2", features = ["postgres", "migrations"] }
mool = { version = "0.2", features = ["sqlite", "mock"] }
mool = { version = "0.2", features = ["postgres", "time"] }
mool = { version = "0.2", features = ["postgres", "test-support"] }
mool = { version = "0.2", features = ["postgres", "text-search", "fuzzy-search", "vector"] }
```

For SQLx-managed live test databases, declare SQLx directly in the consuming
application's dev dependencies:

```toml
[dev-dependencies]
mool = { version = "0.2", features = ["postgres"] }
sqlx = { version = "0.9.1", default-features = false, features = ["runtime-tokio", "postgres", "macros", "migrate"] }
```

Use `#[sqlx::test]` directly. SQLx's attribute expansion resolves the
consuming crate, so Mool does not forward SQLx test macros.

For a plain Mool-owned isolated database, enable `test-support` instead. It
creates a per-test target from `DbConf` without adding an attribute macro or a
direct SQLx dependency:

```rust
let mut test_db = db::testing::setup(db::DbConf::from_env()?)
    .with_migrations(&registry) // PostgreSQL and SQLite only
    .create()
    .await?;

db::from(&Post::table()).all::<Post>().exec(test_db.pool_mut()).await?;
test_db.teardown().await?;
```

An empty registered migration history skips the migration runner entirely.

`TestDatabase` attempts best-effort cleanup on drop, but
`teardown().await` is the deterministic cleanup path and reports permission or
server failures. Server test credentials must be able to create and drop
databases.

Automatic migrations are supported for PostgreSQL and SQLite. MySQL and MariaDB
are query backends only; Mool does not execute migrations for either backend.
On PostgreSQL and MySQL 8.0.14+, use a lateral projection when choosing a row
requires a per-parent query (for example, the newest child). Use an ordinary
reference for an equality relationship, and explicit prefetch for a collection.

```rust
#[derive(db::Record)]
struct CategoryWithLatestChild {
    #[column(flatten)]
    category: Category,
    #[column(lateral = latest_child)]
    latest_child: Option<Category>,
}

fn latest_child(parent: &db::queries::ModelTable<Category>) -> db::queries::Subquery<Category> {
    use db::prelude::*;
    let child = Category::table();
    db::from(&child)
        .filter(child.parent_id.eq(parent.id.as_nullable()))
        .sort(child.created_at.desc())
        .sort(child.id.desc())
        .slice::<Category>(0, 1)
        .subquery()
}

let rows = db::from(&Category::table())
    .all::<CategoryWithLatestChild>()
    .exec(&mut session)
    .await?;
```

The provider builds SQL, not one application query per parent. A nullable field
keeps unmatched parents; a required field removes them. Multiple matches repeat
result rows, and outer pagination counts those rows, not distinct parents.
A root `.count()` does not select a projection. Correlation is scoped to the
immediate flattened model. Do not combine lateral fields with prefetch or nest
lateral providers. SQLite and MariaDB reject lateral projections during planning.
Do not use `--all-features`: backend features are exclusive.

`mool::prelude::*` is the normal application import. It includes the common
query and model API plus only the extensions supported by the chosen backend.

Search capabilities are independent opt-ins. A full-text definition names
existing text columns; it does not add a model field or generated search
handle:

```rust
#[derive(Debug, Clone, db::Model)]
#[table(full_text(name = "content", columns = ["title", "body"]))]
struct Document {
    #[column(primary_key)]
    id: i64,
    #[column(fuzzy(index = "gist"))]
    title: String,
    body: Option<String>,
    #[column(vector(dimensions = 1536, metric = "cosine", index = "hnsw"))]
    embedding: db::types::Vector,
}

let documents = Document::table();
let query = db::var::<String>().named("query");
let needle = db::var::<db::types::Vector>().named("needle");

let text = db::from(&documents)
    .filter(documents.text_search("content", &query))
    .sort(documents.text_relevance("content", &query).desc());

let fuzzy = documents.title.fuzzy_match(&query, db::val(0.4_f64));
let nearest = db::from(&documents)
    .sort(documents.embedding.cosine_distance(&needle).asc())
    .slice::<Document>(0, 20);
```

A bare `db::types::Vector` field needs no `#[column(vector)]` marker. It maps to
an unconstrained PostgreSQL `vector` column with exact cosine search. Declare
`dimensions = N` only when constraining storage or creating an ANN index;
MariaDB requires that dimension because its physical type is `VECTOR(N)`.

PostgreSQL full-text search, `pg_trgm`, and the `vector` extension use natural PostgreSQL
DDL and operators. MySQL-family full-text search uses multi-column `FULLTEXT`;
MariaDB vector support uses `VECTOR` and `VEC_DISTANCE_*`. SQLite search and
MySQL vectors are rejected at planning/schema validation in this release.
See [AI and search](docs/search.md) for feature gates, extension privileges,
backend evidence, and ANN operational tradeoffs.

## Getting Started

Set the connection URL, then create a Mool pool inside your async application:

```sh
export DATABASE_URL='postgres://app:password@localhost:5432/blog'
```

| URL option | `DbConf` field | Behavior |
| --- | --- | --- |
| `acquire_ms` | `acquire_timeout_ms` | Maximum wait to acquire a connection |
| `idle_ms` | `idle_timeout_ms` | Maximum time an unused connection stays in the pool |
| `lifetime_ms` | `max_lifetime_ms` | Maximum age before SQLx retires a connection |

All three take positive millisecond values. An explicit field wins over a
valid value in the URL. Omission preserves SQLx's default. For example,
`?acquire_ms=5000&idle_ms=300000` sets a five-second acquisition timeout and
a five-minute idle timeout. These options do not limit statement execution.

Define a table-backed model and run a typed query. `DbPool` owns the selected
SQLx pool; every Mool executable accepts it as a `DbSession`.

```rust
use mool as db;
use mool::prelude::*;

#[derive(Debug, Clone, db::Model)]
#[table(name = "posts")]
struct Post {
    #[column(primary_key)]
    id: i64,
    author_id: i64,
    title: String,
    published: bool,
    published_at: chrono::DateTime<chrono::Utc>,
}

async fn published_posts() -> Result<Vec<Post>, db::DbError> {
    let conf = db::DbConf::from_env()?;
    let mut pool = db::DbPool::from_conf(&conf).await?;
    let posts = Post::table();

    db::from(&posts)
        .filter(posts.published.eq(true))
        .sort(posts.id.desc())
        .all::<Post>()
        .exec(&mut pool)
        .await
}
```

Use `DbPool::from_pool(...)` when the application already owns a SQLx pool.
`DbPool::as_sqlx()` and `DbTransaction::as_sqlx()` retain direct access to
SQLx for backend facilities outside Mool's typed query API.

Ordinary SQL-bindable Rust values can be used directly in typed expressions,
such as `posts.author_id.eq(author_id)` or `posts.title.eq("Draft")`.
They become bound parameters, exactly as if passed through `db::val(...)`.
The expression's Rust type must match the value; implicit numeric casts and
automatic JSON serialization are not performed. Explicit `db::val` remains
available when type inference needs help.

For model primary keys, use `posts.pk_eq(post_id)` as a normal filter in reads,
updates, or deletes. Composite keys accept the same ordered tuple returned by
`Model::primary_key()`. The predicate uses the actual table handle, including
any schema or `TablePrefix` binding. This convenience is available for models
whose complete key can be bound using their generated typed columns; JSON,
native-array, and non-addressable keys retain their explicit query paths.
Use `posts.pk_in(ids)` to match multiple complete keys; an empty collection
matches no rows, and composite keys retain their component order.

## Core Workflow

### Models, records, and writes

Use `Model` for a table-backed row. Use `Record` for projections, patches,
joined output, and write payloads.

For one-off writes, use the same typed assignments without a record payload:

```rust
let posts = Post::table();
db::from(&posts)
    .filter(posts.pk_eq(post_id))
    .update_values()
    .set(&posts.published, true)
    .set_if_some(&posts.title, title)
    .exec(session)
    .await?;
```

`insert_values()` is the corresponding record-free insert. `set_if_some`
omits `None`; for nullable columns `Some(None)` explicitly writes SQL NULL.
PostgreSQL and SQLite returning updates and deletes also support
`exec_optional()`, returning `None` for zero rows, the row for one, and
`DbError::MultipleMutationRows` for more. That error does not roll back the
statement; use the caller's transaction when rollback is required.

```rust
#[derive(Debug, Clone, db::Record)]
#[table(name = "posts")]
struct PostPatch {
    title: String,
    published: bool,
}

let posts = Post::table();
let id = db::var::<i64>().named("id");

db::from(&posts)
    .filter(posts.id.eq(&id))
    .bind(&id, 42_i64)
    .update(&PostPatch {
        title: "A clearer title".to_string(),
        published: true,
    })
    .exec(&mut pool)
    .await?;
```

Updates can read from typed tables, CTEs, and subqueries without introducing a
join API. Correlations remain ordinary filters and computed assignments reuse
`set`:

```rust
let users = User::table();

db::from(&posts)
    .filter(posts.user_id.eq(users.id.clone()))
    .update(&PostPatch {
        title: "A clearer title".to_string(),
        published: true,
    })
    .set(&posts.title, users.email.clone())
    .from(&users)
    .exec(&mut pool)
    .await?;
```

PostgreSQL additionally exposes `PostgresDeleteUsingExt::using` for native
single-target `DELETE ... USING`. Portable deletes continue to use typed
`EXISTS` and relation predicates.

The same builder handles `insert`, `insert_many`, `update`, `delete`,
`upsert`, `returning`, `count`, `exists`, `scalar`, and paginated reads.
Plans can be inspected without a database:

```rust
let plan = db::from(&Post::table()).all::<Post>().plan()?;
println!("{}", plan.sql);
```

Model schema inference uses Rust traits, so imported names and type aliases work
without macro-specific path spelling:

| Rust field | PostgreSQL | SQLite | MySQL/MariaDB |
| --- | --- | --- | --- |
| `DateTime<Utc>` / `OffsetDateTime` | `timestamptz` | `text` | `timestamp(6)` |
| `NaiveDateTime` / `PrimitiveDateTime` | `timestamp` | `text` | `datetime(6)` |
| Chrono or `time` date | `date` | `text` | `date` |
| `Uuid` | `uuid` | `blob` | `binary(16)` |
| `serde_json::Value` / `sqlx::types::Json<T>` | `jsonb` | `text` | `json` |
| `Vec<T>` | native array | unsupported | unsupported |
| `Vec<u8>` | `bytea` | `blob` | `blob` |

Native arrays require PostgreSQL-compatible SQLx array metadata. Use
`#[column(json)]` on `Vec<T>` for portable list storage without a direct SQLx
dependency. An explicit
`#[column(type = "...")]` always wins, including when an application prefers
`json` over `jsonb`, textual UUIDs, a domain, or custom temporal precision.

For `#[column(json)]` on `Option<T>`, `None` writes SQL `NULL`, and `Some(value)`
writes a document. `Some(serde_json::Value::Null)` is a JSON literal `null`,
distinct from SQL `NULL`. A document that cannot deserialize to `T` is an
error. For migration-managed rows, see the storage requirements below.

If an older deployment stored JSON `null` to mean absence, audit the affected
columns and migrate those rows deliberately. Mool does not reinterpret or
rewrite existing values. Coordinate the migration with retiring old writers
so they cannot reintroduce the old representation.

### Batch inserts, upserts, and updates

Batch writes accept ordinary `Record` or `Model` slices. Mool derives the
largest statement size allowed by the selected backend; `batch_size()` can
lower that limit, while `single_statement()` rejects input that cannot fit.

```rust
db::from(&posts)
    .insert_many(&new_posts)
    .batch_size(1_000)
    .exec(&mut pool)
    .await?;

db::from(&posts)
    .upsert_many(&new_posts, (&posts.author_id, &posts.title))
    .update_only(&posts.published)
    .exec(&mut pool)
    .await?;

db::from(&posts)
    .update_many(&changed_posts, (&posts.title, &posts.published))
    .exec(&mut pool)
    .await?;
```

PostgreSQL and SQLite provide exact `ignore_conflicts()` and
`ignore_conflicts_on(...)` extensions. MySQL and MariaDB provide the broader
`ignore_errors()`, which renders `INSERT IGNORE`. Returning composes with batch
writes on backends that support it; ignored rows are not returned and return
order is unspecified. Affected-row counts follow backend semantics and may not
equal the input length, especially for MySQL-family upserts.

On PostgreSQL and SQLite, `.update_if(...)` adds a typed guard to the conflict
update. For example, to keep the latest revision:

```rust
db::from(&reports)
    .upsert_many(&incoming, &reports.id)
    .update_if(reports.revision.lt(db::excluded(&reports.revision)))
    .exec(&mut pool)
    .await?;
```

`db::excluded(&column)` refers to the candidate row and is valid only in this
guard. New rows still insert. A false or null predicate skips the conflicting
row, which is not returned or counted as updated. Guards combine with `AND`
and compose with `update_only()` and PostgreSQL `using_unnest()`. PostgreSQL
can still lock a conflicting row even when the guard skips its update.
Guards can use a typed subquery with its own bindings. They cannot reference
an undeclared CTE. Guard and returning parameters count toward the statement
limit. For `UNNEST`, reducing the row count cannot reduce the number of array
or guard parameters, so an oversized statement fails during planning.

Use `.plans()` to inspect every generated statement and its input row range.
Each planned batch is one session call. Multiple batches are not implicitly
transactional, so wrap execution in an explicit transaction when all rows must
commit or roll back together.

PostgreSQL can transpose derived records into typed arrays and bind one
parameter per writable column:

```rust
use mool::backend::PostgresUnnestExt;

let inserted = db::from(&posts)
    .returning::<Post>()
    .insert_many(&new_posts)
    .using_unnest()
    .exec(&mut pool)
    .await?;
```

`using_unnest()` is explicit, works with inserts and upserts, and supports
normal models, purpose-built records, nullable values, UUIDs, temporal values,
JSON, and `SqlEnum` fields when their PostgreSQL array representation exists.

### Filters, sorting, and pages

`Filterable` turns request-shaped structs into typed predicates. Empty optional
values are omitted, so one filter type can serve many search forms.

```rust
#[derive(Debug, Clone, db::Filterable)]
#[filter(model = Post)]
struct PostFilter {
    #[filter(op = "eq")]
    published: Option<bool>,
    #[filter(op = "in", column = "id")]
    ids: Vec<i64>,
}

let rows = db::from(&Post::table())
    .filter_with(&filter)
    .all::<Post>()
    .exec(&mut pool)
    .await?;
```

Applications own their request vocabulary while Mool keeps the generated SQL
typed. `Sortable` and `Pageable` follow the same builder-transform shape as
`Filterable`:

```rust
#[derive(db::SortKey)]
#[sort(model = Post, max_terms = 2)]
enum PostSort {
    Title,
    #[sort(name = "newest", by = published_at)]
    Newest,
}

let sort = db::Sort::<PostSort>::parse("-newest,title")?;
let query = db::from(&Post::table()).sort_with(&sort);
```

`Sort` accepts one comma-separated request value. A leading `-` makes a key
descending, request order is preserved, and unknown, duplicate, malformed, or
over-limit keys are rejected. `Sort<K>` deserializes as a scalar, so an
endpoint-owned DTO can use `Option<Sort<PostSort>>` alongside filters and
pagination. `#[sort(model = ...)]` is required because only models own query
sources; records remain row/projection shapes and cannot be used in `FROM`.
The default cap is one term; set `max_terms` explicitly for multi-key sorting.

```rust
enum PostOrdering {
    Newest,
    Title,
    Random,
}

impl db::Sortable for PostOrdering {
    type Model = Post;

    fn apply_sort(
        &self,
        sort: db::SortBuilder<Post>,
    ) -> db::SortBuilder<Post> {
        let order = match self {
            Self::Newest => sort.published_at.desc(),
            Self::Title => sort.title.asc(),
            Self::Random => db::random_order(),
        };
        sort.sort(order)
    }
}

struct BrowserPagination {
    page: db::PageParams,
}

impl db::Pageable for BrowserPagination {
    fn apply_page(
        &self,
        page: db::PaginationBuilder,
    ) -> db::PaginationBuilder {
        self.page.resolve(25, 100).apply_page(page)
    }
}

let query = db::from(&Post::table())
    .filter_with(&filter)
    .sort_with(&ordering);
let page = query.page_with::<Post>(&pagination, &mut pool).await?;
```

Use `.sort(column.asc())` for direct ordering and
`.page::<Post>(Pagination::new(page, per_page), session)` for concrete bounds.
`PageParams` accepts optional `page` and `per_page` request values and
`.resolve(default_per_page, max_per_page)` returns a `Pagination`. Endpoint
policies remain caller-owned. The request, builder, bounds and result types
are available without a database backend; page terminals reject invalid
offsets and limits before executing SQL.
Use `BoundedPage<25, 100, 1_000_000>` as a flattened request field when an
endpoint must reject invalid page sizes and offsets rather than clamp them.
It implements `Pageable` directly. `Option<F>` and `Option<S>` implement
`Filterable` and `Sortable` respectively when the inner type does; `None`
contributes nothing to the query.
`random_order()` uses each backend's trusted random function and can be costly
for large result sets.

Models can declare references, and records can flatten joined rows. Mool also
supports back-reference and many-to-many predicates, relation aggregates, and
two-query prefetch when that is more efficient than a join.

### Subqueries, CTEs, and SQL functions

Derived sources remain typed. Build a query, turn it into a `subquery_as(...)`
or `cte_as(...)`, and use its output handles in the parent query. The expression
API covers comparisons, boolean logic, `IN`, null checks, `CASE`, casts,
common functions, aggregates, windows, and backend-specific capabilities.

Use `.recursive_cte(step)` to walk a hierarchy in one read query. The step
receives the previous rows as a typed source. A reference on the step's
projection can select the next rows, as in this category tree.

```rust
#[derive(Debug, Clone, db::Model)]
#[table(name = "categories")]
struct Category {
    id: i64,
    parent_id: Option<i64>,
    name: String,
}

#[derive(Debug, db::Record)]
struct TreeRow {
    #[column(flatten)]
    category: Category,
    depth: i32,
}

#[derive(Debug, db::Record)]
struct ChildStep {
    #[column(reference(on(from = "id", to = "parent_id")))]
    child: Category,
    depth: i32,
}

let categories = Category::table();
let row = db::out::<TreeRow>();
let step = db::out::<ChildStep>();
let tree = db::from(&categories)
    .filter(categories.id.eq(db::val(root_id)))
    .all::<TreeRow>()
    .set(&row.depth, db::val(0_i32))
    .recursive_cte(|previous| {
        let depth = previous.cols().depth;
        db::from(previous)
            .filter(depth.lt(db::val(max_depth)))
            .all::<ChildStep>()
            .set(&step.depth, depth.plus(db::val(1_i32)))
    });
let rows = db::from(&tree)
    .with(&tree)
    .sort(tree.cols().depth.asc())
    .all::<TreeRow>()
    .exec(&mut session)
    .await?;
```

Use `.recursive_cte_as("category_tree", step)` for a specific name. Both
branches must emit the same ordered SQL columns with compatible types. The
database combines them using `UNION ALL`, so add a step predicate when the
walk needs a bound. MySQL and MariaDB can infer column types and widths from
the seed, so cast seed expressions where needed with the database's supported
cast types. Recursive CTEs are available for read queries on PostgreSQL,
SQLite, MySQL, and MariaDB.

Composition itself is infallible. Invalid names, source ownership, unsupported
combinations, and missing bindings surface from `.plan()`, `.plans()`, or
`.exec()`, so queries can be assembled and passed between application layers
without intermediate error plumbing.

Unsupported dialect features are absent at compile time rather than accepted
and rejected later. For example, PostgreSQL-only helpers such as `ILIKE`,
arrays, `DISTINCT ON`, and `RETURNING` are exposed only in PostgreSQL builds.

### Dates, times, and intervals

Datetime helpers are typed expressions, so they compose with filters,
projections, grouping, ordering, CTEs, and updates. Portable operations use UTC
and accept Chrono, optional `time` types, and standard or Tokio durations:

```rust
let recent = db::from(&posts)
    .filter(posts.published_at.lte(
        db::funcs::datetime::now::<chrono::DateTime<chrono::Utc>>(),
    ))
    .filter(
        db::funcs::datetime::extract_year(posts.published_at.clone())
            .eq(db::val(2026)),
    )
    .sort(db::funcs::datetime::trunc_day(posts.published_at.clone()).desc());

let expires_at = db::funcs::datetime::add(
    posts.published_at.clone(),
    tokio::time::Duration::from_secs(300),
);
```

Fixed-duration arithmetic requires exactly representable millisecond values;
lossy or overflowing durations fail during planning. `now()` means database
statement time on every backend. Calendar months,
time-zone conversion, native intervals, and formatting live in the selected
backend module, such as `funcs::postgres::datetime` or
`funcs::sqlite::datetime`. Mool-created PostgreSQL and MySQL-family pools use
UTC sessions; externally managed pools must be configured equivalently.

When time must be sampled after a row-lock wait, run the locking read with
`.for_update()` inside an explicit transaction, then evaluate `now()` in a
subsequent statement in that same transaction. This works with PostgreSQL,
MySQL, and MariaDB. A clock expression inside the waiting statement does not
guarantee post-lock evaluation. Capture and bind one database timestamp if
several expressions need exactly the same instant. SQLite has no row-level
`FOR UPDATE`, so this recipe does not apply there.

### Transactions and raw SQL

Transactions use the same explicit lifecycle as SQLx:

```rust
let mut transaction = pool.begin().await?;

db::from(&Post::table())
    .insert(&PostPatch {
        title: "Created in a transaction".to_string(),
        published: false,
    })
    .exec(&mut transaction)
    .await?;

transaction.commit().await?;
```

`DbTransaction::as_sqlx()` gives access to the underlying SQLx transaction
when an operation falls outside Mool's builder. Raw SQL is always available:

```rust
let count = db::query("SELECT COUNT(*) FROM posts WHERE author_id = :author_id")
    .bind("author_id", 42_i64)
    .scalar::<i64>(&mut pool)
    .await?;
```

Named raw binds are checked for missing, unused, and duplicate names before a
statement reaches SQLx.

## SQL Enums

`SqlEnum` maps fieldless Rust enums to database values and works directly with
SQLx binds, model fields, filters, and expressions.

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, db::SqlEnum)]
#[sql_enum(rename_all = "snake_case")]
enum PostStatus {
    Draft,
    InReview,
    Published,
}

#[derive(Debug, Clone, db::Model)]
#[table(name = "posts")]
struct PostWithStatus {
    #[column(primary_key)]
    id: i64,
    #[column(sql_enum)]
    status: PostStatus,
}
```

Text labels are portable and the default. Explicit integer codes are available
for compact, stable storage. PostgreSQL native enums are schema-aware; MySQL
native `ENUM` columns are represented in schema metadata.

## Generate Migrations from Your Schema

Models provide schema metadata, including keys, references, checks, indexes,
and enum-backed columns. Build the desired schema directly from Rust models:

```rust
let schema = db::schema()
    .model::<PostWithStatus>()
    .build()?;
```

Reusable application stores can bind their models to independent physical
tables with a compile-time prefix. Prefixes are exact fragments, so the
separator is part of the declaration. `NoPrefix` provides an identity default.

```rust
use std::marker::PhantomData;

struct Shop;

impl db::TablePrefix for Shop {
    const PREFIX: &'static str = "shop_";
}

struct Store<P: db::TablePrefix = db::NoPrefix>(PhantomData<P>);

impl<P: db::TablePrefix> Store<P> {
    fn products() {
        let products = P::table::<Product>();
        let _query = db::from(&products).all::<Product>();
    }

    fn schema() -> db::SchemaBuilder {
        db::schema().model_with::<P, Product>()
    }
}
```

Only roots and schema models explicitly resolved through `P` are prefixed.
Generated joins, relation predicates, prefetches, through tables, and foreign
key targets retain their declared model metadata. Applications should not use
relation-driven queries between independently prefixed tables.

Small deterministic configuration or reference sets can be migration-managed
from purpose-built records. Add `ManagedRecord` to opt into Serde-backed
migration values without imposing serialization requirements on ordinary query
records. The complete declared set is owned: changing a row generates an update
and removing one generates a reviewed delete migration.

`ManagedRecord::managed_values()` returns a map of physical column names to
`db::ManagedValue` (Gaman's native value). For manual implementations, use
`ManagedValue::from(value)` for legacy Serde values, including SQL NULL, and
`ManagedValue::json_null()` for a top-level JSON null document. Use
`as_legacy()` to inspect a legacy value. A typed document has no legacy value.

On a JSON-annotated seed field, the derive distinguishes `None`, `Some(json!(null))`,
and `Some(json!("null"))`. Managed JSON null requires a non-key PostgreSQL
`json`/`jsonb` column or an explicitly declared SQLite `#[column(type = "json")]`
column. SQLite's inferred `TEXT` storage does not signal JSON intent to Gaman.
MySQL and MariaDB do not support Gaman's typed managed JSON documents.
These migration restrictions do not apply to ordinary query writes.

```rust
#[derive(db::Model)]
#[table(name = "app_settings")]
struct AppSetting {
    #[column(primary_key)]
    key: String,
    value: serde_json::Value,
}

#[derive(db::Record, db::ManagedRecord)]
struct AppSettingSeed {
    key: String,
    value: serde_json::Value,
}

let schema = db::schema()
    .model::<AppSetting>()
    .managed_rows::<AppSetting>([AppSettingSeed {
        key: "mail.reply_to".into(),
        value: serde_json::json!("support@example.com"),
    }])
    .build()?;
```

The same builder can extend modeled tables with verified unmanaged clauses,
and register opaque `CREATE` declarations while keeping validation at the
terminal `build()` call.

```rust
let schema = db::schema()
    .model::<PostWithStatus>()
    .extend_table("posts", |table| table.unmanaged_prefix("UNLOGGED"))
    .opaque("CREATE INDEX posts_live_idx ON posts (id) WHERE published")
    .build()?;
```

Dialect-specific parent-table syntax uses the same extension point. For
example, PostgreSQL `PARTITION BY RANGE (purge_at)` belongs in an unmanaged
table suffix:

```rust
let schema = db::schema()
    .model::<CrawlerUrl>()
    .extend_table("crawler_url", |table| {
        table.unmanaged_suffix("PARTITION BY RANGE (purge_at)")
    })
    .build()?;
```

Rolling child partitions are operational objects and are not modeled or
generated by Mool migrations. Converting an existing plain table requires an
explicit reviewed raw migration.

That Rust-derived schema can be combined with authored schema SQL. The migration
workflow compares desired schema state with the committed migration history,
then generates a deterministic migration for review. Hand-authored SQL remains
available for changes that need it.

With the `migrations` feature, Mool embeds committed migration YAML files and
registers migration history with the application:

```rust
static MIGRATIONS: db::migrations::EmbeddedMigrations =
    db::migrations::embed_migrations!("migrations");
```

Register the resulting desired schema and embedded history with
`MigrationRegistry` at the application boundary. The generated migration is a
normal reviewed file, not an opaque runtime schema change.

Frameworks can own command handling without importing Gaman. Build one runner
from the registry, serialize commands through an async mutex, and construct the
public Mool command protocol directly:

```rust
use std::sync::Arc;
use tokio::sync::Mutex;
use mool as db;
use db::migrations::engine::{
    ApplyCommand, MigrationCommand, NativeRunnerFactory,
};

let runner = NativeRunnerFactory::from_store(config, Arc::new(registry)).build();
let runner = Arc::new(Mutex::new(runner));

let result = runner
    .lock()
    .await
    .run_command(&MigrationCommand::Apply(ApplyCommand::Plan))
    .await?;
```

For migration generation, construct `MigrationCommand::Make(...)` with
`registry.schema_for(None)?`. A non-interactive host should return structured
clarifications from `MigrationCommandError::NeedsInput` and resubmit the command
with decisions rather than prompting internally.

Framework command handlers can use
`db::migrations::engine::EntityFilter::parse("[kind:]glob")` to pass repeated
CLI migration filters to Gaman's `MakeCommand::Generate` protocol. Mool does
not add a schema or query filtering API for migration selection.

## Testing

Mool supports database-free testing through planned SQL and `MockDbSession`.
The mock records ordered statements and can return planned query responses, so
unit tests can assert application behavior without booting a database.

```rust
let posts = Post::table();
let plan = db::from(&posts)
    .filter(posts.published.eq(db::val(true)))
    .all::<Post>()
    .plan()?;

assert!(plan.sql.contains("WHERE"));
```

The project maintains offline SQL golden tests across supported dialects,
macro compile-contract tests, SQLx compatibility checks, and database-free
examples. The support and compatibility matrix is in
[SUPPORT.md](SUPPORT.md). Run the local confidence suite with:

```sh
scripts/confidence-check.sh
```

For live backend validation, use `scripts/integration-tests.sh <backend> all`.
The live suite also verifies `db::testing::setup(...)` across every query
backend and applies registry migrations on PostgreSQL and SQLite.

## What Mool Provides

| Area | Capability |
| --- | --- |
| Mapping | Models, records, row scanning, typed table and column handles |
| Queries | Selects, batch insert/upsert/update, conflict handling, returning, variables, subqueries, CTEs, functions, aggregates, windows |
| Application queries | Typed filters, relations, backrefs, many-to-many predicates, prefetch, pagination |
| Database access | SQLx pools and transactions, raw SQL, prepared bind metadata, mock sessions |
| Schema | Keys, references, constraints, indexes, custom types, `SqlEnum` metadata |
| Migrations | Desired schema from Rust models and schema SQL, deterministic generated migrations, embedded migration registration |

Mool keeps SQL explicit while removing the repetitive parts of building and
maintaining typed database code.
