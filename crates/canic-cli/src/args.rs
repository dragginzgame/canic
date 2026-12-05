//! Clap command declarations and argument conversion; execution lives in main.

use canic_host::{Error, Network};
use clap::{Args, CommandFactory as _, Parser, Subcommand, ValueEnum};
use std::path::PathBuf;

#[derive(Parser)]
#[command(
    name = "canic",
    version,
    propagate_version = true,
    disable_help_subcommand = true,
    about = "Manage Canic apps, fleet deployments and Wasm artifacts"
)]
pub(super) struct Cli {
    /// Emit structured JSON on stdout.
    #[arg(long, global = true)]
    pub(super) json: bool,
    #[command(subcommand)]
    pub(super) command: Commands,
}

#[derive(Clone, Debug)]
pub(crate) struct RouteLink {
    pub(crate) entry: String,
    pub(crate) worker: String,
}

impl std::str::FromStr for RouteLink {
    type Err = &'static str;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let (entry, worker) = value
            .split_once(':')
            .filter(|(entry, worker)| {
                !entry.is_empty() && !worker.is_empty() && !worker.contains(':')
            })
            .ok_or("expected ENTRY:WORKER")?;
        Ok(Self {
            entry: entry.into(),
            worker: worker.into(),
        })
    }
}

#[derive(Clone, Copy, ValueEnum)]
pub(super) enum ColorMode {
    Auto,
    Always,
    Never,
}

impl ColorMode {
    pub(crate) fn stdout(self) -> bool {
        use std::io::IsTerminal as _;
        self.enabled(
            std::io::stdout().is_terminal(),
            std::env::var_os("NO_COLOR").is_some_and(|value| !value.is_empty()),
            std::env::var_os("TERM").is_some_and(|value| value == "dumb"),
        )
    }

    pub(super) fn enabled(self, terminal: bool, no_color: bool, dumb: bool) -> bool {
        match self {
            Self::Auto => terminal && !no_color && !dumb,
            Self::Always => true,
            Self::Never => false,
        }
    }
}

#[derive(Subcommand)]
pub(super) enum Commands {
    /// Initialize apps and manage their reusable canister definitions.
    #[command(subcommand)]
    App(AppCommand),
    /// Build or inspect local Wasm artifacts.
    #[command(subcommand)]
    Artifact(ArtifactCommand),
    /// Check database admission and the executable schema fingerprint.
    #[command(subcommand)]
    Db(crate::inspection::DbCommand),
    /// List, deploy and observe fleets, or view a saved fleet report.
    #[command(subcommand)]
    Fleet(FleetCommand),
    /// Show a mainnet wallet's default receive address and public ICP/cycles balances.
    Wallet {
        /// Public owner principal; never an identity name or seed phrase.
        principal: String,
        /// Derive only the receive address locally, without network access.
        #[arg(long)]
        address_only: bool,
    },
}

fn canonical_declaration(value: &str) -> Result<PathBuf, String> {
    let path = PathBuf::from(value);
    if path.file_name() == Some(std::ffi::OsStr::new("canic.toml")) {
        Ok(path)
    } else {
        Err(format!(
            "expected a file named canic.toml, got {value:?}; use --app to select a workspace app"
        ))
    }
}

#[derive(Args)]
pub(super) struct ConfigArgs {
    /// Select a canic.toml outside normal workspace discovery.
    #[arg(long, value_name = "PATH", value_parser = canonical_declaration)]
    pub(super) config: Option<PathBuf>,
}

impl ConfigArgs {
    pub(super) fn path(&self, app: Option<&str>) -> canic_host::Result<PathBuf> {
        canic_host::resolve_config_path(std::path::Path::new(""), self.config.as_deref(), app)
    }
}

#[derive(Args)]
pub(super) struct FleetScope {
    /// Select a journal directory. For status, this alone inspects that journal directly.
    #[arg(long)]
    pub(super) state_dir: Option<PathBuf>,
    #[command(flatten)]
    pub(super) selection: RootSelection,
}

pub(super) struct ResolvedFleet {
    pub(super) path: PathBuf,
    pub(super) config: canic_host::Config,
    pub(super) fleet: canic_host::SelectedFleet,
    pub(super) journal: PathBuf,
}

pub(super) struct StatusScope {
    pub(super) path: PathBuf,
    pub(super) fleet: Option<canic_host::SelectedFleet>,
    pub(super) journal: PathBuf,
    pub(super) warning: Option<String>,
}

fn journal_path(
    path: &std::path::Path,
    fleet: &canic_host::SelectedFleet,
    state_dir: Option<&std::path::Path>,
) -> PathBuf {
    state_dir.map_or_else(|| fleet.journal_path(path), std::path::Path::to_path_buf)
}

impl FleetScope {
    pub(super) fn resolve(&self) -> canic_host::Result<ResolvedFleet> {
        self.selection.resolve(self.state_dir.as_deref())
    }

