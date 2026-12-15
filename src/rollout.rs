use crate::{
    chart::{Manifest, Service, Target},
    history::Snapshot,
    stack::{self, Destination},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub const PREVIEW: &str = "kramecs-preview";
#[derive(Clone, Copy, Debug, Serialize, Deserialize, clap::ValueEnum, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Strategy {
    BlueGreen,
    Canary,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Rollout {
    pub service: String,
    pub base: u64,
    pub strategy: Strategy,
    pub priority: u16,
    pub weight: u8,
}

fn selected<'a>(s: &'a Snapshot, key: &str) -> Result<&'a Service> {
    s.manifest
        .services()
        .iter()
        .find(|svc| svc.name() == key)
        .with_context(|| format!("No existe {key} en el chart"))
}

fn rule_header(rule: &mut Value, value: &str, priority: u16) {
    let prop = &mut rule["Properties"];
    prop["Priority"] = json!(priority);
    prop["Conditions"].as_array_mut().expect("compiled ALB rule").push(json!({
        "Field":"http-header","HttpHeaderConfig":{"HttpHeaderName":"X-Kramecs-Preview","Values":[value]}
    }));
}

pub fn compile(t: &Target, d: &Destination, s: &Snapshot) -> Result<Value> {
    let d = d.bound(&s.bindings);
    let mut tpl = stack::compile(t, &d, &s.manifest)?;
    if let Some(p) = &s.rollout {
        let r = &mut tpl["Resources"];
        let key = d.resource(&p.service, "Rule");
        let preview = d.resource(PREVIEW, "Rule");
        let mut stable = r[&key].clone();
        rule_header(&mut stable, "stable", p.priority + 1);
        r["StableCheckRule"] = stable;
        rule_header(&mut r[preview], "candidate", p.priority);
        if p.weight > 0 {
            r[key]["Properties"]["Actions"] = json!([{"Type":"forward","ForwardConfig":{"TargetGroups":[
                {"TargetGroupArn":{"Ref":d.resource(&p.service,"TargetGroup")},"Weight":100-p.weight},
                {"TargetGroupArn":{"Ref":d.resource(PREVIEW,"TargetGroup")},"Weight":p.weight}
            ]}}]);
        }
    }
    ensure!(
        serde_saphyr::to_string(&tpl)?.len() < 51000,
        "La plantilla del despliegue supera el límite de CloudFormation"
    );
    Ok(tpl)
}
pub fn stage(
    t: &Target,
    d: &Destination,
    old: &Snapshot,
    mut next: Snapshot,
    p: Rollout,
) -> Result<Snapshot> {
    ensure!(old.rollout.is_none(), "Ya hay una candidata");
    ensure!(
        compile(t, d, old)? == old.template,
        "El destino ha cambiado. Aplica primero una actualización normal"
    );
    let previous = selected(old, &p.service)?;
    let mut candidate = selected(&next, &p.service)?.clone();
    let route = previous
        .spec
        .ingress
        .as_ref()
        .context("El servicio necesita ALB")?;
    let new_route = candidate
        .spec
        .ingress
        .as_ref()
        .context("La candidata necesita ALB")?;
    ensure!(
        route.path == new_route.path
            && route.host == new_route.host
            && route.priority == new_route.priority,
        "Mantén host, path y prioridad durante la transición"
    );
    ensure!(
        p.priority > 0 && p.priority.saturating_add(1) < route.priority,
        "Reserva dos prioridades consecutivas antes de la ruta principal"
    );
    let services = old.manifest.services();
    ensure!(
        next.manifest.services().len() == services.len(),
        "No se pueden añadir o quitar servicios durante la transición"
    );
    let alternate = if old.bindings.contains_key(&p.service) {
        p.service.clone()
    } else {
        format!("{}-slot-b", p.service)
    };
    for svc in services {
        ensure!(
            svc.name() != PREVIEW
                && d.bound(&old.bindings).service_name(svc.name()) != d.service_name(&alternate),
            "Colisión de nombres de servicio"
        );
        if svc.name() != p.service {
            ensure!(
                serde_json::to_value(svc)? == serde_json::to_value(selected(&next, svc.name())?)?,
                "stage solo permite cambiar un servicio, también ha cambiado {}",
                svc.name()
            );
        }
        if let Some(i) = &svc.spec.ingress {
            ensure!(
                i.priority != p.priority && i.priority != p.priority + 1,
                "Prioridad de previsualización ocupada"
            );
        }
    }
    ensure!(
        serde_json::to_value(previous)? != serde_json::to_value(&candidate)?,
        "La candidata es idéntica a la versión instalada"
    );
    let mut all = services.to_vec();
    candidate.rename(PREVIEW);
    all.push(candidate);
    next.manifest = Manifest::Multiple(all);
    next.bindings = old.bindings.clone();
    next.bindings.insert(PREVIEW.into(), alternate);
    next.rollout = Some(p);
    next.template = compile(t, d, &next)?;
    Ok(next)
}
pub fn transition(
    t: &Target,
    d: &Destination,
    old: &Snapshot,
    weight: Option<u8>,
) -> Result<Snapshot> {
    let mut next = old.clone();
    let mut p = next
        .rollout
        .take()
        .context("No hay despliegue progresivo")?;
    ensure!(
        compile(t, d, old)? == old.template,
        "El destino cambió durante el despliegue"
    );
    if let Some(w) = weight {
        ensure!(
            p.strategy == Strategy::Canary && w < 100,
            "Usa canary con un peso de 0 a 99. Para completar usa promote"
        );
        p.weight = w;
        next.rollout = Some(p);
    } else {
        let mut candidate = selected(old, PREVIEW)?.clone();
        candidate.rename(&p.service);
        let mut m = old
            .manifest
            .services()
            .iter()
            .filter(|v| v.name() != PREVIEW)
            .cloned()
            .collect::<Vec<_>>();
        let slot = m
            .iter_mut()
            .find(|v| v.name() == p.service)
            .context("Falta servicio estable")?;
        *slot = candidate;
        next.manifest = if m.len() == 1 {
            Manifest::Single(Box::new(m.remove(0)))
        } else {
            Manifest::Multiple(m)
        };
        let physical = next
            .bindings
            .remove(PREVIEW)
            .context("Falta el identificador de la candidata")?;
        if physical == p.service {
            next.bindings.remove(&p.service);
        } else {
            next.bindings.insert(p.service, physical);
        }
    }
    next.template = compile(t, d, &next)?;
    Ok(next)
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::chart::{Chart, render};
    use std::path::Path;
    fn fixture() -> (Target, Destination, Snapshot) {
        let dir = Path::new("examples/tienda");
        let chart = Chart::load(dir).unwrap();
        let target = Target::load(&dir.join("kramecs.yaml"), "dev").unwrap();
        let dest = Destination::new(&target, "dev", "tienda");
        let (manifest, values) = render(dir, &chart, "tienda", "dev", &Default::default()).unwrap();
        let template = stack::compile(&target, &dest, &manifest).unwrap();
        let s = Snapshot {
            chart: chart.name,
            version: chart.version,
            manifest,
            values,
            template,
            bindings: Default::default(),
            rollout: None,
        };
        (target, dest, s)
    }
    fn proposal(mut s: Snapshot) -> Snapshot {
        let api = s
            .manifest
            .services_mut()
            .iter_mut()
            .find(|svc| svc.name() == "api")
            .unwrap();
        api.spec.environment.insert("BUILD".into(), "new".into());
        s
    }
    fn plan(strategy: Strategy) -> Rollout {
        Rollout {
            base: 1,
            service: "api".into(),
            weight: 0,
            priority: 1,
            strategy,
        }
    }
    #[test]
    fn canary_weights_then_switch_back_to_first_slot() {
        let (t, d, s) = fixture();
        let green = stage(&t, &d, &s, proposal(s.clone()), plan(Strategy::Canary)).unwrap();
        let split = transition(&t, &d, &green, Some(12)).unwrap();
        let groups = &split.template["Resources"]["RuleApi"]["Properties"]["Actions"][0]["ForwardConfig"]
            ["TargetGroups"];
        assert_eq!(groups[0]["Weight"], 88);
        assert_eq!(groups[1]["Weight"], 12);
        assert!(transition(&t, &d, &green, Some(100)).is_err());
        let promoted = transition(&t, &d, &split, None).unwrap();
        assert_eq!(promoted.bindings["api"], "api-slot-b");
        assert_eq!(
            promoted.template["Outputs"]["ServiceNameApi"]["Value"],
            green.template["Outputs"]["ServiceNameKramecsZpreview"]["Value"]
        );
        let reverse = stage(&t, &d, &promoted, s.clone(), plan(Strategy::BlueGreen)).unwrap();
        let blue = transition(&t, &d, &reverse, None).unwrap();
        assert_eq!(blue.template, s.template);
    }
    #[test]
    fn blue_green_blocks_partial_forwarding_and_overlapping_priorities() {
        let (t, d, s) = fixture();
        let mut p = plan(Strategy::BlueGreen);
        let green = stage(&t, &d, &s, proposal(s.clone()), p.clone()).unwrap();
        assert!(transition(&t, &d, &green, Some(40)).is_err());
        p.priority = 9;
        assert!(stage(&t, &d, &s, proposal(s.clone()), p).is_err());
    }
    #[test]
    fn isolated_stage_rejects_unrelated_worker_change() {
        let (t, d, s) = fixture();
        let mut next = proposal(s.clone());
        next.manifest
            .services_mut()
            .iter_mut()
            .find(|svc| svc.name() == "worker")
            .unwrap()
            .spec
            .replicas = 3;
        assert!(stage(&t, &d, &s, next, plan(Strategy::Canary)).is_err());
    }
    #[test]
    fn old_snapshots_deserialize_without_new_features() {
        let (_, _, s) = fixture();
        let mut raw = serde_json::to_value(&s).unwrap();
        raw.as_object_mut().unwrap().remove("bindings");
        raw.as_object_mut().unwrap().remove("rollout");
        let old: Snapshot = serde_json::from_value(raw).unwrap();
        assert!(old.bindings.is_empty() && old.rollout.is_none());
        assert_eq!(old.template, s.template);
    }
}
