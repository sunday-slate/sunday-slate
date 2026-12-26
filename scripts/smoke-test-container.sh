#!/usr/bin/env bash
# Start the loaded sunday-slate:latest image and check that it becomes healthy.
set -euo pipefail

docker run -d --name sunday-slate -p 3000:3000 sunday-slate:latest
trap 'docker rm -f -v sunday-slate > /dev/null' EXIT

# Waits for the image's own health check, so its command and user are tested too.
for _ in $(seq 30); do
  status=$(docker inspect -f '{{.State.Health.Status}}' sunday-slate)
  if [ "$status" = healthy ]; then
    curl -fsS http://127.0.0.1:3000/healthz
    # Data must land in the /data volume.
    docker cp sunday-slate:/data/sunday-slate.db - > /dev/null
    exit 0
  fi
  sleep 2
done
docker logs sunday-slate
exit 1
