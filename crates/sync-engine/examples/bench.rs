//! Benchmark driver for the Rust engine, used by `scripts/benchmark.py`.
//!
//! Each subcommand times one engine operation with `std::time::Instant`
//! *inside* this process (so process start-up is never measured) and prints
//! exactly one JSON object on stdout. Errors go to stderr with exit code 1;
//! usage errors exit with code 2.
//!
//! ```text
//! bench scan <dir>
//! bench plan <source> <dest> [mode]            # plan_directories (scans both sides)
//! bench plan-pure <source> <dest> [mode] [repetitions]
//!                                               # build_plan only, per-call seconds;
//!                                               # scans are untimed setup
//! bench sync <source> <dest> <chunk_bytes> [mode]
//! bench hash <file> [repetitions]              # hash_file, best repetition reported
//! ```
//!
//! `mode` is `backup` (default), `mirror` or `two-way`. Build with
//! `cargo build --release --example bench` from `crates/`; never benchmark
//! a debug build. See `docs/performance.md` for methodology and results.

use std::path::Path;
use std::process::ExitCode;
use std::time::Instant;

use serde_json::json;
use sync_engine::{
    build_plan, hash_file, plan_directories, scan_directory, sync_directories_with_chunk_size,
    Manifest, Result, SyncMode,
};

fn usage() -> ExitCode {
    eprintln!(
        "usage:\n  bench scan <dir>\n  bench plan <source> <dest> [mode]\n  \
         bench plan-pure <source> <dest> [mode] [repetitions]\n  \
         bench sync <source> <dest> <chunk_bytes> [mode]\n  \
         bench hash <file> [repetitions]"
    );
    ExitCode::from(2)
}

fn parse_mode(args: &[String], index: usize) -> Result<SyncMode> {
    match args.get(index) {
        Some(value) => SyncMode::parse(value),
        None => Ok(SyncMode::Backup),
    }
}

fn run(args: &[String]) -> Result<Option<serde_json::Value>> {
    let Some(command) = args.first().map(String::as_str) else {
        return Ok(None);
    };
    match command {
        "scan" => {
            let Some(dir) = args.get(1) else {
                return Ok(None);
            };
            let started = Instant::now();
            let manifest = scan_directory(Path::new(dir))?;
            let seconds = started.elapsed().as_secs_f64();
            Ok(Some(json!({
                "op": "scan",
                "seconds": seconds,
                "files": manifest.entries.len(),
                "bytes": manifest.total_bytes(),
            })))
        }
        "plan" => {
            let (Some(source), Some(dest)) = (args.get(1), args.get(2)) else {
                return Ok(None);
            };
            let mode = parse_mode(args, 3)?;
            let started = Instant::now();
            let plan = plan_directories(Path::new(source), Path::new(dest), mode)?;
            let seconds = started.elapsed().as_secs_f64();
            Ok(Some(json!({
                "op": "plan",
                "seconds": seconds,
                "actions": plan.actions.len(),
                "counts": plan.counts(),
            })))
        }
        "plan-pure" => {
            let (Some(source), Some(dest)) = (args.get(1), args.get(2)) else {
                return Ok(None);
            };
            let mode = parse_mode(args, 3)?;
            // Setup (untimed): the manifests a real run would have scanned.
            // A missing destination plans as empty, like plan_directories.
            let source_manifest = scan_directory(Path::new(source))?;
            let dest_manifest = if Path::new(dest).is_dir() {
                scan_directory(Path::new(dest))?
            } else {
                Manifest::new(dest.clone())
            };
            // Planning 10k entries takes well under a millisecond, so repeat
            // it and report per-call seconds to stay above timer noise.
            let repetitions: usize = match args.get(4) {
                Some(value) => value.parse().map_err(|_| {
                    sync_engine::Error::InvalidInput(format!(
                        "repetitions must be a positive integer, got {value:?}"
                    ))
                })?,
                None => 1,
            };
            if repetitions == 0 {
                return Err(sync_engine::Error::InvalidInput(
                    "repetitions must be at least 1".to_string(),
                ));
            }
            let started = Instant::now();
            let mut plan = build_plan(&source_manifest, &dest_manifest, mode, None);
            for _ in 1..repetitions {
                plan = build_plan(&source_manifest, &dest_manifest, mode, None);
            }
            let seconds = started.elapsed().as_secs_f64() / repetitions as f64;
            Ok(Some(json!({
                "op": "plan-pure",
                "seconds": seconds,
                "repetitions": repetitions,
                "actions": plan.actions.len(),
                "counts": plan.counts(),
            })))
        }
        "sync" => {
            let (Some(source), Some(dest), Some(chunk)) = (args.get(1), args.get(2), args.get(3))
            else {
                return Ok(None);
            };
            let chunk_size: usize = chunk.parse().map_err(|_| {
                sync_engine::Error::InvalidInput(format!(
                    "chunk_bytes must be a positive integer, got {chunk:?}"
                ))
            })?;
            let mode = parse_mode(args, 4)?;
            let started = Instant::now();
            let result = sync_directories_with_chunk_size(
                Path::new(source),
                Path::new(dest),
                mode,
                chunk_size,
            )?;
            let seconds = started.elapsed().as_secs_f64();
            Ok(Some(json!({
                "op": "sync",
                "seconds": seconds,
                "chunk_bytes": chunk_size,
                "success": result.success(),
                "counts": result.counts(),
            })))
        }
        "hash" => {
            let Some(file) = args.get(1) else {
                return Ok(None);
            };
            let repetitions: usize = match args.get(2) {
                Some(value) => value.parse().map_err(|_| {
                    sync_engine::Error::InvalidInput(format!(
                        "repetitions must be a positive integer, got {value:?}"
                    ))
                })?,
                None => 1,
            };
            if repetitions == 0 {
                return Err(sync_engine::Error::InvalidInput(
                    "repetitions must be at least 1".to_string(),
                ));
            }
            let bytes = std::fs::metadata(file)?.len();
            let mut runs = Vec::with_capacity(repetitions);
            let mut digest = String::new();
            for _ in 0..repetitions {
                let started = Instant::now();
                digest = hash_file(Path::new(file))?;
                runs.push(started.elapsed().as_secs_f64());
            }
            let best = runs.iter().copied().fold(f64::INFINITY, f64::min);
            Ok(Some(json!({
                "op": "hash",
                "seconds": best,
                "runs_seconds": runs,
                "bytes": bytes,
                "hash": digest,
            })))
        }
        _ => Ok(None),
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(Some(report)) => {
            println!("{report}");
            ExitCode::SUCCESS
        }
        Ok(None) => usage(),
        Err(error) => {
            eprintln!("bench: {error}");
            ExitCode::FAILURE
        }
    }
}
