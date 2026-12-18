use mool::{BoundedPage, PageParams};

fn main() {
    let _page = BoundedPage::<0, 50, 1_000_000>::try_from(PageParams::default()).unwrap();
}
