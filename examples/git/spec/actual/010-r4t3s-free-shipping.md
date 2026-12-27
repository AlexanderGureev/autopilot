+++
format = 1
depends = []
ownerCriteria = []
+++

# 010-r4t3s. Free shipping from 50 USD

## Defect

`store/shipping.py` charges 500 cents when the subtotal is exactly 5000 cents (50.00 USD).

## Expected behaviour

- 4999 cents -> shipping 500 cents
- 5000 cents -> shipping 0 cents
- 5001 cents -> shipping 0 cents

## Verification

Add a regression test in `tests/test_shipping.py` and confirm `./bin/verify` passes.
