use crate::{
    chart::Target,
    history::{Action, History, Revision, Snapshot},
    stack::Destination,
};
use anyhow::{Context, Result, bail, ensure};
use aws_config::{BehaviorVersion, Region};
use aws_sdk_cloudformation::{
    self as cf,
    error::ProvideErrorMetadata,
    types::{Stack, Tag},
};
use aws_sdk_s3::{self as s3, primitives::ByteStream};
use serde_json::{Value, json};
use std::{collections::BTreeMap, time::Duration};

pub struct Cloud {
    s3: s3::Client,
    cfn: cf::Client,
    ecs: aws_sdk_ecs::Client,
    pub(crate) ecr: aws_sdk_ecr::Client,
    pub(crate) elb: aws_sdk_elasticloadbalancingv2::Client,
    pub target: Target,
    pub dest: Destination,
}

pub fn output<'a>(s: &'a Stack, key: &str) -> Option<&'a str> {
    s.outputs()
        .iter()
        .find(|o| o.output_key() == Some(key))
        .and_then(|o| o.output_value())
}
pub fn state(s: &Stack) -> &str {
    s.stack_status().map(|x| x.as_str()).unwrap_or("UNKNOWN")
}

impl Cloud {
    pub async fn connect(target: Target, dest: Destination) -> Result<Self> {
        let mut loader = aws_config::defaults(BehaviorVersion::latest())
            .region(Region::new(target.region.clone()));
        if let Some(url) = &target.endpoint {
            loader = loader
                .endpoint_url(url)
                .credentials_provider(s3::config::Credentials::new(
                    "test", "test", None, None, "floci",
                ));
        } else if let Some(profile) = &target.profile {
            loader = loader.profile_name(profile);
        }
        let cfg = loader.load().await;
        let sts = aws_sdk_sts::Client::new(&cfg);
        let id = sts
            .get_caller_identity()
            .send()
            .await
            .context("STS no respondió. Comprueba el endpoint y las credenciales")?;
        ensure!(
            id.account() == Some(&target.account),
            "La cuenta AWS no coincide con kramecs.yaml"
        );
        let s3 = s3::Client::from_conf(
            s3::config::Builder::from(&cfg)
                .force_path_style(true)
                .build(),
        );
        Ok(Self {
            s3,
            cfn: cf::Client::new(&cfg),
            ecs: aws_sdk_ecs::Client::new(&cfg),
            ecr: aws_sdk_ecr::Client::new(&cfg),
            elb: aws_sdk_elasticloadbalancingv2::Client::new(&cfg),
            target,
            dest,
        })
    }
    pub async fn pin(&self, image: &str) -> Result<String> {
        if image.contains("@sha256:") {
            return Ok(image.into());
        }
        let (repo, tag) = image
            .rsplit_once(':')
            .context("La imagen requiere un tag o digest")?;
        if let Some((registry, path)) = repo.split_once('/') {
            let suffix = format!(".dkr.ecr.{}.amazonaws.com", self.target.region);
            if let Some(account) = registry.strip_suffix(&suffix) {
                let id = aws_sdk_ecr::types::ImageIdentifier::builder()
                    .image_tag(tag)
                    .build();
                let resp = self
                    .ecr
                    .describe_images()
                    .registry_id(account)
                    .repository_name(path)
                    .image_ids(id)
                    .send()
                    .await
                    .context("No se pudo resolver el tag de ECR")?;
                let digest = resp
                    .image_details()
                    .first()
                    .and_then(|i| i.image_digest())
                    .context("ECR no devolvió el digest")?;
                ensure!(
                    regex::Regex::new(r"^sha256:[0-9a-f]{64}$")?.is_match(digest),
                    "Digest incorrecto en ECR"
                );
                return Ok(format!("{repo}@{digest}"));
            }
        }
        ensure!(
            self.target.endpoint.is_some(),
            "Para despliegues AWS usa un tag de ECR privado en la región de destino o indica una imagen con @sha256 en el manifiesto"
        );
        Ok(image.into())
    }
    pub async fn load(&self) -> Result<(History, Option<String>)> {
        let response = self
            .s3
            .get_object()
            .bucket(&self.target.bucket)
            .key(&self.dest.key)
            .expected_bucket_owner(&self.target.account)
            .send()
            .await;
        let obj = match response {
            Ok(x) => x,
            Err(e) if e.as_service_error().is_some_and(|x| x.is_no_such_key()) => {
                return Ok((History::default(), None));
            }
            Err(e) => return Err(e).context(
                "No se pudo leer el historial de S3. Revisa el bucket y permisos GetObject y ListBucket"
            ),
        };
        let etag = obj
            .e_tag()
            .context("S3 no devolvió el ETag del historial")?
            .to_owned();
        let data = obj.body.collect().await?.into_bytes();
        Ok((
            serde_saphyr::from_slice(&data).context("Historial YAML no válido")?,
            Some(etag),
        ))
    }
    // A single conditional object makes reserving a revision and moving the active pointer atomic.
    pub async fn save(&self, h: &History, expected: Option<&str>) -> Result<String> {
        let data = serde_saphyr::to_string(h)?;
        let req = self
            .s3
            .put_object()
            .bucket(&self.target.bucket)
            .key(&self.dest.key)
            .expected_bucket_owner(&self.target.account)
            .content_type("application/yaml")
            .body(ByteStream::from(data.into_bytes()));
        let req = match expected {
            Some(etag) => req.if_match(etag),
            None => req.if_none_match("*"),
        };
        let o = req.send().await.context(
            "No se pudo guardar en S3. Si cambió el historial, consulta status antes de reintentar",
        )?;
        Ok(o.e_tag()
            .context("S3 no devolvió ETag al escribir")?
            .to_owned())
    }
    pub async fn describe(&self) -> Result<Option<Stack>> {
        let r = self
            .cfn
            .describe_stacks()
            .stack_name(&self.dest.stack)
            .send()
            .await;
        match r {
            Ok(out) => Ok(out.stacks().first().cloned()),
            Err(e)
                if e.as_service_error().is_some_and(|s| {
                    s.code() == Some("ValidationError")
                        && s.message().unwrap_or("").contains("does not exist")
                }) =>
            {
                Ok(None)
            }
            Err(e) => Err(e).context("No se pudo consultar CloudFormation"),
        }
    }
    fn owned(&self, stack: &Stack) -> bool {
        output(stack, "KramecsOwner") == Some(&self.dest.id)
            || stack
                .tags()
                .iter()
                .any(|t| t.key() == Some("kramecs-owner") && t.value() == Some(&self.dest.id))
    }
    pub async fn preflight(&self, h: &History, action: Action) -> Result<Option<String>> {
        let stack = self.describe().await?;
        if action == Action::Install {
            ensure!(
                stack.is_none(),
                "Ya existe un stack {}. No se adoptan recursos automáticamente",
                self.dest.stack
            );
            return Ok(None);
        }
        let s = stack.context("No existe el stack. Revisa el destino y el historial")?;
        ensure!(self.owned(&s), "El stack no pertenece a esta release");
        if let Some(id) = &h.stack_id {
            ensure!(
                s.stack_id() == Some(id),
                "El stack ha sido sustituido externamente"
            );
        } else {
            ensure!(
                action == Action::Uninstall
                    && h.revisions.iter().any(|r| r.action == Action::Install)
                    && matches!(
                        state(&s),
                        "ROLLBACK_COMPLETE" | "CREATE_FAILED" | "DELETE_FAILED"
                    ),
                "No hay un stack gestionado por esta release"
            );
        }
        ensure!(
            matches!(
                state(&s),
                "CREATE_COMPLETE" | "UPDATE_COMPLETE" | "UPDATE_ROLLBACK_COMPLETE"
            ) || (action == Action::Uninstall
                && matches!(
                    state(&s),
                    "ROLLBACK_COMPLETE" | "CREATE_FAILED" | "DELETE_FAILED"
                )),
            "Estado de CloudFormation incompatible: {}",
            state(&s)
        );
        if let Some(n) = h.pending().and_then(|r| r.recovery_for).or(h.active) {
            ensure!(
                output(&s, "KramecsRevision") == Some(n.to_string().as_str()),
                "Revisión distinta en AWS y S3. Comprueba status"
            );
        }
        Ok(Some(s.stack_id().context("Falta StackId")?.to_owned()))
    }
    fn token(&self, r: &Revision) -> String {
        format!("kramecs-{}-{}", &self.dest.id[..24], r.revision)
    }

