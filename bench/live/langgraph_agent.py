"""LangChain's agent on LangGraph, as its quick start has it. With `BENCH_CACHE` it uses its middleware for the cache."""

import asyncio
import os

from langchain.agents import create_agent
from langchain_anthropic import ChatAnthropic
from langchain_anthropic.middleware import AnthropicPromptCachingMiddleware
from shop import find_orders, get_order, get_shipment, measure, model, system

agent = create_agent(
    ChatAnthropic(model=model, max_tokens=4000),
    [find_orders, get_order, get_shipment],
    system_prompt=system,
    middleware=[AnthropicPromptCachingMiddleware()] if os.environ.get("BENCH_CACHE") else [],
)


async def run(question):
    result = await agent.ainvoke({"messages": [("user", question)]})
    used = [0] * 5
    for message in result["messages"]:
        u = getattr(message, "usage_metadata", None)
        if u:
            d = u.get("input_token_details", {})
            read = d.get("cache_read", 0) or 0
            written = sum(v or 0 for k, v in d.items() if k != "cache_read")
            more = (1, u["input_tokens"] - read - written, written, read, u["output_tokens"])
            used = [a + b for a, b in zip(used, more)]
    return result["messages"][-1].text, used


asyncio.run(measure(run))
