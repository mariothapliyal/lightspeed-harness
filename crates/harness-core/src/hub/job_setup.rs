//! Machine setups on the hub: the setup form's read, `job.setup_form`, and
//! `job.declare_setup`, which records one setup in the shop. The command
//! runs every write check itself and does not trust the form: the shop
//! tenant, the shop machine and its record in force, the hub's structural
//! and range checks, the kinematics' own check, and each axis span against
//! the machine's declared travel. `JobState::check` checks again what
//! replay can see.

use super::{Context, Hub, Plan};
use crate::canonical;
use crate::error::{Error, Result};
use crate::event::EventKind;
use crate::ids::{SetupId, TenantId};
use crate::job::setup::{self, SetupDraft, SetupEnv, SetupSpec};
use crate::job::JobEvent;
use crate::result::ToolResult;
use crate::state::TenantState;

impl Hub {
    /// The shop's declared machines, read from their records.
    fn shop_machines(
        &self,
        shop: Option<(&TenantId, &TenantState)>,
    ) -> Result<Vec<crate::shop::MachineProfile>> {
        let mut machines = Vec::new();
        if let Some((_, shop_state)) = shop {
            for name in shop_state.machine_profiles.keys() {
                if let Some(profile) = self.machine_record(shop, name)? {
                    machines.push(profile);
                }
            }
        }
        Ok(machines)
    }

    pub(super) fn job_setup_form(
        &self,
        context: &Context,
        shop: Option<(&TenantId, &TenantState)>,
        draft: &SetupDraft,
        from: Option<&SetupId>,
    ) -> Result<ToolResult> {
        let env = SetupEnv {
            tenant: &context.tenant,
            shop_tenant: self.shop.as_ref(),
            shop: shop.map(|(_, state)| state),
            machines: self.shop_machines(shop)?,
        };
        match from {
            Some(from) => setup::answer(&env, &setup::draft_from(&env, from)?),
            None => setup::answer(&env, draft),
        }
    }

    pub(super) fn plan_declare_setup(
        &self,
        context: &Context,
        state: &TenantState,
        shop: Option<(&TenantId, &TenantState)>,
        setup_id: SetupId,
        machine: String,
        spec: SetupSpec,
    ) -> Result<Plan> {
        if self.shop.as_ref() != Some(&context.tenant) {
            return Ok(Plan::new(super::job_record_commands::not_the_shop(
                "A machine setup",
                self.shop.as_ref(),
                &context.tenant,
            )));
        }
        let Some(machine_record) = state.machine_profiles.get(&machine).cloned() else {
            return Err(Error::not_found("shop machine", &machine));
        };
        let Some(profile) = self.machine_record(shop, &machine)? else {
            return Err(Error::not_found("shop machine", &machine));
        };
        if state.jobs.setups.contains_key(&setup_id) {
            return Err(Error::invalid(
                "setup id",
                format!("setup {setup_id} is already declared; a changed setup needs a new id"),
            ));
        }
        let mut problems = setup::structural(&spec);
        problems.extend(setup::ranges(&spec));
        problems.extend(setup::travel(&spec, &profile));
        setup::refusal(problems)?;
        let digest = canonical::digest(&spec)?;
        let reply = ToolResult::success(format!(
            "Declared machine setup {}.",
            setup::title(&setup_id, &spec)
        ))
        .meta("setup", setup_id.as_str())
        .meta("machine", machine.as_str())
        .meta("digest", digest.as_str())
        .next(format!(
            "The job editor offers it for {machine}. A job made from it needs the four qualification steps for its profile, as any new profile does."
        ));
        Ok(Plan::new(reply).event(EventKind::Job {
            record: JobEvent::MachineSetupDeclared {
                setup: setup_id,
                machine,
                machine_record,
                digest,
                spec,
            },
        }))
    }
}
