//! Auth uses ordinary fleet selection, immutable plans and the shared effect commands.
use crate::{Output, args::FleetAuthCommand};

pub(crate) fn run(command: &FleetAuthCommand, json: bool) -> canic_host::Result<Output> {
    let (selection, state_dir) = match command {
        FleetAuthCommand::Plan {
            selection,
            state_dir,
            ..
        }
        | FleetAuthCommand::PlanRevocation {
            selection,
            state_dir,
            ..
        } => (selection, state_dir),
    };
    let crate::args::ResolvedFleet {
        path,
        fleet: selected,
        journal,
        ..
    } = selection.resolve(state_dir.as_deref())?;
    let (operation, plan) = match command {
        FleetAuthCommand::Plan {
            controller,
            receiver,
            ..
        } => canic_host::create_receiver_auth_plan(
            &journal,
            &path,
            &selected,
            controller,
            receiver.as_deref(),
        )?,
        FleetAuthCommand::PlanRevocation { operation, .. } => {
            canic_host::create_auth_revocation(&journal, operation, &selected)?
        }
    };
    crate::planning::retained_review(&journal, &operation, &plan, json)
}
