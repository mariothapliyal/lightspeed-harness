//! The job editor's reads: `job.draft` and `job.draft_from`. Both write
//! nothing. Recording a draft is `job.import` with the bytes the draft read
//! composed, so there is one way in.

use super::job_commands::no_engine;
use super::{Context, Hub};
use crate::error::Result;
use crate::ids::{Digest, JobId, TenantId};
use crate::job::editor::{self, Draft, EditorEnv, StoredVersion};
use crate::result::ToolResult;
use crate::state::TenantState;

impl Hub {
    /// Every job version of the tenant, read from its stored job file.
    fn stored_versions(
        &self,
        context: &Context,
        state: &TenantState,
    ) -> Result<Vec<StoredVersion>> {
        let mut out = Vec::new();
        for (job, record) in &state.jobs.jobs {
            for (index, version) in record.versions.iter().enumerate() {
                let bytes = self.artifacts.get(&context.tenant, &version.version)?;
                out.push(StoredVersion::read(
                    job.clone(),
                    index + 1,
                    version.version.clone(),
                    &bytes,
                )?);
            }
        }
        Ok(out)
    }

    fn editor_answer(
        &self,
        context: &Context,
        state: &TenantState,
        shop: Option<(&TenantId, &TenantState)>,
        answer: impl FnOnce(&EditorEnv) -> Result<ToolResult>,
    ) -> Result<ToolResult> {
        let Some(cam) = self.cam() else {
            return Ok(no_engine());
        };
        let versions = self.stored_versions(context, state)?;
        let mut machines = Vec::new();
        if let Some((_, shop_state)) = shop {
            for name in shop_state.machine_profiles.keys() {
                if let Some(profile) = self.machine_record(shop, name)? {
                    machines.push(profile);
                }
            }
        }
        let env = EditorEnv {
            tenant: &context.tenant,
            state,
            shop: shop.map(|(_, shop)| shop),
            machines,
            versions: &versions,
            cam,
            check: self.manifest_check.as_deref(),
        };
        answer(&env)
    }

    pub(super) fn job_draft(
        &self,
        context: &Context,
        state: &TenantState,
        shop: Option<(&TenantId, &TenantState)>,
        draft: &Draft,
    ) -> Result<ToolResult> {
        self.editor_answer(context, state, shop, |env| {
            editor::answer(env, draft, Vec::new())
        })
    }

    pub(super) fn job_draft_from(
        &self,
        context: &Context,
        state: &TenantState,
        shop: Option<(&TenantId, &TenantState)>,
        job: &JobId,
        version: Option<&Digest>,
    ) -> Result<ToolResult> {
        let record = state.jobs.job(job)?;
        let chosen = record.chosen(job, version)?.version.clone();
        self.editor_answer(context, state, shop, |env| {
            let Some(source) = env.versions.iter().find(|v| v.version == chosen) else {
                return Err(crate::error::Error::not_found("job version", &chosen));
            };
            let (draft, notes) = editor::draft_from(env, source)?;
            let mut notes = notes;
            notes.insert(
                0,
                format!(
                    "Filled from version {} of job {job}. Change what the next version changes, then record it.",
                    source.number
                ),
            );
            editor::answer(env, &draft, notes)
        })
    }
}
