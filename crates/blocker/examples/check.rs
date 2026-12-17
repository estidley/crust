//! Checks one address against a filter list:
//! `cargo run --example check -- LIST_FILE URL PAGE [KIND]`

use crust_blocker::Blocker;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [list, url, page, rest @ ..] = args.as_slice() else {
        return Err("usage: check LIST_FILE URL PAGE [KIND]".into());
    };
    let kind = rest.first().map_or("script", String::as_str);
    let blocker = Blocker::new([std::fs::read_to_string(list)?.as_str()]);
    let blocked = blocker.blocks(url, page, kind)?;
    println!("{}", if blocked { "blocked" } else { "allowed" });
    Ok(())
}
