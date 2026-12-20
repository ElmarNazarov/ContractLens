{{- define "cl.labels" -}}
app.kubernetes.io/name: contractlens
app.kubernetes.io/instance: {{ .Release.Name }}
app.kubernetes.io/version: {{ .Chart.AppVersion | quote }}
{{- end }}
{{- define "cl.security" -}}
securityContext:
  runAsNonRoot: true
  allowPrivilegeEscalation: false
  readOnlyRootFilesystem: true
  capabilities: {drop: [ALL]}
  seccompProfile: {type: RuntimeDefault}
{{- end }}

{{- /* Values that would deploy an unsafe or broken configuration fail rendering. */ -}}
{{- define "cl.validate" -}}
{{- if and .Values.ingress.enabled (not .Values.ingress.tlsSecret) }}
{{- fail "ingress.enabled requires ingress.tlsSecret: bearer tokens must not cross the network in clear text" }}
{{- end }}
{{- if not (or .Values.tls.certSecret (eq .Values.tls.terminatedBy "proxy")) }}
{{- fail "team mode needs TLS: set tls.certSecret, or tls.terminatedBy: proxy when an ingress or mesh terminates TLS" }}
{{- end }}
{{- if and .Values.tls.terminatedBy (ne .Values.tls.terminatedBy "proxy") }}
{{- fail "tls.terminatedBy must be \"proxy\" or empty" }}
{{- end }}
{{- if and .Values.metrics.enabled (not .Values.metrics.from) }}
{{- fail "metrics.enabled requires metrics.from (the peers allowed to scrape the unauthenticated metrics port)" }}
{{- end }}
{{- if and .Values.logging.otlpEndpoint (not .Values.networkPolicy.otlp.to) }}
{{- fail "logging.otlpEndpoint requires networkPolicy.otlp.to (the collector peers)" }}
{{- end }}
{{- if and .Values.oidc.enabled (not (and .Values.oidc.issuer .Values.oidc.audience .Values.oidc.jwksSecret)) }}
{{- fail "oidc.enabled requires oidc.issuer, oidc.audience and oidc.jwksSecret" }}
{{- end }}
{{- if not (has .Values.cas.kind (list "fs" "s3")) }}
{{- fail "cas.kind must be fs or s3" }}
{{- end }}
{{- if eq .Values.cas.kind "s3" }}
{{- if not (and .Values.cas.s3.bucket .Values.cas.s3.credentialsSecret) }}
{{- fail "cas.kind s3 requires cas.s3.bucket and cas.s3.credentialsSecret" }}
{{- end }}
{{- if not .Values.cas.s3.egressTo }}
{{- fail "cas.s3.egressTo must select the S3 endpoint (an empty list would not restrict the destination)" }}
{{- end }}
{{- end }}
{{- if le (int .Values.worker.terminationGracePeriodSeconds) (int .Values.worker.drainTimeoutSeconds) }}
{{- fail "worker.terminationGracePeriodSeconds must exceed worker.drainTimeoutSeconds" }}
{{- end }}
{{- end }}

{{- /* server.yaml (JSON is valid YAML): serverConfig plus the OIDC settings. */ -}}
{{- define "cl.serverConfig" -}}
{{- $cfg := deepCopy (.Values.serverConfig | default dict) -}}
{{- if .Values.oidc.enabled -}}
{{- $auth := deepCopy (get $cfg "auth" | default dict) -}}
{{- $oidc := dict "issuer" .Values.oidc.issuer "audience" .Values.oidc.audience "principalClaim" .Values.oidc.principalClaim "jwksFile" "/etc/contractlens/oidc/jwks.json" -}}
{{- if .Values.oidc.algorithms }}{{- $_ := set $oidc "algorithms" .Values.oidc.algorithms -}}{{- end -}}
{{- $_ := set $auth "oidc" $oidc -}}
{{- $_ := set $cfg "auth" $auth -}}
{{- end -}}
{{- toJson $cfg -}}
{{- end }}

{{- /* Environment of the server containers; secrets are files, never values. */ -}}
{{- define "cl.serverEnv" -}}
{{- $v := .root.Values -}}
- name: CONTRACTLENS_MODE
  value: team
- name: CONTRACTLENS_SERVER_CONFIG
  value: /etc/contractlens/server.yaml
- name: CONTRACTLENS_DATABASE_URL_FILE
  value: /etc/contractlens/secrets/database-url
{{- if $v.secretKeys.databasePassword }}
- name: CONTRACTLENS_DATABASE_PASSWORD_FILE
  value: /etc/contractlens/secrets/database-password
{{- end }}
- name: CONTRACTLENS_TOKENS_FILE
  value: /etc/contractlens/secrets/tokens
{{- if $v.signingKeySecret }}
- name: CONTRACTLENS_SIGNING_KEY_FILE
  value: /etc/contractlens/signing/signing.key
{{- end }}
{{- if $v.aiWorker.enabled }}
- name: CONTRACTLENS_AI_WORKER_URL
  value: http://{{ .root.Release.Name }}-ai-worker:8090
{{- end }}
- name: CONTRACTLENS_HEARTBEAT_FILE
  value: /tmp/contractlens-heartbeat
