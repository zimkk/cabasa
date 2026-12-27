"""Pydantic AI, as its quick start has it. With `BENCH_CACHE` it uses its settings for the cache."""

import asyncio
import os

from pydantic_ai import Agent
from shop import find_orders, get_order, get_shipment, measure, model, system

cache = {"anthropic_cache_instructions": True, "anthropic_cache_messages": True} if os.environ.get("BENCH_CACHE") else {}
agent = Agent(
    f"anthropic:{model}",
    instructions=system,
    tools=[find_orders, get_order, get_shipment],
    model_settings={"max_tokens": 4000, **cache},
)


async def run(question):
    result = await agent.run(question)
    u = result.usage() if callable(result.usage) else result.usage
    new = u.input_tokens - u.cache_read_tokens - u.cache_write_tokens
    return result.output, (u.requests, new, u.cache_write_tokens, u.cache_read_tokens, u.output_tokens)


asyncio.run(measure(run))
