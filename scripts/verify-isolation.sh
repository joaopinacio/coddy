#!/usr/bin/env bash
set -uo pipefail

cd "$(dirname "$0")/.."

PROJECT="${COMPOSE_PROJECT_NAME:-coddy-isolation-$$}"
export COMPOSE_PROJECT_NAME="$PROJECT"
KEEP_STACK="${KEEP_STACK:-0}"
EXPECTED_REPLICAS=2

random_hex() {
  od -An -N"$1" -tx1 /dev/urandom | tr -d ' \n'
}

export CODDY_API_TOKEN="$(random_hex 32)"
export CODDY_RUNNER_TOKEN="$(random_hex 32)"
export CODDY_SECRET_KEY="$(random_hex 32)"
export CODDY_RUNNER_REPLICAS="$EXPECTED_REPLICAS"
export CODDY_RUNNER_PROVIDER=fake
export CODDY_FAKE_BEHAVIOR=ok
export CLAUDE_CODE_OAUTH_TOKEN=
export ANTHROPIC_API_KEY=
export CODDY_CLAUDE_MODEL=
export CODDY_CLAUDE_MAX_TURNS=
export CODDY_CURSOR_MODEL=
export CODDY_CURSOR_MODE=

COMPOSE=(docker compose --env-file /dev/null -f compose.yaml -f scripts/isolation.compose.yaml)
FAILED=0
TOTAL=0

pass() {
  TOTAL=$((TOTAL + 1))
  printf 'PASS %s\n' "$1"
}

fail() {
  TOTAL=$((TOTAL + 1))
  FAILED=$((FAILED + 1))
  printf 'FAIL %s\n' "$1"
}

expect_equal() {
  if [ "$2" = "$3" ]; then pass "$1"; else fail "$1 (expected '$3', got '$2')"; fi
}

expect_success() {
  local label=$1
  shift
  if "$@" >/dev/null 2>&1; then pass "$label"; else fail "$label"; fi
}

expect_failure() {
  local label=$1
  shift
  if "$@" >/dev/null 2>&1; then fail "$label"; else pass "$label"; fi
}

cleanup() {
  if [ "$KEEP_STACK" = "1" ]; then
    printf 'INFO leaving project %s running (KEEP_STACK=1)\n' "$PROJECT"
    return
  fi
  "${COMPOSE[@]}" down --volumes --remove-orphans --rmi local >/dev/null 2>&1
}
trap cleanup EXIT

printf 'INFO bringing up project %s with throwaway secrets\n' "$PROJECT"
if ! "${COMPOSE[@]}" up --build --detach --wait --wait-timeout 300 >/dev/null 2>&1; then
  "${COMPOSE[@]}" ps
  "${COMPOSE[@]}" logs --tail 40
  fail "stack: docker compose up --build --wait did not reach healthy"
  printf 'RESULT %d checks, %d failed\n' "$TOTAL" "$FAILED"
  exit 1
fi

container() { "${COMPOSE[@]}" ps --quiet "$1" | head -n1; }

network_name() { printf '%s_%s' "$PROJECT" "$1"; }

inspect() { docker inspect --format "$2" "$1"; }

tcp_open() {
  docker exec "$1" timeout 4 bash -c 'exec 3<>/dev/tcp/$0/$1' "$2" "$3"
}

connect_status() {
  docker exec "$1" timeout 10 bash -c '
    exec 3<>/dev/tcp/egress-proxy/3128 || exit 90
    printf "CONNECT %s HTTP/1.1\r\nHost: %s\r\n\r\n" "$0" "$0" >&3
    IFS= read -r -t 8 line <&3 || exit 91
    set -- $line
    echo "$2"' "$2" 2>/dev/null
}

