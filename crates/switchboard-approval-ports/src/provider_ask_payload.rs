use approval_request_protocol::{
    ApprovalOffer, HolderEnding, OfferedOptionId, PrivateEnding, ProviderCancellation,
    QuestionAnswer, QuestionOffer, ToolRequestOffer,
};

/// The checked provider offer the harness supplies, narrowing central's OfferView to ACP asks.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ProviderAskOffer {
    ProviderApproval { offer: ApprovalOffer },
    ToolRequest { offer: ToolRequestOffer },
    ProviderQuestion { offer: QuestionOffer },
}

/// The provider-only PrivateEnding that custody prepares before starting a harness reply.
///
/// Central's ProviderEndingView is a recipient projection and ProviderAnswer only carries
/// decisions. This type preserves the private holder's decision, cancellation and timeout.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ProviderAskEnding {
    ProviderApproval {
        ending: HolderEnding<OfferedOptionId, ProviderCancellation>,
    },
    ProviderQuestion {
        ending: HolderEnding<QuestionAnswer, ProviderCancellation>,
    },
}

/// Every private ending belongs to a provider ask (`initiative/D120`).
impl From<PrivateEnding> for ProviderAskEnding {
    fn from(ending: PrivateEnding) -> Self {
        match ending {
            PrivateEnding::ProviderApproval { ending } => Self::ProviderApproval { ending },
            PrivateEnding::ProviderQuestion { ending } => Self::ProviderQuestion { ending },
        }
    }
}