    pub async fn submit(
        &self,
        r: &Revision,
        stack_id: Option<&str>,
        previous: Option<&Snapshot>,
    ) -> Result<()> {
        let token = self.token(r);
        if r.action == Action::Uninstall {
            self.cfn
                .delete_stack()
                .stack_name(stack_id.context("Falta StackId")?)
                .client_request_token(token)
                .send()
                .await?;
        } else {
            let mut tpl = r
                .snapshot
                .as_ref()
                .context("Falta plantilla")?
                .template
                .clone();
            if let Some(old) = previous {
                let new = r.snapshot.as_ref().context("Falta manifiesto")?;
                crate::stack::prepare_update(
                    &mut tpl,
                    &self.dest.bound(&new.bindings),
                    &new.manifest,
                    &self.dest.bound(&old.bindings),
                    &old.manifest,
                );
            }
            tpl["Outputs"]["KramecsRevision"] = json!({"Value":r.revision.to_string()});
            let body = serde_saphyr::to_string(&tpl)?;
            ensure!(
                body.len() <= 51200,
                "Plantilla de CloudFormation demasiado grande"
            );
            let tag = Tag::builder()
                .key("kramecs-owner")
                .value(&self.dest.id)
                .build();
            if r.action == Action::Install {
                self.cfn
                    .create_stack()
                    .stack_name(&self.dest.stack)
                    .client_request_token(token)
                    .tags(tag)
                    .template_body(body)
                    .send()
                    .await?;
            } else {
                self.cfn
                    .update_stack()
                    .stack_name(stack_id.context("Falta StackId")?)
                    .client_request_token(token)
                    .tags(tag)
                    .template_body(body)
                    .send()
                    .await?;
            }
        }
        Ok(())
    }

