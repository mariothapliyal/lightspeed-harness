//! Machine setups and material force data on the hub: the setup form's read, `job.setup_form`, and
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
use crate::ids::{MaterialForcesId, SetupId, TenantId};
use crate::job::forces::{self, ForcesDraft, ForcesEnv, MaterialForcesSpec};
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
        let mut problems = setup::write_checks(&spec);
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

    pub(super) fn job_material_form(
        &self,
        context: &Context,
        shop: Option<(&TenantId, &TenantState)>,
        draft: &ForcesDraft,
    ) -> Result<ToolResult> {
        let env = ForcesEnv {
            tenant: &context.tenant,
            shop_tenant: self.shop.as_ref(),
            shop: shop.map(|(_, state)| state),
        };
        forces::answer(&env, draft)
    }

    pub(super) fn plan_declare_material_forces(
        &self,
        context: &Context,
        state: &TenantState,
        id: MaterialForcesId,
        spec: MaterialForcesSpec,
    ) -> Result<Plan> {
        if self.shop.as_ref() != Some(&context.tenant) {
            return Ok(Plan::new(super::job_record_commands::not_the_shop(
                "Material force data",
                self.shop.as_ref(),
                &context.tenant,
            )));
        }
        if state.jobs.material_forces.contains_key(&id) {
            return Err(Error::invalid(
                "force data id",
                format!("force data {id} is already declared; changed force data needs a new id"),
            ));
        }
        let mut problems = forces::structural(&spec);
        problems.extend(forces::ranges(&spec));
        problems.extend(forces::stock_problem(&state.jobs.stock, &spec));
        forces::refusal(problems)?;
        let digest = canonical::digest(&spec)?;
        let reply = ToolResult::success(format!(
            "Declared material force data {}.",
            forces::title(&id, &spec)
        ))
        .meta("forces", id.as_str())
        .meta("material", spec.material.as_str())
        .meta("digest", digest.as_str())
        .next(format!(
            "The job editor offers it as the cutting data of the material for stock of {}.",
            spec.material
        ));
        Ok(Plan::new(reply).event(EventKind::Job {
            record: JobEvent::MaterialForcesDeclared {
                forces: id,
                digest,
                spec,
            },
        }))
    }

    /// The tools overview's material choices for the cutting data form: the
    /// materials of this tenant's stock records, then those its machines
    /// take, each once, and the hub's word for typing another. The lookup
    /// and the release gate compare materials as text, so the form offers
    /// the names the shop already uses.
    pub(super) fn add_form_materials(
        &self,
        context: &Context,
        state: &TenantState,
        result: &mut ToolResult,
    ) -> Result<()> {
        let mut materials: Vec<String> = forces::stock_materials(&state.jobs.stock);
        for name in state.machine_profiles.keys() {
            if let Some(profile) = self.machine_record(Some((&context.tenant, state)), name)? {
                for material in profile.materials {
                    if !materials.contains(&material) {
                        materials.push(material);
                    }
                }
            }
        }
        if let Some(serde_json::Value::Object(forms)) = result.metadata.get_mut("forms") {
            forms.insert("materials".to_owned(), serde_json::json!(materials));
            forms.insert("other_material".to_owned(), serde_json::json!("Other…"));
        }
        Ok(())
    }
}
