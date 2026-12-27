//! Older-Mac (`vocabulary < 2`, `v0.1.256` and `v0.1.257`) offer projection
//! and decision guard. Sending (`mac_vocabulary_downgrade`) and deciding
//! (`decide_as_session`) both call [`older_form`] so they can never drift apart.

use std::collections::BTreeSet;

use crate::{
    Answer, ApprovalOffer, DESCRIPTION_MAX_CHARACTERS, Description, DestinationEnding,
    InvalidAnswer, LABEL_MAX_CHARACTERS, Label, OfferView, OfferedOption, OfferedOptionId,
    OfferedOptions, OptionEffect, OptionLifetime, QuestionAnswer, QuestionField, QuestionFieldId,
    QuestionFields, QuestionOffer, RequestStateView, RequestView, StandingEnding,
    TITLE_MAX_CHARACTERS, Title, approval_request_views::RequestViewFields,
};

/// Exact reader limits enforced by shipped `v0.1.256` and `v0.1.257` Macs.
/// Kept beside [`older_form`] because JSON Schema cannot observe `TryFrom`
/// character and ordinal caps.
pub const OLDER_MAC_TITLE_MAX_CHARACTERS: usize = TITLE_MAX_CHARACTERS;
pub const OLDER_MAC_DESCRIPTION_MAX_CHARACTERS: usize = DESCRIPTION_MAX_CHARACTERS;
pub const OLDER_MAC_LABEL_MAX_CHARACTERS: usize = LABEL_MAX_CHARACTERS;
pub const OLDER_MAC_MAX_OPTION_ORDINAL: u8 = 16;
pub const OLDER_MAC_MAX_OFFERED_OPTIONS: usize = OLDER_MAC_MAX_OPTION_ORDINAL as usize;
pub const OLDER_MAC_MAX_FIELD_ORDINAL: u8 = 32;
pub const OLDER_MAC_MAX_QUESTION_FIELDS: usize = OLDER_MAC_MAX_FIELD_ORDINAL as usize;

/// Plain sentence shown to a parent agent on a Mac whose Router is below
/// vocabulary 2 whenever an offer cannot be shown in full.
pub const OLDER_MAC_NOTICE: &str =
    "This Mac's Router is too old to show this request in full. Update it, or pass it on.";

/// Returned when an offer requires an older-Mac projection that could not be
/// constructed. Callers must fail closed (refuse the send or decision) and
/// never treat this as "send unchanged".
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[error("cannot project approval offer into the older Mac form")]
pub struct OlderFormUnavailable;

pub(crate) fn chars_within(text: &str, maximum: usize) -> bool {
    text.chars().take(maximum + 1).count() <= maximum
}

