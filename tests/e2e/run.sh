#!/usr/bin/env bash
# End-to-end test with two real Ollama servers: cache, login with the Ollama key, push, pull,
# sending a model to a server, storing one from a server. The GUI is used through its forms.
#
#   tests/e2e/run.sh          run the test (expects the images tagged :e2e, see docker.yml;
#                             locally: MK_E2E_BUILD=1 tests/e2e/run.sh builds them first)
#   tests/e2e/run.sh logs     show the container logs
#   tests/e2e/run.sh down     remove the containers and volumes
set -euo pipefail
cd "$(dirname "$0")/../.."

export MK_VERSION=e2e
export MK_PANEL_URL=http://localhost:8080 MK_PUBLIC_URL=http://registry:5000
export MK_ADMIN_EMAIL=admin@example.com MK_ADMIN_PASSWORD=e2e-test-password-123
export MK_REGISTRY_TOKEN=e2e-registry-token-0123456789
COMPOSE=(docker compose -f deploy/docker-compose.yml -f tests/e2e/compose.e2e.yml)

PANEL=http://localhost:8080
MODEL="${MK_E2E_MODEL:-all-minilm:22m}"      # 46 MB, from ollama.com
NAME="${MODEL%%:*}" TAG="${MODEL##*:}"
CACHED="registry:5000/library/$MODEL"
OURS=registry:5000/team/embedder:v1

case "${1:-}" in
  logs) "${COMPOSE[@]}" logs --no-color --tail 200; exit 0 ;;
  down) "${COMPOSE[@]}" down --volumes --remove-orphans; exit 0 ;;
esac

TMP="$(mktemp -d)"
JAR="$TMP/cookies"
PAGE="$TMP/page.html"

step() { printf '\n== %s\n' "$*"; }
fail() { printf 'FAILED: %s\n' "$*" >&2; exit 1; }

# wait_for SECONDS DESCRIPTION COMMAND...: repeats the command until it succeeds.
wait_for() {
  local seconds=$1 what=$2
  shift 2
  for _ in $(seq "$seconds"); do
    if "$@" >/dev/null 2>&1; then return 0; fi
    sleep 1
  done
  fail "timed out after ${seconds}s waiting for: $what"
}

ollama() { local server=$1; shift; "${COMPOSE[@]}" exec -T "$server" ollama "$@" 2>&1 | tr '\r' '\n' | tail -n 5; }

# has SERVER MODEL
has() { local list; list="$("${COMPOSE[@]}" exec -T "$1" ollama list)"; [[ "$list" == *"$2"* ]]; }

# --- the GUI, used like a browser ---------------------------------------------------------
page() { curl -fsS -b "$JAR" -c "$JAR" -o "$PAGE" "$PANEL$1"; }
csrf() { page "$1" && grep -o 'name="_token" value="[^"]*"' "$PAGE" | head -n1 | cut -d'"' -f4; }

# submit METHOD FORM_PAGE ACTION [curl --data-urlencode arguments]
# Posts a form, follows the redirect and fails on any error or warning the GUI shows.
submit() {
  local method=$1 form=$2 action=$3 token result code target
  shift 3
  token="$(csrf "$form")"
  [ -n "$token" ] || fail "no form on $form"
  result="$(curl -sS -o /dev/null -w '%{http_code} %{redirect_url}' -b "$JAR" -c "$JAR" -X POST "$PANEL$action" \
    -H "Referer: $PANEL$form" -H "Origin: $PANEL" \
    --data-urlencode "_token=$token" --data-urlencode "_method=$method" "$@")"
  code="${result%% *}"
  target="${result#* }"
  case "$code" in 302|303) ;; *) fail "$method $action answered HTTP $code" ;; esac
  curl -fsS -b "$JAR" -c "$JAR" -o "$PAGE" "$target"
  if grep -q 'class="flash \(bad\|warn\)"' "$PAGE"; then
    grep -A4 'class="flash \(bad\|warn\)"' "$PAGE" | sed 's/<[^>]*>//g' >&2
    fail "$method $action was refused"
  fi
}

