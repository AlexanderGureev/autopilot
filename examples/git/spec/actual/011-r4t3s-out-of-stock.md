+++
format = 1
depends = []
ownerCriteria = []
+++

# 011-r4t3s. Out-of-stock product

## Defect

`store/stock.py` allows purchase when product stock is 0.

## Expected behaviour

- stock 0 -> purchase unavailable (`False`)
- stock 1 -> purchase available (`True`)

## Verification

Add a regression test in `tests/test_stock.py` and confirm `./bin/verify` passes.
