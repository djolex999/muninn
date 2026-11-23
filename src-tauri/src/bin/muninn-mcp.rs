//! Read-only MCP server over stdio for Muninn's notes. Protocol on stdout, diagnostics on stderr.

fn main() {
    if let Err(e) = muninn_lib::mcp::run() {
        eprintln!("muninn-mcp: {e}");
        std::process::exit(1);
    }
}
