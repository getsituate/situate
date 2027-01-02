# API-004: Payment API contract

## Create a payment

Send `POST /v1/payments` with an `Idempotency-Key` for the order. The amount is in cents. For a $24.50 order, send `{"amount":2450,"currency":"USD"}`.

## Retry after a timeout

Retry once with the same key and request body. If the first request succeeded, the API returns the original payment ID. A new key can create a second charge.

## Key conflict

If the body changes under the same key, the API returns `409 Conflict`. Check the order against the original request before submitting another payment.