# metric NAME: read inside the network, the admin port is not published
metric() {
  "${COMPOSE[@]}" exec -T panel bash -c 'exec 3<>/dev/tcp/registry/5001; printf "GET /metrics HTTP/1.0\r\n\r\n" >&3; cat <&3' \
    | awk -v name="modelkeeper_$1" '$1 == name { print $2 }'
}

transfers_done() { page /transfers; ! grep -q '>running<' "$PAGE"; }

# approve SERVER PROJECT_ID ACCESS: lets in a server that was refused, with its public key
approve() {
  page /clients
  grep -q 'Waiting for approval' "$PAGE" || fail "the GUI does not show that $1 wants access"
  submit POST /clients/create /clients --data-urlencode "name=$1" --data-urlencode "kind=ollama" \
    --data-urlencode "public_key=$("${COMPOSE[@]}" exec -T "$1" cat /root/.ollama/id_ed25519.pub)" \
    --data-urlencode "access[$2]=$3"
}

# ------------------------------------------------------------------------------------------
step "Start everything"
"${COMPOSE[@]}" down --volumes --remove-orphans >/dev/null 2>&1 || true
if [ "${MK_E2E_BUILD:-0}" = 1 ]; then "${COMPOSE[@]}" build registry panel; fi
"${COMPOSE[@]}" up -d --no-build
wait_for 120 "the GUI to answer on $PANEL/up" curl -fsS "$PANEL/up"
for server in ollama-1 ollama-2; do wait_for 60 "$server" ollama "$server" list; done
"${COMPOSE[@]}" exec -T ollama-1 ollama --version

step "Neither container runs as root, and the admin API is not published"
[ "$("${COMPOSE[@]}" exec -T panel id -u)" = 65532 ] || fail "the GUI runs as root"
[ "$(docker inspect -f '{{.Config.User}}' "$("${COMPOSE[@]}" ps -q registry)")" = 65532:65532 ] || fail "the registry runs as root"
if curl -fsS --max-time 3 http://localhost:5001/metrics >/dev/null 2>&1; then fail "port 5001 is reachable from outside"; fi
headers="$(curl -fsS -D - -o /dev/null "$PANEL/login")"
grep -qi '^x-frame-options: DENY' <<<"$headers" || fail "no X-Frame-Options header"

step "Sign in as the first administrator"
submit POST /login /login --data-urlencode "email=$MK_ADMIN_EMAIL" --data-urlencode "password=$MK_ADMIN_PASSWORD"
grep -q 'Overview' "$PAGE" || fail "not signed in"

step "The first server pulls $MODEL from ollama.com through the cache"
ollama ollama-1 pull "$CACHED" --insecure
has ollama-1 "$CACHED" || fail "ollama-1 does not have the model"
fetched="$(metric upstream_bytes_total)"
[ "$fetched" -gt 1000000 ] || fail "nothing came through the cache ($fetched bytes)"

step "The second server gets it from the cache alone"
ollama ollama-2 pull "$CACHED" --insecure
has ollama-2 "$CACHED" || fail "ollama-2 does not have the model"
[ "$(metric upstream_bytes_total)" = "$fetched" ] || fail "the second pull went to ollama.com again"

step "A server that is not known cannot push, and asks for approval"
submit POST /projects/create /projects --data-urlencode 'name=team' --data-urlencode 'kind=hosted'
ollama ollama-1 cp "$CACHED" "$OURS"
answer="$(ollama ollama-1 push "$OURS" --insecure || true)"
grep -q 'not known yet' <<<"$answer" || fail "expected a refusal, got: $answer"
project="$(page /clients/create; grep -o 'name="access\[[0-9]*\]" aria-label="Access of team"' "$PAGE" | grep -o '[0-9]*' | head -n1)"
approve ollama-1 "$project" push

step "Now it can push"
ollama ollama-1 push "$OURS" --insecure
page /models/team/embedder/v1
grep -q 'by ollama-1' "$PAGE" || fail "the GUI does not show who pushed"