    pub(crate) async fn services(
        &self,
        snapshot: &Snapshot,
    ) -> Result<BTreeMap<String, aws_sdk_ecs::types::Service>> {
        let mut services = BTreeMap::new();
        let dest = self.dest.bound(&snapshot.bindings);
        for group in snapshot.manifest.services().chunks(10) {
            let names = group
                .iter()
                .map(|svc| dest.service_name(svc.name()))
                .collect();
            let response = self
                .ecs
                .describe_services()
                .cluster(&self.target.cluster)
                .set_services(Some(names))
                .send()
                .await
                .context("Error al consultar los servicios ECS")?;
            for svc in response.services() {
                let name = svc
                    .service_name()
                    .context("ECS no devolvió el nombre del servicio")?;
                services.insert(name.to_owned(), svc.clone());
            }
        }
        Ok(services)
    }
    pub async fn status(&self, h: &History) -> Result<Value> {
        let stack = self.describe().await?;
        let mut info = json!({"name":self.dest.stack,"cluster":self.target.cluster,"account":self.target.account,
            "region":self.target.region,"active":h.active,"pending":h.pending().map(|r|r.revision),
            "cloudFormation":stack.as_ref().map(state),"stackRevision":stack.as_ref().and_then(|s|output(s,"KramecsRevision"))});
        if let Some(ref s) = stack
            && let Some(listener) = output(s, "ListenerArn")
        {
            info["alb"] = json!({"listenerArn":listener,"dnsName":output(s,"AlbDnsName")});
        }
        if let Some(snapshot) = h
            .pending()
            .and_then(|r| r.snapshot.as_ref())
            .or(h.current()?)
        {
            let found = self.services(snapshot).await?;
            if let Some(r) = &snapshot.rollout {
                info["rollout"] = json!(r);
            }
            let dest = self.dest.bound(&snapshot.bindings);
            for svc in snapshot.manifest.services() {
                let name = dest.service_name(svc.name());
                let mut row = json!({"name":name,"status":"MISSING"});
                if let Some(live) = found.get(&name) {
                    row["status"] = json!(live.status());
                    if live.status() != Some("INACTIVE") {
                        row["running"] = json!(live.running_count());
                        row["desired"] = json!(live.desired_count());
                        row["pending"] = json!(live.pending_count());
                        row["taskDefinition"] = json!(live.task_definition());
                    }
                }
                if let Some(ingress) = &svc.spec.ingress {
                    row["ingress"] = json!(ingress);
                }
                if let Some(scaling) = &svc.spec.autoscaling {
                    row["autoscaling"] = json!(scaling);
                }
                if snapshot.manifest.services().len() == 1 {
                    info["ecs"] = row;
                } else {
                    info["services"][svc.name()] = row;
                }
            }
        }
        Ok(info)
    }

