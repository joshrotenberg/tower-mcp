from shop.pricing import add, apply_tax, discount


def test_add():
    assert add(1, 2) == 3


def test_apply_tax():
    assert apply_tax(10) == 12


def test_discount():
    assert discount(100, 10) == 90
