{{- define "cat.name" -}}{{ .Release.Name | trunc 50 | trimSuffix "-" }}{{- end -}}
{{- define "cat.secret" -}}{{ .Values.existingSecret | default (printf "%s-cat-env" (include "cat.name" .)) }}{{- end -}}
{{- define "cat.mysql" -}}{{ include "cat.name" . }}-mysql{{- end -}}