- name: CONTRACTLENS_LOG_FORMAT
  value: {{ $v.logging.format | quote }}
- name: CONTRACTLENS_LOG
  value: {{ $v.logging.level | quote }}
{{- if $v.logging.otlpEndpoint }}
- name: CONTRACTLENS_OTLP_ENDPOINT
  value: {{ $v.logging.otlpEndpoint | quote }}
{{- end }}
{{- if $v.metrics.enabled }}
- name: CONTRACTLENS_METRICS_BIND
  value: "0.0.0.0:{{ $v.metrics.port }}"
{{- end }}
- name: CONTRACTLENS_LEASE_MS
  value: {{ $v.worker.leaseMs | int | quote }}
- name: CONTRACTLENS_MAX_QUEUED_JOBS_PER_PROJECT
  value: {{ $v.quotas.maxQueuedJobsPerProject | int | quote }}
- name: CONTRACTLENS_MAX_RUNNING_JOBS_PER_PROJECT
  value: {{ $v.quotas.maxRunningJobsPerProject | int | quote }}
- name: CONTRACTLENS_MAX_STORAGE_BYTES_PER_PROJECT
  value: {{ $v.quotas.maxStorageBytesPerProject | int64 | quote }}
- name: CONTRACTLENS_MAX_MODEL_CALLS_PER_DAY
  value: {{ $v.quotas.maxModelCallsPerDay | int | quote }}
- name: CONTRACTLENS_MAX_SOLVER_MEMORY_MB
  value: {{ $v.quotas.maxSolverMemoryMb | int | quote }}
{{- if eq $v.cas.kind "s3" }}
- name: CONTRACTLENS_CAS_KIND
  value: s3
- name: CONTRACTLENS_CAS_BUCKET
  value: {{ $v.cas.s3.bucket | quote }}
- name: CONTRACTLENS_CAS_ENDPOINT
  value: {{ $v.cas.s3.endpoint | quote }}
- name: CONTRACTLENS_CAS_REGION
  value: {{ $v.cas.s3.region | quote }}
- name: CONTRACTLENS_CAS_PREFIX
  value: {{ $v.cas.s3.prefix | quote }}
- name: CONTRACTLENS_CAS_ALLOW_HTTP
  value: {{ $v.cas.s3.allowHttp | quote }}
- name: CONTRACTLENS_CAS_CREDENTIALS_FILE
  value: /etc/contractlens/s3/credentials.json
{{- end }}
{{- if eq .role "worker" }}
- name: CONTRACTLENS_WORKERS
  value: {{ $v.worker.threads | quote }}
- name: CONTRACTLENS_DRAIN_TIMEOUT_MS
  value: {{ mul $v.worker.drainTimeoutSeconds 1000 | quote }}
{{- else }}
- name: CONTRACTLENS_DRAIN_TIMEOUT_MS
  value: {{ mul (max 1 (sub (sub $v.api.terminationGracePeriodSeconds $v.api.preStopSleepSeconds) 5)) 1000 | quote }}
{{- if $v.tls.certSecret }}
- name: CONTRACTLENS_TLS_CERT_FILE
  value: /etc/contractlens/tls/tls.crt
- name: CONTRACTLENS_TLS_KEY_FILE
  value: /etc/contractlens/tls/tls.key
{{- else if $v.tls.terminatedBy }}
- name: CONTRACTLENS_TLS_TERMINATED_BY
  value: {{ $v.tls.terminatedBy | quote }}
{{- end }}
{{- if $v.webhooks.secretSecret }}
- name: CONTRACTLENS_WEBHOOK_SECRET_FILE
  value: /etc/contractlens/webhook/webhook-secret
{{- end }}
{{- if $v.webhooks.secretsDirSecret }}
- name: CONTRACTLENS_WEBHOOK_SECRETS_DIR
  value: /etc/contractlens/webhook-secrets
{{- end }}
{{- if and $v.aiWorker.enabled $v.aiWorker.tokenSecret }}
- name: CONTRACTLENS_AI_TOKEN_FILE
  value: /etc/contractlens/ai/ai-token
{{- end }}
{{- end }}
{{- end }}

{{- /* Secret files of the server containers (directory mounts, so rotations propagate). */ -}}
{{- define "cl.serverMounts" -}}
{{- $v := .root.Values -}}
- {name: cas, mountPath: /var/lib/contractlens}
- {name: tmp, mountPath: /tmp}
- {name: credentials, mountPath: /etc/contractlens/secrets, readOnly: true}
- {name: config, mountPath: /etc/contractlens/server.yaml, subPath: server.yaml, readOnly: true}
{{- if $v.signingKeySecret }}
- {name: signing, mountPath: /etc/contractlens/signing, readOnly: true}
{{- end }}
{{- if $v.oidc.enabled }}
- {name: oidc, mountPath: /etc/contractlens/oidc, readOnly: true}
{{- end }}
{{- if eq $v.cas.kind "s3" }}
- {name: s3-credentials, mountPath: /etc/contractlens/s3, readOnly: true}
{{- end }}
{{- if eq .role "api" }}
{{- if $v.tls.certSecret }}
- {name: tls, mountPath: /etc/contractlens/tls, readOnly: true}
{{- end }}
{{- if $v.webhooks.secretSecret }}
- {name: webhook, mountPath: /etc/contractlens/webhook, readOnly: true}
{{- end }}
{{- if $v.webhooks.secretsDirSecret }}
- {name: webhook-secrets, mountPath: /etc/contractlens/webhook-secrets, readOnly: true}
{{- end }}
{{- if and $v.aiWorker.enabled $v.aiWorker.tokenSecret }}
- {name: ai-token, mountPath: /etc/contractlens/ai, readOnly: true}
{{- end }}
{{- end }}
{{- end }}

