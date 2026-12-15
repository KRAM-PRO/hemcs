#![forbid(unsafe_code)]
mod aws;
mod chart;
mod history;
mod oci;
mod rollout;
mod stack;
mod verify;

use anyhow::{Context, Result, bail, ensure};
use aws::Cloud;
use chart::{Chart, Overrides, Target};
use clap::{Args, Parser, Subcommand};
use history::{Action, History, Snapshot};
use serde_json::{Value, json};
use stack::Destination;
use std::path::PathBuf;

#[derive(Parser)]
#[command(version, about = "Manage ECS Fargate releases with YAML and Jinja")]
struct Cli {
    /// Chart directory
    #[arg(short = 'C', long, default_value = ".", global = true)]
    project: PathBuf,
    /// Environment in kramecs.yaml and values-ENV.yaml
    #[arg(short = 'e', long, default_value = "dev", global = true)]
    env: String,
    /// Alternative target configuration file
    #[arg(long, global = true)]
    config: Option<PathBuf>,
    /// Seconds to wait for the operation to complete
    #[arg(long, default_value_t = 900, global = true)]
    timeout: u64,
    #[command(subcommand)]
    command: Command,
}
#[derive(Args, Debug)]
struct Input {
    /// Release name
    release: String,
    #[command(flatten)]
    overrides: Overrides,
    /// Render CloudFormation YAML offline
    #[arg(long)]
    dry_run: bool,
}
#[derive(Subcommand)]
enum DependencyCommand {
    /// Verify local charts and fetch missing dependencies from ECR
    Build,
}
#[derive(Subcommand)]
enum Command {
    /// Package the chart and its dependencies as a reproducible .tgz archive
    Package {
        #[arg(short = 'd', long, default_value = ".")]
        destination: PathBuf,
    },
    /// Publish the chart as an OCI artifact to an existing ECR repository
    Push { repository: String },
    /// Download and verify an OCI chart from ECR
    Pull {
        repository: String,
        #[arg(long)]
        version: String,
        #[arg(long)]
        digest: Option<String>,
        #[arg(short = 'd', long, default_value = ".")]
        destination: PathBuf,
    },
    /// Manage subcharts declared in Chart.yaml
    Dependency {
        #[command(subcommand)]
        command: DependencyCommand,
    },
    /// Create a new project
    Create {
        dir: PathBuf,
        /// Include multiple services, ALB routes and autoscaling
        #[arg(long)]
        multi: bool,
    },
    /// Validate the chart, values and target offline
    Lint {
        #[command(flatten)]
        overrides: Overrides,
    },
    /// Render a CloudFormation stack or Service manifests as YAML offline
    Template {
        release: Option<String>,
        /// Print one YAML document per service
        #[arg(long)]
        manifest: bool,
        #[command(flatten)]
        overrides: Overrides,
    },
    /// Compare proposed resources with the active revision without writing changes
    #[command(visible_alias = "diff")]
    Plan {
        release: String,
        #[command(flatten)]
        overrides: Overrides,
    },
    /// Create a new stack
    Install(Input),
    /// Update a release
    Upgrade {
        #[command(flatten)]
        input: Input,
        #[arg(long)]
        install: bool,
        /// Verify the candidate and restore the active revision on confirmed failure
        #[arg(long)]
        atomic: bool,
    },
    /// Check ECS, ALB targets and HTTP GET probes for the active revision
    Test { release: String },
    /// Start a candidate alongside the stable service without shifting regular traffic
    Stage {
        #[command(flatten)]
        input: Input,
        #[arg(long)]
        service: String,
        #[arg(long, value_enum)]
        strategy: rollout::Strategy,
        #[arg(long, default_value_t = 1)]
        priority: u16,
    },
    /// Route 0 to 99 percent of traffic to a canary candidate
    Traffic { release: String, percent: u8 },
    /// Promote the candidate after verification
    Promote { release: String },
    /// Restore the revision that preceded stage
    Abort { release: String },
    /// Install or upgrade a release
    Deploy(Input),
    /// Inspect CloudFormation, ECS and the active revision
    Status { release: String },
    /// Read release history from S3
    History { release: String },
    /// Retrieve the effective configuration of a revision
    Get {
        release: String,
        revision: Option<u64>,
    },
    /// Reapply a successful revision as a new revision
    Rollback {
        release: String,
        revision: u64,
        #[arg(long)]
        dry_run: bool,
    },
    /// Resume verification of an interrupted operation
    Resume {
        release: String,
        #[arg(long, conflicts_with = "abandon")]
        retry: bool,
        /// Close an unapplied attempt after verifying that the stack is still at its previous revision
        #[arg(long)]
        abandon: bool,
    },
    /// Delete the release stack and retain history and logs
    Uninstall {
        release: String,
        #[arg(long)]
        yes: bool,
    },
}

