#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod clipboard;
mod save;

use std::path::PathBuf;

use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(version)] // name/about default to CARGO_PKG_NAME / CARGO_PKG_DESCRIPTION
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Extract photos from save files to disk (GUI starts with no subcommand)
    Extract {
        /// Save files to read; default: every Slot*_Photos.sav found
        saves: Vec<PathBuf>,
        /// Output root; photos land in <out>/<slot>/
        #[arg(short, long, default_value = "extracted")]
        out: PathBuf,
        /// Skip writing .thumb.jpg files
        #[arg(long)]
        no_thumbs: bool,
    },
    /// Debug: parse a save and report (no files written)
    #[command(hide = true)]
    Parse {
        save: PathBuf,
        /// Also copy photo #N to the clipboard (Linux debug aid)
        #[arg(long)]
        copy: Option<usize>,
    },
}

fn main() {
    #[cfg(target_os = "linux")]
    gpui_platform_linux::set_drag_portal_key_provider(|paths| {
        let refs: Vec<&std::path::Path> = paths.iter().map(std::path::PathBuf::as_path).collect();
        clipboard::portal_transfer(&refs)
            .ok()
            .map(|key| key.into_bytes())
    });
    let cli = Cli::parse();
    match cli.command {
        None => app::run(),
        #[cfg_attr(not(target_os = "linux"), allow(unused_variables))]
        Some(Command::Parse { save: path, copy }) => {
            match save::parse(&std::fs::read(&path).unwrap()) {
                Ok(photos) => {
                    println!("{} photos parsed", photos.len());
                    for (i, p) in photos.iter().take(5).enumerate() {
                        println!(
                            "  [{i}] {} ({} bytes, fav={})",
                            p.name,
                            p.image.len(),
                            p.favourite
                        );
                    }
                    #[cfg(target_os = "linux")]
                    if let Some(n) = copy {
                        // need cached files on disk to hand out as uri-list
                        match save::load(&path).and_then(|ps| match ps.get(n) {
                            Some(p) => clipboard::copy_files_uri(&[&p.image_path]),
                            None => {
                                eprintln!("no photo #{n}");
                                Ok(())
                            }
                        }) {
                            Ok(()) => {
                                println!("copied photo {n} to clipboard as file");
                                // stay alive so the clipboard offer keeps serving
                                std::thread::sleep(std::time::Duration::from_secs(8));
                            }
                            Err(e) => eprintln!("copy failed: {e:#}"),
                        }
                    }
                }
                Err(e) => {
                    eprintln!("parse failed: {e:?}");
                    std::process::exit(1);
                }
            }
        }
        Some(Command::Extract {
            saves,
            out,
            no_thumbs,
        }) => {
            let saves = if saves.is_empty() {
                save::discover_slots()
            } else {
                saves
            };
            if saves.is_empty() {
                eprintln!("no Slot*_Photos.sav found; pass a save file explicitly");
                std::process::exit(1);
            }
            let mut failed = false;
            for path in &saves {
                match save::export(path, &out, !no_thumbs) {
                    Ok((n, files)) => println!(
                        "{}: {n} photos, {files} JPEGs -> {}",
                        path.display(),
                        out.join(path.file_stem().unwrap_or_default()).display(),
                    ),
                    Err(e) => {
                        eprintln!("{}: {e:#}", path.display());
                        failed = true;
                    }
                }
            }
            if failed {
                std::process::exit(1);
            }
        }
    }
}
