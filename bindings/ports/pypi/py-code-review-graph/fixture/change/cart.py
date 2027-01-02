"""Shopping cart."""

from shop.pricing import add, apply_tax, discount


class Cart:
    def __init__(self):
        self.items = []

    def add_item(self, name, price):
        if price < 0:
            raise ValueError("negative price")
        self.items.append((name, price))

    def remove_item(self, name):
        self.items = [item for item in self.items if item[0] != name]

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
