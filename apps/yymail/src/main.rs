#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
mod backend;
#[cfg(windows)]
mod hooks;
#[cfg(windows)]
mod mcp;
#[cfg(windows)]
mod storage;
#[cfg(windows)]
mod ui;

#[cfg(windows)]
fn main() {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.iter().any(|arg| arg == "--mcp") {
        if let Err(error) = mcp::run(args.iter().any(|arg| arg == "--mcp-write")) {
            eprintln!("yymail MCP: {error}");
            std::process::exit(1);
        }
    } else if let Err(error) = ui::run(args.iter().any(|arg| arg == "--demo")) {
        ui::startup_error(&error);
        std::process::exit(1);
    }
}

#[cfg(not(windows))]
fn main() {
    eprintln!("yymail のアプリは Windows 版です。");
}
