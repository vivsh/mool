#![cfg(any(
    feature = "postgres",
    feature = "sqlite",
    feature = "mysql",
    feature = "mariadb"
))]

use mool as db;
use mool::sqlx::types::Uuid;
use mool::{DbSession, Model, TablePrefix};

#[derive(Debug, Clone, db::Model)]
#[table(name = "value_posts")]
struct Post {
    #[column(primary_key, name = "post_id")]
    id: i64,
    title: String,
    published: bool,
    visits: i64,
    rating: Option<i64>,
}

#[derive(Debug, Clone, db::Record)]
struct PostPatch {
    published: bool,
}

#[derive(db::Filterable)]
#[filter(model = Post)]
struct PostFilter {
    #[filter(op = "eq")]
    published: Option<bool>,
}

#[derive(db::SortKey)]
#[sort(model = Post, max_terms = 2)]
enum PostSort {
    Title,
    Visits,
}

#[derive(Debug, Clone, db::Model)]
#[table(name = "value_memberships", primary_key(columns = ["account_key", "tenant_id"]))]
struct Membership {
    tenant_id: i64,
    #[column(name = "account_key")]
    account: String,
    role: String,
}

#[derive(Debug, Clone, db::Record)]
struct MembershipPatch {
    role: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, db::SqlEnum)]
#[sql_enum(rename_all = "snake_case")]
enum KeyKind {
    User,
    Group,
}

