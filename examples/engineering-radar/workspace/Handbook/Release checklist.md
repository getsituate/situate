# REL-002: Release checklist

## Staging

1. Place a test order. Confirm that checkout records zero retries.
2. Drop the response after the provider accepts a payment. Confirm one retry, one payment ID and one charge.
3. Attach the test results and build number to PAY-151.

## Rollout

Start with 5% of checkout traffic. Compare the retry rate with the previous build and check the payment ledger for duplicate charges before expanding the rollout.

## Rollback

If an order has two charges, stop the rollout and restore the previous checkout build. Give the on-call engineer both payment IDs for reconciliation.
