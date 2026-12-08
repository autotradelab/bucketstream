{{- define "bucketstream.name" -}}
{{- printf "%s-%s" .Release.Name .Chart.Name | trunc 50 | trimSuffix "-" -}}
{{- end -}}
{{- define "bucketstream.selector" -}}
app.kubernetes.io/name: bucketstream
app.kubernetes.io/instance: {{ .Release.Name }}
{{- end -}}
{{- define "bucketstream.serviceAccount" -}}
{{- if .Values.serviceAccount.create -}}
{{- default (include "bucketstream.name" .) .Values.serviceAccount.name -}}
{{- else -}}
{{- default "default" .Values.serviceAccount.name -}}
{{- end -}}
{{- end -}}
