#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
fn main() {
    let mut args = std::env::args_os().skip(1);
    let first = args.next();
    if first.as_deref().is_some_and(|arg| arg == "--mcp") {
        if let Err(error) = yy_win::run_draw_mcp(args.next().map(std::path::PathBuf::from)) {
            eprintln!("yydraw: {error}");
            std::process::exit(1);
        }
        return;
    }
    let initial = first.map(std::path::PathBuf::from);
    let focus = (|| {
        if args.next()? != "--yy-sheet-page" {
            return None;
        }
        Some((
            args.next()?.to_str()?.parse().ok()?,
            args.next()?.to_str()?.parse().ok()?,
        ))
    })();
    if let Err(error) = yy_win::run_draw_at(initial, focus) {
        eprintln!("yydraw: {error}");
        std::process::exit(1);
    }
}

#[cfg(not(windows))]
fn main() {
    eprintln!("yydraw は Windows 専用です。yy-draw は他の OS でもテストできます。");
}
