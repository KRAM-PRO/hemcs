use anyhow::{Context, Result, bail, ensure};
use minijinja::{Environment, UndefinedBehavior, context};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

const API: &str = "kramecs.io/v1alpha1";
const EXAMPLE: &[(&str, &str)] = &[
    ("Chart.yaml", include_str!("../examples/pedidos/Chart.yaml")),
    (
        "values.yaml",
        include_str!("../examples/pedidos/values.yaml"),
    ),
    (
        "values-dev.yaml",
        include_str!("../examples/pedidos/values-dev.yaml"),
    ),
    (
        "values-prod.yaml",
        include_str!("../examples/pedidos/values-prod.yaml"),
    ),
    (
        "kramecs.yaml",
        include_str!("../examples/pedidos/kramecs.yaml"),
    ),
    (
        "templates/service.yaml",
        include_str!("../examples/pedidos/templates/service.yaml"),
    ),
];
const MULTI: &[(&str, &str)] = &[
    ("Chart.yaml", include_str!("../examples/tienda/Chart.yaml")),
    (
        "values.yaml",
        include_str!("../examples/tienda/values.yaml"),
    ),
    (
        "values-dev.yaml",
        include_str!("../examples/tienda/values-dev.yaml"),
    ),
    (
        "values-prod.yaml",
        include_str!("../examples/tienda/values-prod.yaml"),
    ),
    (
        "kramecs.yaml",
        include_str!("../examples/tienda/kramecs.yaml"),
    ),
    (
        "templates/services.yaml",
        include_str!("../examples/tienda/templates/services.yaml"),
    ),
];

pub fn name(s: &str) -> Result<()> {
    ensure!(
        Regex::new(r"^[a-z][a-z0-9-]{0,38}[a-z0-9]$|^[a-z]$")?.is_match(s),
        "Nombre inválido «{s}». Usa 1–40 caracteres, minúsculas, números o guiones, empezando por letra"
    );
    Ok(())
}

pub fn create(dir: &Path, multi: bool) -> Result<()> {
    let n = dir
        .file_name()
        .and_then(|v| v.to_str())
        .context("Indica una carpeta nueva")?;
    name(n)?;
    fs::create_dir(dir).with_context(|| {
        format!(
            "No se pudo crear {}. Se necesita una carpeta nueva",
            dir.display()
        )
    })?;
    fs::create_dir(dir.join("templates"))?;
    let (files, base) = if multi {
        (MULTI, "tienda")
    } else {
        (EXAMPLE, "pedidos")
    };
    for (path, src) in files {
        fs::write(
            dir.join(path),
            if *path == "Chart.yaml" {
                src.replace(&format!("name: {base}"), &format!("name: {n}"))
            } else {
                src.to_string()
            },
        )?;
    }
    Ok(())
}

pub fn read<T: serde::de::DeserializeOwned>(p: &Path) -> Result<T> {
    let s = fs::read_to_string(p).with_context(|| format!("No se puede leer {}", p.display()))?;
    serde_saphyr::from_str(&s).with_context(|| format!("YAML no válido en {}", p.display()))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    environments: BTreeMap<String, Target>,
}

#[derive(Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Target {
    pub account: String,
    pub region: String,
    pub cluster: String,
    pub bucket: String,
    pub profile: Option<String>,
    pub endpoint: Option<String>,
    pub execution_role_arn: String,
    pub task_role_arn: Option<String>,
    pub subnets: Vec<String>,
    pub security_groups: Vec<String>,
    #[serde(default)]
    pub public_ip: bool,
    pub alb: Option<Alb>,
}

#[derive(Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Alb {
    pub vpc_id: String,
    pub listener_arn: Option<String>,
    pub scheme: Option<String>,
    pub subnets: Option<Vec<String>>,
    pub security_groups: Option<Vec<String>>,
    pub port: Option<u16>,
    pub certificate_arn: Option<String>,
}