    pub(super) fn resolve_status(&self) -> canic_host::Result<StatusScope> {
        if let Some(journal) = &self.state_dir
            && self.selection.config.config.is_none()
            && self.selection.app.is_none()
            && self.selection.fleet.is_none()
            && self.selection.subnet.is_none()
        {
            return Ok(StatusScope {
                path: PathBuf::new(),
                fleet: None,
                journal: journal.clone(),
                warning: None,
            });
        }
        let path = self.selection.config.path(self.selection.app.as_deref())?;
        let (selected, warning) = canic_host::local_fleet::select_for_status(
            &path,
            self.selection.app.as_deref(),
            self.selection.fleet.as_deref(),
        )?;
        let journal = journal_path(&path, &selected, self.state_dir.as_deref());
        let (selected, journal) = if let Some(name) = &self.selection.subnet {
            let config =
                canic_host::load_fleet_config(&path, Some(&selected.app), Some(&selected.fleet))?;
            let app = &config.apps[&selected.app];
            canic_host::deployment::installed_instance(&journal, &selected, app, name)?
        } else {
            (selected, journal)
        };
        Ok(StatusScope {
            path,
            fleet: Some(selected),
            journal,
            warning,
        })
    }

    pub(super) fn operation_dir(&self, digest: &str) -> canic_host::Result<PathBuf> {
        let resolved = self.resolve()?;
        resolved.fleet.check_operation(&resolved.journal, digest)?;
        Ok(resolved.journal)
    }
}

#[derive(Subcommand)]
pub(super) enum AppCommand {
    /// Build app canisters from their declared Cargo recipes; deploys nothing.
    Build {
        #[command(flatten)]
        selection: AppConfigArgs,
        /// Build only this app canister's recipe; omit to build all canisters.
        #[arg(long, value_name = "CANISTER")]
        canister: Option<String>,
    },
    /// Define or list reusable app canisters; affects declarations for every fleet.
    #[command(subcommand)]
    Canister(AppCanisterCommand),
    /// Check app Wire schemas against reviewed contracts and the built Wasm exports.
    CheckWire {
        #[command(flatten)]
        selection: AppConfigArgs,
    },
    /// Generate TypeScript clients for application canisters in a new directory.
    ExportWire {
        #[command(flatten)]
        selection: AppConfigArgs,
        #[arg(long, value_name = "DIRECTORY")]
        out: PathBuf,
    },
    /// Add a fleetless app, creating the config if missing; preserves existing source.
    Init {
        /// Logical application name.
        #[arg(value_name = "APP")]
        name: String,
        #[command(flatten)]
        config: ConfigArgs,
        /// Generate a new standalone source workspace and its config in this directory.
        #[arg(long, value_name = "DIRECTORY", conflicts_with = "config")]
        source: Option<PathBuf>,
        /// Matching local Canic checkout supplying the runtime and app template.
        #[arg(long, value_name = "DIRECTORY", requires = "source")]
        canic_source: Option<PathBuf>,
    },
    /// List declared apps in this checkout; makes no network calls.
    List {
        #[command(flatten)]
        config: ConfigArgs,
    },
    /// Show an app’s configuration path, fleets and canister tree.
    Show {
        #[command(flatten)]
        selection: AppConfigArgs,
    },
}

#[derive(Args)]
pub(super) struct AppConfigArgs {
    #[command(flatten)]
    pub(super) config: ConfigArgs,
    /// Select an app; required when the config has multiple apps.
    #[arg(long)]
    pub(super) app: Option<String>,
}

#[derive(Subcommand)]
pub(super) enum AppCanisterCommand {
    /// Add a shared definition; deploys nothing and grants no management authority.
    Add {
        #[arg(value_name = "CANISTER")]
        name: String,
        #[command(flatten)]
        selection: AppConfigArgs,
        /// Application canister type, independent of controllers.
        #[arg(long = "type", value_name = "TYPE")]
        canister_type: Option<String>,
        /// Parent definition in this app; does not grant control or permission to spawn.
        #[arg(long, value_name = "CANISTER")]
        parent: Option<String>,
        /// Wasm input relative to the config file; planning retains the exact bytes.
        #[arg(long, value_name = "WASM_FILE")]
        wasm: Option<PathBuf>,
        /// Workspace manifest relative to the config file, for app build.
        #[arg(long, requires_all = ["package", "wasm"])]
        manifest: Option<PathBuf>,
        /// Cargo package producing this canister's Wasm.
        #[arg(long, requires = "manifest")]
        package: Option<String>,
        /// Cargo features for the Wasm build.
        #[arg(long, requires = "package", value_delimiter = ',')]
        features: Vec<String>,
        /// Native command codec target in the same package, built by app build.
        #[arg(long, requires = "package")]
        client: Option<String>,
    },
    /// List shared app definitions; no network or journal access.
    List {
        #[command(flatten)]
        selection: AppConfigArgs,
    },
}