#[derive(Debug, Clone, db::Model)]
#[table(primary_key(columns = ["kind", "id"]))]
struct EnumKey {
    #[column(sql_enum)]
    kind: KeyKind,
    id: Uuid,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct DecodeOnly(i64);

impl db::sqlx::Type<db::backend::Database> for DecodeOnly {
    fn type_info() -> <db::backend::Database as db::sqlx::Database>::TypeInfo {
        <i64 as db::sqlx::Type<db::backend::Database>>::type_info()
    }
}

impl<'r> db::sqlx::Decode<'r, db::backend::Database> for DecodeOnly {
    fn decode(
        value: <db::backend::Database as db::sqlx::Database>::ValueRef<'r>,
    ) -> Result<Self, db::sqlx::error::BoxDynError> {
        <i64 as db::sqlx::Decode<'r, db::backend::Database>>::decode(value).map(Self)
    }
}

#[derive(Debug, Clone, db::Model)]
struct ReadOnlyKey {
    #[column(primary_key, read_only, r#type = "bigint")]
    id: DecodeOnly,
}

#[cfg(feature = "postgres")]
#[derive(Debug, Clone, db::Model)]
#[table(name = "value_schema_keys", schema = "inventory")]
struct SchemaKey {
    #[column(primary_key, name = "key_id")]
    id: i64,
}

struct Shop;

impl TablePrefix for Shop {
    const PREFIX: &'static str = "shop_";
}

fn assert_same_plan(actual: &db::QueryPlan, explicit: &db::QueryPlan) {
    assert_eq!(actual.sql, explicit.sql);
    assert_eq!(actual.total_bind_count, explicit.total_bind_count);
    assert_eq!(actual.dynamic_bind_count, explicit.dynamic_bind_count);
    assert_eq!(actual.prebound_count, explicit.prebound_count);
    assert_eq!(actual.params.len(), explicit.params.len());
    for (actual, explicit) in actual.params.values().zip(explicit.params.values()) {
        assert_eq!(actual.position, explicit.position);
        assert_eq!(actual.occurrences, explicit.occurrences);
        assert_eq!(actual.rust_type, explicit.rust_type);
        assert_eq!(actual.source, explicit.source);
    }
}

/// Verifies implicit values use exactly the same parameters as explicit values.
#[test]
fn implicit_values_preserve_binding_semantics() {
    let posts = Post::table();
    let title = "'; DROP TABLE value_posts; --";
    let actual = {
        let owned = title.to_owned();
        db::from(&posts)
            .filter(posts.id.eq(42))
            .filter(posts.published.eq(true))
            .filter(posts.title.eq(&owned))
            .filter(posts.rating.eq(Some(3)))
            .filter(posts.id.between(1, 2))
            .scalar(posts.visits.plus(1))
    };
    let actual = actual.plan().unwrap();
    let explicit = db::from(&posts)
        .filter(posts.id.eq(db::val(42_i64)))
        .filter(posts.published.eq(db::val(true)))
        .filter(posts.title.eq(db::val(title.to_owned())))
        .filter(posts.rating.eq(db::val(Some(3_i64))))
        .filter(posts.id.between(db::val(1_i64), db::val(2_i64)))
        .scalar(posts.visits.plus(db::val(1_i64)))
        .plan()
        .unwrap();
    assert_same_plan(&actual, &explicit);
    assert_eq!(actual.total_bind_count, 7);
    assert!(!actual.sql.contains(title));
}

/// Verifies assignment and filter parameters retain their textual SQL order.
#[test]
fn implicit_assignments_and_primary_key_match_explicit_plan() {
    let posts = Post::table();
    let patch = PostPatch { published: true };
    let actual = db::from(&posts)
        .filter(posts.pk_eq(42))
        .update(&patch)
        .set(&posts.title, "new title")
        .set(&posts.visits, posts.visits.plus(1))
        .plan()
        .unwrap();
    let explicit = db::from(&posts)
        .filter(posts.id.eq(db::val(42_i64)))
        .update(&patch)
        .set(&posts.title, db::val("new title".to_owned()))
        .set(&posts.visits, posts.visits.plus(db::val(1_i64)))
        .plan()
        .unwrap();
    assert_same_plan(&actual, &explicit);
    assert_eq!(actual.total_bind_count, 4);
}

/// Verifies composite-key order, physical column names, and prefixed ownership.
#[test]
fn composite_key_uses_the_bound_table_and_declared_key_order() {
    let memberships = Shop::table::<Membership>();
    let row = Membership {
        tenant_id: 17,
        account: "alice".into(),
        role: "reader".into(),
    };
    let key = row.primary_key();
    assert_eq!(key, ("alice".to_owned(), 17));
    let actual = db::from(&memberships)
        .filter(memberships.pk_eq(key))
        .one::<Membership>()
        .plan()
        .unwrap();
    let explicit = db::from(&memberships)
        .filter(
            memberships
                .account
                .eq("alice")
                .and(memberships.tenant_id.eq(17)),
        )
        .one::<Membership>()
        .plan()
        .unwrap();
    assert_same_plan(&actual, &explicit);
    assert!(actual.sql.contains("shop_value_memberships.account_key ="));
    assert_eq!(actual.total_bind_count, 2);
    assert_eq!(
        actual
            .params
            .values()
            .map(|p| p.rust_type)
            .collect::<Vec<_>>(),
        vec![Some(std::any::type_name::<String>()), Some("i64")]
    );
    let unprefixed = Membership::table();
    assert!(
        db::from(&unprefixed)
            .filter(memberships.pk_eq(row.primary_key()))
            .delete()
            .plan()
            .is_err()
    );
}

/// Verifies the generated capability is usable by generic model code.
#[test]
fn generic_primary_key_predicate_matches_explicit_columns() {
    use db::queries::__private::HasPrimaryKeyPredicate;

    fn by_key<M: HasPrimaryKeyPredicate>(key: M::PrimaryKey) -> db::QueryPlan {
        let table = M::table();
        db::from(&table)
            .filter(table.pk_eq(key))
            .delete()
            .plan()
            .unwrap()
    }

    let actual = by_key::<Post>(42);
    let posts = Post::table();
    let explicit = db::from(&posts)
        .filter(posts.id.eq(db::val(42_i64)))
        .delete()
        .plan()
        .unwrap();
    assert_same_plan(&actual, &explicit);
}

/// Verifies key predicates preserve schema, prefix, and physical column names.
#[cfg(feature = "postgres")]
#[test]
fn primary_key_preserves_schema_qualified_source() {
    let table = Shop::table::<SchemaKey>();
    let actual = db::from(&table)
        .filter(table.pk_eq(7))
        .one::<SchemaKey>()
        .plan()
        .unwrap();
    let explicit = db::from(&table)
        .filter(table.id.eq(db::val(7_i64)))
        .one::<SchemaKey>()
        .plan()
        .unwrap();
    assert_same_plan(&actual, &explicit);
    assert!(actual.sql.contains("inventory.shop_value_schema_keys"));
    assert!(actual.sql.contains("key_id ="));
}

/// Verifies SQL enums and UUIDs retain their exact typed binding contract.
#[test]
fn enum_and_uuid_primary_key_match_explicit_plan() {
    let table = EnumKey::table();
    let id = Uuid::nil();
    let actual = db::from(&table)
        .filter(table.pk_eq((KeyKind::User, id)))
        .one::<EnumKey>()
        .plan()
        .unwrap();
    let explicit = db::from(&table)
        .filter(
            table
                .kind
                .eq(db::val(KeyKind::User))
                .and(table.id.eq(db::val(id))),
        )
        .one::<EnumKey>()
        .plan()
        .unwrap();
    assert_same_plan(&actual, &explicit);
}

/// Verifies that a decode-only key still supports Model without requiring Encode.
#[test]
fn read_only_key_does_not_gain_binding_requirements() {
    let row = ReadOnlyKey { id: DecodeOnly(1) };
    assert_eq!(row.primary_key(), DecodeOnly(1));
    let table = ReadOnlyKey::table();
    db::from(&table).all::<ReadOnlyKey>().plan().unwrap();
}

/// Verifies generic SQL functions infer bindable values and existing expressions.
#[test]
fn generic_functions_accept_implicit_values() {
    let posts = Post::table();
    let actual = db::from(&posts)
        .scalar(db::funcs::sum(1_i64))
        .plan()
        .unwrap();
    let explicit = db::from(&posts)
        .scalar(db::funcs::sum(db::val(1_i64)))
        .plan()
        .unwrap();
    assert_same_plan(&actual, &explicit);
    db::from(&posts)
        .scalar(db::funcs::count(&posts.id))
        .plan()
        .unwrap();
}

/// Verifies caller-defined expression conversions still compose with implicit values.
#[test]
fn custom_expression_conversion_remains_available() {
    struct CustomValue(i64);

    impl db::queries::IntoExpr<i64> for CustomValue {
        fn into_expr(self) -> db::Expr<i64> {
            db::val(self.0)
        }
    }

    let posts = Post::table();
    let actual = db::from(&posts)
        .filter(posts.id.eq(CustomValue(7)))
        .one::<Post>()
        .plan()
        .unwrap();
    let explicit = db::from(&posts)
        .filter(posts.id.eq(7))
        .one::<Post>()
        .plan()
        .unwrap();
    assert_same_plan(&actual, &explicit);
}

/// Verifies record-free assignments preserve binding order and conditional null semantics.
#[test]
fn record_free_writes_match_explicit_assignments() {
    let posts = Post::table();
    let actual = db::from(&posts)
        .insert_values()
        .set(&posts.id, 7)
        .set_if_some(&posts.title, Some("draft"))
        .set_if_some(&posts.published, None::<bool>)
        .set_if_some(&posts.rating, Some(None::<i64>))
        .plan()
        .unwrap();
    let explicit = db::from(&posts)
        .insert_values()
        .set(&posts.id, db::val(7_i64))
        .set(&posts.title, db::val("draft".to_owned()))
        .set(&posts.rating, db::val(None::<i64>))
        .plan()
        .unwrap();
    assert_same_plan(&actual, &explicit);
    assert_eq!(actual.prebound_count, 0);
    assert_eq!(actual.total_bind_count, 3);
    let actual = db::from(&posts)
        .filter(posts.pk_eq(7))
        .update_values()
        .set_if_some(&posts.title, None::<String>)
        .set_if_some(&posts.rating, Some(None::<i64>))
        .set(&posts.visits, posts.visits.plus(2))
        .plan()
        .unwrap();
    let explicit = db::from(&posts)
        .filter(posts.pk_eq(7))
        .update_values()
        .set(&posts.rating, db::val(None::<i64>))
        .set(&posts.visits, posts.visits.plus(2))
        .plan()
        .unwrap();
    assert_same_plan(&actual, &explicit);
    assert_eq!(actual.total_bind_count, 3);
    assert_same_plan(
        &db::from(&posts)
            .insert(&PostPatch { published: true })
            .set_if_some(&posts.title, None::<String>)
            .plan()
            .unwrap(),
        &db::from(&posts)
            .insert(&PostPatch { published: true })
            .plan()
            .unwrap(),
    );
    assert_same_plan(
        &db::from(&posts)
            .filter(posts.pk_eq(7))
            .update(&PostPatch { published: true })
            .set_if_some(&posts.title, Some("new"))
            .plan()
            .unwrap(),
        &db::from(&posts)
            .filter(posts.pk_eq(7))
            .update(&PostPatch { published: true })
            .set(&posts.title, "new")
            .plan()
            .unwrap(),
    );
}

/// Empty writes, foreign targets, duplicates and unfiltered mutations remain invalid.
#[test]
fn record_free_writes_preserve_validation() {
    let posts = Post::table();
    let other = Shop::table::<Post>();
    assert!(db::from(&posts).insert_values().plan().is_err());
    assert!(
        db::from(&posts)
            .filter(posts.pk_eq(1))
            .update_values()
            .set_if_some(&posts.title, None::<String>)
            .plan()
            .is_err()
    );
    assert!(
        db::from(&posts)
            .update_values()
            .set(&posts.title, "oops")
            .plan()
            .is_err()
    );
    assert!(
        db::from(&posts)
            .insert_values()
            .set(&other.title, "oops")
            .plan()
            .is_err()
    );
    assert!(
        db::from(&posts)
            .insert_values()
            .set(&posts.title, "one")
            .set_if_some(&posts.title, Some("two"))
            .plan()
            .is_err()
    );
    let memberships = Membership::table();
    let actual = db::from(&posts)
        .filter(posts.id.eq(memberships.tenant_id.clone()))
        .update_values()
        .set(&posts.title, memberships.role.clone())
        .from(&memberships)
        .plan()
        .unwrap();
    assert_eq!(actual.total_bind_count, 0);
    assert!(actual.sql.contains("__mool_source_0.role"));
}

/// Optional transformations delegate in order and never satisfy missing mutation filters.
#[test]
fn optional_filters_and_sorts_preserve_builder_contracts() {
    let posts = Post::table();
    let sort = db::Sort::<PostSort>::parse("-visits,title").unwrap();
    let actual = db::from(&posts)
        .filter_with(&Some(PostFilter {
            published: Some(true),
        }))
        .sort_with(&Some(sort))
        .all::<Post>()
        .plan()
        .unwrap();
    let explicit = db::from(&posts)
        .filter(posts.published.eq(true))
        .sort(posts.visits.desc())
        .sort(posts.title.asc())
        .all::<Post>()
        .plan()
        .unwrap();
    assert_same_plan(&actual, &explicit);
    let actual = db::from(&posts)
        .filter(posts.pk_eq(7))
        .filter_with(&None::<PostFilter>)
        .sort(posts.title.asc())
        .sort_with(&None::<db::Sort<PostSort>>)
        .all::<Post>()
        .plan()
        .unwrap();
    let explicit = db::from(&posts)
        .filter(posts.pk_eq(7))
        .sort(posts.title.asc())
        .all::<Post>()
        .plan()
        .unwrap();
    assert_same_plan(&actual, &explicit);
    assert!(
        db::from(&posts)
            .filter_with(&None::<PostFilter>)
            .delete()
            .plan()
            .is_err()
    );
}

/// Scalar and composite membership use complete, source-bound keys in input order.
#[test]
fn primary_key_membership_preserves_shape_and_empty_semantics() {
    let posts = Post::table();
    let actual = db::from(&posts)
        .filter(posts.pk_in([7, 2, 9]))
        .all::<Post>()
        .plan()
        .unwrap();
    let explicit = db::from(&posts)
        .filter(posts.id.in_values([7_i64, 2, 9]))
        .all::<Post>()
        .plan()
        .unwrap();
    assert_same_plan(&actual, &explicit);
    let memberships = Shop::table::<Membership>();
    let actual = db::from(&memberships)
        .filter(memberships.pk_in([("alice".into(), 1), ("bob".into(), 2), ("carol".into(), 3)]))
        .all::<Membership>()
        .plan()
        .unwrap();
    let explicit = db::from(&memberships)
        .filter(
            memberships
                .pk_eq(("alice".into(), 1))
                .or(memberships.pk_eq(("bob".into(), 2)))
                .or(memberships.pk_eq(("carol".into(), 3))),
        )
        .all::<Membership>()
        .plan()
        .unwrap();
    assert_same_plan(&actual, &explicit);
    assert_eq!(actual.total_bind_count, 6);
    for plan in [
        db::from(&posts)
            .filter(posts.pk_in([]))
            .delete()
            .plan()
            .unwrap(),
        db::from(&memberships)
            .filter(memberships.pk_in([]))
            .delete()
            .plan()
            .unwrap(),
    ] {
        assert!(plan.sql.contains("FALSE"));
        assert_eq!(plan.total_bind_count, 0);
    }
    assert!(
        db::from(Membership::table())
            .filter(memberships.pk_in([("alice".into(), 1)]))
            .delete()
            .plan()
            .is_err()
    );
}

#[cfg(any(feature = "postgres", feature = "sqlite"))]
/// Returning optional mutations detect multiple rows while issuing exactly one statement.
#[tokio::test]
async fn optional_mutations_preserve_cardinality_and_one_statement() {
    use db::backend::ReturningExt;
    use db::mock::{DbCallKind, MockDbSession, PlannedCall, PlannedResponse, StatementMatcher};

    let posts = Post::table();
    for delete in [false, true] {
        for count in 0..=2 {
            let mut session = MockDbSession::new();
            let rows = (0..count)
                .map(|id| Post {
                    id: id as i64,
                    title: "returned".into(),
                    published: true,
                    visits: 0,
                    rating: None,
                })
                .collect::<Vec<_>>();
            session.plan(PlannedCall {
                kind: DbCallKind::FetchAll,
                matcher: StatementMatcher::Contains("RETURNING".into()),
                response: PlannedResponse::OkAnyVec(Box::new(rows)),
            });
            let scope = db::from(&posts)
                .filter(posts.pk_in([1, 2]))
                .returning::<Post>();
            let result = if delete {
                scope.delete().exec_optional(&mut session).await
            } else {
                scope
                    .update_values()
                    .set_if_some(&posts.published, Some(true))
                    .exec_optional(&mut session)
                    .await
            };
            match count {
                0 => assert!(result.unwrap().is_none()),
                1 => assert_eq!(result.unwrap().unwrap().id, 0),
                _ => {
                    let error = result.unwrap_err();
                    assert_eq!(error.code(), "multiple_mutation_rows");
                    assert!(matches!(
                        error,
                        db::DbError::MultipleMutationRows { returned: 2 }
                    ));
                }
            }
            assert_eq!(session.recorded.len(), 1);
            assert_eq!(session.recorded[0].kind, DbCallKind::FetchAll);
        }
    }
}

#[cfg(any(feature = "postgres", feature = "sqlite"))]
/// Returning record-free writes execute natively and report cardinality without implicit rollback.
#[sqlx::test]
#[ignore = "run through scripts/integration-tests.sh"]
async fn record_free_returning_mutations_execute(pool: db::backend::Pool) {
    use db::backend::ReturningExt;

    let mut pool = db::DbPool::from_pool(pool);
    pool.execute(db::query("CREATE TABLE value_posts (post_id BIGINT PRIMARY KEY, title VARCHAR(100) NOT NULL, published BOOLEAN NOT NULL DEFAULT FALSE, visits BIGINT NOT NULL DEFAULT 0, rating BIGINT)").to_statement().unwrap()).await.unwrap();
    let posts = Post::table();
    for id in [1, 2] {
        let row = db::from(&posts)
            .returning::<Post>()
            .insert_values()
            .set(&posts.id, id)
            .set_if_some(&posts.title, Some("draft"))
            .exec(&mut pool)
            .await
            .unwrap();
        assert_eq!(row.id, id);
        assert!(!row.published);
        assert_eq!(row.visits, 0);
    }
    let missing = db::from(&posts)
        .filter(posts.pk_eq(99))
        .returning::<Post>()
        .update_values()
        .set(&posts.published, true)
        .exec_optional(&mut pool)
        .await
        .unwrap();
    assert!(missing.is_none());
    let updated = db::from(&posts)
        .filter(posts.pk_eq(1))
        .returning::<Post>()
        .update_values()
        .set(&posts.published, true)
        .exec_optional(&mut pool)
        .await
        .unwrap()
        .unwrap();
    assert!(updated.published);
    let error = db::from(&posts)
        .filter(posts.pk_in([1, 2]))
        .returning::<Post>()
        .update_values()
        .set(&posts.title, "changed")
        .exec_optional(&mut pool)
        .await
        .unwrap_err();
    assert!(matches!(
        error,
        db::DbError::MultipleMutationRows { returned: 2 }
    ));
    assert_eq!(
        db::from(&posts)
            .filter(posts.title.eq("changed"))
            .count()
            .exec(&mut pool)
            .await
            .unwrap(),
        2
    );
    let missing = db::from(&posts)
        .filter(posts.pk_eq(99))
        .returning::<Post>()
        .delete()
        .exec_optional(&mut pool)
        .await
        .unwrap();
    assert!(missing.is_none());
    let error = db::from(&posts)
        .filter(posts.pk_in([1, 2]))
        .returning::<Post>()
        .delete()
        .exec_optional(&mut pool)
        .await
        .unwrap_err();
    assert!(matches!(
        error,
        db::DbError::MultipleMutationRows { returned: 2 }
    ));
    assert_eq!(db::from(&posts).count().exec(&mut pool).await.unwrap(), 0);
}

/// Verifies actual parameter values and complete-key mutations on each SQL transport.
#[sqlx::test]
#[ignore = "run through scripts/integration-tests.sh"]
async fn typed_values_and_primary_keys_execute(pool: db::backend::Pool) {
    let mut pool = db::DbPool::from_pool(pool);
    for sql in [
        "CREATE TABLE value_posts (post_id BIGINT PRIMARY KEY, title VARCHAR(100) NOT NULL, published BOOLEAN NOT NULL, visits BIGINT NOT NULL, rating BIGINT)",
        "CREATE TABLE value_memberships (tenant_id BIGINT NOT NULL, account_key VARCHAR(100) NOT NULL, role VARCHAR(100) NOT NULL, PRIMARY KEY (account_key, tenant_id))",
    ] {
        pool.execute(db::query(sql).to_statement().unwrap())
            .await
            .unwrap();
    }
    let posts = Post::table();
    let title = "'; DROP TABLE value_posts; --";
    for id in [1, 2] {
        db::from(&posts)
            .insert_values()
            .set(&posts.id, id)
            .set(&posts.title, "old")
            .set(&posts.published, false)
            .set(&posts.visits, 5)
            .exec(&mut pool)
            .await
            .unwrap();
    }
    let affected = db::from(&posts)
        .filter(posts.pk_eq(1))
        .filter(posts.published.eq(false))
        .update_values()
        .set_if_some(&posts.published, Some(true))
        .set(&posts.title, title)
        .set(&posts.visits, posts.visits.plus(2))
        .set_if_some(&posts.rating, Some(Some(3_i64)))
        .exec(&mut pool)
        .await
        .unwrap();
    assert_eq!(affected, 1);
    let row = db::from(&posts)
        .filter(posts.pk_eq(1))
        .one::<Post>()
        .exec(&mut pool)
        .await
        .unwrap();
    assert_eq!(row.title, title);
    assert!(row.published);
    assert_eq!(row.visits, 7);
    assert_eq!(row.rating, Some(3));
    assert_eq!(
        db::from(&posts)
            .filter(posts.pk_in([]))
            .delete()
            .exec(&mut pool)
            .await
            .unwrap(),
        0
    );
    assert_eq!(
        db::from(&posts)
            .filter(posts.pk_in([1, 99]))
            .delete()
            .exec(&mut pool)
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        db::from(&posts)
            .filter(posts.pk_eq(2))
            .count()
            .exec(&mut pool)
            .await
            .unwrap(),
        1
    );

    let memberships = Membership::table();
    for tenant_id in [1, 2] {
        db::from(&memberships)
            .insert(&Membership {
                tenant_id,
                account: "alice".into(),
                role: "reader".into(),
            })
            .exec(&mut pool)
            .await
            .unwrap();
    }
    db::from(&memberships)
        .insert_values()
        .set(&memberships.tenant_id, 1)
        .set(&memberships.account, "bob")
        .set(&memberships.role, "reader")
        .exec(&mut pool)
        .await
        .unwrap();
    assert_eq!(
        db::from(&memberships)
            .filter(memberships.pk_eq(("alice".into(), 1)))
            .update(&MembershipPatch {
                role: "writer".into()
            })
            .exec(&mut pool)
            .await
            .unwrap(),
        1
    );
    let rows = db::from(&memberships)
        .filter(memberships.pk_in([("alice".into(), 1), ("alice".into(), 2)]))
        .sort(memberships.tenant_id.asc())
        .all::<Membership>()
        .exec(&mut pool)
        .await
        .unwrap();
    assert_eq!(rows[0].role, "writer");
    assert_eq!(rows[1].role, "reader");
    assert_eq!(rows.len(), 2);
    assert_eq!(
        db::from(&memberships)
            .filter(memberships.pk_eq(("alice".into(), 1)))
            .delete()
            .exec(&mut pool)
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        db::from(&memberships)
            .filter(memberships.pk_eq(("alice".into(), 2)))
            .count()
            .exec(&mut pool)
            .await
            .unwrap(),
        1
    );
}