/// Returns the `v0.1.256`/`v0.1.257`-readable form of `offer`:
/// - `Ok(None)`: `offer` already goes out unchanged.
/// - `Ok(Some(adapted))`: `offer` must be replaced by `adapted` for Macs below vocabulary 2.
/// - `Err(OlderFormUnavailable)`: projection failed; callers must fail closed.
///
/// - A tool request always has an older form (`providerApproval`) offering only
///   declining/aborting options the old reader accepts, or a single substitute
///   `Decline` option if none are left.
/// - A question exceeding any `v0.1.256`/`v0.1.257` limit (prompt, field
///   description, label, option count/id, or field count/id) becomes the notice
///   prompt with one optional text field (`field_id = 1`).
/// - Everything else has none.
pub fn older_form(offer: &OfferView) -> Result<Option<OfferView>, OlderFormUnavailable> {
    match offer {
        OfferView::ProviderApproval { .. } => Ok(None),
        OfferView::ToolRequest { offer } => {
            let title_text = offer
                .tool()
                .filter(|name| {
                    !name.is_empty() && chars_within(name, OLDER_MAC_TITLE_MAX_CHARACTERS)
                })
                .unwrap_or("Tool request");
            let title = Title::new(title_text).map_err(|_| OlderFormUnavailable)?;
            let description =
                Some(Description::new(OLDER_MAC_NOTICE).map_err(|_| OlderFormUnavailable)?);
            let mut kept: Vec<OfferedOption> = offer
                .options()
                .as_slice()
                .iter()
                .filter(|option| {
                    matches!(option.effect, OptionEffect::Decline | OptionEffect::Abort)
                        && option.id.get() <= OLDER_MAC_MAX_OPTION_ORDINAL
                        && chars_within(option.label.as_str(), OLDER_MAC_LABEL_MAX_CHARACTERS)
                })
                .cloned()
                .collect();
            if kept.is_empty() {
                let used: BTreeSet<u8> = offer
                    .options()
                    .as_slice()
                    .iter()
                    .map(|option| option.id.get())
                    .collect();
                let substitute_id = (1..=OLDER_MAC_MAX_OPTION_ORDINAL)
                    .find(|id| !used.contains(id))
                    .unwrap_or(1);
                let id = OfferedOptionId::new(substitute_id).map_err(|_| OlderFormUnavailable)?;
                let label = Label::new("Decline").map_err(|_| OlderFormUnavailable)?;
                kept.push(OfferedOption {
                    id,
                    label,
                    effect: OptionEffect::Decline,
                    lasts: OptionLifetime::ThisRequest {},
                });
            }
            let options = OfferedOptions::new(kept).map_err(|_| OlderFormUnavailable)?;
            let adapted = ApprovalOffer::new(title, description, None, options)
                .map_err(|_| OlderFormUnavailable)?;
            Ok(Some(OfferView::ProviderApproval { offer: adapted }))
        }
        OfferView::ProviderQuestion { offer } => {
            if question_fits_older_mac(offer) {
                return Ok(None);
            }
            let prompt = Description::new(OLDER_MAC_NOTICE).map_err(|_| OlderFormUnavailable)?;
            let field_id = QuestionFieldId::new(1).map_err(|_| OlderFormUnavailable)?;
            let label = Label::new("Note").map_err(|_| OlderFormUnavailable)?;
            let fields = QuestionFields::new(vec![QuestionField::Text {
                field_id,
                label,
                description: None,
                required: false,
            }])
            .map_err(|_| OlderFormUnavailable)?;
            let adapted = QuestionOffer::new(prompt, fields).map_err(|_| OlderFormUnavailable)?;
            Ok(Some(OfferView::ProviderQuestion { offer: adapted }))
        }
    }
}

/// Checks whether a parent session over a link with vocabulary `< 2` may submit
/// `answer` to a waiting `offer`.
///
/// Uses [`older_form`] so sending and deciding never drift apart:
/// - If `offer` has no older form (`Ok(None)`), returns `Ok(())`.
/// - If `older_form` fails (`Err`), fails closed with `InvalidAnswer::WrongKind {}`.
/// - On a tool request, only a real option whose own effect is `Decline` or
///   `Abort` goes through; everything else returns `Err` naming only an id from
///   the older form.
/// - On an oversized question, only `QuestionAnswer::Declined {}` goes through;
///   any `Answered` returns `Err(InvalidAnswer::UnofferedField)` naming the
///   older form's field id (`1`).
pub fn check_answer_for_older_mac(offer: &OfferView, answer: &Answer) -> Result<(), InvalidAnswer> {
    let older = match older_form(offer) {
        Ok(None) => return Ok(()),
        Ok(Some(older)) => older,
        Err(OlderFormUnavailable) => return Err(InvalidAnswer::WrongKind {}),
    };
    match (offer, &older, answer) {
        (
            OfferView::ToolRequest { offer: real },
            OfferView::ProviderApproval { offer: shown },
            Answer::Approval { option_id },
        ) => {
            let is_real_decline_or_abort = real.options().as_slice().iter().any(|option| {
                &option.id == option_id
                    && matches!(option.effect, OptionEffect::Decline | OptionEffect::Abort)
            });
            if is_real_decline_or_abort {
                Ok(())
            } else {
                let safe_id = shown
                    .options()
                    .as_slice()
                    .iter()
                    .find(|option| &option.id == option_id)
                    .or_else(|| shown.options().as_slice().first())
                    .map(|option| option.id.clone())
                    .ok_or(InvalidAnswer::WrongKind {})?;
                Err(InvalidAnswer::UnofferedOption { option_id: safe_id })
            }
        }
        (
            OfferView::ProviderQuestion { .. },
            OfferView::ProviderQuestion { .. },
            Answer::Question {
                answer: QuestionAnswer::Declined {},
            },
        ) => Ok(()),
        (
            OfferView::ProviderQuestion { .. },
            OfferView::ProviderQuestion { offer: shown },
            Answer::Question {
                answer: QuestionAnswer::Answered { .. },
            },
        ) => {
            let safe_field_id = shown
                .fields()
                .as_slice()
                .first()
                .map(|field| field.field_id().clone())
                .ok_or(InvalidAnswer::WrongKind {})?;
            Err(InvalidAnswer::UnofferedField {
                field_id: safe_field_id,
            })
        }
        (
            OfferView::ToolRequest { .. } | OfferView::ProviderApproval { .. },
            _,
            Answer::Question { .. },
        )
        | (OfferView::ProviderQuestion { .. }, _, Answer::Approval { .. })
        | (OfferView::ProviderApproval { .. }, _, Answer::Approval { .. })
        | (
            OfferView::ToolRequest { .. },
            OfferView::ProviderQuestion { .. } | OfferView::ToolRequest { .. },
            Answer::Approval { .. },
        )
        | (
            OfferView::ProviderQuestion { .. },
            OfferView::ProviderApproval { .. } | OfferView::ToolRequest { .. },
            Answer::Question { .. },
        ) => Err(InvalidAnswer::WrongKind {}),
    }
}

