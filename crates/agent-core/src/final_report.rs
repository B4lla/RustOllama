//! Metadata-only final result manifest. It binds a trusted review and its
//! evidence to the final journal frame. It is not a semantic fact checker,
//! authenticated signature, proof of OS effects, or retention of raw bytes.
use crate::journal::{self, Identity, JournalError, ReceiptMetadata, State};
use crate::resilience::{ClaimKind, ReceiptState};
use crate::tools::{MAX_WIRE_BYTES, digest};
use crate::{Harness, Revision};
use ai_domain::{EvidenceId, RunState};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;

pub const MAX_REPORT_BYTES: usize = 2 * 1024 * 1024;
type Result<T> = std::result::Result<T, JournalError>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Fact,
    Inference,
    Proposal,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Claim {
    pub start: usize,
    pub end: usize,
    pub kind: Kind,
    pub evidence: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Report {
    pub version: u32,
    pub identity: Identity,
    pub revision: Revision,
    pub text_sha256: [u8; 32],
    pub text_bytes: usize,
    pub confirmed_tokens: u64,
    pub claims: Vec<Claim>,
    /// Unique referenced receipts ordered by evidence ID. No raw outputs.
    pub receipts: Vec<ReceiptMetadata>,
}

impl Report {
    pub fn encode(&self) -> Result<Vec<u8>> {
        let bytes = serde_json::to_vec(self).map_err(|_| JournalError::Integrity)?;
        if bytes.len() > MAX_REPORT_BYTES {
            return Err(JournalError::Capacity);
        }
        Ok(bytes)
    }

    /// Versioned canonical serialization, including scope and byte ranges.
    pub fn fingerprint(&self) -> Result<[u8; 32]> {
        let mut bytes = b"agent-final-report/v1\0".to_vec();
        bytes.extend(self.encode()?);
        Ok(digest(&bytes))
    }
}

pub(crate) fn build(h: &Harness, identity: &Identity) -> Result<Report> {
    if h.state() != RunState::Completed || !h.usage_known() {
        return Err(JournalError::Integrity);
    }
    let text = h.final_text().ok_or(JournalError::Integrity)?;
    let review = h.final_review().ok_or(JournalError::Integrity)?;
    if !h.check_final_review(text, review) {
        return Err(JournalError::Integrity);
    }
    let mut receipts = BTreeMap::new();
    let mut claims = Vec::new();
    for claim in &review.claims {
        let mut evidence = Vec::new();
        for id in &claim.evidence {
            let r = h
                .receipts()
                .iter()
                .find(|r| r.evidence == *id && r.state == ReceiptState::Success)
                .ok_or(JournalError::Integrity)?;
            receipts.insert(id.as_str().to_owned(), journal::receipt_metadata(r));
            evidence.push(id.as_str().to_owned());
        }
        claims.push(Claim {
            start: claim.start,
            end: claim.end,
            kind: match claim.kind {
                ClaimKind::Fact => Kind::Fact,
                ClaimKind::Inference => Kind::Inference,
                ClaimKind::Proposal => Kind::Proposal,
            },
            evidence,
        });
    }
    Ok(Report {
        version: 1,
        identity: identity.clone(),
        revision: review.revision,
        text_sha256: review.text_sha256,
        text_bytes: text.len(),
        confirmed_tokens: h.confirmed_tokens(),
        claims,
        receipts: receipts.into_values().collect(),
    })
}

/// Verify externally retained report and response bytes against the actual
/// terminal journal. Caller authenticates the source, scope and read access.
/// No artifact body is opened here; hashes attest correlation, not physical
/// truth. Old completed journals lack the report commitment and fail closed.
pub fn verify(
    journal_bytes: impl Read,
    expected: &Identity,
    report_bytes: impl Read,
    text: &str,
) -> Result<Report> {
    let recovery = journal::recover(journal_bytes, expected)?;
    let last = &recovery.last;
    if last.state != State::Completed || !recovery.usage_known {
        return Err(JournalError::Integrity);
    }
    let commitment = last.final_report_hash.ok_or(JournalError::Integrity)?;
    let mut bytes = Vec::new();
    report_bytes
        .take(MAX_REPORT_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_REPORT_BYTES {
        return Err(JournalError::Capacity);
    }
    let report: Report = serde_json::from_slice(&bytes).map_err(|_| JournalError::Integrity)?;
    if report.version != 1
        || &report.identity != expected
        || report.revision != last.revision
        || Some(report.text_sha256) != last.final_hash
        || report.confirmed_tokens != last.confirmed_tokens
        || report.text_bytes != text.len()
        || text.trim().is_empty()
        || text.len() > MAX_WIRE_BYTES
        || text.contains('\0')
        || digest(text.as_bytes()) != report.text_sha256
        || report.fingerprint()? != commitment
        || report.claims.is_empty()
        || report.claims.len() > 128
    {
        return Err(JournalError::Integrity);
    }

    let mut end = 0;
    let mut used = BTreeSet::new();
    for claim in &report.claims {
        if claim.start != end
            || claim.start >= claim.end
            || text.get(claim.start..claim.end).is_none()
            || claim.evidence.len() > 16
            || (claim.kind == Kind::Fact && claim.evidence.is_empty())
        {
            return Err(JournalError::Integrity);
        }
        let mut local = BTreeSet::new();
        for id in &claim.evidence {
            if EvidenceId::parse(id).is_err() || !local.insert(id.as_str()) {
                return Err(JournalError::Integrity);
            }
            used.insert(id.as_str());
        }
        end = claim.end;
    }
    if end != text.len() || used.len() != report.receipts.len() {
        return Err(JournalError::Integrity);
    }

    let all: Vec<_> = recovery
        .records
        .iter()
        .filter_map(|r| r.receipt.as_ref())
        .collect();
    let first = all
        .iter()
        .rposition(|r| {
            r.result == "success"
                && matches!(
                    r.binding.kind.as_str(),
                    "replace" | "create" | "command" | "git_mutation"
                )
        })
        .unwrap_or(0);
    for (id, receipt) in used.into_iter().zip(&report.receipts) {
        if receipt.evidence != id
            || receipt.result != "success"
            || receipt.revision != report.revision
            || !all[first..].iter().any(|r| *r == receipt)
        {
            return Err(JournalError::Integrity);
        }
    }
    Ok(report)
}