impl Alb {
    fn validate(&self, t: &Target) -> Result<()> {
        ensure!(
            Regex::new(r"^vpc-[0-9a-f]{8}([0-9a-f]{9})?$")?.is_match(&self.vpc_id),
            "alb.vpcId no válido"
        );
        if let Some(listener) = &self.listener_arn {
            let pattern = format!(
                r"^arn:aws:elasticloadbalancing:{}:{}:listener/app/[A-Za-z0-9-]+/[0-9a-f]{{16}}/[0-9a-f]{{16}}$",
                t.region, t.account
            );
            ensure!(
                Regex::new(&pattern)?.is_match(listener),
                "alb.listenerArn debe identificar un listener ALB de la región y cuenta de destino"
            );
            ensure!(
                self.scheme.is_none()
                    && self.subnets.is_none()
                    && self.security_groups.is_none()
                    && self.port.is_none()
                    && self.certificate_arn.is_none(),
                "Para un ALB existente usa solo vpcId y listenerArn"
            );
        } else {
            ensure!(
                matches!(
                    self.scheme.as_deref(),
                    None | Some("internal" | "internet-facing")
                ) && self.port != Some(0),
                "Esquema o puerto del ALB no válido"
            );
            for (ids, prefix, min, max) in [
                (&self.subnets, "subnet", 2, 16),
                (&self.security_groups, "sg", 1, 5),
            ] {
                let ids = ids
                    .as_ref()
                    .with_context(|| format!("Falta la lista de {prefix} del ALB"))?;
                let re = Regex::new(&format!(r"^{prefix}-[0-9a-f]{{8}}([0-9a-f]{{9}})?$"))?;
                ensure!(
                    (min..=max).contains(&ids.len())
                        && ids.iter().collect::<BTreeSet<_>>().len() == ids.len()
                        && ids.iter().all(|id| re.is_match(id)),
                    "El ALB requiere entre {min} y {max} identificadores {prefix} distintos"
                );
            }
            if let Some(cert) = &self.certificate_arn {
                let re = format!(
                    r"^arn:aws:acm:{}:{}:certificate/[0-9a-fA-F-]{{36}}$",
                    t.region, t.account
                );
                ensure!(
                    Regex::new(&re)?.is_match(cert),
                    "Certificado ACM incompatible con el destino"
                );
            } else {
                ensure!(
                    self.port != Some(443),
                    "El puerto 443 del ALB requiere certificateArn"
                );
            }
        }
        Ok(())
    }
}

