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
- name: CONTRACTLENS_AI_CALLS_PER_DAY
  value: {{ .Values.aiWorker.callsPerProjectPerDay | quote }}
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
