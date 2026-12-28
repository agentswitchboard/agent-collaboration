//! The one answer of Codex's own that each answer to an offer stands for.
use approval_request_protocol::{HolderEnding, QuestionAnswer, QuestionOffer, ToolRequestOffer};
use serde_json::Value;
use switchboard_approval_ports::{ProviderAskEnding, ProviderAskOffer, ReplyKind};

/// Only an answer matching this offer can produce a successful native response.
pub(crate) struct NativeAnswerTable {
    pub(crate) offer: ProviderAskOffer,
    pub(crate) encode: AnswerEncoder,
}

pub(crate) type AnswerEncoder = Box<dyn FnOnce(ReplyKind) -> Option<Value> + Send>;

impl NativeAnswerTable {
    pub(crate) fn form(
        offer: ProviderAskOffer,
        encode: impl FnOnce(ReplyKind) -> Option<Value> + Send + 'static,
    ) -> Self {
        Self {
            offer,
            encode: Box::new(encode),
        }
    }

    pub(crate) fn approval(offer: ToolRequestOffer, responses: Vec<Value>) -> Option<Self> {
        let options = offer.options().as_slice();
        if options.len() != responses.len() {
            return None;
        }
        let choices: Vec<_> = options
            .iter()
            .map(|option| option.id.clone())
            .zip(responses)
            .collect();
        Some(Self {
            offer: ProviderAskOffer::ToolRequest { offer },
            encode: Box::new(move |reply| {
                let ReplyKind::CentralEnding(ProviderAskEnding::ProviderApproval {
                    ending: HolderEnding::Decided { answer, .. },
                }) = reply
                else {
                    return None;
                };
                choices
                    .into_iter()
                    .find_map(|(id, value)| (id == answer).then_some(value))
            }),
        })
    }

    pub(crate) fn question(
        offer: QuestionOffer,
        encode: impl FnOnce(QuestionAnswer) -> Option<Value> + Send + 'static,
    ) -> Self {
        Self {
            offer: ProviderAskOffer::ProviderQuestion { offer },
            encode: Box::new(move |reply| {
                let ReplyKind::CentralEnding(ProviderAskEnding::ProviderQuestion {
                    ending: HolderEnding::Decided { answer, .. },
                }) = reply
                else {
                    return None;
                };
                encode(answer)
            }),
        }
    }
}
