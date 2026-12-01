#[path = "common/category_tree.rs"]
pub mod category_tree;

use category_tree::{CategoryTreeRow, category_tree};
use mool as db;
use mool::DbSession;

/// Walks a branching tree and verifies root, cutoff, empty and cyclic cases on the selected backend.
#[sqlx::test]
#[ignore = "run through scripts/integration-tests.sh"]
async fn selected_backend_walks_category_tree(pool: db::backend::Pool) {
    let mut session = db::DbPool::from_pool(pool);
    for sql in [
        "CREATE TABLE mool_categories (id BIGINT PRIMARY KEY, parent_id BIGINT, name VARCHAR(100) NOT NULL)",
        "INSERT INTO mool_categories (id, parent_id, name) VALUES (1, NULL, 'root'), (2, 1, 'left'), (3, 1, 'right'), (4, 2, 'leaf'), (5, NULL, 'unrelated'), (8, 9, 'cycle-a'), (9, 8, 'cycle-b')",
    ] {
        session
            .execute(db::Statement::raw(sql))
            .await
            .expect("fixture statement");
    }

    let cases = [
        (
            1,
            5,
            &[
                (1, None, "root", 0),
                (2, Some(1), "left", 1),
                (3, Some(1), "right", 1),
                (4, Some(2), "leaf", 2),
            ][..],
        ),
        (
            1,
            1,
            &[
                (1, None, "root", 0),
                (2, Some(1), "left", 1),
                (3, Some(1), "right", 1),
            ][..],
        ),
        (1, 0, &[(1, None, "root", 0)][..]),
        (99, 5, &[][..]),
        (
            8,
            2,
            &[
                (8, Some(9), "cycle-a", 0),
                (9, Some(8), "cycle-b", 1),
                (8, Some(9), "cycle-a", 2),
            ][..],
        ),
    ];
    for (root, max_depth, expected) in cases {
        let tree = category_tree(root, max_depth);
        let columns = tree.cols();
        let rows = db::from(&tree)
            .with(&tree)
            .sort(columns.depth.asc())
            .sort(columns.category.id.asc())
            .all::<CategoryTreeRow>()
            .exec(&mut session)
            .await
            .expect("category walk");
        let observed: Vec<_> = rows
            .iter()
            .map(|row| {
                (
                    row.category.id,
                    row.category.parent_id,
                    row.category.name.as_str(),
                    row.depth,
                )
            })
            .collect();
        assert_eq!(observed, expected, "root {root}, depth {max_depth}");
    }
}