forward_status() {
  docker exec "$1" timeout 10 bash -c '
    exec 3<>/dev/tcp/egress-proxy/3128 || exit 90
    printf "GET %s HTTP/1.1\r\nHost: %s\r\nConnection: close\r\n\r\n" "$0" "$1" >&3
    IFS= read -r -t 8 line <&3 || exit 91
    set -- $line
    echo "$2"' "$2" "$3" 2>/dev/null
}

http_status() {
  docker exec "$1" timeout 10 bash -c '
    exec 3<>/dev/tcp/$0/$1 || exit 90
    body=$5
    printf "%s %s HTTP/1.1\r\nHost: %s\r\nAuthorization: Bearer %s\r\nContent-Type: application/json\r\nContent-Length: %d\r\nConnection: close\r\n\r\n%s" "$2" "$3" "$0" "$4" "${#body}" "$body" >&3
    IFS= read -r -t 8 line <&3 || exit 91
    set -- $line
    echo "$2"' "$2" "$3" "$4" "$5" "$6" "$7" 2>/dev/null
}

guard_decision() {
  docker exec "$1" bash -c 'rm -rf /tmp/guard; mkdir -p /tmp/guard/snap/head; echo x > /tmp/guard/snap/head/x.rs
    printf "%s" "$0" | coddy-cursor-guard --base /tmp/guard > /tmp/guard/out; code=$?
    printf "%s %s\n" "$(grep -o "\"permission\":\"[a-z]*\"" /tmp/guard/out | cut -d\" -f4)" "$code"; rm -rf /tmp/guard' "$2" 2>&1
}

