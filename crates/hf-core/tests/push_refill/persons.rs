//! Wake tokens and people.

use super::*;

#[tokio::test(flavor = "multi_thread")]
async fn no_wake_token_goes_to_a_person_or_is_kept_from_one() {
    let url = relay(&PushSecret::generate(1), &dev_signer()).await;
    let mut pair = Pair::on(&url).await;
    pair.refilled().await;
    change_peer(&pair.pc, |d| d.wake_tokens.clear()).await;
    let person = |d: &mut Device| (d.kind, d.wake_sent) = (PairKind::Person, 0);
    change_peer(&pair.phone, person).await;
    // Both would bring tokens to an own device.
    set_token(&pair.phone, "another-token").await;
    pair.send_to_phone().await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(peer(&pair.phone_home()).wake_sent, 0);
    assert!(peer(&pair.pc_home()).wake_tokens.is_empty());
    // The phone gives them, and the PC has it for a person.
    change_peer(&pair.pc, |d| d.kind = PairKind::Person).await;
    change_peer(&pair.phone, |d| d.kind = PairKind::Own).await;
    set_token(&pair.phone, TOKEN).await;
    let phone = pair.phone_home();
    until("none given", || peer(&phone).wake_sent > 0).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(peer(&pair.pc_home()).wake_tokens.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_person_gets_tokens_and_has_theirs_kept_only_once_accepted() {
    let url = relay(&PushSecret::generate(1), &dev_signer()).await;
    let pair = Pair::on(&url).await;
    pair.refilled().await;
    let (pc, phone) = (pair.pc_home(), pair.phone_home());
    let person = async |core: &Core, accepted| {
        let edit = change_peer(core, |d| {
            d.kind = PairKind::Person;
            d.accepted = accepted;
        });
        edit.await;
    };
    let again = async || {
        pair.phone.stop().await;
        change_peer(&pair.phone, |d| d.wake_sent = 0).await;
        pair.phone.start().await;
    };
    // The phone has not accepted the PC: nothing is handed to it.
    person(&pair.phone, false).await;
    change_peer(&pair.pc, |d| d.wake_tokens.clear()).await;
    again().await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert!(peer(&pc).wake_tokens.is_empty());
    // The PC has not accepted the phone: what it hands over is not kept.
    person(&pair.phone, true).await;
    person(&pair.pc, false).await;
    again().await;
    until("nothing was handed", || peer(&phone).wake_sent > 0).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(peer(&pc).wake_tokens.is_empty());
    person(&pair.pc, true).await;
    again().await;
    until("no tokens came", || !peer(&pc).wake_tokens.is_empty()).await;
}
