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
{{- define "cl.serverEnv" -}}
- name: CONTRACTLENS_MODE
  value: team
- name: CONTRACTLENS_DATABASE_URL
  valueFrom: {secretKeyRef: {name: {{ .Values.existingSecret }}, key: database-url}}
- name: CONTRACTLENS_TOKENS
  valueFrom: {secretKeyRef: {name: {{ .Values.existingSecret }}, key: tokens}}
{{- if .Values.signingKeySecret }}
- name: CONTRACTLENS_SIGNING_KEY_FILE
  value: /secrets/signing/signing.key
{{- end }}
{{- if .Values.aiWorker.enabled }}
- name: CONTRACTLENS_AI_WORKER_URL
  value: http://{{ .Release.Name }}-ai-worker:8090
{{- end }}
{{- if eq .Values.cas.kind "s3" }}
- name: CONTRACTLENS_CAS_KIND
  value: s3
- name: CONTRACTLENS_CAS_BUCKET
  value: {{ required "cas.s3.bucket is required for cas.kind s3" .Values.cas.s3.bucket | quote }}
- name: CONTRACTLENS_CAS_ENDPOINT
  value: {{ .Values.cas.s3.endpoint | quote }}
- name: CONTRACTLENS_CAS_REGION
  value: {{ .Values.cas.s3.region | quote }}
- name: CONTRACTLENS_CAS_PREFIX
  value: {{ .Values.cas.s3.prefix | quote }}
- name: CONTRACTLENS_CAS_ALLOW_HTTP
  value: {{ .Values.cas.s3.allowHttp | quote }}
- name: CONTRACTLENS_CAS_CREDENTIALS_FILE
  value: /secrets/s3/credentials.json
{{- end }}
{{- end }}
{{- define "cl.s3.mount" -}}
{{- if eq .Values.cas.kind "s3" }}
- {name: s3-credentials, mountPath: /secrets/s3, readOnly: true}
{{- end }}
{{- end }}
{{- define "cl.s3.volume" -}}
{{- if eq .Values.cas.kind "s3" }}
- {name: s3-credentials, secret: {secretName: {{ required "cas.s3.credentialsSecret is required for cas.kind s3" .Values.cas.s3.credentialsSecret }}, items: [{key: credentials.json, path: credentials.json}]}}
{{- end }}
{{- end }}
{{- define "cl.egress.s3" -}}
{{- if eq .Values.cas.kind "s3" }}
{{- if not .Values.cas.s3.egressTo }}
{{- fail "cas.s3.egressTo must select the S3 endpoint (an empty list would not restrict the destination)" }}
{{- end }}
- to: {{- toYaml .Values.cas.s3.egressTo | nindent 4 }}
  ports: [{port: {{ .Values.cas.s3.port }}, protocol: TCP}]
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
{{- define "cl.peer" -}}
podSelector: {matchLabels: {app.kubernetes.io/instance: {{ .root.Release.Name }}, app.kubernetes.io/component: {{ .component }}}}
{{- end }}
