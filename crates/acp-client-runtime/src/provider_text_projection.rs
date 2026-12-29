use super::{
    ActiveTextItem, ItemCorrelation, ItemProjectionError, MAX_PROMPT_OUTPUT_BYTES,
    MessageTextSoFar, ProviderItemProjection, SessionEvent, SessionItem, SessionItemKind,
    SourceItemKey, TypedItemFact, TypedTextDraft, text_family,
};
use crate::provider_item_drafts::text_body;
use agent_client_protocol::schema::v1::{ContentBlock, ContentChunk};
use std::collections::BTreeSet;

impl ProviderItemProjection {
    /// A queued prompt can take over before the agent finishes its named messages.
    /// Keep those drafts across the normal reset so late chunks extend their prefixes.
    pub(crate) fn yield_own_turn_cursors(&mut self) -> BTreeSet<String> {
        let mut drafts = std::mem::take(&mut self.typed_texts);
        self.discard_turn_local_cursors();
        let mut message_ids = BTreeSet::new();
        drafts.retain(|draft| {
            let SourceItemKey::AgentNamed(id) = &draft.correlation.source_key else {
                return false;
            };
            message_ids.insert(id.clone());
            true
        });
        self.typed_texts = drafts;
        message_ids
    }

    pub(super) fn observe_text(
        &mut self,
        chunk: &ContentChunk,
        kind: SessionItemKind,
    ) -> Result<(), ItemProjectionError> {
        let ContentBlock::Text(text) = &chunk.content else {
            self.finish_text()?;
            return Ok(());
        };
        let message_id = chunk.message_id.as_ref().map(|id| id.0.to_string());
        if self
            .active_text
            .as_ref()
            .is_some_and(|active| active.item.kind != kind || active.message_id != message_id)
        {
            self.finish_text()?;
        }
        if let Some(active) = &mut self.active_text {
            let prior = active.item.text.as_deref().unwrap_or_default();
            if prior.len().saturating_add(text.text.len()) > MAX_PROMPT_OUTPUT_BYTES {
                return Err(ItemProjectionError::OutputLimit);
            }
            active
                .item
                .text
                .get_or_insert_with(String::new)
                .push_str(&text.text);
            let updated_item = active.item.clone();
            let correlation = active.correlation.clone();
            self.emit(SessionEvent::ItemUpdated { item: updated_item })?;
            self.draft_typed_text(correlation, &text.text)
        } else {
            if text.text.len() > MAX_PROMPT_OUTPUT_BYTES {
                return Err(ItemProjectionError::OutputLimit);
            }
            let family = text_family(&kind);
            let named = message_id.clone().filter(|id| !id.is_empty());
            let correlation = match &named {
                Some(id) => ItemCorrelation {
                    family,
                    source_key: SourceItemKey::AgentNamed(id.clone()),
                },
                None => self.local_correlation(family),
            };
            let item = SessionItem {
                item_id: named.unwrap_or_else(|| uuid::Uuid::now_v7().to_string()),
                kind,
                text: Some(text.text.clone()),
            };
            self.emit(SessionEvent::ItemStarted { item: item.clone() })?;
            self.draft_typed_text(correlation.clone(), &text.text)?;
            self.active_text = Some(ActiveTextItem {
                item,
                message_id,
                correlation,
            });
            Ok(())
        }
    }

    /// Append `chunk` to the typed text item `correlation` (opening it on first sight) and
    /// draft its whole text so far. A named message resumed after another update continues
    /// its own text here, at its first place.
    fn draft_typed_text(
        &mut self,
        correlation: ItemCorrelation,
        chunk: &str,
    ) -> Result<(), ItemProjectionError> {
        let position = match self
            .typed_texts
            .iter()
            .position(|draft| draft.correlation == correlation)
        {
            Some(position) => position,
            None => {
                self.typed_texts.push(TypedTextDraft {
                    correlation,
                    text: MessageTextSoFar::default(),
                });
                self.typed_texts.len() - 1
            }
        };
        let Some(draft) = self.typed_texts.get_mut(position) else {
            return Ok(());
        };
        draft.text.append(chunk);
        let fact = TypedItemFact::Drafted {
            correlation: draft.correlation.clone(),
            body: text_body(draft.correlation.family, draft.text.bounded()),
        };
        self.emit_typed(fact)
    }

    /// Complete open typed text items: the one `ended` names (an unnamed text another
    /// update interrupted), or with `None` all of them, at the turn's end.
    pub(super) fn complete_typed_texts(
        &mut self,
        ended: Option<&ItemCorrelation>,
    ) -> Result<(), ItemProjectionError> {
        let completed = match ended {
            Some(ended) => {
                let Some(position) = self
                    .typed_texts
                    .iter()
                    .position(|draft| draft.correlation == *ended)
                else {
                    return Ok(());
                };
                vec![self.typed_texts.remove(position)]
            }
            None => std::mem::take(&mut self.typed_texts),
        };
        for draft in completed {
            self.emit_typed(TypedItemFact::Completed {
                correlation: draft.correlation,
            })?;
        }
        Ok(())
    }
}
