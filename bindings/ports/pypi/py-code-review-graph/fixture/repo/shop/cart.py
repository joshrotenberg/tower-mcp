"""Shopping cart."""

from shop.pricing import add, apply_tax, discount


class Cart:
    def __init__(self):
        self.items = []

    def add_item(self, name, price):
        self.items.append((name, price))

    def subtotal(self):
        total = 0
        for _, price in self.items:
            total = add(total, price)
        return total

    def total(self, percent=0):
        return apply_tax(discount(self.subtotal(), percent))


def checkout(cart, percent=0):
    amount = cart.total(percent)
    return {"amount": amount, "items": len(cart.items)}
