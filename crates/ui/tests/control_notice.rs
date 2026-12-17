use battery_control::Error;
use battery_control_ui::worker::control_notice;

#[test]
fn a_write_the_device_did_not_confirm_shows_as_a_notice_not_as_success() {
    let outcome = Err(Error::NotConfirmed { wanted: "charging=false".into(), found: "charging=true".into() });
    let text = control_notice(&outcome).expect("an unconfirmed write must raise a notice");
    assert!(text.contains("did not switch"), "{text}");
    assert!(text.contains("not confirmed"), "{text}");
    assert!(text.contains("charging=false") && text.contains("charging=true"), "{text}");
}

#[test]
fn a_confirmed_write_raises_no_notice() {
    assert_eq!(control_notice(&Ok(())), None);
}
