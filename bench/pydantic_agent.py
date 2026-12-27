"""Pydantic AI. Takes what langgraph_agent.py takes."""

import asyncio
import sys
import time

from pydantic_ai import Agent, UsageLimits
from pydantic_ai.models.anthropic import AnthropicModel
from pydantic_ai.providers.anthropic import AnthropicProvider


async def main():
    url, turns, runs = sys.argv[1], int(sys.argv[2]), int(sys.argv[3])

    def add(a: int, b: int) -> str:
        """Adds two numbers."""
        return str(a + b)

    model = AnthropicModel(f"loop-{turns}", provider=AnthropicProvider(api_key="key", base_url=url))
    agent = Agent(model, instructions="Add.", tools=[add], model_settings={"max_tokens": 1024})

    async def run():
        limits = UsageLimits(request_limit=turns + 10)
        async with agent.run_stream("Go", usage_limits=limits) as result:
            assert await result.get_output() == "done"

    begun = time.perf_counter()
    await asyncio.gather(*[run() for _ in range(runs)])
    print(time.perf_counter() - begun)


asyncio.run(main())
