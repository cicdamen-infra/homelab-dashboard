# A username and password on top of the tailnet

The dashboard asks for one username and password (HTTP Basic auth) on every page and the JSON API. The v1 spec (#3) had no login and left access control to the tailnet alone. The owner chose to add one, so that reaching the tailnet is no longer enough to read the homelab's state. Basic auth was chosen over a login page and sessions because browsers and iPhones remember it, so a glance stays quick, and because it needs no state in the dashboard. It is safe only over HTTPS, which the Ingress already gives.

The credentials come from `HD_USERNAME` and `HD_PASSWORD`, fed from a Kubernetes Secret, and are never in either repo. `/health` stays open, because Kubernetes' probes carry no credentials and it reveals nothing but whether collection runs.

## Consequences

The dashboard has no user accounts, logout or rate limiting: one shared login, behind the tailnet, is the whole model. Without the two variables it runs with no login (and says so at startup), as it did before; setting only one is an error, so a half-configured Secret can't silently leave it open.