#[derive(Subcommand)]
pub(super) enum ArtifactCommand {
    /// Build an application Wasm using the locked Cargo graph.
    Build {
        #[arg(long, default_value = "Cargo.toml")]
        manifest: PathBuf,
        /// Cargo package to compile; independent of app/fleet declarations.
        #[arg(long, value_name = "PACKAGE")]
        package: String,
        #[arg(long, value_delimiter = ',')]
        features: Vec<String>,
        /// Atomically write the built Wasm here, replacing a previous build input.
        #[arg(long, value_name = "WASM_FILE")]
        output: Option<PathBuf>,
    },
    /// List callable Wasm exports with their embedded argument and reply types.
    Endpoints {
        #[arg(value_name = "WASM_FILE")]
        wasm: PathBuf,
    },
    /// Report the SHA-256 and size of a local Wasm file; no network calls.
    Inspect {
        #[arg(value_name = "WASM_FILE")]
        wasm: PathBuf,
    },
}

#[derive(Subcommand)]
pub(super) enum FleetCommand {
    /// Inspect and approve source Root signing keys for cross-subnet role calls.
    #[command(subcommand)]
    RoleMembership(RoleMembershipCommand),
    /// Review and install permanent fleet canisters.
    #[command(subcommand)]
    Bootstrap(DeploymentStage),
    /// Interactively bootstrap the fleet and configure its placement pools.
    Deploy(DeploymentArgs),
    /// Review and apply exact Store publications and placement grants.
    #[command(subcommand)]
    Placement(PlacementStage),
    /// Adopt existing empty canisters into this fleet's standby pool.
    #[command(group(clap::ArgGroup::new("candidates").args(["principals", "file"]).required(true)))]
    Adopt {
        #[command(flatten)]
        selection: RootSelection,
        /// Existing canister principals on the Root's subnet.
        #[arg(value_name="PRINCIPAL", num_args=1..)]
        principals: Vec<String>,
        /// Read one principal per line.
        #[arg(long, value_name = "FILE")]
        file: Option<PathBuf>,
        /// Source fleet Root responsible for releasing these principals.
        #[arg(long)]
        previous_root: Option<String>,
        /// Destination Root controller's ICP identity (defaults to the selected account).
        #[arg(long)]
        identity: Option<String>,
        /// Source Root controller's ICP identity when different.
        #[arg(long, requires = "previous_root")]
        source_identity: Option<String>,
        #[command(flatten)]
        signer: SignerArgs,
    },
    /// Review exact optional Auth configuration and revocation approvals.
    #[command(subcommand)]
    Auth(FleetAuthCommand),
    /// Inspect publications or plan exact removal/restoration; no network calls.
    #[command(subcommand)]
    Artifact(FleetArtifactCommand),
    /// Cancel an unsubmitted whole-fleet approval; retain its evidence and release its slots.
    Cancel {
        #[command(flatten)]
        scope: FleetScope,
        #[arg(value_name = "OPERATION")]
        digest: String,
    },
    /// Bind canister IDs and plan funding or snapshot access for a fleet slot.
    #[command(subcommand)]
    Canister(CanisterCommand),
    /// Add a fleet using the app's definitions, with no existing IDs; deploys nothing.
    #[command(mut_arg("network", |arg| arg.required(true)))]
    Init {
        /// New fleet name within the selected app.
        #[arg(value_name = "FLEET")]
        name: String,
        /// Select an existing app; required when the config has multiple apps.
        #[arg(long)]
        app: Option<String>,
        #[command(flatten)]
        config: ConfigArgs,
        #[command(flatten)]
        network: NetworkArgs,
    },
    /// Own the local simulator process until the selected fleet stops.
    #[command(hide = true)]
    LocalRuntime {
        #[command(flatten)]
        selection: CanisterConfigArgs,
    },
    /// Archive a stopped or interrupted managed local fleet before starting fresh.
    Reset {
        #[command(flatten)]
        selection: CanisterConfigArgs,
    },
    /// Start or resume a persistent local fleet using the selected local ICP CLI identity.
    Start {
        /// Show the full ICP signer transcript during startup.
        #[arg(short, long)]
        verbose: bool,
        /// Serve the declared frontend and open its localhost URL in the system browser.
        #[arg(long, conflicts_with = "json")]
        open: bool,
        #[command(flatten)]
        selection: CanisterConfigArgs,
        #[command(flatten)]
        signer: SignerArgs,
    },
    /// Stop this fleet's simulator and retain its canisters and journal.
    Stop {
        #[command(flatten)]
        selection: CanisterConfigArgs,
    },
    /// List configured fleets across apps
    ///
    /// SLOTS counts the canister slots declared by the app. Listing reads local
    /// configuration and makes no network calls.
    List {
        #[command(flatten)]
        config: ConfigArgs,
        /// Filter declarations by application name.
        #[arg(long)]
        app: Option<String>,
    },
    /// Compare two explicit mainnet subnet candidates; partial evidence exits 1.
    CompareSubnets {
        #[command(flatten)]
        selection: CanisterConfigArgs,
        #[arg(value_name = "LEFT_SUBNET_ID")]
        left: String,
        #[arg(value_name = "RIGHT_SUBNET_ID")]
        right: String,
    },
    /// Observe configured mainnet canister placements; no journals or deployment effects.
    Placements {
        #[command(flatten)]
        selection: CanisterConfigArgs,
    },
    /// Plan installation, maintenance or artifact publication.
    #[command(mut_arg("icp_bin", |arg| arg.conflicts_with("controller")))]
    Plan(PlanArgs),
    /// Approve this exact digest and apply or resume its original signed attempts.
    Apply {
        #[command(flatten)]
        scope: FleetScope,
        #[arg(value_name = "OPERATION")]
        digest: String,
        #[arg(long)]
        identity: String,
        #[command(flatten)]
        signer: SignerArgs,
    },
    /// Observe an original app call or reconcile a Root approval without renewing authority.
    Reconcile {
        #[command(flatten)]
        scope: FleetScope,
        #[arg(value_name = "OPERATION")]
        digest: String,
        #[arg(long)]
        identity: String,
        #[command(flatten)]
        signer: SignerArgs,
    },
    /// Show the fleet declaration and canister tree offline.
    Show {
        #[command(flatten)]
        selection: CanisterConfigArgs,
    },
    /// List retiring canisters and their progress toward standby.
    Retiring {
        #[command(flatten)]
        selection: RootSelection,
        /// Sign the query with this Root controller's PEM.
        #[arg(long, value_name = "PEM")]
        identity: PathBuf,
    },
    /// List Root's standby inventory with each principal, source and current state.
    StandbyPool {
        #[command(flatten)]
        selection: RootSelection,
        /// Sign the query with this Root controller's PEM.
        #[arg(long, value_name = "PEM")]
        identity: PathBuf,
    },
    /// Observe the live fleet, or inspect one operation's retained progress offline.
    #[command(group(clap::ArgGroup::new("viewer").args(["open", "serve", "watch"]).multiple(true)))]
    Status {
        #[command(flatten)]
        scope: FleetScope,
        /// Inspect only this original operation in the fleet journal.
        #[arg(value_name = "OPERATION", conflicts_with_all = ["color", "identity", "canister", "wasm", "details", "wallet", "link", "html", "viewer", "port", "app_port"])]
        digest: Option<String>,
        /// ANSI colours in fleet terminal output; auto honours NO_COLOR and TERM=dumb.
        #[arg(long, value_enum, default_value_t = ColorMode::Auto)]
        color: ColorMode,

        /// Query Root's protected live child inventory as this existing controller.
        #[arg(long, value_name = "PEM")]
        identity: Option<PathBuf>,
        /// Inspect one deployed principal and its directly accessible diagnostics.
        #[arg(long, conflicts_with_all = ["viewer", "html", "wallet", "link", "details"])]
        canister: Option<String>,
        /// Local Wasm for the selected principal. Its hash must match certified metadata.
        #[arg(long, requires = "canister")]
        wasm: Option<PathBuf>,
        /// Include code hashes, network bindings and timer diagnostics in terminal output.
        #[arg(long)]
        details: bool,
        /// Include this mainnet wallet's public default-account balances and receive address.
        #[arg(long, value_name = "PRINCIPAL")]
        wallet: Option<String>,
        /// Show a declared application route ENTRY:WORKER between known targets (not an on-chain observation).
        #[arg(long, value_name = "ENTRY:WORKER")]
        link: Vec<RouteLink>,
        /// Write a new HTML report; existing files are preserved. No signed requests are exported.
        #[arg(long)]
        html: Option<PathBuf>,
        /// Serve a fresh report on localhost and launch the default browser; Ctrl-C stops the viewer.
        #[arg(long)]
        open: bool,
        /// Serve on localhost without opening a browser; Ctrl-C stops the viewer.
        #[arg(long)]
        serve: bool,
        /// Open the application's separate localhost sign-in origin from this local fleet console.
        #[arg(
            long,
            requires = "serve",
            conflicts_with = "watch",
            value_name = "PORT"
        )]
        app_port: Option<std::num::NonZeroU16>,
        /// Refresh the localhost view continuously; add --open to launch a browser.
        #[arg(long)]
        watch: bool,
        /// Local viewer port; zero selects a free port.
        #[arg(long, default_value_t = 8787, requires = "viewer")]
        port: u16,
    },
    /// Serve one saved HTML snapshot at a localhost URL; Ctrl-C stops the viewer.
    View {
        /// Saved HTML snapshot file, not a fleet name or live deployment.
        #[arg(value_name = "REPORT_HTML")]
        report: PathBuf,
        #[arg(long, default_value_t = 8787)]
        port: u16,
        /// Also launch the default browser.
        #[arg(long)]
        open: bool,
    },
    /// Execute an app-owned command directly as the selected user; retain uncertain outcomes.
    Call(CallArgs),
}

