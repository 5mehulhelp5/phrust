#!/usr/bin/env bash
# Run only disposable synthetic data in one private loopback network.
set -euo pipefail
cd "$(dirname "$0")/../../.."
export RC2_FIXTURE_PASSWORD
RC2_FIXTURE_PASSWORD=$(python3 -c 'import secrets; print(secrets.token_hex(18))')
database_options=()
if [[ -n "${DB_CPUS:-}" ]]; then
    database_options+=(--cpuset-cpus "$DB_CPUS")
fi
db=$(docker run --rm -d --network none --memory=1g \
    --tmpfs /var/lib/mysql:size=512m "${database_options[@]}" \
    -e MARIADB_RANDOM_ROOT_PASSWORD=1 -e MARIADB_DATABASE=rc2 \
    -e MARIADB_USER=rc2 -e MARIADB_PASSWORD="$RC2_FIXTURE_PASSWORD" \
    mariadb:10.6 --bind-address=127.0.0.1 --max-statement-time=0.5)
trap 'docker rm -f "$db" >/dev/null 2>&1 || true' EXIT

db_query() {
    docker exec -i "$db" sh -ec \
        'MYSQL_PWD="$MARIADB_PASSWORD" exec mariadb --protocol=tcp -h 127.0.0.1 -urc2 rc2'
}
for ((attempt=0; attempt<100; attempt++)); do
    if db_query <<< 'SELECT 1' >/dev/null 2>&1; then
        break
    fi
    sleep .2
done
db_query >&2 <<'SQL'
SELECT VERSION(), @@max_statement_time;
CREATE TABLE items (id INT PRIMARY KEY, title VARCHAR(24) NOT NULL);
INSERT INTO items SELECT seq, CONCAT('item-', seq) FROM seq_0_to_255;
SQL

if [[ $# == 0 ]]; then
    set -- python3 -B experiments/rc2/async/check_clients.py
fi
extra_mounts=()
if [[ -n "${OHA_DIR:-}" ]]; then
    extra_mounts+=(-v "$OHA_DIR:/work/bench/bin:ro")
fi
docker run --rm --init -i --network "container:$db" --memory=3g \
    -u "$(id -u):$(id -g)" -v "$PWD:/work:ro" \
    "${extra_mounts[@]}" \
    -e RC2_FIXTURE_PASSWORD -e RC2_SHOW_LOG -e SERVER_CPUS -e CLIENT_CPUS \
    "${RC2_IMAGE:-phrust-rc2-zts}" "$@"