impl Target {
    pub fn load(path: &Path, env: &str) -> Result<Self> {
        name(env)?;
        let mut cfg: Config = read(path)?;
        let t = cfg
            .environments
            .remove(env)
            .with_context(|| format!("Entorno desconocido: {env}"))?;
        if let Some(url) = &t.endpoint {
            let addr: std::net::SocketAddr = url
                .strip_prefix("http://")
                .context("El endpoint de pruebas debe ser http://127.0.0.1:puerto")?
                .parse()?;
            ensure!(
                addr.ip().is_loopback() && addr.port() != 0 && t.profile.is_none(),
                "El emulador solo acepta una IP local y no admite perfiles AWS"
            );
        }
        ensure!(
            Regex::new(r"^\d{12}$")?.is_match(&t.account)
                && Regex::new(r"^[a-z]{2}(-[a-z]+)+-\d+$")?.is_match(&t.region),
            "Cuenta o región no válida"
        );
        ensure!(
            Regex::new(r"^[A-Za-z0-9_-]{1,255}$")?.is_match(&t.cluster),
            "Indica un nombre de clúster ECS"
        );
        ensure!(
            Regex::new(r"^[a-z0-9][a-z0-9.-]{1,61}[a-z0-9]$")?.is_match(&t.bucket),
            "Bucket S3 no válido"
        );
        for (ids, prefix, max) in [(&t.subnets, "subnet", 16), (&t.security_groups, "sg", 5)] {
            let re = Regex::new(&format!(r"^{prefix}-[0-9a-f]{{8}}([0-9a-f]{{9}})?$"))?;
            ensure!(
                (1..=max).contains(&ids.len()) && ids.iter().all(|id| re.is_match(id)),
                "Lista de identificadores {prefix} no válida"
            );
        }
        let role = Regex::new(&format!(r"^arn:aws:iam::{}:role/[\w+=,.@/-]+$", t.account))?;
        ensure!(
            role.is_match(&t.execution_role_arn)
                && t.task_role_arn.as_ref().is_none_or(|v| role.is_match(v)),
            "Revisa los ARN de roles y la cuenta de destino"
        );
        if let Some(alb) = &t.alb {
            alb.validate(&t)?;
        }
        Ok(t)
    }
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Chart {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dependencies: Vec<Dependency>,
    api_version: String,
    pub name: String,
    pub version: String,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Dependency {
    pub name: String,
    pub version: String,
    pub repository: Option<String>,
    pub digest: Option<String>,
}

impl Dependency {
    pub fn installed(&self, dir: &Path) -> Result<Chart> {
        let sub = dir.join("charts").join(&self.name);
        ensure!(
            !dir.join("charts").is_symlink() && !sub.is_symlink(),
            "No se admiten enlaces en charts"
        );
        let c = Chart::load(&sub)
            .with_context(|| format!("Falta charts/{}. Ejecuta dependency build", self.name))?;
        ensure!(
            c.name == self.name && c.version == self.version,
            "Versión o nombre incompatible en charts/{}",
            self.name
        );
        Ok(c)
    }
}

impl Chart {
    pub fn load(dir: &Path) -> Result<Self> {
        let c: Self = read(&dir.join("Chart.yaml"))?;
        name(&c.name)?;
        let mut deps = BTreeSet::new();
        for dep in &c.dependencies {
            name(&dep.name)?;
            ensure!(deps.insert(&dep.name), "Dependencia repetida: {}", dep.name);
            semver::Version::parse(&dep.version)
                .context("Fija una versión SemVer exacta en cada dependencia")?;
            if dep.repository.is_some() {
                ensure!(
                    dep.digest
                        .as_ref()
                        .is_some_and(|s| s.starts_with("sha256:") && s.len() == 71),
                    "Fija el digest OCI de {}",
                    dep.name
                );
            }
        }
        ensure!(
            c.api_version == API && !c.version.is_empty(),
            "Revisa apiVersion y version en Chart.yaml"
        );
        Ok(c)
    }
}

#[derive(Deserialize, Serialize, Clone, Debug)]
#[serde(untagged)]
pub enum Manifest {
    // Keep reading the original v0.1 S3 representation, including old rollbacks.
    Single(Box<Service>),
    Multiple(Vec<Service>),
}
impl Manifest {
    pub fn services(&self) -> &[Service] {
        match self {
            Self::Single(s) => std::slice::from_ref(s.as_ref()),
            Self::Multiple(v) => v,
        }
    }
    pub fn services_mut(&mut self) -> &mut [Service] {
        match self {
            Self::Single(s) => std::slice::from_mut(s.as_mut()),
            Self::Multiple(v) => v,
        }
    }
}
#[derive(Deserialize, Serialize, Clone, Debug)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Service {
    api_version: String,
    kind: String,
    metadata: Metadata,
    pub spec: Spec,
}
impl Service {
    pub fn rename(&mut self, name: &str) {
        self.metadata.name = name.to_string();
    }
    pub fn name(&self) -> &str {
        &self.metadata.name
    }
}
#[derive(Deserialize, Serialize, Clone, Debug)]
#[serde(deny_unknown_fields)]
struct Metadata {
    name: String,
}
#[derive(Deserialize, Serialize, Clone, Debug)]
#[serde(deny_unknown_fields)]
pub struct Spec {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub checks: Vec<crate::verify::Check>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub hooks: BTreeMap<String, Vec<crate::verify::Check>>,
    pub image: String,
    pub cpu: u32,
    pub memory: u32,
    pub replicas: u16,
    pub port: u16,
    #[serde(default)]
    pub environment: BTreeMap<String, String>,
    #[serde(default)]
    pub secrets: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ingress: Option<Ingress>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub autoscaling: Option<Scaling>,
}

#[derive(Deserialize, Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Ingress {
    pub priority: u16,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    pub path: String,
    pub health_check_path: String,
    #[serde(default)]
    pub grace_period_seconds: u32,
}

#[derive(Deserialize, Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Scaling {
    pub min: u16,
    pub max: u16,
    #[serde(
        rename = "targetCPU",
        alias = "targetCpu",
        skip_serializing_if = "Option::is_none"
    )]
    pub target_cpu: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_memory: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scale_in_cooldown: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scale_out_cooldown: Option<u32>,
}

