//! The checks between a live `hello` and `welcome` (`routes::live::admit`): hello signatures and proof of
//! work. The first byte picks the input: a `hello` decoded from the rest, a correctly signed one carrying a
//! fuzzed registration, or a signed one with a proof of work over a real challenge and a fuzzed nonce. Never
//! panics, whatever the answer.
#![no_main]

use std::net::{IpAddr, Ipv4Addr};
use std::sync::{Arc, OnceLock};

use hf_crypto::keys::{MailboxKey, NodeKey, Signer};
use hf_proto::relay::{LiveHello, LiveToRelay, PowSolution, Registration};
use hf_relay::config::Config;
use hf_relay::routes::{live::admit, register::new_challenge};
use hf_relay::state::{Clock, State};
use libfuzzer_sys::fuzz_target;

const ORIGIN: &str = "https://relay.fuzz";
const NONCE: [u8; 32] = [7; 32];

struct Rig {
    state: Arc<State>,
    runtime: tokio::runtime::Runtime,
}

fn rig() -> &'static Rig {
    static RIG: OnceLock<Rig> = OnceLock::new();
    RIG.get_or_init(|| {
        let mut c = Config {
            origin: ORIGIN.to_owned(),
            ..Config::default()
        };
        c.dev = true;
        c.pow.memory_kib = 8;
        c.pow.bits = 1;
        c.limits.registrations_per_ip_hour = u32::MAX / 2;
        let (clock, _) = Clock::manual(1_800_000_000);
        Rig {
            state: State::new(c, clock).unwrap(),
            runtime: tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap(),
        }
    })
}

fn signed(registration: Option<Registration>) -> LiveHello {
    let (mailbox, node) = (MailboxKey::from_seed(&[1; 32]), NodeKey::from_seed(&[2; 32]));
    let (pk, node_id) = (mailbox.public(), node.public());
    LiveHello {
        mailbox_key: pk,
        sig: mailbox.sign_live_hello(&NONCE, ORIGIN, &node_id),
        node_id,
        registration,
        node_sig: node.sign_live_hello_proof(&NONCE, ORIGIN, &pk),
        ..LiveHello::default()
    }
}

fuzz_target!(|data: &[u8]| {
    let Some((mode, rest)) = data.split_first() else { return };
    let rig = rig();
    let hello = match mode % 3 {
        0 => match LiveToRelay::decode(rest) {
            Ok(LiveToRelay::Hello(h)) => *h,
            _ => return,
        },
        1 => signed(Registration::decode(rest).ok()),
        _ => {
            let Ok(nonce) = <[u8; 16]>::try_from(rest.get(..16).unwrap_or_default()) else { return };
            let challenge = new_challenge(&rig.state).unwrap();
            signed(Some(Registration::Pow(PowSolution {
                challenge,
                nonce,
                ..PowSolution::default()
            })))
        }
    };
    let ip = IpAddr::V4(Ipv4Addr::new(203, 0, 113, 9));
    let _ = rig.runtime.block_on(admit(&rig.state, ip, &hello, &NONCE));
});
