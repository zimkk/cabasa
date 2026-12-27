"""The shop of agent.rs, for the agents in Python."""

import asyncio
import os
import sys
import time

name, model, runs = sys.argv[1], sys.argv[2], int(sys.argv[3])
system = name + " " + open(os.environ["BENCH_MANUAL"]).read()


def number(text):
    return int("".join(c for c in text if c.isdigit()) or 0)


async def find_orders(customer: str) -> str:
    """Gives the ids of a customer's orders."""
    await asyncio.sleep(0.3)
    c = number(customer)
    return f"O{c * 10 + 1}, O{c * 10 + 2}, O{c * 10 + 3}"


async def get_order(order: str) -> str:
    """Gives one order, with its price and its shipment's id."""
    await asyncio.sleep(0.3)
    o = number(order)
    return f"order O{o}: 1 kettle, {20 + o * 7 % 50} dollars, shipment S{o}"


async def get_shipment(shipment: str) -> str:
    """Says where a shipment is."""
    await asyncio.sleep(0.3)
    return f"shipment {shipment}: arrives in {1 + number(shipment) % 5} days"


async def measure(run):
    """`run` takes a question, and gives the text and (requests, new input, written, read, output)."""
    for i in range(runs):
        customer = 11 + i
        total = sum(20 + (customer * 10 + n) * 7 % 50 for n in (1, 2, 3))
        begun = time.perf_counter()
        text, used = await run(
            f"Customer C{customer} asks: when does each of my orders arrive, and what do they cost together? "
            "Look everything up."
        )
        print(time.perf_counter() - begun, int(str(total) in text), *used, flush=True)