fn validate(s: &Spec) -> Result<()> {
    crate::verify::validate(s)?;
    if let Some(i) = &s.ingress {
        ensure!(
            (1..=50000).contains(&i.priority),
            "Prioridad de regla fuera de 1..50000"
        );
        ensure!(
            Regex::new(r"^/[A-Za-z0-9._~*&@:?+$'/-]{0,127}$")?.is_match(&i.path),
            "ingress.path debe empezar por / y tener como máximo 128 caracteres"
        );
        ensure!(
            Regex::new(r"^/[^\s*?#]{0,1023}$")?.is_match(&i.health_check_path),
            "ingress.healthCheckPath requiere una ruta HTTP sin comodines"
        );
        if let Some(host) = &i.host {
            ensure!(
                host.len() <= 128
                    && Regex::new(r"^(\*\.)?([a-z0-9][a-z0-9-]*\.)+[a-z]{2,}$")?.is_match(host),
                "ingress.host no válido"
            );
        }
        let wildcards = i.path.matches(['*', '?']).count()
            + usize::from(i.host.as_ref().is_some_and(|host| host.starts_with('*')));
        ensure!(wildcards <= 5, "Demasiados comodines en la regla del ALB");
    }
    if let Some(a) = &s.autoscaling {
        ensure!(
            a.min > 0 && a.min <= s.replicas && s.replicas <= a.max && a.max <= 5000,
            "Se requiere 1 ≤ min ≤ replicas ≤ max ≤ 5000"
        );
        ensure!(
            a.target_cpu.is_some() || a.target_memory.is_some(),
            "Define targetCPU o targetMemory para autoscaling"
        );
        for target in [a.target_cpu, a.target_memory].into_iter().flatten() {
            ensure!(
                (1..=100).contains(&target),
                "Porcentaje de autoscaling fuera de 1..100"
            );
        }
        ensure!(
            [a.scale_in_cooldown, a.scale_out_cooldown]
                .into_iter()
                .flatten()
                .all(|v| v <= i32::MAX as u32),
            "Cooldown fuera de rango"
        );
    }
    let m = s.memory;
    let valid = match s.cpu {
        256 => matches!(m, 512 | 1024 | 2048),
        512 => m.is_multiple_of(1024) && (1024..=4096).contains(&m),
        1024 => m.is_multiple_of(1024) && (2048..=8192).contains(&m),
        2048 => m.is_multiple_of(1024) && (4096..=16384).contains(&m),
        4096 => m.is_multiple_of(1024) && (8192..=30720).contains(&m),
        8192 => m.is_multiple_of(4096) && (16384..=61440).contains(&m),
        16384 => m.is_multiple_of(8192) && (32768..=122880).contains(&m),
        32768 => matches!(m, 61440 | 122880 | 249856),
        _ => false,
    };
    ensure!(
        valid,
        "CPU y memoria incompatibles con Fargate Linux: {} / {} MiB",
        s.cpu,
        m
    );
    ensure!(
        s.port > 0 && s.replicas <= 5000,
        "Puerto o número de réplicas fuera de rango"
    );
    ensure!(
        Regex::new(
            r"^[a-z0-9][a-z0-9._/-]*(:[A-Za-z0-9_][A-Za-z0-9_.-]{0,127}|@sha256:[a-f0-9]{64})$"
        )?
        .is_match(&s.image),
        "La imagen requiere repositorio y tag o @sha256 de 64 dígitos"
    );
    let key = Regex::new(r"^[A-Za-z_][A-Za-z0-9_]*$")?;
    let arn = Regex::new(
        r"^arn:aws:(secretsmanager:[a-z0-9-]+:[0-9]{12}:secret:|ssm:[a-z0-9-]+:[0-9]{12}:parameter/)\S+$",
    )?;
    for k in s.environment.keys().chain(s.secrets.keys()) {
        ensure!(key.is_match(k), "Nombre de variable inválido: {k}");
    }
    for (k, v) in &s.secrets {
        ensure!(
            !s.environment.contains_key(k) && arn.is_match(v),
            "Secreto {k} duplicado o sin ARN de Secrets Manager/SSM"
        );
    }
    ensure!(
        !s.environment.values().any(|v| v.contains("{{resolve:")),
        "Usa secrets para referencias dinámicas"
    );
    Ok(())
}

fn merge(dst: &mut Value, src: Value) {
    match (dst, src) {
        (Value::Object(a), Value::Object(b)) => {
            for (k, v) in b {
                merge(a.entry(k).or_insert(Value::Null), v)
            }
        }
        (d, v) => *d = v,
    }
}
fn assign(dst: &mut Value, kv: &str, string: bool) -> Result<()> {
    let (k, v) = kv.split_once('=').context("Formato esperado: ruta=valor")?;
    let mut cur = dst;
    for part in k.split('.') {
        ensure!(!part.is_empty(), "Ruta incompleta: {k}");
        cur = cur
            .as_object_mut()
            .context("Solo se pueden atravesar mapas")?
            .entry(part)
            .or_insert_with(|| json!({}));
    }
    *cur = if string {
        Value::String(v.into())
    } else {
        serde_saphyr::from_str(v)?
    };
    Ok(())
}
#[derive(clap::Args, Default, Debug)]
pub struct Overrides {
    #[arg(short = 'f', long = "values", value_name = "YAML")]
    files: Vec<PathBuf>,
    #[arg(long = "set", value_name = "RUTA=VALOR")]
    set: Vec<String>,
    #[arg(long = "set-string", value_name = "RUTA=TEXTO")]
    strings: Vec<String>,
}

pub fn render(
    dir: &Path,
    chart: &Chart,
    release: &str,
    env: &str,
    opts: &Overrides,
) -> Result<(Manifest, Value)> {
    render_tree(dir, chart, release, env, opts, None, 0)
}

