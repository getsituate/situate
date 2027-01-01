# ADR-017: Sign-in migration

## Decision

Keep the old sign-in endpoint available through September 30.

## Compatibility

New clients use `POST /v2/session`. Older mobile apps still call `POST /v1/sign-in`. Removing that route would lock people out the next time their session expires.

## Before removal

Review traffic to the old route by app version with the mobile team. Record the findings and the removal decision in AUTH-87.