#[derive(Args)]
pub(super) struct CallArgs {
    #[command(flatten)]
    pub(super) selection: RootSelection,
    /// Override the selected fleet's application-call journal.
    #[arg(long)]
    pub(super) state_dir: Option<PathBuf>,
    /// Select an app definition with a built native command codec.
    #[arg(long)]
    pub(super) canister: String,
    /// Reuse this caller's original operation for the same target, method and request bytes.
    #[arg(long)]
    pub(super) idempotency_key: Option<String>,
    /// User identity; being a controller grants no application permission.
    #[arg(long)]
    pub(super) identity: String,
    #[command(flatten)]
    pub(super) signer: SignerArgs,
    /// Named command and arguments interpreted by the application's codec.
    #[arg(required = true, num_args = 1..)]
    pub(super) command: Vec<String>,
}

#[derive(Args)]
pub(super) struct CanisterConfigArgs {
    #[command(flatten)]
    pub(super) config: ConfigArgs,
    /// Select an app; required when the config has multiple apps.
    #[arg(long)]
    pub(super) app: Option<String>,
    /// Select a fleet within the app; required when the app has multiple fleets.
    #[arg(long)]
    pub(super) fleet: Option<String>,
}

#[derive(Args)]
pub(super) struct RootSelection {
    #[command(flatten)]
    pub(super) base: CanisterConfigArgs,
    /// Select a declared subnet instance. Infrastructure-only deployment also accepts a subnet principal.
    #[arg(long, value_name = "SUBNET")]
    pub subnet: Option<String>,
}