fn emit<T: serde::Serialize>(data: &T) -> Result<()> {
    println!("{}", serde_saphyr::to_string(data)?.trim_end_matches('\n'));
    Ok(())
}

#[tokio::main]
async fn main() -> Result<()> {
    let args = Cli::parse();
    if let Command::Create { dir, multi } = &args.command {
        chart::create(dir, *multi)?;
        return emit(&json!({"project":dir}));
    }
    let path = args
        .config
        .clone()
        .unwrap_or_else(|| args.project.join("kramecs.yaml"));
    match &args.command {
        Command::Package { destination } => {
            return emit(&oci::Bundle::build(&args.project)?.package(destination)?);
        }
        Command::Dependency { .. } => {
            return emit(
                &oci::dependencies(
                    &args.project,
                    &Chart::load(&args.project)?,
                    &path,
                    &args.env,
                )
                .await?,
            );
        }
        _ => {}
    }
    let target = Target::load(&path, &args.env)?;
    match &args.command {
        Command::Push { repository } => {
            let bundle = oci::Bundle::build(&args.project)?;
            return emit(
                &oci::client(target, &args.env)
                    .await?
                    .push(&bundle, repository)
                    .await?,
            );
        }
        Command::Pull {
            repository,
            version,
            digest,
            destination,
        } => {
            return emit(
                &oci::client(target, &args.env)
                    .await?
                    .pull(repository, version, digest.as_deref(), destination)
                    .await?,
            );
        }
        _ => {}
    }
    let build = |chart: &Chart, release: &str, opts: &Overrides| -> Result<Snapshot> {
        let (manifest, values) = chart::render(&args.project, chart, release, &args.env, opts)?;
        let dest = Destination::new(&target, &args.env, release);
        let template = stack::compile(&target, &dest, &manifest)?;
        Ok(Snapshot {
            bindings: Default::default(),
            rollout: None,
            chart: chart.name.clone(),
            version: chart.version.clone(),
            manifest,
            values,
            template,
        })
    };
    let mut proposed = None;
    let release = match &args.command {
        Command::Create { .. }
        | Command::Package { .. }
        | Command::Push { .. }
        | Command::Pull { .. }
        | Command::Dependency { .. } => unreachable!(),
        Command::Lint { overrides } => {
            let chart = Chart::load(&args.project)?;
            build(&chart, &chart.name, overrides)?;
            return emit(&json!({"chart":chart.name,"environment":args.env,"valid":true}));
        }
        Command::Template {
            release,
            manifest,
            overrides,
        } => {
            let chart = Chart::load(&args.project)?;
            let s = build(&chart, release.as_deref().unwrap_or(&chart.name), overrides)?;
            return if *manifest {
                for (idx, svc) in s.manifest.services().iter().enumerate() {
                    if idx > 0 {
                        println!("---");
                    }
                    emit(svc)?;
                }
                Ok(())
            } else {
                emit(&s.template)
            };
        }
        Command::Plan { release, overrides } => {
            proposed = Some(build(&Chart::load(&args.project)?, release, overrides)?);
            release
        }
        Command::Stage { input, .. } => {
            proposed = Some(build(
                &Chart::load(&args.project)?,
                &input.release,
                &input.overrides,
            )?);
            &input.release
        }
        Command::Install(input) | Command::Upgrade { input, .. } | Command::Deploy(input) => {
            let s = build(
                &Chart::load(&args.project)?,
                &input.release,
                &input.overrides,
            )?;
            if input.dry_run {
                return emit(&s.template);
            }
            proposed = Some(s);
            &input.release
        }
        Command::Uninstall { release, yes } => {
            ensure!(
                *yes,
                "Use --yes to confirm removal of {release} in {}",
                args.env
            );
            release
        }
        Command::Status { release }
        | Command::Test { release }
        | Command::Promote { release }
        | Command::Traffic { release, .. }
        | Command::Abort { release }
        | Command::History { release }
        | Command::Get { release, .. }
        | Command::Resume { release, .. }
        | Command::Rollback { release, .. } => release,
    };
    chart::name(release)?;
    let dest = Destination::new(&target, &args.env, release);
    let cloud = Cloud::connect(target, dest).await?;
    let (mut h, etag) = cloud.load().await?;
    match &args.command {
        Command::History { .. } => return emit(&h.summary()),
        Command::Status { .. } => return emit(&cloud.status(&h).await?),
        Command::Get { revision, .. } => {
            return emit(h.snapshot(revision.or(h.active).context("No active revision")?)?);
        }
        Command::Resume { retry, abandon, .. } => {
            let r = h.pending().context("No pending operation")?;
            if *retry || *abandon {
                let stack_id = cloud.preflight(&h, r.action).await?;
                if *abandon {
                    h.finish(Err(
                        "Operator abandoned the attempt after checking the stack".into(),
                    ))?;
                    cloud.save(&h, etag.as_deref()).await?;
                    return emit(&h.summary());
                }
                let prior = match r.recovery_for {
                    Some(n) => h.revision(n)?.snapshot.as_ref(),
                    None => h.current()?,
                };
                cloud.submit(r, stack_id.as_deref(), prior).await?;
            }
            return confirm(&cloud, &mut h, etag.as_deref(), args.timeout).await;
        }
        _ => {}
    }
    ensure!(
        h.pending().is_none(),
        "Operation pending. Run status and then resume"
    );
    if matches!(args.command, Command::Test { .. }) {
        cloud.preflight(&h, Action::Upgrade).await?;
        let report = cloud
            .verify(
                h.current()?.context("No active release")?,
                None,
                args.timeout.min(15),
            )
            .await?;
        emit(&report)?;
        ensure!(report["passed"] == true, "Release checks failed");
        return Ok(());
    }
    let active = h.current()?;
    let atomic = matches!(
        args.command,
        Command::Upgrade { atomic: true, .. }
            | Command::Stage { .. }
            | Command::Promote { .. }
            | Command::Traffic { .. }
    );
    if atomic {
        ensure!(
            active.is_some(),
            "Automatic recovery requires an installed release"
        );
    }
    if active.is_some_and(|s| s.rollout.is_some()) {
        ensure!(
            matches!(
                args.command,
                Command::Traffic { .. }
                    | Command::Promote { .. }
                    | Command::Abort { .. }
                    | Command::Rollback { .. }
                    | Command::Uninstall { .. }
            ),
            "A candidate is active. Run traffic, promote or abort"
        );
    }
    let mut from = None;
    let action = match args.command {
        Command::Stage { .. } => Action::Upgrade,
        Command::Abort { .. } => {
            let id = active
                .and_then(|s| s.rollout.as_ref())
                .context("No candidate")?
                .base;
            from = Some(id);
            proposed = Some(h.snapshot(id)?.clone());
            Action::Rollback
        }
        Command::Traffic { .. } | Command::Promote { .. } => {
            let weight = if let Command::Traffic { percent, .. } = args.command {
                Some(percent)
            } else {
                None
            };
            proposed = Some(rollout::transition(
                &cloud.target,
                &cloud.dest,
                active.context("No active release")?,
                weight,
            )?);
            Action::Upgrade
        }
        Command::Rollback {
            revision, dry_run, ..
        } => {
            let s = h.snapshot(revision)?.clone();
            ensure!(
                s.template["Outputs"]["KramecsOwner"]["Value"] == cloud.dest.id,
                "Revision belongs to another target"
            );
            if dry_run {
                return emit(&s.template);
            }
            proposed = Some(s);
            from = Some(revision);
            Action::Rollback
        }
        Command::Uninstall { .. } => Action::Uninstall,
        Command::Install(_) => Action::Install,
        Command::Upgrade { install: false, .. } => Action::Upgrade,
        _ if h.active.is_some() => Action::Upgrade,
        _ => Action::Install,
    };
    if let Some(ref mut s) = proposed
        && action != Action::Rollback
        && !matches!(
            args.command,
            Command::Traffic { .. } | Command::Promote { .. }
        )
    {
        let mut pinned = std::collections::BTreeMap::new();
        for svc in s.manifest.services_mut() {
            let image = &svc.spec.image;
            if !pinned.contains_key(image) {
                pinned.insert(
                    image.clone(),
                    cloud
                        .pin(image)
                        .await
                        .with_context(|| format!("Image for {}", svc.name()))?,
                );
            }
            svc.spec.image = pinned[image].clone();
        }
        if let Some(old) = active {
            s.bindings = old.bindings.clone();
            s.bindings
                .retain(|name, _| s.manifest.services().iter().any(|svc| svc.name() == name));
        }
        s.template = rollout::compile(&cloud.target, &cloud.dest, s)?;
    }
    if let Command::Stage {
        ref input,
        ref service,
        strategy,
        priority,
    } = args.command
    {
        let proposal = rollout::stage(
            &cloud.target,
            &cloud.dest,
            active.context("No revision")?,
            proposed.take().context("Missing proposal")?,
            rollout::Rollout {
                base: h.active.context("Missing revision")?,
                strategy,
                priority,
                weight: 0,
                service: service.clone(),
            },
        )?;
        if input.dry_run {
            return emit(&proposal.template);
        }
        proposed = Some(proposal);
    }
    let stack_id = cloud.preflight(&h, action).await?;
    ensure!(
        action != Action::Install || h.active.is_none(),
        "Active stack no longer exists in AWS. Check history before installing"
    );
    let mut changes = Vec::new();
    if let Some(s) = &proposed {
        let empty = json!({});
        let old = h
            .current()?
            .map(|c| &c.template["Resources"])
            .unwrap_or(&empty);
        diff(old, &s.template["Resources"], "Resources", &mut changes);
        if let Some(active) = active {
            diff(
                &serde_json::to_value(&active.manifest)?,
                &serde_json::to_value(&s.manifest)?,
                "Manifest",
                &mut changes,
            );
        }
    }
    if matches!(args.command, Command::Plan { .. }) || (proposed.is_some() && changes.is_empty()) {
        return emit(
            &json!({"stack":cloud.dest.stack,"action":action,"active":h.active,"changes":changes,"applied":false}),
        );
    }
    if matches!(
        args.command,
        Command::Promote { .. } | Command::Traffic { percent: 1.., .. }
    ) {
        let report = cloud
            .verify(active.context("Missing release")?, None, args.timeout)
            .await?;
        ensure!(
            report["passed"] == true,
            "Traffic is unchanged. Run kramecs test"
        );
    }
    if let Some(old) = active {
        let phase = if action == Action::Uninstall {
            "preUninstall"
        } else {
            "preUpgrade"
        };
        let source = if action == Action::Upgrade {
            proposed.as_ref().unwrap_or(old)
        } else {
            old
        };
        if action != Action::Rollback && verify::has_hooks(source, phase) {
            let report = cloud.verify(source, Some(phase), 0).await?;
            ensure!(
                report["passed"] == true,
                "Hook {phase} failed. No resources changed. {report}"
            );
        }
    }
    let id = h.begin(action, proposed, from)?;
    h.revisions.last_mut().unwrap().atomic = atomic;
    let reserved = cloud.save(&h, etag.as_deref()).await?;
    eprintln!("{} · {:?} · revision {id}", cloud.dest.stack, action);
    cloud
        .submit(
            h.pending().context("Missing reservation")?,
            stack_id.as_deref(),
            h.current()?,
        )
        .await
        .context(
            "Request unconfirmed. Run status, then resume, resume --retry or resume --abandon",
        )?;
    confirm(&cloud, &mut h, Some(&reserved), args.timeout).await
}

