//! What `lsh verify` re-derives of a release (`docs/21-jobs-and-setup-sheets.md`,
//! export). The artifact store already finds changed bytes, because it names
//! each file by its SHA-256. This module checks what hashing cannot: that the
//! release record, the evidence bundle and the setup sheet a release names
//! describe that result, its manifest and its program, and that the release
//! record and the sheet are stored in the canonical form their digests are
//! taken over.
//!
//! The views read only the fields the hub checks and ignore every other.

use serde::Deserialize;
use serde_json::Value;

use super::records::{PipelineResult, Release};
use crate::canonical;
use crate::error::{Error, Result};
use crate::ids::{ActorId, Digest, TenantId};

/// The fields of the engine's release record the hub checks.
#[derive(Deserialize)]
struct RecordView {
    tenant: TenantId,
    revision: Digest,
    manifest_digest: Digest,
    program_digest: Digest,
    stage5_verification_digest: Digest,
    decode_agreement_digest: Digest,
    stage8_reverification_digest: Digest,
    approvers: Vec<ActorId>,
}

/// The fields of the engine's evidence bundle the hub checks.
#[derive(Deserialize)]
struct EvidenceView {
    tenant: TenantId,
    revision: Digest,
    manifest_digest: Digest,
    plan_digest: Digest,
    program_digest: Digest,
    stage5_verification_digest: Digest,
    decode_agreement_digest: Digest,
    stage8_reverification_digest: Digest,
}

fn differs(what: &str, release: &Release) -> Error {
    Error::invalid(
        "job release",
        format!(
            "release {} of result {}: its {what} does not match the result it names",
            release.release, release.result
        ),
    )
}

/// The stored artifacts a release names, as bytes.
pub struct ReleaseFiles<'a> {
    pub record: &'a [u8],
    pub evidence: &'a [u8],
    pub sheet: &'a [u8],
}

/// Checks that the stored release record, evidence bundle and setup sheet of
/// `release` describe `content` and its program. `approved` says whether a
/// person approved this manifest and program before the release.
pub fn check_files(
    tenant: &TenantId,
    content: &PipelineResult,
    release: &Release,
    files: &ReleaseFiles,
    approved: &dyn Fn(&ActorId) -> bool,
) -> Result<()> {
    let digests = &content.digests;
    let record: Value = serde_json::from_slice(files.record)?;
    if canonical::to_bytes(&record)? != files.record || Digest::of(files.record) != release.release
    {
        return Err(differs("release record's canonical digest", release));
    }
    let record: RecordView = serde_json::from_value(record)
        .map_err(|error| Error::invalid("job release record", error.to_string()))?;
    let same = &record.tenant == tenant
        && record.revision == content.revision
        && record.manifest_digest == content.manifest
        && record.program_digest == release.program
        && digests.program.as_ref() == Some(&release.program)
        && digests.verification.as_ref() == Some(&record.stage5_verification_digest)
        && digests.agreement.as_ref() == Some(&record.decode_agreement_digest)
        && digests.reverification.as_ref() == Some(&record.stage8_reverification_digest);
    if !same {
        return Err(differs("release record", release));
    }
    if record.approvers.is_empty() || !record.approvers.iter().all(approved) {
        return Err(differs("release record's approvers", release));
    }

    let evidence: EvidenceView = serde_json::from_slice(files.evidence)
        .map_err(|error| Error::invalid("job evidence bundle", error.to_string()))?;
    let same = &evidence.tenant == tenant
        && evidence.revision == content.revision
        && evidence.manifest_digest == content.manifest
        && evidence.program_digest == release.program
        && digests.plan.as_ref() == Some(&evidence.plan_digest)
        && digests.verification.as_ref() == Some(&evidence.stage5_verification_digest)
        && digests.agreement.as_ref() == Some(&evidence.decode_agreement_digest)
        && digests.reverification.as_ref() == Some(&evidence.stage8_reverification_digest);
    if !same {
        return Err(differs("evidence bundle", release));
    }

    let sheet: Value = serde_json::from_slice(files.sheet)?;
    if canonical::to_bytes(&sheet)? != files.sheet || Digest::of(files.sheet) != release.sheet {
        return Err(differs("setup sheet's canonical digest", release));
    }
    let footer = |label: &str| {
        sheet["footer"]
            .as_array()
            .and_then(|rows| rows.iter().find(|row| row["label"] == label))
            .map(|row| row["value"].clone())
    };
    let text = |digest: &Digest| Some(Value::String(digest.to_string()));
    let same = sheet["released"] == Value::Bool(true)
        && sheet["result"].as_str() == Some(release.result.as_str())
        && sheet["release"]["digest"].as_str() == Some(release.release.as_str())
        && sheet["release"]["at_ms"].as_u64() == Some(release.at_ms)
        && sheet["release"]["by"].as_str() == Some(release.by.as_str())
        && sheet["release"]["shop"].as_str() == Some(release.shop.as_str())
        && footer("Result") == text(&release.result)
        && footer("Resolved manifest") == text(&content.manifest)
        && footer("Program") == text(&release.program)
        && footer("Release") == text(&release.release);
    if !same {
        return Err(differs("setup sheet", release));
    }
    Ok(())
}