impl std::ops::Deref for RootSelection {
    type Target = CanisterConfigArgs;
    fn deref(&self) -> &Self::Target {
        &self.base
    }
}

impl RootSelection {
    pub(super) fn inventory_target(
        &self,
    ) -> canic_host::Result<(canic_host::SelectedFleet, std::path::PathBuf)> {
        let path = self.config.path(self.app.as_deref())?;
        let (fleet, _) = canic_host::local_fleet::select_for_status(
            &path,
            self.app.as_deref(),
            self.fleet.as_deref(),
        )?;
        let journal = fleet.journal_path(&path);
        if fleet.config.policy.subnet_instance.is_none() && self.subnet.is_none() {
            return Ok((fleet, journal));
        }
        let config =
            canic_host::load_fleet_config(&path, self.app.as_deref(), self.fleet.as_deref())?;
        let r = self.scoped(
            ResolvedFleet {
                path,
                config,
                fleet,
                journal,
            },
            None,
        )?;
        Ok((r.fleet, r.journal))
    }
    fn scoped(
        &self,
        mut r: ResolvedFleet,
        slot: Option<&str>,
    ) -> canic_host::Result<ResolvedFleet> {
        let app = &r.config.apps[&r.fleet.app];
        let d = &app.fleets[&r.fleet.fleet];
        if d.subnets.is_empty() && self.subnet.is_none() {
            return Ok(r);
        }
        let name = if let Some(name) = self.subnet.as_deref() {
            name
        } else {
            let names = d
                .subnets
                .keys()
                .map(String::as_str)
                .filter(|name| {
                    slot.is_none_or(|s| {
                        app.select_subnet(&r.fleet, name)
                            .is_ok_and(|f| f.config.canisters.contains_key(s))
                    })
                })
                .collect::<Vec<_>>();
            match names.as_slice() {
                [n] => *n,
                [] => {
                    return Err(canic_host::Error::Invalid(format!(
                        "no subnet declares slot {slot:?}"
                    )));
                }
                _ => {
                    return Err(canic_host::Error::Invalid(format!(
                        "select --subnet from {}",
                        names.join(", ")
                    )));
                }
            }
        };
        (r.fleet, r.journal) =
            canic_host::deployment::installed_instance(&r.journal, &r.fleet, app, name)?;
        Ok(r)
    }
    pub(super) fn resolve_slot(
        &self,
        dir: Option<&std::path::Path>,
        slot: Option<&str>,
    ) -> canic_host::Result<ResolvedFleet> {
        self.scoped(self.base.resolve(dir)?, slot)
    }
    pub(super) fn resolve(
        &self,
        dir: Option<&std::path::Path>,
    ) -> canic_host::Result<ResolvedFleet> {
        self.resolve_slot(dir, None)
    }
}

impl CanisterConfigArgs {
    pub(super) fn resolve(
        &self,
        state_dir: Option<&std::path::Path>,
    ) -> canic_host::Result<ResolvedFleet> {
        let path = self.config.path(self.app.as_deref())?;
        let config =
            canic_host::load_fleet_config(&path, self.app.as_deref(), self.fleet.as_deref())?;
        let fleet = config.select(self.app.as_deref(), self.fleet.as_deref())?;
        let journal = journal_path(&path, &fleet, state_dir);
        Ok(ResolvedFleet {
            path,
            config,
            fleet,
            journal,
        })
    }
}

