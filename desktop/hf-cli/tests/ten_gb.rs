//! `--ignored`: a big file (10 GB by default) goes over the direct path and over the
//! relay pipe while the receiver is killed twice, the sender twice (`--resume`) and, on the relay path,
//! the relay once. BLAKE3 matches, nothing is left behind, and neither process peaks over 200 MB.
#![allow(clippy::unwrap_used, clippy::expect_used)]
#![cfg(target_os = "linux")] // VmHWM and GNU df are Linux-only.
mod common;
use common::{home, receiver::pair};
use hf_relay::config::Config;
use hf_relay::state::{Clock, State};
use serde_json::{Value, json};
use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::io::copy_bidirectional;
use tokio::net::{TcpListener, TcpStream};
use tokio::process::{Child, Command};
use tokio::task::JoinHandle;
use tokio::time::sleep;
const MIB: u64 = 1024 * 1024;
const LIMIT_KB: u64 = 200 * 1024;
#[derive(Default)]
struct Peaks {
    hwm: [u64; 2],
}
struct Setup {
    a: PathBuf,
    b: PathBuf,
    file: PathBuf,
    root: PathBuf,
}
struct RelayCut {
    url: String,
    down: Arc<AtomicBool>,
    conns: Arc<Mutex<Vec<JoinHandle<()>>>>,
}
impl RelayCut {
    async fn cut(&self) {
        self.down.store(true, Ordering::SeqCst);
        let handles: Vec<JoinHandle<()>> = std::mem::take(&mut *self.conns.lock().unwrap());
        for handle in handles {
            handle.abort();
        }
        sleep(Duration::from_millis(500)).await;
        self.down.store(false, Ordering::SeqCst);
    }
}
async fn cuttable_relay() -> RelayCut {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let upstream = listener.local_addr().unwrap();
    let public = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", public.local_addr().unwrap());
    let mut config = Config {
        origin: url.clone(),
        ..Config::default()
    };
    config.pow.bits = 4;
    config.pow.memory_kib = 8;
    config.limits.ip_per_second = 10_000;
    config.limits.pair_per_ip_hour = 10_000;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let state = State::new(config, Clock::manual(now).0).unwrap();
    tokio::spawn(hf_relay::serve(listener, state));
    let down = Arc::new(AtomicBool::new(false));
    let conns: Arc<Mutex<Vec<JoinHandle<()>>>> = Arc::default();
    let (flag, list) = (Arc::clone(&down), Arc::clone(&conns));
    tokio::spawn(async move {
        while let Ok((mut client, _)) = public.accept().await {
            if flag.load(Ordering::SeqCst) {
                continue;
            }
            let handle = tokio::spawn(async move {
                let Ok(mut server) = TcpStream::connect(upstream).await else {
                    return;
                };
                let _ = copy_bidirectional(&mut client, &mut server).await;
            });
            list.lock().unwrap().push(handle);
        }
    });
    RelayCut { url, down, conns }
}
fn spawn_cli(home: &Path, args: &[&str], out: &Path) -> Child {
    let stdout = File::create(out).unwrap();
    let stderr = File::create(out.with_extension("err")).unwrap();
    Command::new(env!("CARGO_BIN_EXE_hf-cli"))
        .arg("--json")
        .arg("--home")
        .arg(home)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::from(stdout))
        .stderr(Stdio::from(stderr))
        .kill_on_drop(true)
        .spawn()
        .unwrap()
}
fn sample(peaks: &mut Peaks, child: &Child, sender: bool) {
    let Some(pid) = child.id() else { return };
    let Ok(text) = fs::read_to_string(format!("/proc/{pid}/status")) else {
        return;
    };
    let kb = text
        .lines()
        .find_map(|l| l.strip_prefix("VmHWM:"))
        .and_then(|l| l.split_whitespace().next())
        .and_then(|n| n.parse::<u64>().ok());
    if let Some(kb) = kb {
        let i = usize::from(!sender);
        peaks.hwm[i] = peaks.hwm[i].max(kb);
    }
}
fn fill(slice: &mut [u8], state: &mut u64) {
    for block in slice.chunks_exact_mut(8) {
        *state ^= *state >> 12;
        *state ^= *state << 25;
        *state ^= *state >> 27;
        block.copy_from_slice(&state.wrapping_mul(0x2545_f491_4f6c_dd1d).to_le_bytes());
    }
}
fn make_file(path: &Path, size: u64) {
    let chunk = usize::try_from(MIB).unwrap();
    let mut file = BufWriter::with_capacity(chunk, File::create(path).unwrap());
    let mut buf = vec![0u8; chunk];
    let mut state: u64 = 0x9e37_79b9_7f4a_7c15;
    let mut left = size;
    while left > 0 {
        let n = usize::try_from(left.min(MIB)).unwrap();
        fill(&mut buf[..n], &mut state);
        file.write_all(&buf[..n]).unwrap();
        left -= u64::try_from(n).unwrap();
    }
    file.flush().unwrap();
}
fn blake3_file(path: &Path) -> blake3::Hash {
    let mut hasher = blake3::Hasher::new();
    std::io::copy(&mut File::open(path).unwrap(), &mut hasher).unwrap();
    hasher.finalize()
}
type Progress = (String, u64, u64, bool);
fn progress(a: &Path) -> Option<Progress> {
    for entry in fs::read_dir(a.join("outgoing")).ok()?.flatten() {
        let Ok(text) = fs::read_to_string(entry.path().join("record.json")) else {
            continue;
        };
        let Ok(record) = serde_json::from_str::<Value>(&text) else {
            continue;
        };
        let objects = record["objects"].as_array().map_or(0, Vec::len);
        let delivered = record["delivered"].as_u64().unwrap_or(0);
        let sending = record["state"] == "sending";
        let tid = entry.file_name().to_string_lossy().into_owned();
        let total = u64::try_from(objects).unwrap() + 1;
        return Some((tid, delivered, total, sending));
    }
    None
}
fn threshold(total: u64, percent: u64) -> u64 {
    (total * percent / 100).clamp(2, total.saturating_sub(1))
}
fn alive(child: &mut Child, who: &str) {
    let s = child.try_wait().unwrap();
    assert!(s.is_none(), "the {who} ended before its cut ({s:?})");
}
async fn wait_receiving(out: &Path) {
    let deadline = Instant::now() + Duration::from_secs(30);
    let is_ready =
        |line: &str| serde_json::from_str::<Value>(line).is_ok_and(|v| v["receiving"] == true);
    loop {
        let text = fs::read_to_string(out).unwrap_or_default();
        if text.lines().any(is_ready) {
            return;
        }
        assert!(Instant::now() < deadline, "the receiver never started");
        sleep(Duration::from_millis(10)).await;
    }
}
async fn stop(child: &mut Child, peaks: &mut Peaks, sender: bool) {
    sample(peaks, child, sender);
    let _ = child.kill().await;
}
async fn finish_json(child: &mut Child, peaks: &mut Peaks, sender: bool, out: &Path) -> Value {
    let deadline = Instant::now() + Duration::from_mins(30);
    let status = loop {
        sample(peaks, child, sender);
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        assert!(Instant::now() < deadline, "a process did not finish");
        sleep(Duration::from_millis(10)).await;
    };
    let err = fs::read_to_string(out.with_extension("err")).unwrap_or_default();
    assert!(status.success(), "a process failed ({status}): {err}");
    let text = fs::read_to_string(out).unwrap();
    let line = text.lines().rev().find(|l| !l.trim().is_empty()).unwrap();
    serde_json::from_str(line).unwrap()
}
struct Run<'a> {
    setup: &'a Setup,
    dir: PathBuf,
    logs: PathBuf,
    peaks: Peaks,
    sender: Child,
    receiver: Child,
}
impl<'a> Run<'a> {
    async fn start(setup: &'a Setup, label: &str, via: &str) -> Self {
        let dir = setup.root.join(format!("{label}-received"));
        let logs = setup.root.join(format!("{label}-logs"));
        fs::create_dir_all(&dir).unwrap();
        fs::create_dir_all(&logs).unwrap();
        let send_out = logs.join("send1.out");
        let recv_out = logs.join("recv1.out");
        let path = setup.file.to_str().unwrap();
        let sender = spawn_cli(
            &setup.a,
            &["send", path, "--to", "b", "--via", via],
            &send_out,
        );
        let receiver = spawn_cli(
            &setup.b,
            &["receive", "--dir", dir.to_str().unwrap(), "--once"],
            &recv_out,
        );
        wait_receiving(&recv_out).await;
        Run {
            setup,
            dir,
            logs,
            peaks: Peaks::default(),
            sender,
            receiver,
        }
    }
    async fn wait(&mut self, target: Option<u64>) -> Progress {
        let deadline = Instant::now() + Duration::from_mins(30);
        loop {
            sample(&mut self.peaks, &self.sender, true);
            sample(&mut self.peaks, &self.receiver, false);
            if let Some(p) = progress(&self.setup.a)
                && ((target.is_none() && p.3 && p.1 >= 1) || target.is_some_and(|t| p.1 >= t))
            {
                return p;
            }
            alive(&mut self.sender, "sender");
            alive(&mut self.receiver, "receiver");
            assert!(Instant::now() < deadline, "the transfer stalled");
            sleep(Duration::from_millis(5)).await;
        }
    }
    async fn restart_receiver(&mut self, name: &str) {
        let out = self.logs.join(format!("{name}.out"));
        let dir = self.dir.to_str().unwrap();
        self.receiver = spawn_cli(&self.setup.b, &["receive", "--dir", dir, "--once"], &out);
        wait_receiving(&out).await;
    }
    fn resume_sender(&mut self, tid: &str, via: &str, name: &str) {
        let out = self.logs.join(format!("{name}.out"));
        self.sender = spawn_cli(
            &self.setup.a,
            &["send", "--resume", tid, "--via", via],
            &out,
        );
    }
    async fn check(&mut self, via: &str) {
        let send_out = self.logs.join("send3.out");
        let recv_out = self.logs.join("recv3.out");
        let sent = finish_json(&mut self.sender, &mut self.peaks, true, &send_out).await;
        let received = finish_json(&mut self.receiver, &mut self.peaks, false, &recv_out).await;
        let name = self.setup.file.file_name().unwrap().to_str().unwrap();
        let size = fs::metadata(&self.setup.file).unwrap().len();
        assert_eq!(sent["sent"], name, "{sent}");
        assert_eq!(sent["bytes"], size, "{sent}");
        assert_eq!(sent["path"], via, "{sent}");
        assert_eq!(sent["confirmed"], true, "{sent}");
        assert_eq!(received["received"], json!([name]), "{received}");
        assert_eq!(received["bytes"], size, "{received}");
        let got = self.dir.join(name);
        assert_eq!(blake3_file(&self.setup.file), blake3_file(&got), "{via}");
        let outgoing = self.setup.a.join("outgoing");
        assert_eq!(fs::read_dir(outgoing).unwrap().count(), 0);
        assert!(!self.dir.join(".homeflight-partial").exists());
        let mut names: Vec<String> = fs::read_dir(&self.dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(names, [name.to_owned()], "leftovers in the receive folder");
        assert!(
            self.peaks.hwm[0] < LIMIT_KB,
            "{via}: sender peak over 200 MB"
        );
        assert!(
            self.peaks.hwm[1] < LIMIT_KB,
            "{via}: receiver peak over 200 MB"
        );
        fs::remove_file(got).unwrap();
        fs::remove_dir_all(&self.dir).unwrap();
    }
}
async fn scenario(
    setup: &Setup,
    label: &str,
    via: &str,
    cut_relay: bool,
    relay: &RelayCut,
) -> (Duration, Peaks) {
    let started = Instant::now();
    let mut run = Run::start(setup, label, via).await;
    let ready = run.wait(None).await;
    let (total, tid) = (ready.2, ready.0);
    let d = u64::from(cut_relay);
    let (r1, s1, r2, s2) = (15 - 3 * d, 35 - 8 * d, 58 - d, 78 - 6 * d);
    run.wait(Some(threshold(total, r1))).await;
    stop(&mut run.receiver, &mut run.peaks, false).await;
    run.restart_receiver("recv2").await;
    run.wait(Some(threshold(total, s1))).await;
    stop(&mut run.sender, &mut run.peaks, true).await;
    run.resume_sender(&tid, via, "send2");
    if cut_relay {
        run.wait(Some(threshold(total, 42))).await;
        relay.cut().await;
    }
    run.wait(Some(threshold(total, r2))).await;
    stop(&mut run.receiver, &mut run.peaks, false).await;
    run.restart_receiver("recv3").await;
    run.wait(Some(threshold(total, s2))).await;
    stop(&mut run.sender, &mut run.peaks, true).await;
    run.resume_sender(&tid, via, "send3");
    run.check(via).await;
    (started.elapsed(), run.peaks)
}
fn free_bytes(dir: &Path) -> u64 {
    let out = std::process::Command::new("df")
        .args(["-B1", "--output=avail"])
        .arg(dir)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    text.lines().nth(1).unwrap().trim().parse().unwrap()
}
fn work_dir(size: u64) -> tempfile::TempDir {
    let big = PathBuf::from(std::env::var("HF_BIG_DIR").expect("HF_BIG_DIR is required"));
    fs::create_dir_all(&big).unwrap();
    let need = size.checked_mul(3).unwrap();
    let free = free_bytes(&big);
    assert!(
        free >= need,
        "{} has {free} bytes free; it needs three times the size: {need}",
        big.display()
    );
    tempfile::Builder::new()
        .prefix("ten-gb-")
        .tempdir_in(&big)
        .unwrap()
}
fn report(label: &str, size: u64, elapsed: Duration, peaks: &Peaks) {
    let millis = elapsed.as_millis().max(1);
    let mib_s = u128::from(size) * 1000 / u128::from(MIB) / millis;
    eprintln!(
        "{label}: {size} bytes in {:.1} s ({mib_s} MiB/s), peak sender {} MiB, receiver {} MiB",
        elapsed.as_secs_f64(),
        peaks.hwm[0] / 1024,
        peaks.hwm[1] / 1024
    );
}
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs HF_BIG_DIR with three times HF_BIG_GB of free space"]
async fn a_big_file_crosses_direct_and_relay_with_cuts() {
    let gb = std::env::var("HF_BIG_GB").unwrap_or_else(|_| "10".into());
    let gb: u64 = gb.parse().expect("HF_BIG_GB must be a number of gigabytes");
    let size = gb.checked_mul(1024 * MIB).expect("HF_BIG_GB is too large");
    let dir = work_dir(size);
    let file = dir.path().join("big.bin");
    make_file(&file, size);
    let relay = cuttable_relay().await;
    let a = home(dir.path(), "a", &relay.url).await;
    let b = home(dir.path(), "b", &relay.url).await;
    pair(&a, &b).await;
    let setup = Setup {
        a,
        b,
        file,
        root: dir.path().to_path_buf(),
    };
    for (label, via, cut) in [("direct", "direct", false), ("relay", "relay", true)] {
        let (elapsed, peaks) = scenario(&setup, label, via, cut, &relay).await;
        report(label, size, elapsed, &peaks);
    }
}
