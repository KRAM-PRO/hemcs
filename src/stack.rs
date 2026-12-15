use crate::chart::{Alb, Ingress, Manifest, Scaling, Service, Target};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

#[derive(Debug, Clone)]
pub struct Destination {
    bindings: std::collections::BTreeMap<String, String>,
    pub id: String,
    release: String,
    pub stack: String,
    pub key: String,
}

impl Destination {
    pub fn new(t: &Target, env: &str, release: &str) -> Self {
        let prefix = format!(
            "kramecs/v1/{}/{}/{}/{}/{}",
            t.account, t.region, t.cluster, env, release
        );
        let id = format!("{:x}", Sha256::digest(format!("{}/{prefix}", t.bucket)));
        let stack = format!("kramecs-{env}-{release}-{}", &id[..12]);
        Self {
            bindings: Default::default(),
            id,
            release: release.to_owned(),
            stack,
            key: format!("{prefix}/history.yaml"),
        }
    }
}

impl Destination {
    // IDs depend on the component key, never its position. The original component
    // keeps its previous physical name and CloudFormation IDs even when others join.
    pub fn resource(&self, name: &str, base: &str) -> String {
        let name = if matches!(base, "Rule" | "TaskArn" | "ServiceName") {
            name
        } else {
            self.bindings.get(name).map_or(name, String::as_str)
        };
        if name == self.release {
            return base.to_owned();
        }
        let mut suffix = name.replace('-', "Z");
        if let Some(first) = suffix.get_mut(0..1) {
            first.make_ascii_uppercase();
        }
        format!("{base}{suffix}")
    }
    pub fn service_name(&self, name: &str) -> String {
        let name = self.bindings.get(name).map_or(name, String::as_str);
        if name == self.release {
            self.stack.clone()
        } else {
            format!("{}-{name}", self.stack)
        }
    }
    pub fn bound(&self, bindings: &std::collections::BTreeMap<String, String>) -> Self {
        Self {
            bindings: bindings.clone(),
            ..self.clone()
        }
    }
}

fn listener(tpl: &mut Value, alb: &Alb) -> Value {
    if let Some(arn) = &alb.listener_arn {
        tpl["Outputs"]["ListenerArn"] = json!({"Value":arn});
        return json!(arn);
    }
    let https = alb.certificate_arn.is_some();
    let resources = &mut tpl["Resources"];
    resources["Alb"] = json!({
        "Type":"AWS::ElasticLoadBalancingV2::LoadBalancer",
        "Properties":{"Type":"application","Scheme":alb.scheme.as_deref().unwrap_or("internal"),
                      "Subnets":alb.subnets,"SecurityGroups":alb.security_groups}
    });
    resources["Listener"] = json!({
        "Type":"AWS::ElasticLoadBalancingV2::Listener",
        "Properties":{
            "LoadBalancerArn":{"Ref":"Alb"},
            "Port":alb.port.unwrap_or(if https{443}else{80}),
            "Protocol":if https{"HTTPS"}else{"HTTP"},
            "DefaultActions":[{"Type":"fixed-response","FixedResponseConfig":{"StatusCode":"404","ContentType":"text/plain","MessageBody":"Not found"}}]
        }
    });
    if let Some(cert) = &alb.certificate_arn {
        resources["Listener"]["Properties"]["Certificates"] = json!([{"CertificateArn":cert}]);
    }
    tpl["Outputs"]["AlbDnsName"] = json!({"Value":{"Fn::GetAtt":["Alb","DNSName"]}});
    tpl["Outputs"]["ListenerArn"] = json!({"Value":{"Ref":"Listener"}});
    json!({"Ref":"Listener"})
}

fn route(
    resources: &mut Value,
    d: &Destination,
    svc: &Service,
    ingress: &Ingress,
    alb: &Alb,
    listener: &Value,
) {
    let target = d.resource(svc.name(), "TargetGroup");
    let rule = d.resource(svc.name(), "Rule");
    let service_id = d.resource(svc.name(), "Service");
    let mut conditions = vec![json!({"Field":"path-pattern","Values":[ingress.path]})];
    if let Some(host) = &ingress.host {
        conditions.push(json!({"Field":"host-header","Values":[host]}));
    }
    resources[&target] = json!({
        "Type":"AWS::ElasticLoadBalancingV2::TargetGroup",
        "Properties":{"Port":svc.spec.port,"Protocol":"HTTP","TargetType":"ip","VpcId":alb.vpc_id,
            "HealthCheckEnabled":true, "HealthCheckProtocol":"HTTP",
            "HealthCheckPath":ingress.health_check_path, "Matcher":{"HttpCode":"200-399"}}
    });
    resources[&rule] = json!({
        "Type":"AWS::ElasticLoadBalancingV2::ListenerRule",
        "Properties":{"ListenerArn":listener,"Priority":ingress.priority,"Conditions":conditions,
            "Actions":[{"Type":"forward","TargetGroupArn":{"Ref":target}}]}
    });
    let service = &mut resources[&service_id];
    service["DependsOn"] = if alb.listener_arn.is_none() {
        json!(["Listener", rule])
    } else {
        json!([rule])
    };
    service["Properties"]["LoadBalancers"] = json!([{"ContainerName":"app","ContainerPort":svc.spec.port,"TargetGroupArn":{"Ref":target}}]);
    service["Properties"]["HealthCheckGracePeriodSeconds"] = json!(ingress.grace_period_seconds);
}

