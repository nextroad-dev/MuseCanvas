#!/bin/sh
set -eu

# A missing or wrong credential must fail the one-shot dependency, not leave
# the whole application starting forever. Never print credentials or raw mc
# alias errors; the app's own setup flow handles verifying storage settings.
: "${MINIO_ROOT_USER:?MINIO_ROOT_USER is required}"
: "${MINIO_ROOT_PASSWORD:?MINIO_ROOT_PASSWORD is required}"
attempt=1
until mc alias set local http://minio:9000 "$MINIO_ROOT_USER" "$MINIO_ROOT_PASSWORD" >/dev/null 2>&1; do
  if [ "$attempt" -ge 30 ]; then
    printf '%s\n' 'MinIO initialization failed after 30 attempts; check service health and credentials.' >&2
    exit 1
  fi
  attempt=$((attempt + 1))
  sleep 2
done

# Preserve the real exit code: API startup depends on a usable bucket.
exec mc mb --ignore-existing local/musecanvas
