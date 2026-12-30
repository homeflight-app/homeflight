//! Desktops whose firewall refuses what nobody asked for, as Windows does until an administrator allows
//! the app, on one network and with no relay. Two network namespaces joined by a veth pair, each with one
//! paired home; says SKIPPED without `unshare`, `ip` and `iptables`. `HF_FIREWALL_RUNS` asks for more runs.
#![cfg(feature = "iroh")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
// The print macros are captured by the test harness, and a skip must be seen.
#![allow(clippy::explicit_write)]

mod common;

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::{Duration, Instant};

use common::{delivered, options, paired_cores, until};
use hf_core::api::{Core, FileSource};
use tokio::task::block_in_place;

const ROLE: &str = "HF_FIREWALL_ROLE";
const HOMES: &str = "HF_FIREWALL_HOMES";

/// A firewall that refuses inbound lets in the answers to what went out, and of mDNS what the next ones say.
const REFUSE: &str = "iptables -P INPUT DROP \
    && iptables -A INPUT -i lo -j ACCEPT \
    && iptables -A INPUT -m conntrack --ctstate ESTABLISHED -j ACCEPT";

/// Windows, as measured on a real one: nothing sent to the group gets in, whoever asked; only what comes to
/// one port, for 3 s after that port asked the group. `recent` counts no ports, so what tells it is that it
/// is none of the 5353 ones and that the answer comes from 5353, which Windows does not demand.
const WINDOWS: &str = "iptables -A OUTPUT -d 224.0.0.251 -p udp ! --sport 5353 --dport 5353 \
        -m recent --name asked --rsource --set \
    && iptables -A INPUT -p udp --sport 5353 ! --dport 5353 \
        -m recent --name asked --rdest --rcheck --seconds 3 -j ACCEPT";

/// Linux's `ufw`: it lets in what goes to the group.
const UFW: &str = "iptables -A INPUT -d 224.0.0.251 -p udp --dport 5353 -j ACCEPT";

fn say(text: &str) {
    writeln!(std::io::stderr(), "{text}").unwrap();
}

fn sh(script: &str) {
    let status = Command::new("sh").args(["-c", script]).status().unwrap();
    assert!(status.success(), "{script}");
}

/// Runs the test `name` again, alone, as `role` in a namespace made by `unshare <flags>`.
fn again(flags: &str, name: &str, role: &str) -> Command {
    let mut command = Command::new("unshare");
    command
        .arg(flags)
        .arg(std::env::current_exe().unwrap())
        .args(["--exact", name, "--nocapture"])
        .env(ROLE, role);
    command
}

/// One of the two homes; IPv4 only, so that one firewall is enough.
struct Side {
    home: PathBuf,
    core: Option<Core>,
}

impl Side {
    fn new(name: &str) -> Self {
        let home = Path::new(&std::env::var_os(HOMES).unwrap()).join(name);
        Side { home, core: None }
    }

    async fn start(&mut self) {
        let deadline = Instant::now() + Duration::from_secs(10);
        let core = loop {
            match Core::open(options(&self.home).0) {
                Ok(core) => break core,
                Err(error) if Instant::now() >= deadline => panic!("{error}"),
                Err(_) => tokio::time::sleep(Duration::from_millis(50)).await,
            }
        };
        core.start().await;
        self.core = Some(core);
    }

    async fn stop(&mut self) {
        let core = self.core.take().unwrap();
        let asked = Instant::now();
        core.stop().await;
        let took = asked.elapsed();
        assert!(took < Duration::from_secs(4), "stop took {took:?}");
    }

    /// Sends a new file to `to` and waits for it; how long it took since the tap.
    async fn send(&self, to: &str, file: &str) -> Duration {
        let core = self.core.as_ref().unwrap();
        let path = self.home.with_file_name(file);
        std::fs::write(&path, file).unwrap();
        let tapped = Instant::now();
        let sent = core.send_files(to, vec![FileSource::Path(path)]).await;
        until(core, &sent.unwrap(), delivered).await;
        let took = tapped.elapsed();
        let inbox = self.home.with_file_name(to).join("inbox").join(file);
        assert_eq!(std::fs::read_to_string(inbox).unwrap(), file);
        took
    }
}

/// The process with `b`, which does what the one with `a` writes to it.
struct Other {
    child: Child,
    to: ChildStdin,
    from: BufReader<ChildStdout>,
}

impl Other {
    fn start(name: &str) -> Self {
        let mut child = again("-n", name, "b")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let (to, from) = (child.stdin.take().unwrap(), child.stdout.take().unwrap());
        let from = BufReader::new(from);
        let mut other = Other { child, to, from };
        other.done();
        other
    }

    fn done(&mut self) {
        block_in_place(|| {
            let mut line = String::new();
            while !line.contains("DONE") {
                line.clear();
                assert!(self.from.read_line(&mut line).unwrap() > 0, "b died");
            }
        });
    }

    fn ask(&mut self, order: &str) {
        writeln!(self.to, "{order}").unwrap();
    }

    fn tell(&mut self, order: &str) {
        self.ask(order);
        self.done();
    }
}

