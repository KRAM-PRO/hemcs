use crate::chart::Manifest;
use anyhow::{Context, Result, bail, ensure};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Snapshot {
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub bindings: std::collections::BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rollout: Option<crate::rollout::Rollout>,
    pub chart: String,
    pub version: String,
    pub manifest: Manifest,
    pub values: Value,
    pub template: Value,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Action {
    Install,
    Upgrade,
    Rollback,
    Uninstall,
}
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Pending,
    Success,
    Failed,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Revision {
    #[serde(default)]
    pub atomic: bool,
    #[serde(default)]
    pub recovery_for: Option<u64>,
    pub revision: u64,
    pub at: String,
    pub action: Action,
    pub from: Option<u64>,
    pub state: State,
    pub snapshot: Option<Snapshot>,
    pub reason: Option<String>,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct History {
    pub active: Option<u64>,
    pub stack_id: Option<String>,
    pub revisions: Vec<Revision>,
}

impl History {
    pub fn revision(&self, id: u64) -> Result<&Revision> {
        self.revisions
            .iter()
            .find(|r| r.revision == id)
            .with_context(|| format!("No existe la revisión {id}"))
    }
    pub fn snapshot(&self, id: u64) -> Result<&Snapshot> {
        let r = self.revision(id)?;
        ensure!(
            r.state == State::Success,
            "La revisión {id} no se completó correctamente"
        );
        r.snapshot
            .as_ref()
            .context("Una desinstalación no tiene configuración restaurable")
    }
    pub fn current(&self) -> Result<Option<&Snapshot>> {
        self.active.map(|id| self.snapshot(id)).transpose()
    }
    pub fn pending(&self) -> Option<&Revision> {
        self.revisions.last().filter(|r| r.state == State::Pending)
    }
    pub fn begin(
        &mut self,
        action: Action,
        snapshot: Option<Snapshot>,
        from: Option<u64>,
    ) -> Result<u64> {
        ensure!(
            self.pending().is_none(),
            "Hay una operación pendiente. Usa resume"
        );
        if action == Action::Install {
            ensure!(self.active.is_none(), "La release ya está instalada");
        } else if action != Action::Uninstall {
            ensure!(self.active.is_some(), "No hay una release activa");
        }
        if action == Action::Rollback {
            self.snapshot(from.context("Falta la revisión de origen")?)?;
        }
        ensure!(
            snapshot.is_some() == (action != Action::Uninstall),
            "Configuración inesperada"
        );
        let revision = self.revisions.last().map_or(1, |r| r.revision + 1);
        self.revisions.push(Revision {
            atomic: false,
            recovery_for: None,
            revision,
            at: Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
            action,
            from,
            state: State::Pending,
            snapshot,
            reason: None,
        });
        Ok(revision)
    }
    pub fn finish(&mut self, result: Result<Option<String>, String>) -> Result<()> {
        let r = self
            .revisions
            .last_mut()
            .context("Falta la revisión pendiente")?;
        ensure!(r.state == State::Pending, "La operación ya terminó");
        match result {
            Ok(id) => {
                if r.action == Action::Uninstall {
                    self.active = None;
                    self.stack_id = None;
                } else if id.is_some() {
                    self.active = Some(r.revision);
                    self.stack_id = id;
                } else {
                    bail!("CloudFormation no devolvió el identificador de stack");
                }
                r.state = State::Success;
            }
            Err(reason) => {
                r.state = State::Failed;
                r.reason = Some(reason);
            }
        }
        Ok(())
    }
    pub fn summary(&self) -> Value {
        let list = self
            .revisions
            .iter()
            .map(|r| {
                let mut row = serde_json::json!({
                    "revision":r.revision,"at":r.at,"action":r.action,"from":r.from,"state":r.state,
                    "reason":r.reason
                });
                if r.atomic {
                    row["atomic"] = serde_json::json!(true);
                }
                if let Some(id) = r.recovery_for {
                    row["recoveryFor"] = serde_json::json!(id);
                }
                if let Some(snapshot) = &r.snapshot {
                    if let Some(p) = &snapshot.rollout {
                        row["rollout"] = serde_json::json!(p);
                    }
                    let services = snapshot.manifest.services();
                    if let [one] = services {
                        row["image"] = serde_json::json!(one.spec.image);
                    }
                    for svc in services {
                        row["images"][svc.name()] = serde_json::json!(svc.spec.image);
                    }
                }
                row
            })
            .collect::<Vec<_>>();
        serde_json::json!({"active":self.active,"revisions":list})
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn example() -> Snapshot {
        let p = std::path::Path::new("examples/pedidos");
        let chart = crate::chart::Chart::load(p).unwrap();
        let (manifest, values) =
            crate::chart::render(p, &chart, "pedidos", "dev", &Default::default()).unwrap();
        Snapshot {
            bindings: Default::default(),
            rollout: None,
            chart: chart.name,
            version: chart.version,
            manifest,
            values,
            template: serde_json::json!({}),
        }
    }
    #[test]
    fn failed_release_keeps_last_success() {
        let mut h = History::default();
        h.begin(Action::Install, Some(example()), None).unwrap();
        h.finish(Ok(Some("id".into()))).unwrap();
        h.begin(Action::Upgrade, Some(example()), None).unwrap();
        h.finish(Err("rollback automático".into())).unwrap();
        assert_eq!(h.active, Some(1));
        assert!(h.snapshot(2).is_err());
        assert!(h.snapshot(1).is_ok());
    }
    #[test]
    fn pending_survives_reload_and_blocks_another_writer() {
        let mut h = History::default();
        h.begin(Action::Install, Some(example()), None).unwrap();
        let mut recovered: History =
            serde_saphyr::from_str(&serde_saphyr::to_string(&h).unwrap()).unwrap();
        assert!(
            recovered
                .begin(Action::Install, Some(example()), None)
                .is_err()
        );
        recovered.finish(Ok(Some("id".into()))).unwrap();
        assert_eq!(recovered.active, Some(1));
        assert!(recovered.finish(Ok(None)).is_err());
    }
    #[test]
    fn uninstall_keeps_history_and_revision_sequence() {
        let mut h = History::default();
        h.begin(Action::Install, Some(example()), None).unwrap();
        h.finish(Ok(Some("id".into()))).unwrap();
        h.begin(Action::Uninstall, None, None).unwrap();
        h.finish(Ok(None)).unwrap();
        assert!(h.active.is_none());
        assert!(h.snapshot(1).is_ok());
        assert!(h.snapshot(2).is_err());
        assert_eq!(h.begin(Action::Install, Some(example()), None).unwrap(), 3);
    }
}
