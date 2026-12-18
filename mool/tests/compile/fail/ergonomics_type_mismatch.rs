use mool as db;
use mool::Model;

#[derive(Debug, Clone, db::Model)]
struct Post {
    id: i64,
    published: bool,
}

#[derive(Debug, Clone, db::Model)]
#[table(primary_key(columns = ["tenant_id", "user_id"]))]
struct Membership {
    tenant_id: i64,
    user_id: i64,
}

fn main() {
    let posts = Post::table();
    let memberships = Membership::table();
    let _ = posts.pk_in(["wrong"]);
    let _ = memberships.pk_in([1_i64]);
    let _ = db::from(&posts).update_values().set_if_some(&posts.published, Some("true"));
}
