def is_free_shipping(subtotal_cents: int) -> bool:
    """Return whether the order meets the 5,000-cent free shipping minimum."""
    return subtotal_cents > 5_000
