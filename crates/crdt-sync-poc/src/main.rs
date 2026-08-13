//! PROTOTYPE — throwaway TUI, drive it by hand. See README.md for the question this answers.
//!
//! Usage:  cargo run -q            interactive
//!         cargo run -q -- --scenario N   run scripted scenario N and exit non-zero on FAIL

mod crypto;
mod replica;
mod scenarios;
mod server;
mod web;

use replica::Replica;
use scenarios::World;
use std::io::BufRead;

const B: &str = "\x1b[1m";
const D: &str = "\x1b[2m";
const G: &str = "\x1b[32m";
const R: &str = "\x1b[31m";
const Y: &str = "\x1b[33m";
const X: &str = "\x1b[0m";

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() >= 2 && args[1] == "serve" {
        let port = args.get(2).and_then(|p| p.parse().ok()).unwrap_or(7373);
        web::serve(port);
        return;
    }
    if args.len() >= 3 && args[1] == "--scenario" {
        let n: usize = args[2].parse().unwrap_or(0);
        match scenarios::run(n) {
            Some((transcript, _)) => {
                let failed = transcript.iter().any(|l| l.starts_with("FAIL"));
                for line in &transcript {
                    println!("{line}");
                }
                std::process::exit(if failed { 1 } else { 0 });
            }
            None => {
                eprintln!("no scenario {n} ({})", scenarios::MENU);
                std::process::exit(2);
            }
        }
    }

    let mut world = World::new();
    let mut transcript: Vec<String> = vec!["fresh world — try: a i 0 hello   sync   sc 2".into()];
    render(&world, &transcript);

    let stdin = std::io::stdin();
    for line in stdin.lock().lines() {
        let line = line.unwrap_or_default();
        let cmd = line.trim();
        if cmd == "q" {
            break;
        }
        handle(cmd, &mut world, &mut transcript);
        render(&world, &transcript);
    }
}

fn handle(cmd: &str, world: &mut World, transcript: &mut Vec<String>) {
    let mut parts = cmd.splitn(2, ' ');
    let head = parts.next().unwrap_or("");
    let rest = parts.next().unwrap_or("");

    match head {
        "" => {}
        "reset" => {
            *world = World::new();
            transcript.clear();
            transcript.push("fresh world".into());
        }
        "sync" => {
            world.sync_all();
            world.sync_all(); // second round so both sides see each other's frames
            transcript.push("sync: flush+pull both, twice".into());
        }
        "sc" => match rest.trim().parse::<usize>().ok().and_then(scenarios::run) {
            Some((t, w)) => {
                *world = w;
                *transcript = t;
            }
            None => transcript.push(format!("no such scenario ({})", scenarios::MENU)),
        },
        "a" | "b" => {
            let (this, server) = match head {
                "a" => (&mut world.a, &mut world.server),
                _ => (&mut world.b, &mut world.server),
            };
            replica_cmd(this, server, rest, transcript);
        }
        _ => transcript.push(format!("unknown command {cmd:?}")),
    }
    if transcript.len() > 12 {
        let drop = transcript.len() - 12;
        transcript.drain(0..drop);
    }
}

fn replica_cmd(r: &mut Replica, server: &mut server::Server, rest: &str, transcript: &mut Vec<String>) {
    let mut parts = rest.splitn(2, ' ');
    let verb = parts.next().unwrap_or("");
    let arg = parts.next().unwrap_or("");
    let name = r.name.clone();
    match verb {
        "i" => {
            let mut p = arg.splitn(2, ' ');
            if let (Some(pos), Some(text)) = (p.next().and_then(|s| s.parse().ok()), p.next()) {
                r.insert(pos, text);
            } else {
                transcript.push("usage: a i <pos> <text>".into());
            }
        }
        "app" => r.insert(usize::MAX, arg),
        "d" => {
            let mut p = arg.split(' ');
            if let (Some(s), Some(e)) = (
                p.next().and_then(|s| s.parse().ok()),
                p.next().and_then(|s| s.parse().ok()),
            ) {
                r.delete(s, e);
            } else {
                transcript.push("usage: a d <start> <end>".into());
            }
        }
        "x" => r.external_edit(arg),
        "off" => {
            r.online = false;
            transcript.push(format!("{name} offline"));
        }
        "on" => {
            r.online = true;
            transcript.push(format!("{name} online"));
        }
        "f" => match r.flush(server) {
            Ok(Some(n)) => transcript.push(format!("{name} flushed {n} B")),
            Ok(None) => transcript.push(format!("{name}: nothing to flush")),
            Err(e) => transcript.push(format!("{name}: {e}")),
        },
        "p" => match r.pull(server) {
            Ok(n) => transcript.push(format!("{name} pulled {n} frame(s)")),
            Err(e) => transcript.push(format!("{name}: {e}")),
        },
        "crash" => r.crash_and_restore(arg.trim() == "ack"),
        _ => transcript.push("verbs: i app d x off on f p crash [ack]".into()),
    }
}

fn render(world: &World, transcript: &[String]) {
    print!("\x1b[2J\x1b[H");
    println!("{B}crdt-sync-poc{X}  {D}diamond-types over an opaque op log — PROTOTYPE{X}");
    println!(
        "{B}server{X}  {} frames, {} B total  {D}(sees only ciphertext){X}",
        world.server.len(),
        world.server.total_bytes()
    );
    let badge = if world.converged() {
        format!("{G}{B}CONVERGED ✓{X}")
    } else {
        format!("{Y}diverged / in flight{X}")
    };
    println!("{B}state{X}   {badge}");
    println!();
    for r in [&world.a, &world.b] {
        let status = if r.online {
            format!("{G}online{X}")
        } else {
            format!("{R}OFFLINE{X}")
        };
        let lag = world.server.len() - r.pull_offset;
        println!(
            "{B}[{}]{X} {status}  {D}offset {}/{} ({} behind){}{X}",
            r.name,
            r.pull_offset,
            world.server.len(),
            lag,
            if r.unflushed() { ", unflushed ops" } else { "" },
        );
        let shown: String = r.file.chars().take(220).collect();
        println!("  {:?}{}", shown, if r.file.chars().count() > 220 { " …" } else { "" });
        for e in &r.events {
            println!("  {D}· {e}{X}");
        }
        println!();
    }
    println!("{B}log{X}");
    for line in transcript {
        let color = if line.starts_with("PASS") {
            G
        } else if line.starts_with("FAIL") {
            R
        } else {
            D
        };
        println!("  {color}{line}{X}");
    }
    println!();
    println!("{D}cmds: [a|b] i <pos> <txt> · app <txt> · d <s> <e> · x <new file txt> · off/on · f · p · crash [ack]{X}");
    println!("{D}      sync · sc <n> ({}) · reset · q{X}", scenarios::MENU);
}
