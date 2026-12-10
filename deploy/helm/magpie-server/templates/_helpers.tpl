{{/* The names of the chart. */}}
{{- define "magpie.name" -}}
{{- default .Chart.Name .Values.nameOverride | trunc 63 | trimSuffix "-" }}
{{- end }}

{{- define "magpie.fullname" -}}
{{- if .Values.fullnameOverride }}
{{- .Values.fullnameOverride | trunc 63 | trimSuffix "-" }}
{{- else }}
{{- $name := default .Chart.Name .Values.nameOverride }}
{{- if contains $name .Release.Name }}
{{- .Release.Name | trunc 63 | trimSuffix "-" }}
{{- else }}
{{- printf "%s-%s" .Release.Name $name | trunc 63 | trimSuffix "-" }}
{{- end }}
{{- end }}
{{- end }}

{{- define "magpie.chart" -}}
{{- printf "%s-%s" .Chart.Name .Chart.Version | replace "+" "_" | trunc 63 | trimSuffix "-" }}
{{- end }}

{{- define "magpie.selectorLabels" -}}
app.kubernetes.io/name: {{ include "magpie.name" . }}
app.kubernetes.io/instance: {{ .Release.Name }}
{{- end }}

{{- define "magpie.labels" -}}
helm.sh/chart: {{ include "magpie.chart" . }}
{{ include "magpie.selectorLabels" . }}
app.kubernetes.io/version: {{ include "magpie.tag" . | quote }}
app.kubernetes.io/managed-by: {{ .Release.Service }}
{{- end }}

{{- define "magpie.serviceAccountName" -}}
{{- if .Values.serviceAccount.create }}
{{- default (include "magpie.fullname" .) .Values.serviceAccount.name }}
{{- else }}
{{- default "default" .Values.serviceAccount.name }}
{{- end }}
{{- end }}

{{/* The image tag: the value, else the chart's appVersion. */}}
{{- define "magpie.tag" -}}
{{- default .Chart.AppVersion .Values.image.tag }}
{{- end }}

{{/* Values that do not work together stop the render with the reason. */}}
{{- define "magpie.validate" -}}
{{- if and .Values.tenants.enabled (eq .Values.auth.mode "none") }}
{{- fail "tenants.enabled needs auth.mode keys (the key decides the tenant) or trusted-header (behind a proxy that authenticates callers and sets x-magpie-tenant)" }}
{{- end }}
{{- if and (eq .Values.auth.mode "trusted-header") (not .Values.tenants.enabled) }}
{{- fail "auth.mode trusted-header is for tenants.enabled" }}
{{- end }}
{{- if and (eq .Values.auth.mode "keys") (not .Values.auth.keys.existingSecret) }}
{{- fail "auth.mode keys needs auth.keys.existingSecret: a Secret with the key file (magpie-server keygen)" }}
{{- end }}
{{- if and .Values.tls.enabled (not .Values.tls.existingSecret) }}
{{- fail "tls.enabled needs tls.existingSecret: a Secret of type kubernetes.io/tls" }}
{{- end }}
{{- if and .Values.metrics.serviceMonitor.enabled (not .Values.metrics.enabled) }}
{{- fail "metrics.serviceMonitor.enabled needs metrics.enabled" }}
{{- end }}
{{- if and .Values.metrics.enabled (eq (include "magpie.tag" .) "0.1.0") }}
{{- fail "metrics.enabled needs an image after 0.1.0: the image 0.1.0 has no --metrics-addr. Set image.tag to a later release" }}
{{- end }}
{{- end }}

{{/* The host names of the chart's Services, for --allowed-host: the OTLP Service, and the metrics Service when it is
on (--metrics-addr has the same host check, and NOTES.txt prints that name). */}}
{{- define "magpie.serviceHosts" -}}
{{- $ns := .Release.Namespace -}}
{{- $hosts := list -}}
{{- $services := list (include "magpie.fullname" .) -}}
{{- if .Values.metrics.enabled }}
{{- $services = append $services (printf "%s-metrics" (include "magpie.fullname" .)) -}}
{{- end }}
{{- range $svc := $services }}
{{- $hosts = concat $hosts (list $svc (printf "%s.%s" $svc $ns) (printf "%s.%s.svc" $svc $ns) (printf "%s.%s.svc.%s" $svc $ns $.Values.clusterDomain)) -}}
{{- end }}
{{- $hosts | toJson }}
{{- end }}

{{/* The flags of magpie-server. */}}
{{- define "magpie.args" -}}
{{- $host := .Values.server.listenHost -}}
{{- $addr := ternary (printf "[%s]" $host) $host (contains ":" $host) -}}
{{- if .Values.tenants.enabled }}
- --tenants-dir
- /data
- --max-open-tenants
- {{ .Values.tenants.maxOpen | quote }}
- --tenant-idle-secs
- {{ .Values.tenants.idleSecs | quote }}
{{- else }}
- --dir
- /data
{{- end }}
- --http-addr
- {{ printf "%s:4318" $addr | quote }}
- --grpc-addr
- {{ printf "%s:4317" $addr | quote }}
- --durability
- {{ .Values.server.durability | quote }}
{{- with .Values.server.retention }}
- --retention
- {{ . | quote }}
{{- end }}
{{- if not (kindIs "invalid" .Values.server.minFreeMb) }}
- --min-free-mb
- {{ .Values.server.minFreeMb | int64 | toString | quote }}
{{- end }}
{{- if eq .Values.auth.mode "keys" }}
- --auth
- keys
- --keys-file
- {{ printf "/etc/magpie/keys/%s" .Values.auth.keys.key | quote }}
{{- else }}
{{- if eq .Values.auth.mode "trusted-header" }}
- --auth
- trusted-header
{{- end }}
{{- /* No keys: the host check, with the Service's names. */}}
{{- range concat (include "magpie.serviceHosts" . | fromJsonArray) .Values.server.allowedHosts }}
- --allowed-host
- {{ . | quote }}
{{- end }}
{{- end }}
{{- if .Values.tls.enabled }}
- --tls-cert
- /etc/magpie/tls/tls.crt
- --tls-key
- /etc/magpie/tls/tls.key
{{- end }}
{{- if .Values.metrics.enabled }}
- --metrics-addr
- {{ printf "%s:%d" $addr (int .Values.metrics.port) | quote }}
{{- end }}
{{- range .Values.server.extraArgs }}
- {{ . | quote }}
{{- end }}
{{- end }}
