#[path = "common/category_tree.rs"]
pub mod category_tree;

use category_tree::{Category, CategoryTreeRow, category_tree};
use mool as db;
use mool::Model;

/// Checks that projection joins and bind positions stay correct in all three parts of the query.
#[test]
fn category_tree_renders_one_recursive_statement() {
    let tree = category_tree(1, 4);
    let plan = db::from(&tree)
        .with(&tree)
        .filter(tree.cols().depth.gte(db::val(1_i32)))
        .sort(tree.cols().depth.asc())
        .all::<CategoryTreeRow>()
        .plan()
        .expect("category tree plan");
    let [seed_depth, root_id, increment, max_depth, outer_depth] = [1, 2, 3, 4, 5].map(placeholder);
    assert_eq!(
        plan.sql,
        format!(
            "WITH RECURSIVE category_tree AS (SELECT mool_categories.id, mool_categories.parent_id, mool_categories.name, {seed_depth} AS depth FROM mool_categories WHERE (mool_categories.id = {root_id}) UNION ALL SELECT child.id, child.parent_id, child.name, (category_tree.depth + {increment}) AS depth FROM category_tree JOIN mool_categories child ON child.parent_id = category_tree.id WHERE (category_tree.depth < {max_depth})) SELECT category_tree.id, category_tree.parent_id, category_tree.name, category_tree.depth FROM category_tree WHERE (category_tree.depth >= {outer_depth}) ORDER BY category_tree.depth ASC"
        )
    );
    assert_eq!(plan.prebound_count, 0);
    assert_eq!(plan.dynamic_bind_count, 5);
    assert_eq!(plan.total_bind_count, 5);
    assert_eq!(
        plan.params
            .values()
            .map(|param| param.position)
            .collect::<Vec<_>>(),
        [1, 2, 3, 4, 5]
    );
}

/// Checks that ordinary CTEs can share one WITH list with a recursive definition.
#[test]
fn ordinary_and_recursive_ctes_share_one_with_clause() {
    let categories = Category::table();
    let ordinary = db::from(&categories).all::<Category>().cte_as("chosen");
    let tree = category_tree(1, 2);
    let plan = db::from(&categories)
        .with(&ordinary)
        .with(&tree)
        .filter(categories.id.in_(ordinary.pick(&ordinary.cols().id)))
        .filter(categories.id.in_(tree.pick(&tree.cols().category.id)))
        .all::<Category>()
        .plan()
        .expect("mixed CTE plan");

    assert!(plan.sql.starts_with(
        "WITH RECURSIVE chosen AS (SELECT mool_categories.id, mool_categories.parent_id, mool_categories.name FROM mool_categories), category_tree AS ("
    ));
    assert_eq!(plan.sql.matches("WITH RECURSIVE").count(), 1);
    assert!(plan.sql.contains("SELECT id FROM chosen"));
    assert!(plan.sql.contains("SELECT id FROM category_tree"));
}

/// Checks the generated name and a recursive step that uses only its own columns.
#[test]
fn generated_name_supports_recursion_without_a_join() {
    let categories = Category::table();
    let out = db::out::<CategoryTreeRow>();
    let numbers = seed().recursive_cte(|previous| {
        let id = previous.cols().category.id;
        db::from(previous)
            .filter(id.lt(db::val(5_i64)))
            .all::<CategoryTreeRow>()
            .set(&out.category.id, id.plus(db::val(1_i64)))
    });
    let metadata = db::meta(&numbers);
    let name = metadata.name();
    let plan = db::from(&numbers)
        .with(&numbers)
        .all::<CategoryTreeRow>()
        .plan()
        .expect("numeric recursion plan");
    assert!(plan.sql.starts_with(&format!("WITH RECURSIVE {name} AS (")));
    assert!(
        plan.sql
            .contains(&format!("FROM {name} WHERE ({name}.id < "))
    );
    assert!(!plan.sql.contains(" JOIN "));

    let ordinary = db::from(&categories).all::<Category>().cte_as("chosen");
    let sql = db::from(&ordinary)
        .with(&ordinary)
        .all::<Category>()
        .plan()
        .expect("ordinary CTE")
        .sql;
    assert_eq!(
        sql,
        "WITH chosen AS (SELECT mool_categories.id, mool_categories.parent_id, mool_categories.name FROM mool_categories) SELECT chosen.id, chosen.parent_id, chosen.name FROM chosen"
    );
}

#[derive(Debug, db::Record)]
struct ReorderedRow {
    depth: i32,
    id: i64,
    parent_id: Option<i64>,
    name: String,
}

/// Indexes in the UNION must map to the same output columns in both branches.
#[test]
fn rejects_reordered_output_columns() {
    let cte = seed().recursive_cte(|previous| db::from(previous).all::<ReorderedRow>());
    let error = db::from(&cte)
        .with(&cte)
        .all::<CategoryTreeRow>()
        .plan()
        .expect_err("mismatched UNION output");
    assert!(
        matches!(error, db::QueryError::InvalidProjection(reason) if reason.contains("in order"))
    );
}