step "The other server may not pull it until it is approved, and may never push"
answer="$(ollama ollama-2 pull "$OURS" --insecure || true)"
grep -q 'not known yet' <<<"$answer" || fail "expected a refusal, got: $answer"
approve ollama-2 "$project" pull
ollama ollama-2 pull "$OURS" --insecure
has ollama-2 "$OURS" || fail "ollama-2 does not have the model"
answer="$(ollama ollama-2 push "$OURS" --insecure || true)"
grep -q 'not push to it' <<<"$answer" || fail "expected a refusal, got: $answer"

step "The pulled model works"
answer="$("${COMPOSE[@]}" exec -T panel bash -c "exec 3<>/dev/tcp/ollama-2/11434
  body='{\"model\":\"$OURS\",\"input\":\"hello\"}'
  printf 'POST /api/embed HTTP/1.0\r\nHost: ollama-2\r\nContent-Type: application/json\r\nContent-Length: %s\r\n\r\n%s' \"\${#body}\" \"\$body\" >&3; cat <&3")"
grep -q '"embeddings":\[\[' <<<"$answer" || fail "ollama-2 cannot run the model: ${answer:0:300}"

step "Add both servers to the GUI and send the model to one from there"
for n in 1 2; do submit POST /servers/create /servers --data-urlencode "name=ollama-$n" --data-urlencode "url=http://ollama-$n:11434"; done
page /servers; id="$(grep -o '/servers/[0-9]*"><b>ollama-2' "$PAGE" | grep -o '[0-9]*' | head -n1)"
ollama ollama-2 rm "$OURS"
submit POST /models/team/embedder/v1 /models/team/embedder/v1/deploy --data-urlencode "servers[]=$id"
wait_for 60 "the transfer to finish" transfers_done
has ollama-2 "$OURS" || { sed 's/<[^>]*>//g' "$PAGE" | grep -v '^ *$' >&2; fail "the model did not arrive"; }
page /models/team/embedder/v1
[ "$(grep -c 'Has this version' "$PAGE")" = 2 ] || fail "the GUI does not see the version on both servers"

step "The set-up command does nothing twice"
setup() {
  "${COMPOSE[@]}" exec -T panel modelkeeper-entrypoint modelkeeper:server ollama-1 http://ollama-1:11434 \
    --key "$("${COMPOSE[@]}" exec -T ollama-1 cat /root/.ollama/id_ed25519.pub)" --push scripted
}
answer="$(setup)"
grep -q 'added the project scripted' <<<"$answer" || fail "expected a new project, got: $answer"
answer="$(setup)"
grep -q 'Nothing to do' <<<"$answer" || fail "expected no changes, got: $answer"

step "Store a model of a server in the registry from the GUI"
page /servers; id="$(grep -o '/servers/[0-9]*"><b>ollama-1' "$PAGE" | grep -o '[0-9]*' | head -n1)"
ollama ollama-1 cp "$CACHED" imported:v3
submit POST "/servers/$id" "/servers/$id/check"
submit POST "/servers/$id" "/servers/$id/import" --data-urlencode 'source=imported:v3' --data-urlencode 'project=team'
wait_for 60 "the transfer to finish" transfers_done
page /models/team/imported/v3

step "Give the cached model a name in a project, then delete the cached one"
submit POST "/models/library/$NAME/$TAG" "/models/library/$NAME/$TAG/copy" \
  --data-urlencode 'project=team' --data-urlencode 'model=kept' --data-urlencode 'tag=v1'
submit DELETE "/models/library/$NAME" "/models/library/$NAME"
submit POST / /cleanup
ollama ollama-1 pull registry:5000/team/kept:v1 --insecure
has ollama-1 'team/kept:v1' || fail "the kept model is gone"

step "Everything is still there after a restart"
"${COMPOSE[@]}" restart registry panel scheduler >/dev/null
wait_for 60 "the GUI" curl -fsS "$PANEL/up"
page /models
grep -q 'embedder' "$PAGE" || fail "the models are gone"
ollama ollama-2 rm "$OURS"
ollama ollama-2 pull "$OURS" --insecure
has ollama-2 "$OURS" || fail "pulling after a restart does not work"

printf '\nAll end-to-end checks passed.\n'
