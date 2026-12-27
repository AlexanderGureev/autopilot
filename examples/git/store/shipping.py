"""Shipping fee calculation in cents."""

FREE_SHIPPING_CENTS = 5000
STANDARD_SHIPPING_CENTS = 500


def shipping_cost(subtotal_cents: int) -> int:
    if subtotal_cents > FREE_SHIPPING_CENTS:
        return 0
    return STANDARD_SHIPPING_CENTS
