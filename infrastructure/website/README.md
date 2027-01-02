# Retired preview hosting

`https://reboot.getsituate.com` redirects permanently (301) to `https://getsituate.com`, preserving the path and query string. The [application Caddyfile](../production/blue-green/app/Caddyfile) owns the redirect; no preview container is needed.

Use the [website publication guide](../production/immutable/README.md#website-only-publication) for website updates, SSH configuration and recovery. Keep the [reboot CNAME](../production/README.md#dns-records) pointed at the apex. Do not restore preview storage, test feeds or proxy snippets from an old backup.

After edge recovery or website activation, verify the reboot HTTPS response is 301 with the expected production `Location`, including a path and query string. Check that the production home page and both `/releases/current/{download,update}.json` endpoints still respond successfully.