async fn confirm(cloud: &Cloud, h: &mut History, etag: Option<&str>, timeout: u64) -> Result<()> {
    let mut tag = etag.map(str::to_owned);
    loop {
        let r = h.pending().context("Missing pending revision")?;
        let id = r.revision;
        let result = cloud.wait(r, timeout).await?;
        let recovery = r.recovery_for;
        if let Ok(Some(ref stack_id)) = result {
            let candidate = r.snapshot.as_ref().context("Missing candidate")?;
            let phase = match r.action {
                Action::Install => "postInstall",
                Action::Upgrade => "postUpgrade",
                Action::Rollback => "postRollback",
                Action::Uninstall => unreachable!(),
            };
            let mut failure = None;
            if r.atomic || recovery.is_some() {
                let report = cloud
                    .verify(candidate, None, timeout)
                    .await
                    .context("Check was inconclusive. Keep the operation pending and run resume")?;
                eprintln!("{}", serde_saphyr::to_string(&report)?);
                if report["passed"] != true {
                    failure = Some(format!("Service checks failed for revision {id}"));
                }
            }
            if failure.is_none() && verify::has_hooks(candidate, phase) {
                let report = cloud.verify(candidate, Some(phase), 0).await?;
                eprintln!("{}", serde_saphyr::to_string(&report)?);
                if report["passed"] != true {
                    failure = Some(format!("Hook {phase} failed"));
                }
            }
            if let Some(reason) = failure {
                if r.atomic {
                    let source = h.active.context("No recoverable revision")?;
                    let original = h.snapshot(source)?.clone();
                    let failed = candidate.clone();
                    h.finish(Err(reason.clone()))?;
                    let restored = h.begin(Action::Rollback, Some(original), Some(source))?;
                    h.revisions.last_mut().unwrap().recovery_for = Some(id);
                    // Reserve the recovery and record the failure in the same conditional S3 write.
                    tag = Some(cloud.save(h, tag.as_deref()).await?);
                    eprintln!("{reason}. Restoring {source} as revision {restored}");
                    cloud
                        .submit(h.pending().unwrap(), Some(stack_id), Some(&failed))
                        .await
                        .context("Recovery pending. Run status and then resume")?;
                    continue;
                }
                if recovery.is_some() {
                    anyhow::bail!(
                        "Recovery checks failed. The operation remains pending. Run resume. {reason}"
                    );
                }
                // The stack is live even when an optional post hook fails.
                h.finish(result)?;
                h.revisions.last_mut().unwrap().reason = Some(reason.clone());
                cloud.save(h, tag.as_deref()).await?;
                bail!("{reason}. Revision {id} remains deployed");
            }
        }
        let error = result.as_ref().err().cloned();
        h.finish(result)?;
        cloud
            .save(h, tag.as_deref())
            .await
            .context("Result pending. Run status and then resume")?;
        if let Some(msg) = error {
            bail!("Revision {id} failed. {msg}");
        }
        if let Some(failed) = recovery {
            emit(
                &json!({"stack":cloud.dest.stack,"failed":failed,"recovered":true,"active":h.active}),
            )?;
            bail!("Revision {failed} failed. Recovery verified as revision {id}");
        }
        return emit(
            &json!({"stack":cloud.dest.stack,"revision":id,"active":h.active,"applied":true}),
        );
    }
}

// Diff paths avoid printing environment contents into CI output.
fn diff(a: &Value, b: &Value, path: &str, changes: &mut Vec<String>) {
    if a == b {
        return;
    }
    if let (Value::Object(l), Value::Object(r)) = (a, b) {
        for key in l
            .keys()
            .chain(r.keys())
            .collect::<std::collections::BTreeSet<_>>()
        {
            diff(&a[key], &b[key], &format!("{path}.{key}"), changes);
        }
    } else if let (Value::Array(l), Value::Array(r)) = (a, b) {
        for i in 0..l.len().max(r.len()) {
            diff(&a[i], &b[i], &format!("{path}[{i}]"), changes);
        }
    } else {
        changes.push(path.into());
    }
}