impl Drop for Other {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

async fn run_b() {
    let mut b = Side::new("b");
    let done = || writeln!(std::io::stdout(), "\nDONE").unwrap();
    done();
    let mut lines = std::io::stdin().lines();
    while let Some(line) = block_in_place(|| lines.next()) {
        match line.unwrap().as_str() {
            "start" => b.start().await,
            "stop" => b.stop().await,
            order => match order.strip_prefix("send ") {
                Some(file) => drop(b.send("a", file).await),
                None => sh(order),
            },
        }
        done();
    }
}

/// `a` sends to `b`, a Windows that refuses inbound; `a`, a Linux, too with `both`, and then each sends to the other at once.
async fn run_a(name: &str, both: bool) {
    let runs = std::env::var("HF_FIREWALL_RUNS").map_or(2, |runs| runs.parse().unwrap());
    let mut other = Other::start(name);
    sh(&format!(
        "ip link set lo up && ip link add va type veth peer name vb && ip link set vb netns {} \
         && ip link set va addrgenmode none && ip addr add 10.1.0.1/24 dev va && ip link set va up \
         && ip route add default dev va",
        other.child.id()
    ));
    other.tell(
        "ip link set lo up && ip link set vb addrgenmode none && ip addr add 10.1.0.2/24 dev vb \
         && ip link set vb up && ip route add default dev vb",
    );
    other.tell(&format!("{REFUSE} && {WINDOWS}"));
    if both {
        sh(&format!("{REFUSE} && {UFW}"));
    }
    let mut a = Side::new("a");
    for run in 0..runs {
        other.tell("start");
        // The other comes at once, or to one that has been on for a while.
        let late = run % 2 == 1;
        if late {
            tokio::time::sleep(Duration::from_secs(10)).await;
        }
        a.start().await;
        let took = a.send("b", &format!("a{run}.txt")).await;
        say(&format!("{name} run {run} late {late}: {took:?}"));
        assert!(took < Duration::from_secs(10), "run {run} took {took:?}");
        if both {
            other.ask(&format!("send b{run}.txt"));
        }
        let took = a.send("b", &format!("again{run}.txt")).await;
        assert!(took < Duration::from_secs(3), "connected, took {took:?}");
        if both {
            other.done();
        }
        a.stop().await;
        other.tell("stop");
    }
    if !both {
        starts_over(name, &mut a, &mut other).await;
    }
}

/// `b` changes network, then sleeps: whoever comes afterwards is heard as before.
async fn starts_over(name: &str, a: &mut Side, other: &mut Other) {
    other.tell("start");
    other.tell(
        "ip link set vb down && ip addr flush dev vb && ip addr add 10.1.0.3/24 dev vb \
         && ip link set vb up && ip route add default dev vb",
    );
    tokio::time::sleep(Duration::from_secs(22)).await;
    for run in ["moved", "slept"] {
        if run == "slept" {
            let pid = other.child.id();
            sh(&format!("kill -STOP {pid} && sleep 8 && kill -CONT {pid}"));
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
        a.start().await;
        let took = a.send("b", &format!("{run}.txt")).await;
        say(&format!("{name} {run}: {took:?}"));
        assert!(took < Duration::from_secs(10), "{run} took {took:?}");
        a.stop().await;
    }
    other.tell("stop");
}

/// Why this machine cannot run these tests, if it cannot.
fn cannot() -> bool {
    let needs = format!(
        "ip link add va type veth peer name vb && {REFUSE} && {WINDOWS} && unshare -n true"
    );
    let tried = Command::new("unshare")
        .args(["-rn", "sh", "-c", &needs])
        .output();
    !tried.is_ok_and(|out| out.status.success())
}

/// Pairs the homes here, where there is a relay, and has them meet where there is none; with `unset`,
/// they are not told of any.
async fn meet(name: &str, both: bool, unset: bool) {
    match std::env::var(ROLE).as_deref() {
        Ok("a") => return run_a(name, both).await,
        Ok(_) => return run_b().await,
        Err(_) if cannot() => return say(&format!("\nSKIPPED {name}: no namespaces or firewall")),
        Err(_) => {}
    }
    let (a, b, mut relay) = paired_cores().await;
    if unset {
        for core in [&a, &b] {
            core.edit_state(|state| state.relay = None).await.unwrap();
        }
    }
    relay.server.stop();
    drop((a, b));
    let mut again = again("-rn", name, "a");
    again.env(HOMES, relay.homes.path());
    let status = block_in_place(|| again.status()).unwrap();
    assert!(status.success(), "{name} failed in its namespace");
}

#[tokio::test(flavor = "multi_thread")]
async fn one_that_refuses_inbound_receives() {
    meet("one_that_refuses_inbound_receives", false, false).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn two_that_refuse_inbound_receive() {
    meet("two_that_refuse_inbound_receive", true, false).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn one_that_refuses_inbound_receives_with_no_relay_set() {
    let name = "one_that_refuses_inbound_receives_with_no_relay_set";
    meet(name, false, true).await;
}