fn question_fits_older_mac(offer: &QuestionOffer) -> bool {
    if !chars_within(
        offer.prompt().as_str(),
        OLDER_MAC_DESCRIPTION_MAX_CHARACTERS,
    ) {
        return false;
    }
    let fields = offer.fields().as_slice();
    if fields.len() > OLDER_MAC_MAX_QUESTION_FIELDS {
        return false;
    }
    for field in fields {
        if field.field_id().get() > OLDER_MAC_MAX_FIELD_ORDINAL {
            return false;
        }
        if !chars_within(field.label().as_str(), OLDER_MAC_LABEL_MAX_CHARACTERS) {
            return false;
        }
        if field
            .description()
            .is_some_and(|desc| !chars_within(desc.as_str(), OLDER_MAC_DESCRIPTION_MAX_CHARACTERS))
        {
            return false;
        }
        match field {
            QuestionField::Text { .. }
            | QuestionField::Number { .. }
            | QuestionField::Boolean { .. } => {}
            QuestionField::SingleChoice { options, .. } => {
                if !choice_options_fit_older_mac(options.as_slice()) {
                    return false;
                }
            }
            QuestionField::MultiChoice { selection, .. } => {
                if !choice_options_fit_older_mac(selection.options()) {
                    return false;
                }
            }
        }
    }
    true
}

fn choice_options_fit_older_mac(options: &[crate::ChoiceOption]) -> bool {
    options.len() <= OLDER_MAC_MAX_OFFERED_OPTIONS
        && options.iter().all(|option| {
            option.option_id.get() <= OLDER_MAC_MAX_OPTION_ORDINAL
                && chars_within(option.label.as_str(), OLDER_MAC_LABEL_MAX_CHARACTERS)
        })
}

