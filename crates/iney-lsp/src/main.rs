//! Standalone `iney-lsp` Language Server CLI for `.iney` UI DSL files.

use std::io;
use std::path::PathBuf;
use std::process::ExitCode;

use iney_lsp::IneyLspServer;

fn print_help() {
    eprintln!(
        "iney-lsp v{}\n\
         Standalone Language Server Protocol (LSP) server for .iney UI DSL files.\n\
         \n\
         USAGE:\n\
         \x20 iney-lsp [--stdio] [--root <workspace-dir>]\n\
         \x20 iney-lsp --version\n\
         \x20 iney-lsp --help",
        env!("CARGO_PKG_VERSION")
    );
}

fn run() -> io::Result<bool> {
    let mut root = std::env::current_dir()?;
    let mut args = std::env::args().skip(1);

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--stdio" => {}
            "--root" => {
                let val = args.next().ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidInput, "missing --root value")
                })?;
                root = PathBuf::from(val);
            }
            "-V" | "--version" => {
                println!("iney-lsp {}", env!("CARGO_PKG_VERSION"));
                return Ok(true);
            }
            "-h" | "--help" => {
                print_help();
                return Ok(true);
            }
            other => {
                eprintln!("unknown option: {other}");
                print_help();
                return Ok(false);
            }
        }
    }

    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut server = IneyLspServer::new(root);
    server.run_stdio(&mut stdin.lock(), &mut stdout.lock())?;
    Ok(true)
}

fn main() -> ExitCode {
    match run() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(err) => {
            eprintln!("iney-lsp error: {err}");
            ExitCode::FAILURE
        }
    }
}
