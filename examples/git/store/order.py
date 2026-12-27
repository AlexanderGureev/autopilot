"""Order summary combining stock, shipping and buyer help."""
from pathlib import Path
import re

from store.shipping import shipping_cost
from store.stock import can_purchase

HELP_PATH = Path(__file__).resolve().parent.parent / "help.txt"


def support_email(help_path: Path = HELP_PATH) -> str:
    text = help_path.read_text(encoding="utf-8")
    match = re.search(r"^Support:\s*(\S+@\S+)\s*$", text, re.MULTILINE)
    if not match:
        raise ValueError("Missing Support address in help.txt")
    return match.group(1)


def quote_order(item: str, subtotal_cents: int, stock: int, help_path: Path = HELP_PATH) -> dict:
    available = can_purchase(stock)
    shipping = shipping_cost(subtotal_cents) if available else None
    total = subtotal_cents + shipping if shipping is not None else None
    return {
        "item": item,
        "available": available,
        "subtotal_cents": subtotal_cents,
        "shipping_cents": shipping,
        "total_cents": total,
        "support": support_email(help_path),
    }