{{- define "cl.credentialsVolume" -}}
- name: credentials
  secret:
    secretName: {{ .Values.existingSecret }}
    defaultMode: 0440
    items:
      - {key: {{ .Values.secretKeys.databaseUrl }}, path: database-url}
      - {key: {{ .Values.secretKeys.tokens }}, path: tokens}
      {{- if .Values.secretKeys.databasePassword }}
      - {key: {{ .Values.secretKeys.databasePassword }}, path: database-password}
      {{- end }}
{{- end }}

{{- define "cl.serverVolumes" -}}
{{- $v := .root.Values -}}
- {name: cas, persistentVolumeClaim: {claimName: {{ .root.Release.Name }}-cas}}
- {name: tmp, emptyDir: {}}
{{ include "cl.credentialsVolume" .root }}
- {name: config, secret: {secretName: {{ .root.Release.Name }}-config, defaultMode: 0440}}
{{- if $v.signingKeySecret }}
- {name: signing, secret: {secretName: {{ $v.signingKeySecret }}, defaultMode: 0440, items: [{key: signing.key, path: signing.key}]}}
{{- end }}
{{- if $v.oidc.enabled }}
- {name: oidc, secret: {secretName: {{ $v.oidc.jwksSecret }}, items: [{key: jwks.json, path: jwks.json}]}}
{{- end }}
{{- if eq $v.cas.kind "s3" }}
- {name: s3-credentials, secret: {secretName: {{ $v.cas.s3.credentialsSecret }}, defaultMode: 0440, items: [{key: credentials.json, path: credentials.json}]}}
{{- end }}
{{- if eq .role "api" }}
{{- if $v.tls.certSecret }}
- {name: tls, secret: {secretName: {{ $v.tls.certSecret }}, defaultMode: 0440}}
{{- end }}
{{- if $v.webhooks.secretSecret }}
- {name: webhook, secret: {secretName: {{ $v.webhooks.secretSecret }}, defaultMode: 0440}}
{{- end }}
{{- if $v.webhooks.secretsDirSecret }}
- {name: webhook-secrets, secret: {secretName: {{ $v.webhooks.secretsDirSecret }}, defaultMode: 0440}}
{{- end }}
{{- if and $v.aiWorker.enabled $v.aiWorker.tokenSecret }}
- {name: ai-token, secret: {secretName: {{ $v.aiWorker.tokenSecret }}, defaultMode: 0440, items: [{key: ai-token, path: ai-token}]}}
{{- end }}
{{- end }}
{{- end }}

{{- define "cl.scheduling" -}}
{{- with .nodeSelector }}
nodeSelector: {{- toYaml . | nindent 2 }}
{{- end }}
{{- with .tolerations }}
tolerations: {{- toYaml . | nindent 2 }}
{{- end }}
{{- with .affinity }}
affinity: {{- toYaml . | nindent 2 }}
{{- end }}
{{- end }}

{{- define "cl.egress.postgres" -}}
- to: {{- toYaml .Values.networkPolicy.postgres.to | nindent 4 }}
  ports: [{port: {{ .Values.networkPolicy.postgres.port }}, protocol: TCP}]
{{- end }}
{{- define "cl.egress.dns" -}}
- to: {{- toYaml .Values.networkPolicy.dns.to | nindent 4 }}
  ports: [{port: 53, protocol: UDP}, {port: 53, protocol: TCP}]
{{- end }}
{{- define "cl.egress.otlp" -}}
{{- if .Values.logging.otlpEndpoint }}
- to: {{- toYaml .Values.networkPolicy.otlp.to | nindent 4 }}
  ports: [{port: {{ .Values.networkPolicy.otlp.port }}, protocol: TCP}]
{{- end }}
{{- end }}
{{- define "cl.egress.s3" -}}
{{- if eq .Values.cas.kind "s3" }}
- to: {{- toYaml .Values.cas.s3.egressTo | nindent 4 }}
  ports: [{port: {{ .Values.cas.s3.port }}, protocol: TCP}]
{{- end }}
{{- end }}
{{- define "cl.peer" -}}
podSelector: {matchLabels: {app.kubernetes.io/instance: {{ .root.Release.Name }}, app.kubernetes.io/component: {{ .component }}}}
{{- end }}