fn scaling(resources: &mut Value, t: &Target, d: &Destination, key: &str, a: &Scaling) {
    let target = d.resource(key, "ScalableTarget");
    let name = d.service_name(key);
    let role = format!(
        "arn:aws:iam::{}:role/aws-service-role/ecs.application-autoscaling.amazonaws.com/AWSServiceRoleForApplicationAutoScaling_ECSService",
        t.account
    );
    resources[&target] = json!({
        "Type":"AWS::ApplicationAutoScaling::ScalableTarget",
        "DependsOn":d.resource(key,"Service"),
        "Properties":{"ServiceNamespace":"ecs","ScalableDimension":"ecs:service:DesiredCount",
            "ResourceId":format!("service/{}/{name}",t.cluster),"MinCapacity":a.min,"MaxCapacity":a.max,"RoleARN":role}
    });
    for (metric, value) in [("CPU", a.target_cpu), ("Memory", a.target_memory)] {
        if let Some(percent) = value {
            let id = d.resource(key, &format!("Scale{metric}"));
            resources[&id] = json!({
                "Type":"AWS::ApplicationAutoScaling::ScalingPolicy",
                "Properties":{"ScalingTargetId":{"Ref":target},"PolicyName":format!("{name}-{metric}"),
                    "PolicyType":"TargetTrackingScaling",
                    "TargetTrackingScalingPolicyConfiguration":{
                        "TargetValue":percent,
                        "PredefinedMetricSpecification":{"PredefinedMetricType":format!("ECSServiceAverage{metric}Utilization")},
                        "ScaleOutCooldown":a.scale_out_cooldown.unwrap_or(60),
                        "ScaleInCooldown":a.scale_in_cooldown.unwrap_or(300)
                    }
                }
            });
        }
    }
}

fn add_service(
    tpl: &mut Value,
    t: &Target,
    d: &Destination,
    svc: &Service,
    listener: Option<&Value>,
) -> Result<()> {
    let key = svc.name();
    let name = d.service_name(key);
    let log = d.resource(key, "LogGroup");
    let td = d.resource(key, "TaskDefinition");
    let sid = d.resource(key, "Service");
    let s = &svc.spec;
    let mut container = json!({
        "Name":"app","Image":s.image,"Essential":true,
        "PortMappings":[{"ContainerPort":s.port,"Protocol":"tcp"}],
        "LogConfiguration":{"LogDriver":"awslogs","Options":{
            "awslogs-group":{"Ref":log},"awslogs-region":{"Ref":"AWS::Region"},"awslogs-stream-prefix":"ecs"}
        }
    });
    if !s.environment.is_empty() {
        container["Environment"] = Value::Array(
            s.environment
                .iter()
                .map(|(k, v)| json!({"Name":k,"Value":v}))
                .collect(),
        );
    }
    if !s.secrets.is_empty() {
        container["Secrets"] = Value::Array(
            s.secrets
                .iter()
                .map(|(k, v)| json!({"Name":k,"ValueFrom":v}))
                .collect(),
        );
    }
    let mut task = json!({
        "Family":name,"RequiresCompatibilities":["FARGATE"],"NetworkMode":"awsvpc",
        "ExecutionRoleArn":t.execution_role_arn,"Cpu":s.cpu.to_string(),"Memory":s.memory.to_string(),
        "ContainerDefinitions":[container]
    });
    if let Some(role) = &t.task_role_arn {
        task["TaskRoleArn"] = json!(role);
    }
    let resources = &mut tpl["Resources"];
    resources[&log] = json!({"Type":"AWS::Logs::LogGroup","DeletionPolicy":"Retain","UpdateReplacePolicy":"Retain","Properties":{"RetentionInDays":14}});
    resources[&td] = json!({"Type":"AWS::ECS::TaskDefinition","Properties":task});
    resources[&sid] = json!({"Type":"AWS::ECS::Service","Properties":{
        "ServiceName":name,"Cluster":t.cluster,"TaskDefinition":{"Ref":td},
        "DesiredCount":s.replicas,"LaunchType":"FARGATE",
        "DeploymentController":{"Type":"ECS"},
        "DeploymentConfiguration":{
            "MaximumPercent":200,"MinimumHealthyPercent":100,
            "DeploymentCircuitBreaker":{"Enable":true,"Rollback":true}
        },
        "NetworkConfiguration":{"AwsvpcConfiguration":{
            "Subnets":t.subnets,"SecurityGroups":t.security_groups,
            "AssignPublicIp":if t.public_ip {"ENABLED"} else {"DISABLED"}
        }}
    }});
    if let Some(i) = &s.ingress {
        route(
            resources,
            d,
            svc,
            i,
            t.alb.as_ref().context("Falta alb en el entorno")?,
            listener.context("Falta listener")?,
        );
    }
    if let Some(a) = &s.autoscaling {
        scaling(resources, t, d, key, a);
    }
    tpl["Outputs"][d.resource(key, "TaskArn")] = json!({"Value":{"Ref":td}});
    tpl["Outputs"][d.resource(key, "ServiceName")] = json!({"Value":name});
    Ok(())
}

