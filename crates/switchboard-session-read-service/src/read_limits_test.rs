use super::ReadLimits;

#[test]
fn default_page_and_router_pin_caps_match_a15_and_a23() {
    let limits = ReadLimits::default();
    assert_eq!(limits.pins_total, 64);
    assert_eq!(limits.page_item_cap.get(), 64);
    assert_eq!(limits.page_byte_cap.get(), 512 * 1024);
}
