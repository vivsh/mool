use mool as db;
use mool::Model;

#[derive(Debug, Clone, db::Model)]
#[table(name = "mool_categories")]
pub struct Category {
    pub id: i64,
    pub parent_id: Option<i64>,
    pub name: String,
}

#[derive(Debug, db::Record)]
#[table(name = "mool_categories")]
pub struct CategoryTreeRow {
    #[column(flatten)]
    pub category: Category,
    pub depth: i32,
}

#[derive(Debug, db::Record)]
pub struct CategoryStep {
    #[column(reference(on(from = "id", to = "parent_id")))]
    pub child: Category,
    pub depth: i32,
}

/// Builds the category walk from a seed and a child projection.
pub fn category_tree(root_id: i64, max_depth: i32) -> db::queries::Cte<CategoryTreeRow> {
    let categories = Category::table();
    let row = db::out::<CategoryTreeRow>();
    let step = db::out::<CategoryStep>();
    db::from(&categories)
        .filter(categories.id.eq(db::val(root_id)))
        .all::<CategoryTreeRow>()
        .set(&row.depth, db::val(0_i32))
        .recursive_cte_as("category_tree", |previous| {
            let depth = previous.cols().depth;
            db::from(previous)
                .filter(depth.lt(db::val(max_depth)))
                .all::<CategoryStep>()
                .set(&step.depth, depth.plus(db::val(1_i32)))
        })
}
