#!/usr/bin/env bash
# Build and publish the SpacetimeDB mirror module to the local dev server.
# Usage: [SPACETIMEDB_DATABASE=tol-mirror-test SPACETIMEDB_RESET=1] scripts/spacetime-deploy.sh   (needs: docker compose --profile spacetime up -d spacetimedb)
# Reads SPACETIMEDB_LINK_SECRET (>= 32 chars) from the environment; the owner
# token is kept in .spacetime/owner.token (git-ignored).
set -euo pipefail
cd "$(dirname "$0")/.."
CONTAINER=${SPACETIMEDB_CONTAINER:-the-open-lands-spacetimedb-1}
DB=${SPACETIMEDB_DATABASE:-tol-mirror}
CLI=/opt/spacetime/spacetimedb-cli

(cd spacetime/tol-mirror && cargo build --release --target wasm32-unknown-unknown)
docker cp spacetime/tol-mirror/target/wasm32-unknown-unknown/release/tol_mirror.wasm "$CONTAINER:/tmp/tol_mirror.wasm"
RESET=()
if [[ "${SPACETIMEDB_RESET:-}" == "1" ]]; then
  # Destroys the *mirror's* data only (PostgreSQL is untouched); test databases only.
  [[ "$DB" == *test* ]] || { echo "refusing to reset '$DB': only databases named *test*" >&2; exit 1; }
  RESET=(--delete-data=always)
fi
docker exec "$CONTAINER" $CLI publish "$DB" --bin-path /tmp/tol_mirror.wasm --server local -y ${RESET[@]+"${RESET[@]}"}
mkdir -p .spacetime
docker exec "$CONTAINER" $CLI login show --token | grep -oE 'eyJ[A-Za-z0-9._-]+' > .spacetime/owner.token
chmod 600 .spacetime/owner.token
if [[ -n "${SPACETIMEDB_LINK_SECRET:-}" ]]; then
  docker exec "$CONTAINER" $CLI call "$DB" configure "$SPACETIMEDB_LINK_SECRET" --server local
fi
echo "published $DB; export SPACETIMEDB_TOKEN=\$(cat .spacetime/owner.token)"