pub fn compile(t: &Target, d: &Destination, manifest: &Manifest) -> Result<Value> {
    let mut tpl = json!({
        "AWSTemplateFormatVersion":"2010-09-09",
        "Description":"kramecs | ECS Fargate Linux",
        "Resources":{},
        "Outputs":{"KramecsOwner":{"Value":d.id}}
    });
    let alb = if manifest
        .services()
        .iter()
        .any(|svc| svc.spec.ingress.is_some())
    {
        Some(listener(
            &mut tpl,
            t.alb
                .as_ref()
                .context("Hay rutas ingress. Configura alb en kramecs.yaml para este entorno")?,
        ))
    } else {
        None
    };
    let mut names = std::collections::BTreeSet::new();
    for svc in manifest.services() {
        ensure!(
            names.insert(d.service_name(svc.name())),
            "Dos servicios usarían el mismo nombre físico de ECS"
        );
        add_service(&mut tpl, t, d, svc, alb.as_ref())?;
    }
    ensure!(
        serde_saphyr::to_string(&tpl)?.len() < 51000,
        "La plantilla supera el límite de CloudFormation para envíos directos"
    );
    Ok(tpl)
}

// UpdateService distinguishes omitted properties from explicit empty collections.
pub fn prepare_update(
    tpl: &mut Value,
    d: &Destination,
    manifest: &Manifest,
    old_dest: &Destination,
    previous: &Manifest,
) {
    for svc in manifest.services() {
        let Some(old) = previous
            .services()
            .iter()
            .find(|old| old_dest.service_name(old.name()) == d.service_name(svc.name()))
        else {
            continue;
        };
        let resource = d.resource(svc.name(), "Service");
        let Some(props) = tpl["Resources"][resource]["Properties"].as_object_mut() else {
            continue;
        };
        // Keep the live count chosen by Application Auto Scaling on unrelated changes.
        if svc.spec.autoscaling.is_some()
            && old.spec.autoscaling.is_some()
            && old.spec.replicas == svc.spec.replicas
        {
            props.remove("DesiredCount");
        }
        if old.spec.ingress.is_some() && svc.spec.ingress.is_none() {
            props.insert("LoadBalancers".into(), json!([]));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chart::{Chart, render};
    use std::path::Path;

    #[test]
    fn detach_alb_without_resetting_scaled_capacity() {
        let path = Path::new("examples/tienda");
        let chart = Chart::load(path).unwrap();
        let target = Target::load(&path.join("kramecs.yaml"), "dev").unwrap();
        let d = Destination::new(&target, "dev", "tienda");
        let (previous, _) = render(path, &chart, "tienda", "dev", &Default::default()).unwrap();
        let mut next = previous.clone();
        let api = next
            .services_mut()
            .iter_mut()
            .find(|svc| svc.name() == "api")
            .unwrap();
        api.spec.ingress = None;
        let mut tpl = compile(&target, &d, &next).unwrap();
        prepare_update(&mut tpl, &d, &next, &d, &previous);
        let resources = &tpl["Resources"];
        let api = &resources["ServiceApi"]["Properties"];
        assert_eq!(api["LoadBalancers"], json!([]));
        assert!(api.get("DesiredCount").is_none());
        assert_eq!(resources["ServiceWorker"]["Properties"]["DesiredCount"], 1);
        assert!(resources.get("RuleApi").is_none());
        assert!(resources.get("RuleWeb").is_some());
    }
}