#[derive(Args)]
pub(super) struct MembershipTarget {
    #[command(flatten)]
    pub(super) selection: CanisterConfigArgs,
    /// Named source subnet instance.
    #[arg(long)]
    pub(super) subnet: String,
}

#[derive(Subcommand)]
pub(super) enum RoleMembershipCommand {
    /// Approve the exact source, next revision and group/key pin (JSON). A null pin withdraws it.
    Set {
        approval: String,
        #[command(flatten)]
        target: MembershipTarget,
        /// Coordinator controller's signing identity.
        #[arg(long)]
        identity: String,
        #[command(flatten)]
        signer: SignerArgs,
    },
    /// Read the enrolled pair and current membership revision from the Coordinator.
    Show {
        #[command(flatten)]
        target: MembershipTarget,
    },
}

#[derive(Subcommand)]
pub(super) enum CanisterCommand {
    /// Bind an app-defined slot to an existing ID for observation; does not verify control.
    Bind {
        /// Existing app canister definition.
        #[arg(value_name = "SLOT")]
        name: String,
        /// Existing canister to observe on this fleet's network; does not verify control or deploy.
        #[arg(long, value_name = "PRINCIPAL")]
        id: String,
        #[command(flatten)]
        selection: CanisterConfigArgs,
    },
    /// Preview native snapshot download access for one permanent application child.
    PlanSnapshotReaders {
        /// Child component whose snapshots will be readable.
        name: String,
        #[command(flatten)]
        selection: RootSelection,
    },
    /// Prepare a finite top-up approval from the declared direct funding edge.
    PlanFunding {
        /// Bound child component.
        name: String,
        /// Total cycles available to this child under this approval.
        #[arg(long)]
        budget_cycles: u64,
        /// Exclusive deadline in Unix nanoseconds.
        #[arg(long)]
        expires_at_ns: u64,
        #[command(flatten)]
        selection: RootSelection,
    },
}

#[derive(Args)]
pub(super) struct DeploymentArgs {
    /// Local simulator routing principal on the additional subnet.
    #[arg(long, requires = "subnet", value_name = "PRINCIPAL")]
    pub local_routing_canister: Option<String>,
    #[command(flatten)]
    pub scope: FleetScope,
    /// Operator ICP identity that owns the deployment.
    #[arg(long)]
    pub identity: String,
    #[command(flatten)]
    pub signer: SignerArgs,
}

#[derive(Subcommand)]
pub(super) enum DeploymentStage {
    /// Apply or resume this stage's exact reviewed digest.
    Apply {
        #[arg(value_name = "DIGEST")]
        digest: String,
        #[command(flatten)]
        operator: DeploymentArgs,
    },
    /// Prepare and display this stage without signing a request.
    Review(DeploymentArgs),
}

#[derive(Subcommand)]
pub(super) enum PlacementStage {
    #[command(flatten)]
    Stage(DeploymentStage),
    /// Retire an unused placement review so the operator can review fresh terms.
    Discard {
        #[arg(value_name = "DIGEST")]
        digest: String,
        #[command(flatten)]
        operator: DeploymentArgs,
    },
}
impl PlacementStage {
    pub fn operator(&self) -> &DeploymentArgs {
        match self {
            Self::Stage(s) => s.operator(),
            Self::Discard { operator, .. } => operator,
        }
    }
}

impl DeploymentStage {
    pub fn operator(&self) -> &DeploymentArgs {
        match self {
            Self::Review(operator) | Self::Apply { operator, .. } => operator,
        }
    }
}

impl FleetCommand {
    pub(super) fn scope(&self) -> Option<&FleetScope> {
        match self {
            Self::Bootstrap(stage) => Some(&stage.operator().scope),
            Self::Placement(stage) => Some(&stage.operator().scope),
            Self::Deploy(operator) => Some(&operator.scope),
            Self::Plan(PlanArgs { scope, .. })
            | Self::Cancel { scope, .. }
            | Self::Apply { scope, .. }
            | Self::Reconcile { scope, .. }
            | Self::Status { scope, .. } => Some(scope),
            _ => None,
        }
    }
}

#[derive(Subcommand)]
pub(super) enum FleetAuthCommand {
    /// Retain the fleet's exact Auth grant; sends nothing.
    Plan {
        #[command(flatten)]
        selection: RootSelection,
        #[arg(long)]
        state_dir: Option<PathBuf>,
        /// Named receiver slot. Required when several grants are declared.
        #[arg(long)]
        receiver: Option<String>,
        /// Actual sole Root controller; this approval grants no application permission.
        #[arg(long)]
        controller: String,
    },
    /// Retain terminal revocation of an original Auth configuration approval.
    PlanRevocation {
        #[arg(value_name = "CONFIGURATION_OPERATION")]
        operation: String,
        #[command(flatten)]
        selection: RootSelection,
        #[arg(long)]
        state_dir: Option<PathBuf>,
    },
}

