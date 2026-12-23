"""`langgraph_agent.py <url> <turns> <runs at once> [memory]`, for bench/run.py. The last one keeps checkpoints."""

import asyncio
import sys
import time

from langchain_anthropic import ChatAnthropic
from langchain_core.tools import tool
from langgraph.checkpoint.memory import InMemorySaver
from langgraph.prebuilt import create_react_agent


@tool
def add(a: int, b: int) -> str:
    """Adds two numbers."""
    return str(a + b)


url, turns, runs = sys.argv[1], int(sys.argv[2]), int(sys.argv[3])
model = ChatAnthropic(model=f"loop-{turns}", api_key="key", base_url=url, max_tokens=1024, streaming=True)
saver = InMemorySaver() if len(sys.argv) > 4 else None
agent = create_react_agent(model, [add], prompt="Add.", checkpointer=saver)


async def run(i):
    config = {"recursion_limit": 10 * turns + 10, "configurable": {"thread_id": str(i)}}
    result = await agent.ainvoke({"messages": [("user", "Go")]}, config)
    assert result["messages"][-1].text == "done", result["messages"][-1]
    assert len(result["messages"]) == 2 * turns + 2


async def main():
    await asyncio.gather(*[run(i) for i in range(runs)])


begun = time.perf_counter()
asyncio.run(main())
print(time.perf_counter() - begun)
