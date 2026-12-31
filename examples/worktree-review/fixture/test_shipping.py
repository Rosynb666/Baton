from shipping import is_free_shipping


def main():
    cases = (
        (4_999, False, "An order of $49.99 should pay for shipping"),
        (5_000, True, "An order of exactly $50.00 should ship free"),
        (5_001, True, "An order of $50.01 should ship free"),
    )
    passed = 0
    for subtotal_cents, expected, message in cases:
        if is_free_shipping(subtotal_cents) == expected:
            passed += 1
        else:
            print(f"FAIL: {message}")
    print(f"{passed}/{len(cases)} tests passed")
    return 0 if passed == len(cases) else 1


if __name__ == "__main__":
    raise SystemExit(main())
