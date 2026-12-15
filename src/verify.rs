use crate::{
    aws::{Cloud, output},
    chart::{Service, Spec},
    history::Snapshot,
};
use anyhow::{Context, Result, ensure};
use reqwest::{Certificate, Client, redirect::Policy};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{env, net::SocketAddr, time::Duration};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Check {
    path: String,
    #[serde(default = "ok")]
    status: u16,
    #[serde(default)]
    contains: Option<String>,
    #[serde(default = "timeout")]
    timeout_seconds: u64,
    #[serde(default)]
    host: Option<String>,
}
fn ok() -> u16 {
    200
}
fn timeout() -> u64 {
    5
}

pub fn validate(s: &Spec) -> Result<()> {
    for name in s.hooks.keys() {
        ensure!(
            matches!(
                name.as_str(),
                "preUpgrade" | "postUpgrade" | "postInstall" | "postRollback" | "preUninstall"
            ),
            "Hook desconocido: {name}"
        );
    }
    let checks = s.checks.iter().chain(s.hooks.values().flatten());
    ensure!(checks.clone().count() <= 32, "Demasiadas comprobaciones");
    let domain = regex::Regex::new(r"^([a-z0-9][a-z0-9-]*\.)+[a-z]{2,}$")?;
    for c in checks {
        let i = s
            .ingress
            .as_ref()
            .context("Una comprobación HTTP necesita ingress")?;
        ensure!(
            c.path.starts_with('/')
                && !c.path.starts_with("//")
                && !c.path.contains(['#', '\\'])
                && !c.path.contains(char::is_whitespace)
                && c.path.len() <= 2048,
            "Ruta HTTP inválida"
        );
        ensure!(
            (100..=599).contains(&c.status) && (1..=60).contains(&c.timeout_seconds),
            "Estado o timeoutSeconds de prueba inválido"
        );
        ensure!(
            c.contains
                .as_ref()
                .is_none_or(|v| !v.is_empty() && v.len() <= 4096),
            "contains inválido"
        );
        if let Some(h) = &c.host {
            ensure!(domain.is_match(h), "Host de prueba inválido");
            if let Some(pattern) = &i.host {
                ensure!(
                    pattern == h
                        || pattern
                            .strip_prefix('*')
                            .is_some_and(|suffix| h.ends_with(suffix)),
                    "Dominio incompatible con ingress.host"
                );
            }
        } else {
            ensure!(
                !i.host.as_deref().is_some_and(|h| h.contains('*')),
                "Con un comodín define checks[].host"
            );
        }
    }
    Ok(())
}

pub fn has_hooks(s: &Snapshot, phase: &str) -> bool {
    s.manifest
        .services()
        .iter()
        .any(|svc| svc.spec.hooks.get(phase).is_some_and(|v| !v.is_empty()))
}
struct Listener {
    dns: String,
    port: u16,
    https: bool,
    local: bool,
}

impl Cloud {
    async fn listener(&self, stack: &aws_sdk_cloudformation::types::Stack) -> Result<Listener> {
        let arn = output(stack, "ListenerArn").context("Sin listener en la release")?;
        let rsp = self
            .elb
            .describe_listeners()
            .listener_arns(arn)
            .send()
            .await?;
        let l = rsp
            .listeners()
            .first()
            .context("No se encontró el listener")?;
        let protocol = l.protocol().context("Sin protocolo")?.as_str();
        ensure!(matches!(protocol, "HTTP" | "HTTPS"), "Listener no HTTP");
        let dns = if let Some(d) = output(stack, "AlbDnsName") {
            d.to_owned()
        } else {
            let lb = self
                .elb
                .describe_load_balancers()
                .load_balancer_arns(l.load_balancer_arn().context("Falta ARN del ALB")?)
                .send()
                .await?;
            lb.load_balancers()
                .first()
                .and_then(|b| b.dns_name())
                .context("Sin DNS del ALB")?
                .to_owned()
        };
        Ok(Listener {
            dns,
            port: l.port().context("Falta puerto")?.try_into()?,
            https: protocol == "HTTPS",
            local: self.target.endpoint.is_some(),
        })
    }