#[derive(Subcommand)]
pub(super) enum FleetArtifactCommand {
    /// List local publication approvals and validated completion; not the live Store catalog.
    List {
        #[command(flatten)]
        selection: RootSelection,
        /// Override the selected fleet's journal directory.
        #[arg(long)]
        state_dir: Option<PathBuf>,
        /// Show operation IDs and original Wasm, Root and Store bindings.
        #[arg(long)]
        details: bool,
    },
    /// Plan exact removal from an independent publication; sends nothing.
    PlanRemoval {
        #[command(flatten)]
        selection: RootSelection,
        #[arg(long)]
        state_dir: Option<PathBuf>,
        /// Original standalone publication approval.
        #[arg(value_name = "PUBLICATION_OPERATION")]
        operation: String,
        /// Delete published content or cancel an incomplete upload.
        #[arg(long, value_enum)]
        action: RemovalAction,
    },
    /// Plan same-content restoration after the original removal settles and expires; sends nothing.
    PlanRestoration {
        #[command(flatten)]
        selection: RootSelection,
        #[arg(long)]
        state_dir: Option<PathBuf>,
        /// Original removal approval with its successful retained reply.
        #[arg(value_name = "REMOVAL_OPERATION")]
        operation: String,
    },
}

#[derive(Clone, Copy, ValueEnum)]
pub(super) enum RemovalAction {
    Cancel,
    Delete,
}

pub(super) fn checkout() -> Option<PathBuf> {
    let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()?
        .parent()?;
    source
        .join("crates/canic-cli/Cargo.toml")
        .is_file()
        .then(|| source.to_owned())
}

pub(super) fn default_signer() -> PathBuf {
    checkout().map_or_else(
        || PathBuf::from("icp"),
        |source| source.join(".tools/ic/bin/icp"),
    )
}

#[derive(Args)]
pub(super) struct SignerArgs {
    /// Override the checkout signer or the registry installation's icp on PATH.
    #[arg(long, default_value_os_t = default_signer(), hide_default_value = true)]
    pub(super) icp_bin: PathBuf,
}

#[derive(Clone, Copy, ValueEnum)]
pub(super) enum NetworkName {
    Ic,
    Local,
}

#[derive(Args, Clone)]
pub(super) struct NetworkArgs {
    /// Explicit network; planning otherwise uses the selected fleet's binding.
    #[arg(long, value_enum)]
    pub(super) network: Option<NetworkName>,
    /// Local replica URL; --network local requires all four trust inputs.
    #[arg(long, requires_all = ["root_key", "root_subnet", "routing_canister"])]
    pub(super) url: Option<String>,
    /// Local replica root key as hex.
    #[arg(long, requires_all = ["url", "root_subnet", "routing_canister"])]
    pub(super) root_key: Option<String>,
    /// Independently obtained local root-subnet principal.
    #[arg(long, requires_all = ["url", "root_key", "routing_canister"])]
    pub(super) root_subnet: Option<String>,
    /// Local routing canister principal.
    #[arg(long, requires_all = ["url", "root_key", "root_subnet"])]
    pub(super) routing_canister: Option<String>,
}

impl NetworkArgs {
    pub(super) fn is_managed_local(&self) -> bool {
        matches!(self.network, Some(NetworkName::Local))
            && self.url.is_none()
            && self.root_key.is_none()
            && self.root_subnet.is_none()
            && self.routing_canister.is_none()
    }

    pub(super) fn into_network(self) -> canic_host::Result<Network> {
        match self.network {
            Some(NetworkName::Ic)
                if self.url.is_none()
                    && self.root_key.is_none()
                    && self.root_subnet.is_none()
                    && self.routing_canister.is_none() =>
            {
                Ok(Network::Mainnet)
            }
            Some(NetworkName::Local) => Ok(Network::Local {
                root_subnet: Some(
                    self.root_subnet
                        .ok_or_else(|| Error::Invalid("local root subnet required".into()))?,
                ),
                url: self
                    .url
                    .ok_or_else(|| Error::Invalid("local URL required".into()))?,
                root_key: self
                    .root_key
                    .ok_or_else(|| Error::Invalid("local root key required".into()))?,
                routing_canister: self
                    .routing_canister
                    .ok_or_else(|| Error::Invalid("local routing canister required".into()))?,
            }),
            None => Err(Error::Invalid(
                "select --network ic or --network local explicitly".into(),
            )),
            _ => Err(Error::Invalid(
                "mainnet uses its fixed URL and compiled trust root".into(),
            )),
        }
    }
}

pub(super) fn help_command() -> clap::Command {
    fn banner(command: clap::Command) -> clap::Command {
        command
            .display_order(None)
            .mut_args(|arg| arg.display_order(None))
            .help_template(concat!(
                "Canic ",
                env!("CARGO_PKG_VERSION"),
                " : {about-with-newline}\n{usage-heading} {usage}\n\n{all-args}{after-help}"
            ))
            .mut_subcommands(banner)
    }
    banner(Cli::command())
}

