//! The exported TypeScript approval wire types match the expected roots and their
//! named dependencies exactly. `expected_wire_roots!` comes from the parent's textual scope.

pub(crate) fn check_expected_typescript_roots(typescript: &str) {
    // These exported dependencies are exercised inside the standalone roots and
    // concrete generic instantiations. This inventory also detects added exports.
    let dependencies = [
        "ApprovalDestination",
        "ApprovalGrantLeaseId",
        "ApprovalLeaseTargetKind",
        "ApprovalListReply",
        "ApprovalNotice",
        "ApprovalNoticeReply",
        "ApprovalSessionCall",
        "ApprovalSummaryEnding",
        "ApprovalSummaryState",
        "DecideApprovalAsSessionReply",
        "DecideApprovalAsSessionRequest",
        "InvalidAnswer",
        "ListApprovalsForSessionReply",
        "ListApprovalsForSessionRequest",
        "PassOnApprovalReply",
        "PassOnApprovalRequest",
        "ReadApprovalForSessionReply",
        "ReadApprovalForSessionRequest",
        "RequestKind",
        "RequestSummary",
        "ApprovalOffer",
        "ApprovalRequestId",
        "ApprovalWindowFields",
        "Attachment",
        "AttachmentKind",
        "CancelReason",
        "ChoiceOption",
        "ChoiceOptions",
        "DecideReplyWire",
        "Description",
        "DestinationEnding",
        "EndingViewWire",
        "GiverDecision",
        "HolderEnding",
        "Label",
        "Location",
        "MultiChoiceSelection",
        "MultiChoiceSelectionFields",
        "OfferedOption",
        "OfferedOptionId",
        "OfferedOptions",
        "OptionEffect",
        "ProposedChange",
        "ProviderCancellation",
        "ProviderAnswer",
        "ProviderEndingView",
        "ProviderStopCause",
        "QuestionAnswer",
        "QuestionAnswerValue",
        "QuestionField",
        "QuestionFieldAnswers",
        "QuestionFieldId",
        "QuestionFields",
        "QuestionNumber",
        "RequestStateView",
        "RequestViewFields",
        "RetainedOptionStorage",
        "RouterRunId",
        "StandingEnding",
        "Subject",
        "Title",
        "ToolInput",
        "ToolKind",
        "ToolRequestOffer",
        "TransientOptionStorage",
        "WaitingStatus",
    ];
    let mut expected: std::collections::BTreeSet<_> = dependencies.into_iter().collect();
    macro_rules! check_export {
        ($wire_type:ident, $($specimen:expr),+ $(,)?) => {
            expected.insert(stringify!($wire_type));
            let declaration = concat!("export type ", stringify!($wire_type), " =");
            assert!(
                typescript.lines().any(|line| line.starts_with(declaration)),
                "missing TypeScript wire root {}",
                stringify!($wire_type)
            );
        };
    }
    expected_wire_roots!(check_export);
    let observed: std::collections::BTreeSet<_> = typescript
        .lines()
        .filter_map(|line| line.strip_prefix("export type "))
        .filter_map(|line| line.split(['<', ' ', '=']).next())
        .map(|name| {
            name.strip_suffix("_Serialize")
                .or_else(|| name.strip_suffix("_Deserialize"))
                .unwrap_or(name)
        })
        .collect();
    assert_eq!(
        observed, expected,
        "exported approval wire type inventory changed"
    );
}