    // An SDK or transport error is inconclusive. Only an observed mismatch
    // produces a negative report that can trigger automatic recovery.
    pub async fn verify(&self, s: &Snapshot, phase: Option<&str>, wait: u64) -> Result<Value> {
        let stack = self.describe().await?.context("No hay stack")?;
        let d = self.dest.bound(&s.bindings);
        let mut report = json!({"passed":true,"phase":phase.unwrap_or("test"),"services":{}});
        let live = self.services(s).await?;
        let mut listener = None;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(wait.min(900));
        for svc in s.manifest.services() {
            let name = svc.name();
            let tests = match phase {
                Some(p) => match svc.spec.hooks.get(p) {
                    Some(t) => t,
                    None => continue,
                },
                None => &svc.spec.checks,
            };
            let mut row = json!({"passed":true,"checks":[]});
            let mut pass = true;
            if phase.is_none() {
                let Some(ecs) = live.get(&d.service_name(name)) else {
                    report["passed"] = json!(false);
                    report["services"][name] = json!({"passed":false,"ecs":"MISSING"});
                    continue;
                };
                let n = ecs.desired_count();
                let count_ok = svc
                    .spec
                    .autoscaling
                    .as_ref()
                    .map_or(n == i32::from(svc.spec.replicas), |a| {
                        (i32::from(a.min)..=i32::from(a.max)).contains(&n)
                    });
                let task = output(&stack, &d.resource(name, "TaskArn")).context("Falta TaskArn")?;
                pass = ecs.status() == Some("ACTIVE")
                    && ecs.pending_count() == 0
                    && ecs.running_count() == n
                    && count_ok
                    && ecs.task_definition() == Some(task);
                row["ecs"] = json!({"desired":n,"running":ecs.running_count(),"pending":ecs.pending_count(),"passed":pass});
                if svc.spec.ingress.is_some() {
                    let arn = ecs
                        .load_balancers()
                        .first()
                        .and_then(|v| v.target_group_arn())
                        .context("Falta el grupo de destino")?;
                    loop {
                        let rsp = self
                            .elb
                            .describe_target_health()
                            .target_group_arn(arn)
                            .send()
                            .await?;
                        let states = rsp
                            .target_health_descriptions()
                            .iter()
                            .map(|t| {
                                t.target_health()
                                    .and_then(|h| h.state())
                                    .map(|v| v.as_str())
                                    .unwrap_or("unknown")
                            })
                            .filter(|v| *v != "draining")
                            .collect::<Vec<_>>();
                        let good = n >= 0
                            && states.len() >= n as usize
                            && (n > 0 || (states.is_empty() && tests.is_empty()))
                            && states.iter().all(|v| *v == "healthy");
                        if good || tokio::time::Instant::now() >= deadline {
                            row["targets"] = json!(states);
                            pass &= good;
                            break;
                        }
                        tokio::time::sleep(Duration::from_secs(1)).await;
                    }
                }
            }
            if pass {
                for test in tests {
                    if listener.is_none() {
                        listener = Some(self.listener(&stack).await?);
                    }
                    let result = probe(listener.as_ref().unwrap(), test, svc, s)
                        .await
                        .with_context(|| format!("Sin respuesta concluyente de {name}"))?;
                    pass &= result["passed"] == true;
                    row["checks"].as_array_mut().unwrap().push(result);
                }
            }
            row["passed"] = json!(pass);
            if !pass {
                report["passed"] = json!(false);
            }
            report["services"][name] = row;
        }
        Ok(report)
    }
}

async fn probe(l: &Listener, c: &Check, svc: &Service, s: &Snapshot) -> Result<Value> {
    let ingress = svc.spec.ingress.as_ref().context("Falta ingress")?;
    let mut host = c
        .host
        .clone()
        .or_else(|| ingress.host.clone())
        .unwrap_or_else(|| l.dns.clone());
    let mut client = Client::builder()
        .no_proxy()
        .redirect(Policy::none())
        .timeout(Duration::from_secs(c.timeout_seconds));
    let mut port = l.port;
    if l.local {
        let addr = env::var("KRAMECS_TEST_ADDR")
            .unwrap_or_else(|_| format!("127.0.0.1:{port}"))
            .parse::<SocketAddr>()?;
        ensure!(
            addr.ip().is_loopback() && addr.port() > 0,
            "KRAMECS_TEST_ADDR debe ser de bucle local"
        );
        port = addr.port();
        if host == l.dns {
            host = env::var("KRAMECS_TEST_HOST").unwrap_or(host);
        }
        if let Ok(file) = env::var("KRAMECS_TEST_CA") {
            client = client.add_root_certificate(Certificate::from_pem(&std::fs::read(file)?)?);
        }
        client = client.resolve(&host, addr);
    } else if host != l.dns {
        let ips = tokio::net::lookup_host((l.dns.as_str(), port))
            .await?
            .collect::<Vec<_>>();
        ensure!(!ips.is_empty(), "El ALB no resolvió a ninguna dirección");
        client = client.resolve_to_addrs(&host, &ips);
    }
    ensure!(
        regex::Regex::new(r"^[A-Za-z0-9.-]+$")?.is_match(&host)
            && host.parse::<std::net::IpAddr>().is_err(),
        "Se requiere nombre DNS de prueba"
    );
    let scheme = if l.https { "https" } else { "http" };
    let mut request = client
        .build()?
        .get(format!("{scheme}://{host}:{port}{}", c.path))
        .header("host", &host);
    if let Some(p) = &s.rollout {
        if svc.name() == crate::rollout::PREVIEW {
            request = request.header("x-kramecs-preview", "candidate");
        } else if svc.name() == p.service {
            request = request.header("x-kramecs-preview", "stable");
        }
    }
    let mut response = request.send().await?;
    let status = response.status().as_u16();
    let mut matches = true;
    if let Some(needle) = &c.contains {
        let mut buf = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            let n = chunk.len().min(1024 * 1024 - buf.len());
            buf.extend_from_slice(&chunk[..n]);
            if buf.len() == 1024 * 1024 {
                break;
            }
        }
        matches = String::from_utf8_lossy(&buf).contains(needle);
    }
    Ok(
        json!({"path":c.path,"status":status,"expected":c.status,"contentMatched":matches,"passed":status==c.status&&matches}),
    )
}