/// Clap stops parsing at a help flag. Resolve an explicit help topic against
/// the same command tree, then let Clap render the selected command normally.
pub(super) fn parse_cli(mut argv: Vec<std::ffi::OsString>) -> Result<Cli, clap::Error> {
    use clap::FromArgMatches as _;

    let mut command = help_command();
    let mut current = &command;
    for (index, arg) in argv.iter().enumerate().skip(1) {
        if arg == "--help" || arg == "-h" {
            for topic in &argv[index + 1..] {
                let Some(child) = topic
                    .to_str()
                    .and_then(|name| current.find_subcommand(name))
                else {
                    return Err(command.error(
                        clap::error::ErrorKind::InvalidSubcommand,
                        format!("unknown help topic {topic:?}"),
                    ));
                };
                current = child;
            }
            argv[index..].rotate_left(1);
            break;
        }
        if arg != "--json" {
            let Some(child) = arg.to_str().and_then(|name| current.find_subcommand(name)) else {
                break;
            };
            current = child;
        }
    }
    Cli::from_arg_matches(&command.try_get_matches_from(argv)?)
}

#[derive(Args)]
pub(super) struct PlanArgs {
    #[command(flatten)]
    pub(super) scope: FleetScope,
    /// App-defined slot for deployment or artifact publication; repeats reuse its plan.
    #[arg(long, value_name = "SLOT")]
    pub(super) canister: Option<String>,
    /// Local Wasm input; omit for a named canister with an app-defined Wasm path.
    #[arg(long, value_name = "WASM_FILE")]
    pub(super) wasm: Option<PathBuf>,
    /// Controller principal to bind into this exact plan.
    #[arg(
        long,
        value_name = "PRINCIPAL",
        required_unless_present = "identity",
        conflicts_with = "identity"
    )]
    pub(super) controller: Option<String>,
    /// Read this signer's public principal and bind it as the controller; signs nothing.
    #[arg(long, required_unless_present = "controller")]
    pub(super) identity: Option<String>,
    #[command(flatten)]
    pub(super) signer: SignerArgs,
    /// Existing canister to upgrade, preserving its principal.
    #[arg(long, value_name = "PRINCIPAL", requires = "previous_module")]
    pub(super) target: Option<String>,
    /// Certified module hash from the previous deployment receipt.
    #[arg(long, requires = "target")]
    pub(super) previous_module: Option<String>,
    /// Exact reviewed Root module for child management, Store bootstrap or publication.
    #[arg(long, value_name = "SHA256", requires = "canister")]
    pub(super) root_module: Option<String>,
    /// Exact initialization or upgrade frame to retain in a Store-backed child plan.
    #[arg(long, value_name = "FILE", requires_all = ["canister", "root_module", "release"])]
    pub(super) install_args: Option<PathBuf>,
    /// Install at the principal Root reserved for this permanent slot.
    #[arg(long, requires = "install_args", conflicts_with = "target")]
    pub(super) reserved_child: Option<String>,
    /// Exact nonzero attempt for a child with managed upgrade hooks.
    #[arg(long, requires = "target", value_parser = clap::value_parser!(u64).range(1..))]
    pub(super) upgrade_attempt: Option<u64>,
    #[command(flatten)]
    pub(super) publication: Box<PublicationArgs>,
    /// Optional future Unix seconds for Root's child dispatch; default is ready once approved.
    /// Reopening a slot keeps its original schedule.
    #[arg(long, value_name = "UNIX_SECONDS")]
    pub(super) execute_at: Option<u64>,
    /// Total creation debit ceiling including fees (up to 100T, e.g. --cycles 50T): fleet defaults to 3T/4T for one/two apps, plus 1T for Store; single creation 1T, upgrade zero.
    #[arg(long, value_parser = canic_host::parse_creation_budget)]
    pub(super) cycles: Option<u64>,
}

#[derive(Args)]
pub(super) struct PublicationArgs {
    /// Publish this named canister's artifact only; does not install or deploy it.
    #[arg(long, value_name = "VERSION", requires_all = ["canister", "root_module", "store", "store_module"], conflicts_with_all = ["target", "previous_module", "execute_at", "cycles"])]
    pub(super) publish_version: Option<String>,
    /// Deploy the exact release from this completed publication operation.
    #[arg(long, value_name = "PUBLICATION_OPERATION", requires_all = ["canister", "root_module"], conflicts_with = "publish_version")]
    pub(super) release: Option<String>,
    /// Existing bound wasm-store slot under the same Root as the artifact.
    #[arg(long, value_name = "SLOT", requires = "publish_version")]
    pub(super) store: Option<String>,
    /// Exact reviewed Store executable; publication requires Root's sole control.
    #[arg(long, value_name = "SHA256", requires = "publish_version")]
    pub(super) store_module: Option<String>,
}
