//! What the built-in demos open to the network: nothing. Windows Firewall asks the user about a
//! program that opens a port on more than loopback (`model/ports.rs`).

use std::collections::BTreeSet;
use std::process::Command;

use vt_protocol::{Protocol, Role};

use super::*;

/// Names the one demo to run in this process; unset, every demo runs in a process of its own.
const DEMO: &str = "VOLTRUS_TEST_DEMO";
/// How long a running demo's sockets are watched: the sessions poll, renew and answer meanwhile.
const WATCHED: Duration = Duration::from_secs(2);
/// Another program can take the port between the demo's check and its bind.
const ATTEMPTS: usize = 3;

/// Every demo, each in a fresh process, so a port another test holds is not counted as the demo's.
#[gpui::test]
fn the_demos_open_ports_on_loopback_only(cx: &mut TestAppContext) {
    if let Ok(name) = std::env::var(DEMO) {
        let protocol = Protocol::ALL
            .iter()
            .copied()
            .find(|protocol| protocol.name() == name)
            .expect("a protocol");
        return on_loopback_only(protocol, cx);
    }
    let program = std::env::current_exe().expect("this test's program");
    let runs: Vec<_> = Protocol::ALL
        .iter()
        // The demo historian is a file and the demo peripherals are simulated: no ports.
        .filter(|protocol| !matches!(protocol, Protocol::Historian | Protocol::Ble))
        .map(|protocol| {
            let run = Command::new(&program)
                .args([
                    "--exact",
                    "ui_tests::demo_sockets::the_demos_open_ports_on_loopback_only",
                    "--nocapture",
                ])
                .env(DEMO, protocol.name())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .expect("the test starts again");
            (protocol.name(), run)
        })
        .collect();
    let mut failed = Vec::new();
    for (name, run) in runs {
        let output = run.wait_with_output().expect("the demo's test ends");
        let said = String::from_utf8_lossy(&output.stdout);
        // A renamed test would run nothing and pass.
        if !output.status.success() || !said.contains("1 passed") {
            failed.push(format!(
                "── {name}\n{said}{}",
                String::from_utf8_lossy(&output.stderr)
            ));
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

fn on_loopback_only(protocol: Protocol, cx: &mut TestAppContext) {
    let (model, cx) = open(cx);
    let mut seen = BTreeSet::new();
    let mut started = Vec::new();
    for attempt in 1..=ATTEMPTS {
        let before = model.read_with(cx, |model, _| model.workspace.connections.len());
        model.update(cx, |model, cx| model.start_demo(protocol, cx));
        started = model.read_with(cx, |model, _| {
            model.workspace.connections[before..]
                .iter()
                .map(|saved| (saved.id, saved.spec.role(), saved.spec.address()))
                .collect()
        });
        assert!(!started.is_empty(), "the demo added its connections");
        let mut lost_port = false;
        wait(cx, "the demo runs", |cx| {
            seen.extend(own_ports());
            model.read_with(cx, |model, _| {
                let states: Vec<&SessionState> = started
                    .iter()
                    .filter_map(|(id, ..)| model.live.get(id).map(|live| &live.state))
                    .collect();
                lost_port = states.iter().any(|state| {
                    matches!(state, SessionState::Closed { error: Some(error) } if error.contains("in use"))
                });
                lost_port
                    || (states.len() == started.len() && states.iter().all(|state| state.is_live()))
            })
        });
        if !lost_port {
            break;
        }
        assert!(attempt < ATTEMPTS, "no port for the demo");
    }
    let running = Instant::now();
    wait(cx, "the demo was watched", |_| {
        seen.extend(own_ports());
        running.elapsed() >= WATCHED
    });

    // The simulator's own port is there, so the list is this process's.
    if !matches!(protocol, Protocol::Serial | Protocol::Can) {
        for (_, role, address) in &started {
            if *role == Role::Simulator {
                assert!(seen.contains(address), "{address} is not among {seen:?}");
            }
        }
    }
    let open: Vec<&String> = seen
        .iter()
        .filter(|address| !address.starts_with("127.") && !address.starts_with("[::1]"))
        .collect();
    assert!(
        open.is_empty(),
        "{} opened {open:?} to the network",
        protocol.name()
    );
}

/// The addresses this process listens on (TCP) or receives at (UDP), as the system lists them.
#[cfg(target_os = "macos")]
fn own_ports() -> Vec<String> {
    let pid = std::process::id().to_string();
    ["-iTCP", "-iUDP"]
        .into_iter()
        .flat_map(|kind| {
            let mut lsof = Command::new("/usr/sbin/lsof");
            lsof.args(["-nP", "-a", "-p", &pid, kind, "-Fn"]);
            if kind == "-iTCP" {
                lsof.arg("-sTCP:LISTEN");
            }
            let output = lsof.output().expect("lsof runs");
            String::from_utf8_lossy(&output.stdout)
                .lines()
                // "n127.0.0.1:47808", or "n*:47808" on every interface.
                .filter_map(|line| line.strip_prefix('n'))
                .filter_map(|name| name.split("->").next())
                // A UDP socket made and not bound yet.
                .filter(|name| *name != "*:*")
                .map(str::to_owned)
                .collect::<Vec<_>>()
        })
        .collect()
}

#[cfg(windows)]
fn own_ports() -> Vec<String> {
    let pid = std::process::id().to_string();
    let output = Command::new("netstat")
        .args(["-a", "-n", "-o"])
        .output()
        .expect("netstat runs");
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| {
            // "TCP 127.0.0.1:5020 0.0.0.0:0 LISTENING 4242", "UDP 127.0.0.1:47808 *:* 4242"
            let words: Vec<&str> = line.split_whitespace().collect();
            let (&kind, &local, &remote) = (words.first()?, words.get(1)?, words.get(2)?);
            let waits = kind == "UDP" || (kind == "TCP" && remote.ends_with(":0"));
            (waits && words.last() == Some(&pid.as_str())).then(|| local.to_owned())
        })
        .collect()
}

#[cfg(target_os = "linux")]
fn own_ports() -> Vec<String> {
    use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};

    let own: BTreeSet<String> = std::fs::read_dir("/proc/self/fd")
        .expect("this process's files")
        .filter_map(|file| std::fs::read_link(file.ok()?.path()).ok())
        .filter_map(|link| {
            let link = link.to_string_lossy().into_owned();
            Some(link.strip_prefix("socket:[")?.strip_suffix(']')?.to_owned())
        })
        .collect();
    // An address is its 32-bit words in this computer's byte order, then the port.
    let address = |text: &str| -> Option<SocketAddr> {
        let (ip, port) = text.split_once(':')?;
        let port = u16::from_str_radix(port, 16).ok()?;
        let mut bytes = Vec::new();
        for start in (0..ip.len()).step_by(8) {
            let word = u32::from_str_radix(ip.get(start..start + 8)?, 16).ok()?;
            bytes.extend(word.to_ne_bytes());
        }
        if let Ok(v4) = <[u8; 4]>::try_from(bytes.as_slice()) {
            return Some((Ipv4Addr::from(v4), port).into());
        }
        let v6 = <[u8; 16]>::try_from(bytes.as_slice()).ok()?;
        Some((Ipv6Addr::from(v6), port).into())
    };
    ["tcp", "tcp6", "udp", "udp6"]
        .into_iter()
        .flat_map(|kind| {
            let table = std::fs::read_to_string(format!("/proc/net/{kind}")).unwrap_or_default();
            table
                .lines()
                .skip(1)
                .filter_map(|line| {
                    let words: Vec<&str> = line.split_whitespace().collect();
                    // 0A is LISTEN; the tenth column is the socket's inode.
                    let waits = kind.starts_with("udp") || *words.get(3)? == "0A";
                    (waits && own.contains(*words.get(9)?))
                        .then(|| address(words[1]))
                        .flatten()
                })
                .map(|address| address.to_string())
                .collect::<Vec<_>>()
        })
        .collect()
}
