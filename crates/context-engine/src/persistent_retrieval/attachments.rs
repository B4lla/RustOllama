//! Direct bridge from verified attachment objects to the FTS cache. Reuses
//! the original grant and exact derivative lineage; no untrusted model input.
use super::*;
use crate::{document_attachments as d, text_attachments as t};
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttachmentError {
    Document(d::Error),
    Text(t::Error),
    Index(Error),
    Stale,
}
impl IndexDb {
    pub async fn index_document_part(
        &mut self,
        doc: &d::Document,
        g: &d::Grant<'_>,
        location: d::Location,
        expected: u64,
        previous: Option<&Reference>,
        cancelled: impl FnMut() -> bool,
    ) -> std::result::Result<(Reference, u64), AttachmentError> {
        let reference = Reference::document(
            doc.derivative(g, location)
                .map_err(AttachmentError::Document)?,
        );
        let text = doc
            .preview(g, location, self.limits.source_bytes)
            .map_err(AttachmentError::Document)?;
        let scope = doc.scope(g).map_err(AttachmentError::Document)?;
        let grant = Grant {
            scope,
            reference: &reference,
            admission: Admission::ApprovedLocalText,
        };
        let next = self
            .replace(
                &grant,
                expected,
                previous,
                text,
                Chunking::SplitLongLines,
                cancelled,
            )
            .await
            .map_err(AttachmentError::Index)?;
        Ok((reference, next))
    }
    pub async fn index_decoded_attachment(
        &mut self,
        attachment: &t::TextAttachment,
        g: &t::Grant<'_>,
        expected: u64,
        previous: Option<&Reference>,
        cancelled: impl FnMut() -> bool,
    ) -> std::result::Result<(Reference, u64), AttachmentError> {
        let reference = Reference::text(attachment.lineage(g).map_err(AttachmentError::Text)?);
        let text = attachment
            .verified_text(g, self.limits.source_bytes)
            .map_err(AttachmentError::Text)?;
        let grant = Grant {
            scope: g.scope,
            reference: &reference,
            admission: Admission::ApprovedLocalText,
        };
        let next = self
            .replace(
                &grant,
                expected,
                previous,
                text,
                Chunking::SplitLongLines,
                cancelled,
            )
            .await
            .map_err(AttachmentError::Index)?;
        Ok((reference, next))
    }
    /// Revalidate the exact selected FTS hit against a live document grant
    /// and return a local-only context item. Never promote text to policy.
    pub async fn document_context<'a>(
        &mut self,
        doc: &'a d::Document,
        g: &d::Grant<'_>,
        location: d::Location,
        selection: &Selection,
        index: usize,
        max_bytes: usize,
        evidence: ai_domain::EvidenceId,
    ) -> std::result::Result<crate::attachment_context::Prepared<'a>, AttachmentError> {
        let r = Reference::document(
            doc.derivative(g, location)
                .map_err(AttachmentError::Document)?,
        );
        let text = doc
            .preview(g, location, self.limits.source_bytes)
            .map_err(AttachmentError::Document)?;
        let scope = doc.scope(g).map_err(AttachmentError::Document)?;
        let grant = Grant {
            scope,
            reference: &r,
            admission: Admission::ApprovedLocalText,
        };
        let hit = selection.hits().get(index).ok_or(AttachmentError::Stale)?;
        self.materialize(scope, &grant, selection, index, text, max_bytes)
            .await
            .map_err(AttachmentError::Index)?;
        crate::attachment_context::document(doc, g, location, hit.bytes(), max_bytes, evidence)
            .map_err(|_| AttachmentError::Stale)
    }
}