    async fn stable(&self, stack: &Stack, snapshot: &Snapshot) -> Result<bool> {
        let services = self.services(snapshot).await?;
        let dest = self.dest.bound(&snapshot.bindings);
        for svc in snapshot.manifest.services() {
            let key = self.dest.resource(svc.name(), "TaskArn");
            let task =
                output(stack, &key).with_context(|| format!("CloudFormation no devolvió {key}"))?;
            let Some(live) = services.get(&dest.service_name(svc.name())) else {
                return Ok(false);
            };
            let desired = live.desired_count();
            let count_ok = match &svc.spec.autoscaling {
                Some(a) => (i32::from(a.min)..=i32::from(a.max)).contains(&desired),
                None => desired == i32::from(svc.spec.replicas),
            };
            if live.status() != Some("ACTIVE")
                || live.task_definition() != Some(task)
                || !count_ok
                || live.running_count() != desired
                || live.pending_count() != 0
            {
                return Ok(false);
            }
        }
        Ok(true)
    }

    // Only a terminal AWS result may advance the active revision. Transport errors remain resumable.
    pub async fn wait(&self, r: &Revision, timeout: u64) -> Result<Result<Option<String>, String>> {
        let start = tokio::time::Instant::now();
        let pause = if self.target.endpoint.is_some() {
            Duration::from_millis(300)
        } else {
            Duration::from_secs(5)
        };
        let expected = r.revision.to_string();
        loop {
            let stack = self.describe().await?;
            if let Some(ref s) = stack {
                let status = state(s);
                if status == "DELETE_COMPLETE" && r.action == Action::Uninstall {
                    return Ok(Ok(None));
                }
                if status.ends_with("_FAILED")
                    || matches!(status, "ROLLBACK_COMPLETE" | "UPDATE_ROLLBACK_COMPLETE")
                {
                    // DescribeStacks may still show the *previous* operation after a retry.
                    // Confirm the terminal event's request token before recording failure.
                    let events = self
                        .cfn
                        .describe_stack_events()
                        .stack_name(&self.dest.stack)
                        .send()
                        .await
                        .context("No se pudo comprobar el evento de CloudFormation")?;
                    let token = self.token(r);
                    if events.stack_events().iter().any(|e| {
                        e.resource_type() == Some("AWS::CloudFormation::Stack")
                            && e.client_request_token() == Some(token.as_str())
                            && e.resource_status().map(|s| s.as_str()) == Some(status)
                    }) {
                        return Ok(Err(format!(
                            "{}: {}",
                            status,
                            s.stack_status_reason()
                                .unwrap_or("consulta los eventos de CloudFormation")
                        )));
                    }
                }
                if r.action != Action::Uninstall
                    && matches!(status, "CREATE_COMPLETE" | "UPDATE_COMPLETE")
                    && output(s, "KramecsRevision") == Some(&expected)
                    && self.owned(s)
                {
                    let snapshot = r.snapshot.as_ref().context("Falta la revisión")?;
                    if self.stable(s, snapshot).await? {
                        return Ok(Ok(Some(s.stack_id().context("Falta StackId")?.into())));
                    }
                }
            } else if r.action == Action::Uninstall {
                return Ok(Ok(None));
            }
            if start.elapsed() >= Duration::from_secs(timeout) {
                bail!(
                    "Se agotó la espera sin confirmar la revisión {}. Conservada como pendiente. Consulta status y ejecuta resume",
                    r.revision
                );
            }
            tokio::time::sleep(pause).await;
        }
    }
}
