use super::write_restore_warnings;
use collaboration_client::protocol::{
    ProviderRestoreReason, ProviderSettingName, ProviderSettingNotRestored,
};

#[test]
fn each_unrestored_choice_has_one_readable_line() {
    let mut output = Vec::new();
    write_restore_warnings(&mut output, &[]).unwrap();
    assert!(output.is_empty());
    write_restore_warnings(
        &mut output,
        &[
            ProviderSettingNotRestored {
                setting: ProviderSettingName::Model,
                wanted: "X".into(),
                reason: ProviderRestoreReason::NotOffered,
            },
            ProviderSettingNotRestored {
                setting: ProviderSettingName::Effort,
                wanted: "high".into(),
                reason: ProviderRestoreReason::Refused,
            },
        ],
    )
    .unwrap();
    assert_eq!(
        String::from_utf8(output).unwrap(),
        "model X was not restored: the agent does not offer it\neffort high was not restored: the agent refused it\n"
    );
}
