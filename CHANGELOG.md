# Changelog

All notable Mool changes are recorded here. The project follows Keep a
Changelog structure and Rust semantic-versioning conventions.

## Unreleased

- Add backend-independent `BoundedPage` for strict request pagination.
- Support record-free `insert_values` and `update_values`, conditional
  `set_if_some`, and cardinality-aware returning `exec_optional`.
- Compose optional filters and sorts directly and match complete primary-key
  collections with `pk_in`.
- Accept SQL-bindable Rust values directly in typed expressions, preserving
  the parameter binding and type checks of `db::val`.
- Add `ModelTable::pk_eq` for complete scalar and composite primary-key
  predicates, using the physical columns of the bound table handle.
- Unify numbered pagination across backendless and database builds.
  `PageParams::resolve` applies caller-owned defaults and bounds.
  `Pagination` and its builder use `page` and `per_page`; `page` and
  `page_with` require only the row type as an explicit generic.
  Pagination failures carry a backend-independent `PaginationError`.

## 0.2.17

### Added

- PostgreSQL and SQLite conditional upserts with `.update_if(...)` and typed
  `db::excluded(&column)`. Repeated guards combine with `AND`.
- Configure pool acquisition, idle time and connection lifetime with
  `acquire_ms`, `idle_ms` and `lifetime_ms` in database URLs.

### Changed

- Breaking: `ManagedRecord::managed_values()` now returns
  `BTreeMap<String, ManagedValue>` using Gaman 0.3.40. JSON-annotated seeds
  distinguish SQL NULL, JSON null, and the JSON string `"null"`.
- Breaking: exhaustive `DbConf` literals must include `acquire_timeout_ms`,
  `idle_timeout_ms` and `max_lifetime_ms`. Omit them in serialized configs
  or use `None` to retain the pool defaults.
- Nullable JSON fields now store `None` as SQL NULL. Existing JSON null
  documents are not migrated. Audit legacy values before upgrading.

### Fixed

- Validate conditional upsert guard ownership, CTE references, nested bindings,
  and the full PostgreSQL `UNNEST` parameter budget before execution.

## 0.2.16

### Added

- Projection-owned lateral joins on PostgreSQL and MySQL 8.0.14 or later.
- Typed recursive CTEs for reads on PostgreSQL, SQLite, MySQL, and MariaDB.

### Security

- Require `url` 2.5.9 or later to address RUSTSEC-2026-0592.

## 0.2.15

### Changed

- Upgrade to Gaman 0.3.39 and SQLx 0.9.1; this patch explicitly raises the
  minimum supported Rust version to 1.94. Consumers using SQLx directly must
  use the 0.9 line.
- Consolidate CI backend, migration, and compiler contracts; retain live
  database tests and security audits, and run sanitizer fuzzing with nightly Rust.

## Previous changes

### Changed

- Register advanced search indexes as top-level Gaman opaque declarations while
  keeping model tables limited to modeled columns, constraints, and indexes.
- Rename the multi-row write terminals from `batch_insert`, `batch_upsert`,
  and `batch_update` to `insert_many`, `upsert_many`, and `update_many`.
  `batch_size()` remains the statement-chunking control.
- Require exactly one compile-time backend: PostgreSQL, SQLite, MySQL, or MariaDB.
- Select one renderer and expose backend capabilities through `mool::prelude`.
- Remove public runtime query dialect selection from planning and statements.
- Rename `DBSession` to `DbSession` and add explicit transaction completion.
- Move schema and migration APIs under `mool::schema` and `mool::migrations`.
- Expose SQLx and Gaman only through their namespaced interoperability modules.
- Define `funcs::now()` as statement time on every backend. PostgreSQL callers
  requiring transaction-start time can use
  `funcs::postgres::datetime::transaction_timestamp()`.
- Make CTE and subquery composition infallible; validation now occurs only at
  planning or execution boundaries.
- Qualify root columns with physical source names and omit redundant table
  aliases.
- Split record write metadata into insertable and updateable columns, excluding
  model primary keys from update payloads.
- Replace ambiguous arithmetic helpers with `plus`, `minus`, `times`, and
  `divide_by`; standard Rust arithmetic operators remain supported.
- Replace `Statement::from_str` with the explicit `Statement::raw` constructor.
- Remove callback-based `insert_using`, `update_using`, and `DbPool::transaction`
  APIs. Record-backed `.set(...)` overrides and explicit transactions remain.
- Replace macro token-name matching for temporal and PostgreSQL array columns
  with trait-based Chrono, `time`, UUID, JSON, and SQLx array inference.
- Replace `.order_by(...)` with `.sort(...)` and replace positional pagination
  with `.page(Pagination { page_num, page_size }, session)`.

### Added

- Feature-gated named full-text search, PostgreSQL trigram fuzzy matching, and
  dynamically sized vector similarity with type-inferred table metadata,
  optional dimension/index configuration, ordinary typed expressions, natural
  dialect indexes, and structured planning failures.
- PostgreSQL `pg_trgm` and `vector` extension registration with dependency-safe
  schema ordering, plus MySQL-family `FULLTEXT` and MariaDB vector DDL metadata.
- Distinct MariaDB rendering and capability exports.
- Structured database errors with operation context and SQLx sources.
- Savepoint-backed nested transactions.
- Composite-key relation prefetch, batch chunking, row locking, casts, and typed predicates.
- Four-backend compile tests, exact SQL tests, and live CRUD/transaction suites.
- Dialect-neutral batch insert, selective upsert, and primary-key batch update
  with automatic parameter-limit sizing, explicit `BatchPlan` inspection, and
  returning support where available.
- PostgreSQL `UNNEST` inserts and upserts generated from ordinary derived
  records, including PostgreSQL array metadata for `SqlEnum` values.
- Exact conflict ignoring for PostgreSQL and SQLite, plus explicit MySQL-family
  `INSERT IGNORE` support.
- Typed portable datetime extraction, truncation, UTC current values, fixed
  duration arithmetic, backend-specific temporal functions, and optional
  `time` crate integration without replacement temporal value types.
- Alias-safe UUID and JSON model schema inference, including typed
  `sqlx::types::Json<T>` values and SQLx-compatible PostgreSQL arrays.
- Record-backed managed rows for migration-owned configuration and reference
  data, including complete-set insert, update, and reviewed delete planning.
- Application-implemented `Sortable` and `Pageable` traits, plus typed
  `sort_with(...)`, `page_with(...)`, and dialect-aware `random_order()`.

### Compatibility Notes

- An oversized batch operation may now resolve to multiple inspectable
  statements. `.plan()` returns `MultipleStatementsRequired`; use `.plans()`
  to inspect row ranges or `.single_statement()` to require one statement.
- Multi-statement batch execution is not implicitly wrapped in a transaction.

### Fixed

- Multibyte named-placeholder parsing and deterministic empty-list predicates.
- Preservation of SQLx URL transport options while consuming Mool pool options.
- Grouped count/exists semantics, ordered scalar limits, checked pagination
  offsets, CTE source identity, relation-prefetch chunking, and raw duplicate
  bind detection.
