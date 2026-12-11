//! Shared, native-friendly read projection. No toolkit, IPC, or OS effects
//! are installed by this crate. Model data cannot choose a host action.
use super::consumer::{AnswerError, CopyKind, QuestionView, ToolView};
use super::conversation::Conversation;
use super::{Block, Body, Content, Error, Key};
use crate::{Harness, questions};
use ai_domain::{OwnerId, RunState};
use std::collections::BTreeSet;

pub enum FormState {
    Live(QuestionView),
    Historical {
        status: Option<questions::Status>,
        version: Option<u32>,
    },
}
pub struct BlockCard<'a> {
    pub block: &'a Block,
    pub form: Option<FormState>,
}
pub struct TurnCard<'a> {
    pub turn: u32,
    pub blocks: Vec<BlockCard<'a>>,
    pub tools: Vec<&'a ToolView>,
}
pub struct Page<'a> {
    pub state: RunState,
    pub turns: Vec<TurnCard<'a>>,
    pub next_after: Option<u32>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopyError {
    Block(Error),
    Unavailable,
}
/// Implemented by the trusted desktop host. Called only after an explicit
/// user copy action, never during rendering or on model input.
pub trait Clipboard {
    fn write_text(&mut self, literal: &str) -> Result<(), CopyError>;
}
impl Conversation {
    /// Pages contain only turns with visible blocks or tool metadata.
    /// No cached values are included for a historical/expired question.
    pub fn page<'a>(
        &'a self,
        user: &OwnerId,
        h: &'a Harness,
        now: u64,
        after: u32,
        limit: usize,
    ) -> Result<Page<'a>, Error> {
        self.host(h, user)?;
        if now < h.elapsed {
            return Err(Error::Stale);
        }
        if !(1..=8).contains(&limit) {
            return Err(Error::Bounds);
        }
        let blocks = self.blocks(user, after, 32)?;
        let mut ids: BTreeSet<u32> = blocks.iter().map(|b| b.key.context.turn).collect();
        ids.extend(
            h.tool_lifecycle
                .iter()
                .filter(|v| v.turn > after)
                .map(|v| v.turn),
        );
        let more = ids.len() > limit;
        let mut turns = Vec::new();
        for turn in ids.into_iter().take(limit) {
            let mut cards = Vec::new();
            for block in blocks
                .iter()
                .copied()
                .filter(|b| b.key.context.turn == turn)
            {
                let form = match &block.content {
                    Content::Question { key, .. } => {
                        let key = key.as_ref();
                        if let Ok(view) = self.question(&block.key, user, h, now) {
                            Some(FormState::Live(view))
                        } else {
                            let summary = h.question_history().iter().find(|s| &s.key == key);
                            let expired = h
                                .question()
                                .filter(|(r, ..)| &r.key == key && now >= r.expires_ms);
                            let (status, version) = match (summary, expired) {
                                (Some(s), _) => (Some(s.status), Some(s.version)),
                                (None, Some((_, _, v, _))) => {
                                    (Some(questions::Status::Expired), Some(v))
                                }
                                _ => (None, None),
                            };
                            Some(FormState::Historical { status, version })
                        }
                    }
                    _ => None,
                };
                cards.push(BlockCard { block, form });
            }
            let tools = h.tool_lifecycle.iter().filter(|v| v.turn == turn).collect();
            turns.push(TurnCard {
                turn,
                blocks: cards,
                tools,
            });
        }
        let next_after = if more {
            turns.last().map(|t| t.turn)
        } else {
            None
        };
        Ok(Page {
            state: h.state(),
            turns,
            next_after,
        })
    }
    pub fn copy_to(
        &self,
        key: &Key,
        user: &OwnerId,
        kind: CopyKind,
        clipboard: &mut impl Clipboard,
    ) -> Result<(), CopyError> {
        let literal = self.copy(key, user, kind).map_err(CopyError::Block)?;
        clipboard.write_text(&literal)
    }
    // The consumer provides a bounded, explicit sort/filter/page request.
    #[allow(clippy::too_many_arguments)]
    pub fn table_rows(
        &self,
        key: &Key,
        user: &OwnerId,
        column: &str,
        descending: bool,
        filter: Option<&str>,
        offset: usize,
        limit: usize,
    ) -> Result<Vec<usize>, Error> {
        let Body::Table(table) = self.visual(key, user)? else {
            return Err(Error::Schema);
        };
        table.view(column, descending, filter, offset, limit)
    }
    pub fn chart_domain(&self, key: &Key, user: &OwnerId) -> Result<Option<(i64, i64)>, Error> {
        let Body::Chart(chart) = self.visual(key, user)? else {
            return Err(Error::Schema);
        };
        chart.domain()
    }
    pub fn diagram_preview(&self, key: &Key, user: &OwnerId) -> Result<String, Error> {
        self.store(key, user)?.diagram_svg(key)
    }
    pub fn cancel_form(
        &self,
        key: &Key,
        user: &OwnerId,
        h: &mut Harness,
        now: u64,
    ) -> Result<(), AnswerError> {
        self.host(h, user)?;
        let store = self.store(key, user)?;
        let b = store
            .blocks
            .get(&key.block)
            .filter(|b| b.key == *key)
            .ok_or(Error::Stale)?;
        let Content::Question { key: q, .. } = &b.content else {
            return Err(Error::Question.into());
        };
        let q = q.as_ref();
        // Check before touching the harness clock or cancelling anything.
        if !h.question().is_some_and(|(r, ..)| &r.key == q) {
            return Err(Error::Stale.into());
        }
        Ok(h.cancel_question(now, q, user)?)
    }
}
