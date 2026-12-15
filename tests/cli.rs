#![forbid(unsafe_code)]
use serde_json::Value;
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};
use tempfile::{TempDir, tempdir};

fn run(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_kramecs"))
        .current_dir(dir)
        .env_clear()
        .env("PATH", "")
        .env("AWS_EC2_METADATA_DISABLED", "true")
        .args(args)
        .output()
        .unwrap()
}
fn ok(dir: &Path, args: &[&str]) -> Value {
    let output = run(dir, args);
    assert!(
        output.status.success(),
        "{:?}: {}",
        args,
        String::from_utf8_lossy(&output.stderr)
    );
    serde_saphyr::from_slice(&output.stdout).unwrap()
}
fn project() -> TempDir {
    let dir = tempdir().unwrap();
    ok(dir.path(), &["create", "store"]);
    dir
}

#[test]
fn scaffold_wont_overwrite() {
    let t = project();
    let f = t.path().join("store/Chart.yaml");
    fs::write(&f, "personal").unwrap();
    assert!(!run(t.path(), &["create", "store"]).status.success());
    assert_eq!(fs::read_to_string(f).unwrap(), "personal");
}

#[test]
fn offline_template_and_dry_run_match() {
    let t = project();
    let p = t.path().join("store");
    assert_eq!(ok(&p, &["lint"])["valid"], true);
    let out = ok(&p, &["template"]);
    assert_eq!(out, ok(&p, &["upgrade", "store", "--install", "--dry-run"]));
    let svc = &out["Resources"]["Service"]["Properties"];
    assert_eq!(svc["LaunchType"], "FARGATE");
    assert_eq!(
        svc["DeploymentConfiguration"]["DeploymentCircuitBreaker"]["Rollback"],
        true
    );
    assert_eq!(
        out["Resources"]["TaskDefinition"]["Properties"]["NetworkMode"],
        "awsvpc"
    );
    assert_eq!(out["Resources"]["LogGroup"]["DeletionPolicy"], "Retain");
}
#[test]
fn overlays_and_typed_overrides() {
    let t = project();
    let p = t.path().join("store");
    fs::write(
        p.join("extra.yaml"),
        "environment:\n  MODE: test\nreplicas: 2\n",
    )
    .unwrap();
    let m = ok(
        &p,
        &[
            "template",
            "other",
            "--env",
            "prod",
            "--manifest",
            "-f",
            "extra.yaml",
            "--set",
            "replicas=4",
            "--set-string",
            "image.tag=001",
        ],
    );
    assert_eq!(m["spec"]["replicas"], 4);
    assert_eq!(m["spec"]["environment"]["APP_ENV"], "prod");
    assert_eq!(m["spec"]["environment"]["MODE"], "test");
    assert_eq!(m["spec"]["environment"]["LOG_LEVEL"], "info");
    assert_eq!(
        m["spec"]["image"],
        "public.ecr.aws/docker/library/nginx:001"
    );
    assert_eq!(m["metadata"]["name"], "other");
}
#[test]
fn bad_input_fails_offline() {
    let t = project();
    let p = t.path().join("store");
    for kv in [
        "memory=123",
        "replicas=-1",
        "port=65536",
        "image.digest=wrong",
        "secrets.KEY=plaintext",
        "cpu=8192",
    ] {
        assert!(!run(&p, &["lint", "--set", kv]).status.success(), "{kv}");
    }
    assert!(!run(&p, &["template", "../escape"]).status.success());
    assert!(!run(&p, &["lint", "-e", "missing"]).status.success());
}
#[test]
fn jinja_is_strict_and_manifest_typed() {
    let t = project();
    let p = t.path().join("store");
    let file = p.join("templates/service.yaml");
    let original = fs::read_to_string(&file).unwrap();
    for invalid in ["  typo: true", "  port2: {{ values.undefined }}"] {
        fs::write(&file, format!("{original}\n{invalid}\n")).unwrap();
        assert!(!run(&p, &["lint"]).status.success());
    }
}
#[test]
fn secret_references_and_environment_are_separate() {
    let t = project();
    let p = t.path().join("store");
    let out = ok(
        &p,
        &[
            "template",
            "--set-string",
            "secrets.DB=arn:aws:ssm:us-east-1:000000000000:parameter/db",
        ],
    );
    let container = &out["Resources"]["TaskDefinition"]["Properties"]["ContainerDefinitions"][0];
    assert_eq!(
        container["Secrets"][0]["ValueFrom"],
        "arn:aws:ssm:us-east-1:000000000000:parameter/db"
    );
    assert!(
        !run(
            &p,
            &[
                "lint",
                "--set-string",
                "secrets.LOG_LEVEL=arn:aws:ssm:us-east-1:000000000000:parameter/db"
            ]
        )
        .status
        .success()
    );
}
#[test]
fn no_remote_emulator_or_unconfirmed_deletion() {
    let t = project();
    let p = t.path().join("store");
    assert!(String::from_utf8_lossy(&run(&p, &["uninstall", "store"]).stderr).contains("--yes"));
    let cfg = p.join("kramecs.yaml");
    let raw = fs::read_to_string(&cfg).unwrap();
    fs::write(&cfg, raw.replace("127.0.0.1", "192.0.2.1")).unwrap();
    assert!(!run(&p, &["lint"]).status.success());
}

