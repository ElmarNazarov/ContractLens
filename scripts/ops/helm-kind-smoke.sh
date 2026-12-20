#!/usr/bin/env bash
# Helm install smoke on a throwaway kind cluster (CL-FR-38, CL-NFR-22; spec §17.4): PostgreSQL, the chart
# with its NetworkPolicies and migration hook, one verification job through the API, the web UI proxy, an
# upgrade and an uninstall.
#
# Usage: scripts/ops/helm-kind-smoke.sh SERVER_IMAGE WEB_IMAGE      (local images, loaded into the cluster)
#
# Needs docker, kind, kubectl, helm, curl and python3. The cluster, its kubeconfig and the random
# credentials exist only for this run; the caller's kubeconfig is not touched. The single kind node has no
# shared storage class, so a hostPath volume stands in for the ReadWriteMany volume of the chart.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
SERVER_IMAGE="${1:?usage: helm-kind-smoke.sh SERVER_IMAGE WEB_IMAGE}"
WEB_IMAGE="${2:?usage: helm-kind-smoke.sh SERVER_IMAGE WEB_IMAGE}"
NODE_IMAGE="${KIND_NODE_IMAGE:-kindest/node:v1.37.0@sha256:a1ed56cfb0e7b93589bdf97c8cd566405a265939e3620fc4f5de89adff580ae5}"
POSTGRES_IMAGE="${POSTGRES_IMAGE:-postgres:17-alpine@sha256:84962f84a57fd2e6333de040999ad81cb6497e10bbf428579955fec06c5db325}"
PY="${PYTHON:-python3}"
cluster="cl-smoke-$$"
work="$(mktemp -d)"
export KUBECONFIG="$work/kubeconfig"
pids=()
cleanup() {
  code=$?
  if [ "$code" != 0 ]; then
    kubectl get pods,jobs,pvc -o wide || true
    kubectl get events --sort-by=.lastTimestamp | tail -30 || true
    for c in api worker web migrate; do kubectl logs -l "app.kubernetes.io/component=$c" --tail 40 || true; done
  fi
  [ "${#pids[@]}" = 0 ] || kill "${pids[@]}" 2>/dev/null || true
  kind delete cluster --name "$cluster" >/dev/null 2>&1 || true
  rm -rf "$work"
}
trap cleanup EXIT
rand() { head -c 24 /dev/urandom | od -An -tx1 | tr -d ' \n'; }

kind create cluster --name "$cluster" --image "$NODE_IMAGE" --wait 180s
kind load docker-image --name "$cluster" "$SERVER_IMAGE" "$WEB_IMAGE"
docker exec "$cluster-control-plane" mkdir -m 0777 /cas

pg="$(rand)" token="$(rand)"
hash="$(printf %s "$token" | sha256sum | cut -d' ' -f1)"
printf 'postgres://contractlens:%s@postgres/contractlens' "$pg" > "$work/database-url"
printf 'admin:%s:operator\n' "$hash" > "$work/tokens"
kubectl create secret generic contractlens --from-file="$work/database-url" --from-file="$work/tokens"
kubectl create secret generic postgres --from-literal=password="$pg"
kubectl apply -f - <<YAML
apiVersion: v1
kind: PersistentVolume
metadata: {name: cl-cas}
spec:
  storageClassName: cl-smoke
  capacity: {storage: 1Gi}
  accessModes: [ReadWriteMany]
  hostPath: {path: /cas}
---
apiVersion: v1
kind: Service
metadata: {name: postgres}
spec:
  selector: {app.kubernetes.io/name: postgresql}
  ports: [{port: 5432}]
---
apiVersion: apps/v1
kind: Deployment
metadata: {name: postgres}
spec:
  selector: {matchLabels: {app.kubernetes.io/name: postgresql}}
  template:
    metadata: {labels: {app.kubernetes.io/name: postgresql}}
    spec:
      containers:
        - name: postgres
          image: $POSTGRES_IMAGE
          env:
            - {name: POSTGRES_USER, value: contractlens}
            - {name: POSTGRES_PASSWORD, valueFrom: {secretKeyRef: {name: postgres, key: password}}}
          readinessProbe: {exec: {command: [pg_isready, -h, 127.0.0.1, -U, contractlens]}, periodSeconds: 2}
YAML
kubectl rollout status deployment/postgres --timeout=300s

cat > "$work/values.yaml" <<YAML
image: {server: "$SERVER_IMAGE", web: "$WEB_IMAGE", pullPolicy: Never}
storage: {size: 1Gi, storageClassName: cl-smoke}
api: {replicas: 1, resources: {requests: {cpu: 50m, memory: 64Mi}}, podDisruptionBudget: {enabled: false}}
worker: {replicas: 1, resources: {requests: {cpu: 50m, memory: 64Mi}}, podDisruptionBudget: {enabled: false}}
YAML
deploy() { helm "$1" smoke "$ROOT/deploy/helm/contractlens" -f "$work/values.yaml" --wait --timeout 5m >/dev/null; echo "ok   helm $1"; }
forward() { kubectl port-forward "service/smoke-$1" ":$2" > "$work/forward-$1" 2>&1 & pids+=($!); }
port_of() { # port_of NAME: the local port once the forward is ready
  for _ in $(seq 1 100); do
    p="$(sed -n 's/^Forwarding from 127\.0\.0\.1:\([0-9]*\) .*/\1/p' "$work/forward-$1")"
    [ -z "$p" ] || { echo "$p"; return 0; }
    sleep 0.2
  done
  cat "$work/forward-$1" >&2; return 1
}
deploy install
forward api 8080
forward web 3000
"$PY" "$ROOT/scripts/ops/compose_smoke.py" --url "http://127.0.0.1:$(port_of api)" --token "$token"
web="http://127.0.0.1:$(port_of web)"
curl -fsS --retry 10 --retry-delay 1 --retry-all-errors -o /dev/null "$web/"
curl -fsS "$web/api/health" | grep -q '"ok"'
echo "ok   web UI and its API proxy"
deploy upgrade
kubectl rollout status deployment/smoke-api --timeout=300s
kubectl rollout status deployment/smoke-worker --timeout=300s
helm uninstall smoke --wait >/dev/null
echo "HELM KIND SMOKE PASSED"