fn render_tree(
    dir: &Path,
    chart: &Chart,
    release: &str,
    env: &str,
    opts: &Overrides,
    parent: Option<Value>,
    depth: u8,
) -> Result<(Manifest, Value)> {
    ensure!(depth <= 8, "Más de ocho niveles de dependencias");
    name(release)?;
    name(env)?;
    let mut values: Value = read(&dir.join("values.yaml"))?;
    let overlay = dir.join(format!("values-{env}.yaml"));
    if overlay.try_exists()? {
        merge(&mut values, read(&overlay)?);
    }
    if let Some(overrides) = parent {
        ensure!(
            overrides.is_object(),
            "Los valores para una dependencia deben formar un mapa"
        );
        merge(&mut values, overrides);
    }
    for path in &opts.files {
        merge(&mut values, read(path)?);
    }
    for arg in &opts.set {
        assign(&mut values, arg, false)?;
    }
    for arg in &opts.strings {
        assign(&mut values, arg, true)?;
    }
    ensure!(values.is_object(), "Los valores deben formar un mapa YAML");
    let mut engine = Environment::new();
    engine.set_undefined_behavior(UndefinedBehavior::Strict);
    engine.set_fuel(Some(100_000));
    engine.set_recursion_limit(50);
    let mut files = fs::read_dir(dir.join("templates"))
        .context("Falta el directorio templates")?
        .map(|entry| entry.map(|e| e.path()))
        .collect::<std::io::Result<Vec<_>>>()?;
    files.sort();
    let mut all = BTreeMap::new();
    let mut priorities = BTreeSet::new();
    let mut routes = BTreeSet::new();
    for dep in &chart.dependencies {
        let sub = dep.installed(dir)?;
        let subdir = dir.join("charts").join(&dep.name);
        if let Some(expected) = &dep.digest {
            ensure!(
                *expected == crate::oci::Bundle::build(&subdir)?.reference(),
                "Digest inválido para la dependencia {}",
                dep.name
            );
        }
        let v = values["dependencies"].get(&dep.name).cloned();
        let (children, effective) = render_tree(
            &subdir,
            &sub,
            release,
            env,
            &Overrides::default(),
            v,
            depth + 1,
        )?;
        ensure!(
            values.get("dependencies").is_none_or(|v| v.is_object()),
            "dependencies debe ser un mapa"
        );
        values["dependencies"][&dep.name] = effective;
        for svc in children.services() {
            ensure!(
                all.insert(svc.name().to_owned(), svc.clone()).is_none(),
                "Servicio duplicado en dependencias: {}",
                svc.name()
            );
            if let Some(i) = &svc.spec.ingress {
                ensure!(
                    priorities.insert(i.priority)
                        && routes.insert((i.host.clone(), i.path.clone())),
                    "Ruta o prioridad repetida en {}",
                    dep.name
                );
            }
        }
    }
    for path in files {
        if !matches!(
            path.extension().and_then(|e| e.to_str()),
            Some("yaml" | "yml")
        ) {
            continue;
        }
        let source = fs::read_to_string(&path)?;
        let out = engine
            .render_str(
                &source,
                context!(values=>&values,release=>release,env=>env,chart=>chart),
            )
            .with_context(|| format!("Error de plantilla Jinja en {}", path.display()))?;
        let services = serde_saphyr::from_multiple::<Service>(&out)
            .with_context(|| format!("{} · documento Service inválido", path.display()))?;
        for service in services {
            let key = service.name().to_owned();
            if service.kind != "Service" || service.api_version != API {
                bail!("Se esperaba Service de {API} en {}", path.display());
            }
            name(&key)?;
            validate(&service.spec).with_context(|| format!("Servicio {key}"))?;
            ensure!(
                !all.contains_key(&key),
                "Nombre de servicio duplicado: {key}"
            );
            if let Some(i) = &service.spec.ingress {
                ensure!(
                    priorities.insert(i.priority),
                    "Prioridad ALB duplicada: {}",
                    i.priority
                );
                ensure!(
                    routes.insert((i.host.clone(), i.path.clone())),
                    "Ruta ALB duplicada en {key}"
                );
            }
            all.insert(key, service);
        }
    }
    ensure!(
        !all.is_empty(),
        "El chart no genera ningún Service en templates/*.yaml"
    );
    let manifest = if all.len() == 1 {
        Manifest::Single(Box::new(all.pop_first().unwrap().1))
    } else {
        Manifest::Multiple(all.into_values().collect())
    };
    Ok((manifest, values))
}