fn multi_project() -> TempDir {
    let t = tempdir().unwrap();
    ok(t.path(), &["create", "store", "--multi"]);
    t
}

#[test]
fn three_services_share_one_listener_with_only_two_routes() {
    let t = multi_project();
    let p = t.path().join("store");
    let tpl = ok(&p, &["template"]);
    let r = &tpl["Resources"];
    assert_eq!(r["Alb"]["Properties"]["Scheme"], "internal");
    assert_eq!(
        r["Listener"]["Properties"]["DefaultActions"][0]["FixedResponseConfig"]["StatusCode"],
        "404"
    );
    assert_eq!(
        r["ServiceApi"]["DependsOn"],
        serde_json::json!(["Listener", "RuleApi"])
    );
    assert_eq!(
        r["ServiceApi"]["Properties"]["LoadBalancers"][0]["TargetGroupArn"]["Ref"],
        "TargetGroupApi"
    );
    assert_eq!(r["TargetGroupApi"]["Properties"]["TargetType"], "ip");
    assert_eq!(
        r["RuleWeb"]["Properties"]["Conditions"][0]["Values"][0],
        "/*"
    );
    assert!(
        r["ServiceWorker"]["Properties"]
            .get("LoadBalancers")
            .is_none()
    );
    assert!(r.get("ScalableTargetWorker").is_none());
    for key in ["Api", "Web", "Worker"] {
        assert_eq!(
            r[format!("Service{key}")]["Properties"]["TaskDefinition"]["Ref"],
            format!("TaskDefinition{key}")
        );
        assert_eq!(
            r[format!("TaskDefinition{key}")]["Properties"]["ContainerDefinitions"][0]["LogConfiguration"]
                ["Options"]["awslogs-group"]["Ref"],
            format!("LogGroup{key}")
        );
    }
    let raw = run(&p, &["template", "--manifest"]);
    assert_eq!(
        serde_saphyr::from_slice_multiple::<Value>(&raw.stdout)
            .unwrap()
            .len(),
        3
    );
}

#[test]
fn external_listener_routes_with_host_and_multiple_policies() {
    let t = multi_project();
    let p = t.path().join("store");
    let tpl = ok(&p, &["template", "--env", "prod"]);
    let r = &tpl["Resources"];
    assert!(r.get("Alb").is_none() && r.get("Listener").is_none());
    assert_eq!(r["ServiceApi"]["DependsOn"], serde_json::json!(["RuleApi"]));
    assert!(
        r["RuleApi"]["Properties"]["ListenerArn"]
            .as_str()
            .unwrap()
            .contains(":listener/app/")
    );
    assert_eq!(
        r["RuleApi"]["Properties"]["Conditions"][1]["Values"][0],
        "store.example.com"
    );
    let name = r["ServiceApi"]["Properties"]["ServiceName"]
        .as_str()
        .unwrap();
    assert_eq!(
        r["ScalableTargetApi"]["Properties"]["ResourceId"],
        format!("service/production/{name}")
    );
    assert_eq!(r["ScalableTargetApi"]["Properties"]["MaxCapacity"], 10);
    for (metric, target) in [("CPU", 60), ("Memory", 80)] {
        let policy = &r[format!("Scale{metric}Api")]["Properties"];
        assert_eq!(policy["ScalingTargetId"]["Ref"], "ScalableTargetApi");
        assert_eq!(
            policy["TargetTrackingScalingPolicyConfiguration"]["TargetValue"],
            target
        );
    }
}
#[test]
fn tls_uses_acm_certificate_and_https() {
    let t = multi_project();
    let p = t.path().join("store");
    let path = p.join("kramecs.yaml");
    let s=fs::read_to_string(&path).unwrap().replace("scheme: internal","scheme: internal\n      certificateArn: arn:aws:acm:us-east-1:000000000000:certificate/01234567-89ab-cdef-0123-456789abcdef");
    fs::write(&path, s).unwrap();
    let tpl = ok(&p, &["template"]);
    let listener = &tpl["Resources"]["Listener"]["Properties"];
    assert_eq!(listener["Protocol"], "HTTPS");
    assert_eq!(listener["Port"], 443);
    assert_eq!(listener["Certificates"].as_array().unwrap().len(), 1);
}

