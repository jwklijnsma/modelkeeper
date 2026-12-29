{{- define "mk.name" -}}
{{- if contains .Chart.Name .Release.Name -}}
{{- .Release.Name | trunc 50 | trimSuffix "-" -}}
{{- else -}}
{{- printf "%s-%s" .Release.Name .Chart.Name | trunc 50 | trimSuffix "-" -}}
{{- end -}}
{{- end -}}

{{- define "mk.labels" -}}
app.kubernetes.io/name: {{ .Chart.Name }}
app.kubernetes.io/instance: {{ .Release.Name }}
app.kubernetes.io/version: {{ .Chart.AppVersion | quote }}
app.kubernetes.io/managed-by: {{ .Release.Service }}
helm.sh/chart: {{ printf "%s-%s" .Chart.Name .Chart.Version | quote }}
{{- end -}}

{{- define "mk.selector" -}}
app.kubernetes.io/name: {{ .Chart.Name }}
app.kubernetes.io/instance: {{ .Release.Name }}
{{- end -}}

{{- define "mk.secret" -}}
{{- default (include "mk.name" .) .Values.existingSecret -}}
{{- end -}}

{{- define "mk.podSecurity" -}}
runAsNonRoot: true
runAsUser: 65532
runAsGroup: 65532
fsGroup: 65532
fsGroupChangePolicy: OnRootMismatch
seccompProfile: { type: RuntimeDefault }
{{- end -}}

{{- define "mk.containerSecurity" -}}
allowPrivilegeEscalation: false
readOnlyRootFilesystem: true
capabilities:
  drop: [ALL]
{{- end -}}

{{- define "mk.placement" -}}
{{- with .Values.imagePullSecrets }}
imagePullSecrets: {{- toYaml . | nindent 2 }}
{{- end }}
{{- with .Values.nodeSelector }}
nodeSelector: {{- toYaml . | nindent 2 }}
{{- end }}
{{- with .Values.tolerations }}
tolerations: {{- toYaml . | nindent 2 }}
{{- end }}
{{- with .Values.affinity }}
affinity: {{- toYaml . | nindent 2 }}
{{- end }}
{{- end -}}

{{/* Environment shared by the GUI and its scheduler. */}}
{{- define "mk.panelEnv" -}}
- name: APP_URL
  value: {{ required "panelUrl is required" .Values.panelUrl | quote }}
- name: APP_KEY
  valueFrom: { secretKeyRef: { name: {{ include "mk.secret" . }}, key: app-key } }
- name: MK_ADMIN_EMAIL
  value: {{ .Values.admin.email | quote }}
- name: MK_ADMIN_PASSWORD
  valueFrom: { secretKeyRef: { name: {{ include "mk.secret" . }}, key: admin-password } }
- name: MK_REQUIRE_2FA
  value: {{ .Values.security.require2fa | quote }}
- name: MK_REGISTRY_URL
  value: http://{{ include "mk.name" . }}-registry-admin:5001
- name: MK_REGISTRY_TOKEN
  valueFrom: { secretKeyRef: { name: {{ include "mk.secret" . }}, key: registry-token } }
- name: MK_PUBLIC_URL
  value: {{ .Values.registry.publicUrl | quote }}
{{- with .Values.sso }}
{{- if .enabled }}
- name: MK_OIDC_ISSUER
  value: {{ required "sso.issuer is required" .issuer | quote }}
- name: MK_OIDC_CLIENT_ID
  value: {{ .clientId | quote }}
- name: MK_OIDC_CLIENT_SECRET
  valueFrom: { secretKeyRef: { name: {{ include "mk.secret" $ }}, key: oidc-client-secret } }
- name: MK_OIDC_NAME
  value: {{ .name | quote }}
- name: MK_OIDC_ALLOWED_GROUPS
  value: {{ join "," .allowedGroups | quote }}
- name: MK_OIDC_OPERATOR_GROUPS
  value: {{ join "," .operatorGroups | quote }}
- name: MK_OIDC_ADMIN_GROUPS
  value: {{ join "," .adminGroups | quote }}
- name: MK_OIDC_LINK_BY_EMAIL
  value: {{ .linkByEmail | quote }}
{{- end }}
{{- end }}
{{- if eq .Values.panel.database.type "postgres" }}
- name: DB_CONNECTION
  value: postgres
- name: DATABASE_URL
  valueFrom: { secretKeyRef: { name: {{ include "mk.secret" . }}, key: database-url } }
{{- end }}
{{- end -}}

{{- define "mk.ingress" -}}
{{- $ := .root }}
apiVersion: networking.k8s.io/v1
kind: Ingress
metadata:
  name: {{ .name }}
  labels: {{- include "mk.labels" $ | nindent 4 }}
  {{- with .ingress.annotations }}
  annotations: {{- toYaml . | nindent 4 }}
  {{- end }}
spec:
  {{- with .ingress.className }}
  ingressClassName: {{ . | quote }}
  {{- end }}
  {{- if .ingress.tls.enabled }}
  tls:
    - hosts: [{{ .ingress.host | quote }}]
      secretName: {{ default (printf "%s-tls" .name) .ingress.tls.secretName }}
  {{- end }}
  rules:
    - host: {{ .ingress.host | quote }}
      http:
        paths:
          - path: /
            pathType: Prefix
            backend:
              service:
                name: {{ .name }}
                port: { name: http }
{{- end -}}
