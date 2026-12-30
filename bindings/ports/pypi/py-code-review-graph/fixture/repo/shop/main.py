"""Command line entry point."""

from shop.cart import Cart, checkout


def main():
    cart = Cart()
    cart.add_item("tea", 4)
    cart.add_item("cup", 6)
    print(checkout(cart, 10))


if __name__ == "__main__":
    main()
