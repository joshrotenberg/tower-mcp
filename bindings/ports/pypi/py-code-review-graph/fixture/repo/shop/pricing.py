"""Price arithmetic."""

TAX_RATE = 0.2


def add(a, b):
    return a + b


def apply_tax(amount):
    return add(amount, amount * TAX_RATE)


def discount(amount, percent):
    if percent < 0 or percent > 100:
        raise ValueError("percent out of range")
    return amount - amount * percent / 100
