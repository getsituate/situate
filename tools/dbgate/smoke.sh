#!/usr/bin/env bash
# Run from the repository root with Docker and the client's Playwright Chromium installed.
set -euo pipefail

tmp=$(mktemp -d "${TMPDIR:-/tmp}/situate-sync-XXXXXXXX")
project="situate-dbgate-test-$$"
backend='' viewer=''
cleanup() {
  for pid in "$viewer" "$backend"; do
    if [[ -n "$pid" ]]; then
      kill -TERM "$pid" 2>/dev/null || true
      wait "$pid" || true
    fi
  done
  rm -rf -- "$tmp"
}
trap cleanup EXIT

env -i HOME="$HOME" PATH="$PATH" SITUATE_DEV_DBGATE_TARGET="$tmp/postgres" \
  bash services/backend/local-stack.sh --disposable --project "$project" --ready-file "$tmp/ready" &
backend=$!
for ((i=0; i<600; i++)); do
  [[ ! -f "$tmp/ready" ]] || break
  kill -0 "$backend"
  sleep 1
done
[[ -f "$tmp/ready" ]]
{
  read -r endpoint
  read -r postgres
} < "$tmp/postgres"
docker_local() { docker --host "$endpoint" "$@"; }
[[ -z "$(docker_local port "$postgres")" ]]

open_viewer() {
  : > "$tmp/output"
  env -i HOME="$HOME" PATH="$PATH" python3 tools/dbgate/launch.py < "$tmp/postgres" > "$tmp/output" &
  viewer=$!
  for ((i=0; i<600; i++)); do
    if grep -q '^DbGate: ' "$tmp/output"; then return; fi
    kill -0 "$viewer"
    sleep 0.25
  done
  return 1
}
open_viewer
url=$(awk '/^DbGate: / {print $2}' "$tmp/output")
[[ "$url" =~ ^http://127\.0\.0\.1:[0-9]+/$ ]]
(
  cd client
  node - "$url" <<'JS'
const assert = require('node:assert/strict');
const { chromium } = require('playwright');
(async () => {
  const browser = await chromium.launch();
  try {
    const page = await browser.newPage();
    page.setDefaultTimeout(8000);
    const text = value => page.getByText(value, { exact: true }).first();
    const url = process.argv[2];
    await page.route('**/*', route => route.request().url().startsWith(url) ? route.continue() : route.abort());
    const model = page.waitForResponse(async response => {
      if (!response.url().includes('database-connections')) return false;
      return (await response.json().catch(() => null))?.tables?.some(t => t.pureName === 'sessions');
    });
    await page.goto(url);
    const { tables } = await (await model).json();
    const sessions = tables.find(t => t.pureName === 'sessions');
    const devices = sessions.foreignKeys.find(k => k.refTableName === 'devices');
    assert.deepEqual(devices.columns.map(c => [c.columnName, c.refColumnName]),
      [['account_id', 'account_id'], ['device_id', 'id']]);
    await page.getByText('public.store_format').first().dblclick();
    await page.getByText('fingerprint bytea').first().waitFor();
    await page.locator('[title="Add New"]').click();
    await text('ER Diagram').click();
    await text('Add all tables').click();
    await text('sessions').waitFor();
    await text('workspaces').waitFor();
    await page.locator('[title="Add New"]').click();
    await text('Query').click();
    await page.locator('.ace_text-input').waitFor({ state: 'attached' });
    await page.keyboard.type("SELECT 'dbgate-test' AS result FROM public.store_format");
    await page.keyboard.press('F5');
    await text('dbgate-test').waitFor();
    console.log(`DbGate opened ${tables.length} tables and ran a query.`);
  } finally {
    await browser.close();
  }
})();
JS
)
kill -TERM "$viewer"
wait "$viewer"
viewer=''
docker_local exec "$postgres" pg_isready -q -U situate
open_viewer
kill -TERM "$backend"
wait "$backend"
backend=''
wait "$viewer"
viewer=''
[[ -z "$(docker_local ps -aq --filter "label=com.docker.compose.project=$project")" ]]