/// Checks that an ordinary or nested source cannot replace the supplied recursive root.
#[test]
fn rejects_missing_or_nested_self_reference() {
    let missing = seed().recursive_cte(|_| seed());
    let nested = seed().recursive_cte(|previous| {
        let subquery = db::from(previous).all::<CategoryTreeRow>().subquery();
        db::from(&subquery).all::<CategoryTreeRow>()
    });
    for cte in [missing, nested] {
        let error = db::from(&cte)
            .with(&cte)
            .all::<CategoryTreeRow>()
            .plan()
            .expect_err("invalid self-reference");
        assert!(
            matches!(error, db::QueryError::BindError(reason) if reason.contains("supplied source"))
        );
    }
}

/// Checks that a self-reference captured from one closure cannot be planned or used in another.
#[test]
fn rejects_an_escaped_or_foreign_self_reference() {
    let mut escaped = None;
    let _cte = seed().recursive_cte_as("same_name", |previous| {
        escaped = Some(db::from(previous));
        db::from(previous).all::<CategoryTreeRow>()
    });
    let escaped = escaped.expect("captured self-reference");
    let error = escaped
        .clone()
        .all::<CategoryTreeRow>()
        .plan()
        .expect_err("escaped self-reference");
    assert!(
        matches!(error, db::QueryError::BindError(reason) if reason.contains("not registered"))
    );

    let cte = seed().recursive_cte_as("same_name", |_| escaped.all::<CategoryTreeRow>());
    let error = db::from(&cte)
        .with(&cte)
        .all::<CategoryTreeRow>()
        .plan()
        .expect_err("same-name references must retain identity");
    assert!(
        matches!(error, db::QueryError::BindError(reason) if reason.contains("supplied source"))
    );
}

/// Checks that the recursive name cannot turn an anchor table into a self-reference.
#[test]
fn rejects_shadowing_the_anchor_table() {
    let cte = seed().recursive_cte_as("mool_categories", |previous| {
        db::from(previous).all::<CategoryTreeRow>()
    });
    let error = db::from(&cte)
        .with(&cte)
        .all::<CategoryTreeRow>()
        .plan()
        .expect_err("shadowed table");
    assert!(
        matches!(error, db::QueryError::BindError(reason) if reason.contains("shadows a source"))
    );
}

/// Rejects recursive SELECT features outside the common backend subset.
#[test]
fn rejects_ordering_distinct_and_aggregates_in_the_step() {
    let out = db::out::<CategoryTreeRow>();
    let sorted = seed().recursive_cte(|previous| {
        db::from(previous)
            .sort(previous.cols().depth.asc())
            .all::<CategoryTreeRow>()
    });
    let distinct =
        seed().recursive_cte(|previous| db::from(previous).distinct().all::<CategoryTreeRow>());
    let aggregate = seed().recursive_cte(|previous| {
        db::from(previous)
            .all::<CategoryTreeRow>()
            .set(&out.depth, db::funcs::sum(previous.cols().depth))
    });
    for cte in [sorted, distinct, aggregate] {
        let error = db::from(&cte)
            .with(&cte)
            .all::<CategoryTreeRow>()
            .plan()
            .expect_err("unsupported modifier");
        assert!(matches!(
            error,
            db::QueryError::InvalidModifier {
                terminal: "recursive CTE branch",
                ..
            }
        ));
    }
}

/// Prevents typed mutations from using either a registered or nested recursive CTE.
#[test]
fn rejects_recursive_ctes_in_mutations() {
    let categories = Category::table();
    let tree = category_tree(1, 2);
    let nested = db::from(&tree)
        .with(&tree)
        .all::<CategoryTreeRow>()
        .subquery();
    let direct = db::from(&categories)
        .with(&tree)
        .filter(categories.id.in_(tree.pick(&tree.cols().category.id)))
        .delete()
        .plan();
    let indirect = db::from(&categories)
        .filter(categories.id.in_(nested.pick(&nested.cols().category.id)))
        .delete()
        .plan();
    for result in [direct, indirect] {
        assert!(matches!(
            result,
            Err(db::QueryError::Unsupported {
                feature: "recursive CTEs in mutations",
                ..
            })
        ));
    }
}

fn seed() -> db::queries::All<CategoryTreeRow> {
    let categories = Category::table();
    let out = db::out::<CategoryTreeRow>();
    db::from(&categories)
        .filter(categories.id.eq(db::val(1_i64)))
        .all::<CategoryTreeRow>()
        .set(&out.depth, db::val(0_i32))
}

fn placeholder(position: usize) -> String {
    if cfg!(feature = "postgres") {
        format!("${position}")
    } else {
        "?".to_string()
    }
}
