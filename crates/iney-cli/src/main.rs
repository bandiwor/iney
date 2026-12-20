//! `iney` developer CLI binary (`new`, `i18n-audit`, `dist`, `lsp`).

use std::io;
use std::path::PathBuf;
use std::process::ExitCode;

use iney_cli::audit::audit_locales_dir;
use iney_cli::dist::build_dist_profile;
use iney_cli::lsp::IneyLspServer;
use iney_cli::templates::{ProjectTemplate, scaffold_project};

fn print_usage() {
    eprintln!(
        "iney CLI v0.1.0\n\
         \n\
         USAGE:\n\
         \x20 iney new <name> [--template minimal|desktop-dsl|custom-ui|media] [--dir <path>]\n\
         \x20 iney i18n-audit <locales-dir> [--base en-US]\n\
         \x20 iney dist [--bin <name>] [--manifest-dir <path>]\n\
         \x20 iney lsp [--root <workspace-dir>]"
    );
}

fn run_cli() -> io::Result<bool> {
    let mut args = std::env::args().skip(1);
    let Some(cmd) = args.next() else {
        print_usage();
        return Ok(false);
    };

    match cmd.as_str() {
        "new" => {
            let name = args.next().ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidInput, "missing project <name>")
            })?;
            let mut template = ProjectTemplate::DesktopDsl;
            let mut dir = std::env::current_dir()?;
            while let Some(flag) = args.next() {
                match flag.as_str() {
                    "--template" | "-t" => {
                        let val = args.next().ok_or_else(|| {
                            io::Error::new(io::ErrorKind::InvalidInput, "missing --template value")
                        })?;
                        template = ProjectTemplate::parse(&val)?;
                    }
                    "--dir" | "-d" => {
                        let val = args.next().ok_or_else(|| {
                            io::Error::new(io::ErrorKind::InvalidInput, "missing --dir value")
                        })?;
                        dir = PathBuf::from(val);
                    }
                    other => {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidInput,
                            format!("unknown flag '{other}'"),
                        ));
                    }
                }
            }
            let created = scaffold_project(&dir, &name, template)?;
            println!(
                "Created Iney project '{}' (template: {}) at {}",
                name,
                template.as_str(),
                created.display()
            );
            Ok(true)
        }
        "i18n-audit" => {
            let locales_dir = PathBuf::from(args.next().ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidInput, "missing <locales-dir>")
            })?);
            let mut base = String::from("en-US");
            while let Some(flag) = args.next() {
                if flag == "--base" {
                    base = args.next().ok_or_else(|| {
                        io::Error::new(io::ErrorKind::InvalidInput, "missing --base value")
                    })?;
                }
            }
            let report = audit_locales_dir(&locales_dir, &base)?;
            if report.is_clean() {
                println!(
                    "i18n audit PASSED for {} (base: {})",
                    locales_dir.display(),
                    base
                );
                Ok(true)
            } else {
                eprintln!(
                    "i18n audit FAILED for {} (base: {}): {report:?}",
                    locales_dir.display(),
                    base
                );
                Ok(false)
            }
        }
        "dist" => {
            let mut bin_name: Option<String> = None;
            let mut manifest_dir = std::env::current_dir()?;
            while let Some(flag) = args.next() {
                match flag.as_str() {
                    "--bin" => {
                        bin_name = Some(args.next().ok_or_else(|| {
                            io::Error::new(io::ErrorKind::InvalidInput, "missing --bin value")
                        })?);
                    }
                    "--manifest-dir" => {
                        manifest_dir = PathBuf::from(args.next().ok_or_else(|| {
                            io::Error::new(
                                io::ErrorKind::InvalidInput,
                                "missing --manifest-dir value",
                            )
                        })?);
                    }
                    other => {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidInput,
                            format!("unknown flag '{other}'"),
                        ));
                    }
                }
            }
            let report = build_dist_profile(&manifest_dir, bin_name.as_deref())?;
            println!(
                "Built dist artifact {} ({:.2} MiB / {} bytes)",
                report.binary_path.display(),
                report.size_mib(),
                report.size_bytes
            );
            Ok(true)
        }
        "lsp" => {
            let mut root = std::env::current_dir()?;
            while let Some(flag) = args.next() {
                if flag == "--root" {
                    root = PathBuf::from(args.next().ok_or_else(|| {
                        io::Error::new(io::ErrorKind::InvalidInput, "missing --root value")
                    })?);
                }
            }
            let stdin = io::stdin();
            let stdout = io::stdout();
            let mut server = IneyLspServer::new(root);
            server.run_stdio(&mut stdin.lock(), &mut stdout.lock())?;
            Ok(true)
        }
        "-h" | "--help" | "help" => {
            print_usage();
            Ok(true)
        }
        other => {
            eprintln!("Unknown command: {other}");
            print_usage();
            Ok(false)
        }
    }
}

fn main() -> ExitCode {
    match run_cli() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}
