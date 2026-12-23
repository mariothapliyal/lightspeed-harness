//! The job editor's reads: `job.draft` and `job.draft_from`. Both write
//! nothing. Recording a draft is `job.import` with the bytes the draft read
//! composed, so there is one way in.

use std::sync::Arc;

use super::job_commands::no_engine;
use super::{Context, Hub};
use crate::error::{Error, Result};
use crate::ids::{Digest, JobId, TenantId};
use crate::job::editor::{self, Draft, EditorEnv, StoredVersion, Versions};
use crate::job::JobVersion;
use crate::result::ToolResult;
use crate::state::TenantState;

impl Hub {
    /// One job version, read from its stored job file and cached by immutable
    /// `(tenant, digest)` key on the hub.
    fn stored_version(
        &self,
        tenant: &TenantId,
        job: &JobId,
        number: usize,
        version: &Digest,
    ) -> Result<Arc<StoredVersion>> {
        let key = (tenant.clone(), version.clone());
        let cached = Self::lock(&self.job_versions)?.get(&key).cloned();
        if let Some(found) = cached.filter(|found| found.number == number) {
            return Ok(found);
        }
        let bytes = self.artifacts.get(tenant, version)?;
        let parsed = Arc::new(StoredVersion::read(
            job.clone(),
            number,
            version.clone(),
            &bytes,
        )?);
        Self::lock(&self.job_versions)?.insert(key, Arc::clone(&parsed));
        Ok(parsed)
    }

    /// Works out the index of a job version from its stored file again, for
    /// `verify`. A record made before the hub wrote one has nothing to check.
    pub(super) fn rederive_job_index(
        &self,
        tenant: &TenantId,
        job: &JobId,
        number: usize,
        version: &JobVersion,
    ) -> Result<()> {
        let Some(index) = &version.index else {
            return Ok(());
        };
        let bytes = self.artifacts.get(tenant, &version.version)?;
        let read = StoredVersion::read(job.clone(), number, version.version.clone(), &bytes)?;
        if &read.index()? != index {
            return Err(Error::invalid(
                "job version",
                format!(
                    "the index of version {number} of job {job} is not that of its stored job file"
                ),
            ));
        }
        Ok(())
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
        let open = |job: &JobId, number: usize, version: &Digest| {
            self.stored_version(&context.tenant, job, number, version)
        };
        let versions = Versions::new(state, &open);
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
            let source = env.versions.named(job, &chosen)?;
            // The draft names its source, so every later check reads the
            // notes about it from there.
            editor::answer_for_version(env, &source)
        })
    }
}