#[test]
fn incompatible_ingress_or_policy_fails_lint() {
    let t = multi_project();
    let p = t.path().join("store");
    for kv in [
        "services.web.ingress.priority=10",
        "services.web.ingress.path=/api/*",
        "services.api.ingress.path=bad",
        "services.api.ingress.healthCheckPath=bad",
        "services.api.autoscaling.min=3",
        "services.api.autoscaling.max=0",
        "services.api.autoscaling.targetCPU=101",
        "services.api.autoscaling.targetCPU=null",
        "services.web.autoscaling.targetMemory=0",
        "services.web.ingress.priority=50001",
    ] {
        assert!(!run(&p, &["lint", "--set", kv]).status.success(), "{kv}");
    }
    let cfg = p.join("kramecs.yaml");
    fs::write(
        &cfg,
        fs::read_to_string(&cfg)
            .unwrap()
            .replace("subnet-bbbbbbbb", "subnet-aaaaaaaa"),
    )
    .unwrap();
    assert!(!run(&p, &["lint"]).status.success());
}
#[test]
fn legacy_service_keeps_ids_after_adding_another_file() {
    let t = project();
    let p = t.path().join("store");
    let before = ok(&p, &["template"]);
    let second = p.join("templates/background.yml");
    let text = fs::read_to_string(p.join("templates/service.yaml")).unwrap();
    fs::write(
        &second,
        text.replace("{{ release | tojson }}", "background"),
    )
    .unwrap();
    let after = ok(&p, &["template"]);
    for key in ["Service", "TaskDefinition", "LogGroup"] {
        assert_eq!(before["Resources"][key], after["Resources"][key]);
    }
    assert!(after["Resources"].get("ServiceBackground").is_some());
    fs::write(second, text).unwrap();
    assert!(!run(&p, &["lint"]).status.success());
}
#[test]
fn removing_routes_and_scaling_releases_resources() {
    let t = multi_project();
    let p = t.path().join("store");
    let out = ok(
        &p,
        &[
            "template",
            "--set",
            "services.web=null",
            "--set",
            "services.api.ingress=null",
            "--set",
            "services.api.autoscaling=null",
        ],
    );
    let r = &out["Resources"];
    assert!(
        r.get("Alb").is_none() && r.get("ServiceWeb").is_none() && r.get("ScaleCPUApi").is_none()
    );
    assert_eq!(r["ServiceApi"]["Properties"]["DesiredCount"], 1);
    assert!(r.get("ServiceWorker").is_some());
}
#[test]
fn check_and_hook_validation() {
    let t = multi_project();
    let p = t.path().join("store");
    for kv in [
        "services.api.checks=[{path: //example.com}]",
        "services.api.checks=[{path: /, timeoutSeconds: 0}]",
        "services.web.hooks.unknown=[{path: /}]",
        "services.worker.checks=[{path: /}]",
        "services.web.checks=[{path: /, status: 604}]",
    ] {
        assert!(!run(&p, &["lint", "--set", kv]).status.success(), "{kv}");
    }
    assert_eq!(
        ok(
            &p,
            &[
                "lint",
                "--set",
                "services.api.hooks.postInstall=[{path: /api/check, status: 200}]"
            ]
        )["valid"],
        true
    );
}
#[test]
fn local_dependencies_are_versioned_and_overridable() {
    let tmp = project();
    let p = tmp.path().join("store");
    fs::create_dir(p.join("charts")).unwrap();
    ok(&p, &["create", "charts/shop", "--multi"]);
    let mut meta = fs::read_to_string(p.join("Chart.yaml")).unwrap();
    meta.push_str("\ndependencies:\n  - {name: shop, version: 0.2.0}\n");
    fs::write(p.join("Chart.yaml"), &meta).unwrap();
    fs::copy(p.join("charts/shop/kramecs.yaml"), p.join("kramecs.yaml")).unwrap();
    assert_eq!(
        ok(&p, &["dependency", "build"])["dependencies"][0]["name"],
        "shop"
    );
    let tpl = ok(
        &p,
        &[
            "template",
            "--set",
            "dependencies.shop.services.worker.replicas=4",
        ],
    );
    assert_eq!(
        tpl["Resources"]["ServiceWorker"]["Properties"]["DesiredCount"],
        4
    );
    fs::write(p.join("Chart.yaml"), meta.replace("0.2.0", "0.3.0")).unwrap();
    assert!(!run(&p, &["lint"]).status.success());
}
#[test]
fn package_is_offline_and_never_overwrites() {
    let tmp = multi_project();
    let p = tmp.path().join("store");
    fs::remove_file(p.join("kramecs.yaml")).unwrap();
    let a = ok(&p, &["package"]);
    assert!(a["digest"].as_str().unwrap().starts_with("sha256:"));
    assert!(!run(&p, &["package"]).status.success());
}

#[test]
fn english_help_and_errors_preserve_machine_readable_output() {
    let dir = project();
    let chart = dir.path().join("store");
    let help = run(&chart, &["upgrade", "--help"]);
    assert!(help.status.success());
    let text = String::from_utf8(help.stdout).unwrap();
    for phrase in [
        "Update a release",
        "PATH=VALUE",
        "PATH=TEXT",
        "Release name",
    ] {
        assert!(text.contains(phrase), "missing {phrase} in {text}");
    }
    let failure = run(&chart, &["lint", "--env", "missing"]);
    assert!(!failure.status.success());
    assert!(failure.stdout.is_empty());
    assert!(String::from_utf8_lossy(&failure.stderr).contains("Unknown environment missing"));
    assert_eq!(ok(&chart, &["lint"])["valid"], true);
}
