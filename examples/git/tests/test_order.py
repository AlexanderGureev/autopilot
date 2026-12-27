import unittest

from store.order import quote_order, support_email


class OrderTest(unittest.TestCase):
    def test_regular_in_stock_order(self):
        quote = quote_order("Desk lamp", 2000, 5)
        self.assertTrue(quote["available"])
        self.assertEqual(quote["shipping_cents"], 500)
        self.assertEqual(quote["total_cents"], 2500)

    def test_help_support_address(self):
        address = support_email()
        self.assertRegex(address, r"^help(?:-old)?@example\.invalid$")
        quote = quote_order("Desk lamp", 2000, 5)
        self.assertEqual(quote["support"], address)
