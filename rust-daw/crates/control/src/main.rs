//! Offline inspection only. The real server is started by daw-lab --mcp.
fn main() {
    println!("{}", daw_control::tool_catalog());
}
