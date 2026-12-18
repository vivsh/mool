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
    let _ = posts.pk_eq("wrong");
    let _ = posts.published.eq("true");
    let _ = posts.id.eq(1_i32);
    let memberships = Membership::table();
    let _ = memberships.pk_eq(1_i64);
}