impl RequestView {
    /// Projects `self` to a `v0.1.256`/`v0.1.257`-readable view when its offer
    /// has an [`older_form`]:
    /// - `Ok(None)`: goes out unchanged.
    /// - `Ok(Some(adapted))`: adapted for Macs below vocabulary 2.
    /// - `Err(OlderFormUnavailable)`: projection failed; caller must fail closed.
    ///
    /// When ended by the reader's own answer (`Giver`), the ending becomes
    /// `Standing { Decided { by } }` so the older reader never checks the real
    /// answer against the adapted offer.
    pub fn older_mac_form(&self) -> Result<Option<Self>, OlderFormUnavailable> {
        let Some(older_offer) = older_form(&self.offer_view())? else {
            return Ok(None);
        };
        let fields = match (self.fields(), older_offer) {
            (
                RequestViewFields::ToolRequest {
                    request_id,
                    session_id,
                    state,
                    window,
                    ..
                },
                OfferView::ProviderApproval { offer },
            ) => RequestViewFields::ProviderApproval {
                request_id: request_id.clone(),
                session_id: session_id.clone(),
                offer,
                state: downgrade_ended_giver(state),
                window: *window,
            },
            (
                RequestViewFields::ProviderQuestion {
                    request_id,
                    session_id,
                    state,
                    window,
                    ..
                },
                OfferView::ProviderQuestion { offer },
            ) => RequestViewFields::ProviderQuestion {
                request_id: request_id.clone(),
                session_id: session_id.clone(),
                offer,
                state: downgrade_ended_giver(state),
                window: *window,
            },
            (RequestViewFields::ProviderApproval { .. }, _)
            | (
                RequestViewFields::ToolRequest { .. },
                OfferView::ToolRequest { .. } | OfferView::ProviderQuestion { .. },
            )
            | (
                RequestViewFields::ProviderQuestion { .. },
                OfferView::ProviderApproval { .. } | OfferView::ToolRequest { .. },
            ) => return Err(OlderFormUnavailable),
        };
        Self::try_from(fields)
            .map(Some)
            .map_err(|_| OlderFormUnavailable)
    }

    /// If `self` is an ended view carrying a `Giver` answer (for example a
    /// legacy `0.1.257` question whose unbounded answer makes the pair exceed
    /// one list page), projects it to `Standing { Decided { by } }` so the row
    /// stays visible on the list instead of blocking the page.
    #[must_use]
    pub fn standing_without_giver_answer(&self) -> Option<Self> {
        let fields = match self.fields() {
            RequestViewFields::ProviderApproval {
                request_id,
                session_id,
                offer,
                state:
                    state @ RequestStateView::Ended {
                        ending: DestinationEnding::Giver { .. },
                        ..
                    },
                window,
            } => RequestViewFields::ProviderApproval {
                request_id: request_id.clone(),
                session_id: session_id.clone(),
                offer: offer.clone(),
                state: downgrade_ended_giver(state),
                window: *window,
            },
            RequestViewFields::ToolRequest {
                request_id,
                session_id,
                offer,
                state:
                    state @ RequestStateView::Ended {
                        ending: DestinationEnding::Giver { .. },
                        ..
                    },
                window,
            } => RequestViewFields::ToolRequest {
                request_id: request_id.clone(),
                session_id: session_id.clone(),
                offer: offer.clone(),
                state: downgrade_ended_giver(state),
                window: *window,
            },
            RequestViewFields::ProviderQuestion {
                request_id,
                session_id,
                offer,
                state:
                    state @ RequestStateView::Ended {
                        ending: DestinationEnding::Giver { .. },
                        ..
                    },
                window,
            } => RequestViewFields::ProviderQuestion {
                request_id: request_id.clone(),
                session_id: session_id.clone(),
                offer: offer.clone(),
                state: downgrade_ended_giver(state),
                window: *window,
            },
            RequestViewFields::ProviderApproval { .. }
            | RequestViewFields::ToolRequest { .. }
            | RequestViewFields::ProviderQuestion { .. } => return None,
        };
        Self::try_from(fields).ok()
    }
}

fn downgrade_ended_giver<AcceptedAnswer, Cancellation: Copy>(
    state: &RequestStateView<AcceptedAnswer, Cancellation>,
) -> RequestStateView<AcceptedAnswer, Cancellation> {
    match state {
        RequestStateView::Waiting { status } => RequestStateView::Waiting { status: *status },
        RequestStateView::Ended {
            ending,
            ended_at,
            delivery,
        } => {
            let ending = match ending {
                DestinationEnding::Giver { decision } => DestinationEnding::Standing {
                    ending: StandingEnding::Decided {
                        by: decision.by.clone(),
                    },
                },
                DestinationEnding::Standing { ending } => DestinationEnding::Standing {
                    ending: ending.clone(),
                },
            };
            RequestStateView::Ended {
                ending,
                ended_at: *ended_at,
                delivery: *delivery,
            }
        }
    }
}
