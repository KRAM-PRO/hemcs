# Verification and progressive deployments

These examples assume an installed release named `store`. Run them in the chart directory with `kramecs` on your path, or supply `-C path/to/chart`. To exercise the scenarios locally, run the [extended Floci test](development.md#integration-tests).

## Verify the active revision

```bash
kramecs test store --env dev
kramecs status store
kramecs history store
```

`test` compares S3 history with CloudFormation. It uses the saved manifests to check service state, the task definition, desired counts and pending tasks. For services with ingress it also checks ELBv2 targets and runs the declared HTTP GET checks. A worker without ingress gets ECS checks only.

The command writes a YAML report and exits unsuccessfully if a check fails. It waits up to 15 seconds for healthy targets. Use `--timeout 0` for an immediate reading. Draining targets are excluded. A service scaled to zero with no GET checks may have an empty target group.

Add checks and hooks to the API values in the store chart. For a custom chart, place them in the rendered `spec` of each `Service`.

```yaml
services:
  api:
    checks:
      - path: /api/health
        status: 200
        contains: '"service":"api"'
        timeoutSeconds: 5
    hooks:
      preUpgrade:
        - path: /api/health
      postUpgrade:
        - path: /api/health
          contains: '"service":"api"'
      postRollback:
        - path: /api/health
```

`contains` matches a literal substring in the first MiB of the response, including whitespace. The client reports redirects without following them. Each GET expects 200 by default and has a five-second timeout, configurable from 1 to 60 seconds.

The client uses `ingress.host` or the ALB DNS name. For a wildcard, set a specific `host` in each check. The client running kramecs must be able to reach the ALB and trust its certificate. Choose read-only endpoints that can handle repeated requests. Keep credentials and tokens out of paths.

## Hooks

Hooks run declarative GET checks. Keep scripts and schema migrations in a separate deployment step.

| Hook | Runs | On an HTTP failure |
|---|---|---|
| `preUpgrade` | Against the installed release before reserving an update | Blocks the update |
| `postInstall` | After installation | Reports the error and leaves the installation available for inspection |
| `postUpgrade` | After an update, including progressive transitions | Starts recovery with `--atomic` |
| `postRollback` | After restoring an earlier revision | Reports the failure or leaves automatic recovery pending |
| `preUninstall` | Before deleting the stack | Blocks removal |

An unchanged operation skips hooks and consumes no revision. Without automatic recovery, a failed post-deployment check returns an error and records the reason on the deployed revision. A transport error leaves the check pending. Inspect `status` before running `resume`.

## Recover a failed upgrade

```bash
kramecs diff store -f next.yaml
kramecs upgrade store -f next.yaml --atomic --timeout 300
kramecs history store
```

`--atomic` requires an active revision. After CloudFormation and ECS settle, kramecs checks targets and application responses. An observed failure such as a 503 or incorrect response body records the failed attempt and reserves recovery in a single conditional S3 write. kramecs then restores the last active snapshot as a new revision and checks it again.

A verified recovery reports `recovered: true`. The original command exits unsuccessfully so CI can detect the failed update. Timeouts apply per phase. Recovery has its own time window.

```bash
kramecs status store
kramecs resume store
```

An interrupted request or uncertain response can leave the revision pending. `resume` checks the outcome without resubmitting the operation. If a restored revision fails verification, fix availability before resuming. Use `resume --retry` only after confirming that the request never applied. Never abandon a running operation. Stack rollback leaves external data, migrations and secret rotation to their respective recovery procedures.

## Blue/green deployment

Start from a stable release. Choose one ALB-backed service. Include all existing file and command-line overrides in `next.yaml` so that only that service changes.

```bash
kramecs stage store --service api --strategy blue-green --priority 1 -f next.yaml
kramecs test store
kramecs promote store
```

`stage` creates a separate task definition, ECS service and target group. Ordinary traffic stays on the stable service. `promote` verifies the candidate, switches the route and removes the old service. The logical name `api` remains stable even if the physical name changes.

Before promotion, `kramecs abort store` restores the revision from before staging. After promotion, use `rollback` with the original revision number.

## Canary deployment

```bash
kramecs stage store --service api --strategy canary --priority 1 -f next.yaml
kramecs traffic store 10
kramecs status store
kramecs traffic store 40
kramecs promote store
```

Set the candidate weight from 0 to 99. `traffic store 0` removes ordinary traffic from the candidate while keeping it available for inspection. A weight is a statistical proportion. Advance it manually and use `promote` to finish.

`stage`, `traffic` and `promote` use verification and recovery by default. A failure restores the immediately preceding revision, which may still split traffic. `abort` returns to the pre-stage revision.

## Operating constraints

- Only one candidate can be active per release. Keep the target, host, path and main route priority stable during a rollout. Reserve `kramecs-preview` and avoid another service with the same prefix and the `-slot-b` suffix.
- `--priority 1` reserves priorities 1 and 2 for checks. Both must be free and precede the main rule. Check unrelated rules on shared listeners.
- `X-Kramecs-Preview: candidate` and `X-Kramecs-Preview: stable` select a version. **Any client that can reach the listener can send these headers.** Use a controlled network or filter the headers at public entry points.
- Both services consume capacity until promotion or cancellation. Allow time for CloudFormation updates and measure availability in the intended environment.
- `stage --dry-run` reads state and resolves images. `template` renders the chart locally. Use `diff` or `get` to compare it with persisted deployment state.
