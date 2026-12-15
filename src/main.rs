//! SigmaOS-daemon-apt — privileged apt transaction queue CLI.
//!
//! `daemon-apt [--queue PATH] <command>`:
//!   submit <install|remove|purge|upgrade> <pkg...>   enqueue an op
//!   list                                             show queued ops
//!   status                                           daemon state + queue length
//!   run                                              process the next queued op
//!   stats                                            queue statistics
//!
//! Queue file: `--queue PATH`, `$SIGMAOS_APT_QUEUE`, else
//! `$XDG_STATE_HOME/sigmaos/daemon-apt.queue` (default `~/.local/state/...`).
//! `run` performs the state-machine transition and reports the op;
//! it does not itself invoke apt-get (the real daemon would).

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use sigmaos_daemon_apt::{AptDaemon, DaemonState, OpType};

fn fail(msg: impl std::fmt::Display) -> ExitCode {
    eprintln!("daemon-apt: {msg}");
    ExitCode::FAILURE
}

const USAGE: &str = "usage: daemon-apt [--queue PATH] <command>\n\
         \n\
         commands:\n\
         \x20 submit <install|remove|purge|upgrade> <pkg...>\n\
         \x20 list\n\
         \x20 status\n\
         \x20 run\n\
         \x20 stats";

fn usage() -> ! {
    eprintln!("{USAGE}");
    std::process::exit(2);
}

fn help() -> ! {
    println!("{USAGE}");
    std::process::exit(0);
}

fn queue_path(args: &[String]) -> Result<(PathBuf, Vec<String>), ExitCode> {
    let mut path = std::env::var("SIGMAOS_APT_QUEUE")
        .map(PathBuf::from)
        .ok()
        .or_else(|| {
            std::env::var("XDG_STATE_HOME")
                .ok()
                .map(|d| PathBuf::from(d).join("sigmaos/daemon-apt.queue"))
        })
        .or_else(|| {
            std::env::var("HOME")
                .ok()
                .map(|h| PathBuf::from(h).join(".local/state/sigmaos/daemon-apt.queue"))
        })
        .unwrap_or_else(|| PathBuf::from("daemon-apt.queue"));
    let mut rest = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if a == "--queue" {
            match it.next() {
                Some(p) => path = PathBuf::from(p),
                None => return Err(fail("--queue requires a path")),
            }
        } else {
            rest.push(a.clone());
        }
    }
    Ok((path, rest))
}

fn op_name(t: OpType) -> &'static str {
    match t {
        OpType::Install => "install",
        OpType::Remove => "remove",
        OpType::Purge => "purge",
        OpType::Upgrade => "upgrade",
    }
}

fn state_name(s: DaemonState) -> String {
    match s {
        DaemonState::Idle => "idle".into(),
        DaemonState::Authorizing => "authorizing".into(),
        DaemonState::AcquiringLock => "acquiring-lock".into(),
        DaemonState::Processing { progress_pct } => format!("processing {progress_pct}%"),
        DaemonState::Completed => "completed".into(),
        DaemonState::Failed => "failed".into(),
    }
}

fn save(daemon: &AptDaemon, path: &Path) -> Result<(), ExitCode> {
    daemon
        .save_to(path)
        .map_err(|e| fail(format!("cannot save {}: {e}", path.display())))
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--help" || a == "-h") {
        help();
    }
    let (path, rest) = match queue_path(&args) {
        Ok(v) => v,
        Err(code) => return code,
    };
    let (cmd, rest) = match rest.split_first() {
        Some((c, r)) => (c.as_str(), r),
        None => usage(),
    };
    let mut daemon = match AptDaemon::load_from(&path) {
        Ok(d) => d,
        Err(e) => return fail(format!("cannot load {}: {e}", path.display())),
    };

    match cmd {
        "submit" => {
            let op_type = match rest.first().map(String::as_str) {
                Some("install") => OpType::Install,
                Some("remove") => OpType::Remove,
                Some("purge") => OpType::Purge,
                Some("upgrade") => OpType::Upgrade,
                _ => usage(),
            };
            let pkgs: Vec<String> = rest[1..].to_vec();
            if pkgs.is_empty() {
                usage();
            }
            let uid = caller_uid();
            match daemon.submit_request(uid, op_type, pkgs) {
                Ok(id) => {
                    println!("queued op {id}");
                    if let Err(code) = save(&daemon, &path) {
                        return code;
                    }
                }
                Err(e) => return fail(e),
            }
        }
        "list" => {
            for op in daemon.pending() {
                println!(
                    "#{} {} uid={} [{}]",
                    op.op_id,
                    op_name(op.op_type),
                    op.caller_uid,
                    op.packages.join(" ")
                );
            }
        }
        "status" => {
            println!("state: {}", state_name(daemon.state()));
            println!("queued: {}", daemon.queue_len());
        }
        "run" => match daemon.process_next() {
            Ok(Some(id)) => {
                println!("processed op {id}");
                if let Err(code) = save(&daemon, &path) {
                    return code;
                }
            }
            Ok(None) => println!("queue empty"),
            Err(e) => return fail(e),
        },
        "stats" => {
            let pending = daemon.pending();
            let installs = pending
                .iter()
                .filter(|o| o.op_type == OpType::Install)
                .count();
            println!("queued: {}", pending.len());
            println!("install ops: {installs}");
            println!("state: {}", state_name(daemon.state()));
        }
        _ => usage(),
    }
    ExitCode::SUCCESS
}

/// Effective uid of this process (`id -u`; 0 if undeterminable).
fn caller_uid() -> u32 {
    std::process::Command::new("id")
        .arg("-u")
        .output()
        .ok()
        .and_then(|o| {
            String::from_utf8_lossy(&o.stdout)
                .trim()
                .parse::<u32>()
                .ok()
        })
        .unwrap_or(0)
}
