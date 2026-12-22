//! The job editor's reads: `job.draft` and `job.draft_from`. Both write
//! nothing. Recording a draft is `job.import` with the bytes the draft read
//! composed, so there is one way in.

use std::sync::Arc;

use super::job_commands::no_engine;
use super::{Context, Hub};
use crate::error::Result;
use crate::ids::{Digest, JobId, TenantId};
use crate::job::editor::{self, Draft, EditorEnv, StoredVersion};
use crate::result::ToolResult;
use crate::state::TenantState;

impl Hub {
    /// Every job version of the tenant, read from its stored job file and
    /// cached by immutable `(tenant, digest)` key on the hub.
    fn stored_versions(
        &self,
        context: &Context,
        state: &TenantState,
    ) -> Result<Vec<Arc<StoredVersion>>> {
        let mut out = Vec::new();
        for (job, record) in &state.jobs.jobs {
            for (index, version) in record.versions.iter().enumerate() {
                // A job file imported again is read once, at its last place.
                let number = index + 1;
                if record.number(&version.version) != Some(number) {
                    continue;
                }
                let key = (context.tenant.clone(), version.version.clone());
                let cached = {
                    let guard = Self::lock(&self.job_versions)?;
                    guard.get(&key).cloned()
                };
                if let Some(found) = cached.filter(|found| found.number == number) {
                    out.push(found);
                    continue;
                }
                let bytes = self.artifacts.get(&context.tenant, &version.version)?;
                let parsed = Arc::new(StoredVersion::read(
                    job.clone(),
                    number,
                    version.version.clone(),
                    &bytes,
                )?);
                {
                    let mut guard = Self::lock(&self.job_versions)?;
                    guard.insert(key, Arc::clone(&parsed));
                }
                out.push(parsed);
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
        let machines = self.shop_machines(shop)?;
        let artifact = |digest: &Digest| self.stored_report(context, state, digest);
        let env = EditorEnv {
            tenant: &context.tenant,
            state,
            shop: shop.map(|(_, shop)| shop),
            machines,
            versions: &versions,
            cam,
            check: self.manifest_check.as_deref(),
            artifact: &artifact,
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
        self.editor_answer(context, state, shop, |env| editor::answer(env, draft))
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
            // The draft names its source, so every later check reads the
            // notes about it from there.
            editor::answer_for_version(env, source)
        })
    }
}
