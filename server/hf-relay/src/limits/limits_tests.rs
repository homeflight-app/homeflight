#![allow(clippy::unwrap_used)]

use super::*;

/// Every limiter allows a hit each few milliseconds here, so that a short wait makes all of them recover.
#[test]
fn a_sweep_forgets_every_address_whose_allowance_recovered() {
    let often = 1_000_000;
    let limits = Limits::new(&Config {
        ip_per_second: 1_000,
        registrations_per_ip_hour: often,
        pair_per_ip_hour: often,
        pair_invite_per_ip_hour: often,
        mailbox_per_second: 1_000,
        ..Config::default()
    });
    let (ip, now) = (IpAddr::from([192, 0, 2, 1]), 1_000_000);
    limits.check_ip(ip, now).unwrap();
    limits.check_registration(ip, now).unwrap();
    limits.check_pair(ip, now).unwrap();
    limits.check_pair_failed(ip, now).unwrap();
    limits.check_pair_invite(ip, now).unwrap();
    limits.check_mailbox([1; 16]).unwrap();
    limits.check_owner([1; 16]).unwrap();
    assert_eq!(limits.tracked(), 9, "one in each table");
    std::thread::sleep(Duration::from_millis(50));
    limits.sweep();
    assert_eq!(limits.tracked(), 0);
}