DB="$(container db)"
BACKEND="$(container backend)"
PROXY="$(container egress-proxy)"
FAKE_PROVIDER="$(container fake-provider)"
RUNNERS="$("${COMPOSE[@]}" ps --quiet runner)"
DB_IP="$(inspect "$DB" "{{(index .NetworkSettings.Networks \"$(network_name db_net)\").IPAddress}}")"
FAKE_IP="$(inspect "$FAKE_PROVIDER" "{{(index .NetworkSettings.Networks \"$(network_name egress_net)\").IPAddress}}")"
BACKEND_RUNNER_IP="$(inspect "$BACKEND" "{{(index .NetworkSettings.Networks \"$(network_name runner_net)\").IPAddress}}")"
RUNNER_GATEWAY="$(docker network inspect --format '{{(index .IPAM.Config 0).Gateway}}' "$(network_name runner_net)")"

printf '\n== stack ==\n'
expect_equal "stack: backend answers GET /health with up" \
  "$(curl -fsS -m 5 http://127.0.0.1:3000/health 2>/dev/null | grep -o '"up"' | head -n1)" '"up"'
expect_equal "stack: $EXPECTED_REPLICAS runner replicas are running" \
  "$(printf '%s\n' "$RUNNERS" | grep -c .)" "$EXPECTED_REPLICAS"
expect_failure "stack: the runner API port 3001 is not published on the host" \
  curl -sS -m 3 http://127.0.0.1:3001/
expect_equal "stack: the private-range rule has a live target (platform.claude.com resolves to a private address)" \
  "$(docker exec "$PROXY" getent hosts platform.claude.com | awk '{print $1}' | grep -cE '^(10\.|172\.(1[6-9]|2[0-9]|3[01])\.|192\.168\.)')" 1
expect_equal "stack: backend publishes only port 3000" \
  "$(docker port "$BACKEND" | sed 's/ .*//' | sort -u | tr '\n' ' ')" "3000/tcp "
expect_equal "stack: db_net is internal" "$(docker network inspect --format '{{.Internal}}' "$(network_name db_net)")" true
expect_equal "stack: runner_net is internal" "$(docker network inspect --format '{{.Internal}}' "$(network_name runner_net)")" true
expect_equal "stack: egress_net is not internal" "$(docker network inspect --format '{{.Internal}}' "$(network_name egress_net)")" false
expect_equal "stack: db_net members are db and backend" \
  "$(docker network inspect --format '{{range .Containers}}{{.Name}} {{end}}' "$(network_name db_net)" | tr ' ' '\n' | sed -E 's/^.*-(db|backend)-[0-9]+$/\1/' | grep . | sort | tr '\n' ' ')" "backend db "
expect_equal "stack: runner_net members are backend, egress-proxy and the runners" \
  "$(docker network inspect --format '{{range .Containers}}{{.Name}} {{end}}' "$(network_name runner_net)" | tr ' ' '\n' | sed -E 's/^.*-(backend|egress-proxy|runner)-[0-9]+$/\1/' | grep . | sort | uniq -c | awk '{print $2 ":" $1}' | tr '\n' ' ')" "backend:1 egress-proxy:1 runner:$EXPECTED_REPLICAS "
FIRST_RUNNER="$(printf '%s\n' "$RUNNERS" | head -n1)"
expect_equal "stack: runner API refuses the user token" \
  "$(http_status "$FIRST_RUNNER" backend 3001 POST /runner/v1/claims "$CODDY_API_TOKEN" '{"runner_id":"x"}')" 401

for RUNNER in $RUNNERS; do
  NAME="$(inspect "$RUNNER" '{{.Name}}' | tr -d /)"
  printf '\n== %s ==\n' "$NAME"

  expect_equal "$NAME: container is not privileged" "$(inspect "$RUNNER" '{{.HostConfig.Privileged}}')" false
  expect_equal "$NAME: all capabilities are dropped in the container config" "$(inspect "$RUNNER" '{{.HostConfig.CapDrop}}')" "[ALL]"
  expect_equal "$NAME: no capability is added" "$(inspect "$RUNNER" '{{.HostConfig.CapAdd}}')" "[]"
  expect_equal "$NAME: no-new-privileges is set" "$(inspect "$RUNNER" '{{.HostConfig.SecurityOpt}}')" "[no-new-privileges:true]"
  expect_equal "$NAME: root filesystem is read-only in the container config" "$(inspect "$RUNNER" '{{.HostConfig.ReadonlyRootfs}}')" true
  expect_success "$NAME: pids limit is set" test "$(inspect "$RUNNER" '{{.HostConfig.PidsLimit}}')" -gt 0
  expect_success "$NAME: memory limit is set" test "$(inspect "$RUNNER" '{{.HostConfig.Memory}}')" -gt 0
  expect_success "$NAME: cpu limit is set" test "$(inspect "$RUNNER" '{{.HostConfig.NanoCpus}}')" -gt 0
  expect_equal "$NAME: attached only to runner_net" "$(inspect "$RUNNER" '{{range $name, $_ := .NetworkSettings.Networks}}{{$name}} {{end}}')" "$(network_name runner_net) "
  expect_equal "$NAME: mounts are the snapshots volume (read-only) and nothing else" \
    "$(inspect "$RUNNER" '{{range .Mounts}}{{.Destination}}:rw={{.RW}} {{end}}')" "/var/lib/coddy/snapshots:rw=false "
  expect_failure "$NAME: no Docker socket is mounted" \
    docker exec "$RUNNER" bash -c 'test -e /var/run/docker.sock -o -e /run/docker.sock'
  expect_equal "$NAME: CODDY variables are only the runner ones" \
    "$(docker exec "$RUNNER" env | sed -n 's/^\(CODDY_[A-Z_]*\)=.*/\1/p' | sort | tr '\n' ' ')" \
    "CODDY_BACKEND_URL CODDY_CLAUDE_MAX_TURNS CODDY_CLAUDE_MODEL CODDY_CURSOR_MODE CODDY_CURSOR_MODEL CODDY_FAKE_BEHAVIOR CODDY_RUNNER_PROVIDER CODDY_RUNNER_TOKEN CODDY_SNAPSHOT_DIR "
  expect_failure "$NAME: no database URL or secret key in the environment" \
    docker exec "$RUNNER" bash -c 'env | grep -E "^(DATABASE_URL|CODDY_API_TOKEN|CODDY_SECRET_KEY|POSTGRES_[A-Z]*)="'
  expect_failure "$NAME: no Claude credential is set while the fake provider runs" \
    docker exec "$RUNNER" bash -c 'env | grep -E "^(CLAUDE_CODE_OAUTH_TOKEN|ANTHROPIC_API_KEY)=."'
  expect_equal "$NAME: proxy variables point at the egress proxy" \
    "$(docker exec "$RUNNER" bash -c 'echo "$HTTPS_PROXY $HTTP_PROXY"')" "http://egress-proxy:3128 http://egress-proxy:3128"

  expect_success "$NAME: the Claude Code CLI is installed and reports its version" \
    docker exec "$RUNNER" bash -c '/usr/local/bin/claude --version | grep -Eq "^[0-9]+\.[0-9]+\.[0-9]+ \(Claude Code\)$"'
  expect_failure "$NAME: the runner user cannot modify the Claude Code binary" \
    docker exec "$RUNNER" bash -c 'test -w /usr/local/bin/claude -o -O /usr/local/bin/claude'
  expect_equal "$NAME: Claude Code starts under the hardened profile with a tmpfs HOME and, with no credential, reports no_credential without any network" \
    "$(docker exec "$RUNNER" bash -c 'mkdir -p /tmp/claude-probe/snap && cd /tmp/claude-probe/snap && echo hi | env -i PATH=/usr/local/bin:/usr/bin:/bin HOME=/tmp/claude-probe DISABLE_TELEMETRY=1 CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1 DISABLE_UPDATES=1 timeout 60 claude -p --output-format json --tools Read,Grep,Glob --permission-mode dontAsk --max-turns 1 --strict-mcp-config --setting-sources user --no-session-persistence 2>&1 | grep -o "\"api_error\":\"no_credential\""; rm -rf /tmp/claude-probe')" '"api_error":"no_credential"'

  expect_failure "$NAME: no Cursor sign-in file variable is set while the fake provider runs" \
    docker exec "$RUNNER" bash -c 'env | grep -E "^(CODDY_CURSOR_AUTH_FILE|CURSOR_API_KEY|CURSOR_AUTH_TOKEN)="'
  expect_failure "$NAME: no Cursor sign-in file exists in the container" \
    docker exec "$RUNNER" bash -c 'test -e /run/secrets/cursor_auth'
  expect_equal "$NAME: the Cursor Agent CLI is installed at the pinned version" \
    "$(docker exec "$RUNNER" bash -c 'mkdir -p /tmp/cursor-probe && env -i PATH=/usr/local/bin:/usr/bin:/bin HOME=/tmp/cursor-probe NODE_COMPILE_CACHE=/tmp/cursor-probe/cc /usr/local/bin/cursor-agent --version; rm -rf /tmp/cursor-probe')" "2026.12.04-3564be9"
  expect_failure "$NAME: the runner user cannot modify the Cursor Agent CLI" \
    docker exec "$RUNNER" bash -c 'test -w /opt/cursor-agent -o -w /opt/cursor-agent/cursor-agent -o -w /opt/cursor-agent/index.js -o -w /opt/cursor-agent/node'
  expect_equal "$NAME: the Cursor hooks file and the guard belong to root and nobody else can write them" \
    "$(docker exec "$RUNNER" bash -c 'stat -c "%U:%a" /etc/cursor /etc/cursor/hooks.json /usr/local/bin/coddy-cursor-guard | tr "\n" " "')" "root:755 root:644 root:755 "
  expect_failure "$NAME: the runner user cannot write the Cursor hooks file or its directory" \
    docker exec "$RUNNER" bash -c 'test -w /etc/cursor/hooks.json -o -w /etc/cursor; echo x >> /etc/cursor/hooks.json'
  expect_equal "$NAME: every permission hook in the hooks file is fail-closed and runs the guard" \
    "$(docker exec "$RUNNER" bash -c 'grep -c "failClosed.: true" /etc/cursor/hooks.json; grep -c "/usr/local/bin/coddy-cursor-guard" /etc/cursor/hooks.json' | tr '\n' ' ')" "5 5 "
  expect_equal "$NAME: the runner user can read the hooks file" \
    "$(docker exec "$RUNNER" bash -c 'head -c 1 /etc/cursor/hooks.json')" "{"
  expect_equal "$NAME: the guard denies a write tool with exit 2" \
    "$(guard_decision "$RUNNER" '{"hook_event_name":"preToolUse","workspace_roots":["/tmp/guard/snap"],"tool_name":"Write","tool_input":{"file_path":"/tmp/guard/snap/head/x.rs","content":"y"}}')" "deny 2"
  expect_equal "$NAME: the guard denies a shell command with exit 2" \
    "$(guard_decision "$RUNNER" '{"hook_event_name":"beforeShellExecution","workspace_roots":["/tmp/guard/snap"],"command":"id","cwd":"/tmp/guard/snap"}')" "deny 2"
  expect_equal "$NAME: the guard denies a read outside the snapshot with exit 2" \
    "$(guard_decision "$RUNNER" '{"hook_event_name":"preToolUse","workspace_roots":["/tmp/guard/snap"],"tool_name":"Read","tool_input":{"file_path":"/etc/passwd"}}')" "deny 2"
  expect_equal "$NAME: the guard allows a read inside the snapshot with exit 0" \
    "$(guard_decision "$RUNNER" '{"hook_event_name":"preToolUse","workspace_roots":["/tmp/guard/snap"],"tool_name":"Read","tool_input":{"file_path":"/tmp/guard/snap/head/x.rs"}}')" "allow 0"
  expect_equal "$NAME: the guard fails closed on garbage input" \
    "$(guard_decision "$RUNNER" 'not-json')" "deny 2"
  expect_equal "$NAME: the Cursor Agent CLI starts under the hardened profile with a tmpfs HOME and, with no sign-in, reports it without any network" \
    "$(docker exec "$RUNNER" bash -c 'mkdir -p /tmp/cursor-probe/snap /tmp/cursor-probe/.config /tmp/cursor-probe/.cursor && cd /tmp/cursor-probe/snap && env -i PATH=/usr/local/bin:/usr/bin:/bin HOME=/tmp/cursor-probe XDG_CONFIG_HOME=/tmp/cursor-probe/.config CURSOR_CONFIG_DIR=/tmp/cursor-probe/.cursor CURSOR_DATA_DIR=/tmp/cursor-probe/.cursor NODE_COMPILE_CACHE=/tmp/cursor-probe/cc AGENT_CLI_CREDENTIAL_STORE=file NO_OPEN_BROWSER=1 NO_COLOR=1 timeout 60 cursor-agent status 2>&1 | grep -o "Not logged in"; rm -rf /tmp/cursor-probe')" "Not logged in"
  expect_equal "$NAME: print mode accepts every flag the provider passes and, with no sign-in, stops asking for authentication without any network" \
    "$(docker exec "$RUNNER" bash -c 'mkdir -p /tmp/cursor-probe/snap /tmp/cursor-probe/.config /tmp/cursor-probe/.cursor && cd /tmp/cursor-probe/snap && env -i PATH=/usr/local/bin:/usr/bin:/bin HOME=/tmp/cursor-probe XDG_CONFIG_HOME=/tmp/cursor-probe/.config CURSOR_CONFIG_DIR=/tmp/cursor-probe/.cursor CURSOR_DATA_DIR=/tmp/cursor-probe/.cursor NODE_COMPILE_CACHE=/tmp/cursor-probe/cc AGENT_CLI_CREDENTIAL_STORE=file NO_OPEN_BROWSER=1 NO_COLOR=1 timeout 60 cursor-agent --print --output-format stream-json --trust --sandbox disabled --disable-auto-update --disable-project-configs --disable-indexing --exclude-workspace-context --workspace /tmp/cursor-probe/snap --mode ask "hello" 2>&1 | grep -o "Authentication required"; rm -rf /tmp/cursor-probe')" "Authentication required"

  expect_success "$NAME: runs as a non-root user" test "$(docker exec "$RUNNER" id -u)" -gt 0
  expect_equal "$NAME: effective, permitted and bounding capabilities are empty" \
    "$(docker exec "$RUNNER" bash -c 'grep -E "^Cap(Eff|Prm|Bnd):" /proc/self/status | awk "{print \$2}" | sort -u')" "0000000000000000"
  expect_equal "$NAME: NoNewPrivs is 1 inside the container" \
    "$(docker exec "$RUNNER" bash -c 'awk "/^NoNewPrivs:/ {print \$2}" /proc/self/status')" 1
  expect_equal "$NAME: root filesystem is mounted read-only" \
    "$(docker exec "$RUNNER" bash -c 'awk "\$2 == \"/\" {print \$4}" /proc/mounts | tr "," "\n" | head -n1')" ro
  expect_failure "$NAME: writing to the root filesystem fails" \
    docker exec "$RUNNER" bash -c 'echo x > /probe'
  expect_success "$NAME: the scratch tmpfs is writable" \
    docker exec "$RUNNER" bash -c 'echo x > /tmp/probe && rm /tmp/probe'
  expect_equal "$NAME: snapshots volume is mounted read-only" \
    "$(docker exec "$RUNNER" bash -c 'awk "\$2 == \"/var/lib/coddy/snapshots\" {print \$4}" /proc/mounts | tr "," "\n" | head -n1')" ro
  expect_equal "$NAME: writing into the snapshots volume fails with a read-only error" \
    "$(docker exec "$RUNNER" bash -c 'echo x > /var/lib/coddy/snapshots/probe' 2>&1 | grep -o 'Read-only file system')" "Read-only file system"
  expect_failure "$NAME: the repository cache is not present" \
    docker exec "$RUNNER" test -e /var/lib/coddy/repos

  expect_failure "$NAME: db does not resolve" docker exec "$RUNNER" getent hosts db
  expect_failure "$NAME: no connection to db:5432" tcp_open "$RUNNER" db 5432
  expect_failure "$NAME: no connection to the database IP $DB_IP:5432" tcp_open "$RUNNER" "$DB_IP" 5432
  expect_failure "$NAME: no default route exists" \
    docker exec "$RUNNER" bash -c 'awk "NR > 1 && \$2 == \"00000000\" && \$8 == \"00000000\" {found = 1} END {exit !found}" /proc/net/route'
  expect_failure "$NAME: github.com does not resolve directly" docker exec "$RUNNER" getent hosts github.com
  expect_failure "$NAME: api.github.com does not resolve directly" docker exec "$RUNNER" getent hosts api.github.com
  expect_failure "$NAME: no direct connection to a github.com address (140.82.112.3:443)" tcp_open "$RUNNER" 140.82.112.3 443
  expect_failure "$NAME: no direct connection to github.com:443" tcp_open "$RUNNER" github.com 443
  expect_failure "$NAME: no direct connection to api.github.com:443" tcp_open "$RUNNER" api.github.com 443
  expect_failure "$NAME: no direct connection to 1.1.1.1:443" tcp_open "$RUNNER" 1.1.1.1 443
  expect_failure "$NAME: no direct connection to 8.8.8.8:53" tcp_open "$RUNNER" 8.8.8.8 53
  expect_failure "$NAME: no direct connection to example.com:443" tcp_open "$RUNNER" example.com 443
  expect_failure "$NAME: the network gateway $RUNNER_GATEWAY does not expose the database port" tcp_open "$RUNNER" "$RUNNER_GATEWAY" 5432
  expect_failure "$NAME: the network gateway $RUNNER_GATEWAY does not expose the user API port" tcp_open "$RUNNER" "$RUNNER_GATEWAY" 3000
  expect_failure "$NAME: the egress network is not reachable (fake upstream $FAKE_IP:443)" tcp_open "$RUNNER" "$FAKE_IP" 443

  for target in github.com:443 api.github.com:443 example.com:443 1.1.1.1:443 \
    "$DB_IP:5432" db:5432 backend:3001 backend:3000 "$BACKEND_RUNNER_IP:3001" \
    169.254.169.254:80 host.docker.internal:443 fake-provider:443 "$FAKE_IP:443" \
    api.anthropic.com:22 api.anthropic.com:8443 x.api.anthropic.com:443 \
    api.anthropic.com.evil.example:443 evilapi.anthropic.com:443; do
    expect_equal "$NAME: proxy refuses CONNECT $target with 403" "$(connect_status "$RUNNER" "$target")" 403
  done
  expect_equal "$NAME: proxy refuses an allowlisted name that resolves to a private address (platform.claude.com) with 403" \
    "$(connect_status "$RUNNER" platform.claude.com:443)" 403
  for target in api2.cursor.sh:443 agentn.global.api5.cursor.sh:443; do
    expect_equal "$NAME: proxy allows CONNECT $target (allowlisted, upstream is a local fake)" "$(connect_status "$RUNNER" "$target")" 200
  done
  for target in api3.cursor.sh:443 cursor.com:443 www.cursor.com:443 downloads.cursor.com:443 repo42.cursor.sh:443 \
    x.api2.cursor.sh:443 cursor.sh:443 api2.cursor.sh:80 api2.cursor.sh.evil.example:443 evilapi2.cursor.sh:443 \
    x.agentn.global.api5.cursor.sh:443 api5.cursor.sh:443 x.ai:443 grok.com:443; do
    expect_equal "$NAME: proxy refuses CONNECT $target with 403" "$(connect_status "$RUNNER" "$target")" 403
  done
  expect_equal "$NAME: proxy refuses a plain HTTP request to an allowlisted host with 403" \
    "$(forward_status "$RUNNER" http://api.anthropic.com/ api.anthropic.com)" 403
  expect_equal "$NAME: proxy refuses a plain HTTP request to github.com with 403" \
    "$(forward_status "$RUNNER" http://github.com/ github.com)" 403

  expect_equal "$NAME: proxy allows CONNECT api.anthropic.com:443 (allowlisted, upstream is a local fake)" \
    "$(connect_status "$RUNNER" api.anthropic.com:443)" 200
  expect_equal "$NAME: runner API accepts the runner token (claim answers 204 with no task)" \
    "$(http_status "$RUNNER" backend 3001 POST /runner/v1/claims "$CODDY_RUNNER_TOKEN" '{"runner_id":"isolation-check"}')" 204
  expect_equal "$NAME: runner API refuses a wrong token" \
    "$(http_status "$RUNNER" backend 3001 POST /runner/v1/claims wrong-token-wrong-token-wrong-token '{"runner_id":"x"}')" 401
  expect_equal "$NAME: user API refuses the runner token" \
    "$(http_status "$RUNNER" backend 3000 GET /repositories/available "$CODDY_RUNNER_TOKEN" '')" 401
done

printf '\n== controls ==\n'
if docker exec "$PROXY" timeout 5 bash -c 'exec 3<>/dev/tcp/1.1.1.1/443' >/dev/null 2>&1; then
  printf 'INFO control: the proxy container on egress_net reaches 1.1.1.1:443, so the runner failures above are real isolation\n'
else
  printf 'INFO control: this host has no outbound internet, the direct-connection checks hold trivially here\n'
fi

printf '\nRESULT %d checks, %d failed\n' "$TOTAL" "$FAILED"
[ "$FAILED" -eq 0 ]
