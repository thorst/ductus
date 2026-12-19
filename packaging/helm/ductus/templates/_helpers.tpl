{{/* The release's name, with "ductus" in it once: "ductus" stays "ductus", "east" becomes "east-ductus". */}}
{{- define "ductus.fullname" -}}
{{- if contains .Chart.Name .Release.Name -}}
{{- .Release.Name | trunc 50 | trimSuffix "-" -}}
{{- else -}}
{{- printf "%s-%s" .Release.Name .Chart.Name | trunc 50 | trimSuffix "-" -}}
{{- end -}}
{{- end -}}

{{/* What selects every pod of this release (Services, the API). */}}
{{- define "ductus.selector" -}}
app.kubernetes.io/name: {{ .Chart.Name }}
app.kubernetes.io/instance: {{ .Release.Name }}
{{- end -}}

{{- define "ductus.labels" -}}
{{ include "ductus.selector" . }}
app.kubernetes.io/version: {{ .Chart.AppVersion | quote }}
app.kubernetes.io/managed-by: {{ .Release.Service }}
helm.sh/chart: {{ printf "%s-%s" .Chart.Name .Chart.Version }}
{{- end -}}

{{- define "ductus.image" -}}
{{ .Values.image.repository }}:{{ .Values.image.tag | default .Chart.AppVersion }}
{{- end -}}

{{/* A member's pools: its own, or `default` (what the engine runs without --pool). */}}
{{- define "ductus.pools" -}}
{{- if .pools -}}{{ join "," .pools }}{{- else -}}default{{- end -}}
{{- end -}}

{{/*
What the schema can't say, refused at install with what to change (nothing is ignored silently).
Without a cluster: one engine, so one member of one pod, running every interface.
*/}}
{{- define "ductus.check" -}}
{{- if not .Values.cluster -}}
{{- if ne (len .Values.members) 1 -}}
{{- fail "members: without `cluster:` there is one engine, so one entry (set `cluster:` to a name for several kinds of member; the official build)" -}}
{{- end -}}
{{- $m := index .Values.members 0 -}}
{{- if ne (int $m.replicas) 1 -}}
{{- fail (printf "members[0].replicas is %v: without `cluster:` there is one engine, so 1 (two would refuse each other's interfaces; set `cluster:` to share them, the official build)" $m.replicas) -}}
{{- end -}}
{{- if or $m.pools (and $m.role (ne $m.role "both")) -}}
{{- fail "members[0]: pools and role need `cluster:` (one engine runs every interface)" -}}
{{- end -}}
{{- end -}}
{{- $names := dict -}}
{{- range .Values.members -}}
{{- if hasKey $names .name -}}
{{- fail (printf "members: two entries are named %s (each is a Deployment of its own)" .name) -}}
{{- end -}}
{{- $_ := set $names .name true -}}
{{- end -}}
{{- if .Values.cluster -}}
{{- range .Values.listeners -}}
{{- $pool := .pool | default "default" -}}
{{- $l := . -}}
{{- $found := false -}}
{{- range $.Values.members -}}
{{- if and (ne (.role | default "both") "deliver") (has $pool (splitList "," (include "ductus.pools" .))) -}}
{{- $found = true -}}
{{- end -}}
{{- end -}}
{{- if not $found -}}
{{- fail (printf "listeners: %s is in pool %s, and no member takes input for it (a member with that pool and role both or intake)" $l.name $pool) -}}
{{- end -}}
{{- end -}}
{{- end -}}
{{- end -}}
