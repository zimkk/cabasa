"""The same loop by hand on Anthropic's Python SDK, with no framework. Takes what langgraph_agent.py takes."""

import asyncio
import sys
import time

from anthropic import AsyncAnthropic

url, turns, runs = sys.argv[1], int(sys.argv[2]), int(sys.argv[3])
client = AsyncAnthropic(api_key="key", base_url=url)
number = {"type": "integer"}
tools = [
    {
        "name": "add",
        "description": "Adds two numbers.",
        "input_schema": {"type": "object", "properties": {"a": number, "b": number}, "required": ["a", "b"]},
    }
]


async def run(_):
    messages = [{"role": "user", "content": "Go"}]
    while True:
        async with client.messages.stream(
            model=f"loop-{turns}", max_tokens=1024, system="Add.", tools=tools, messages=messages
        ) as stream:
            reply = await stream.get_final_message()
        messages.append({"role": "assistant", "content": [block.model_dump(exclude_none=True) for block in reply.content]})
        if reply.stop_reason != "tool_use":
            assert reply.content[0].text == "done"
            assert len(messages) == 2 * turns + 2
            return
        results = []
        for block in reply.content:
            total = str(block.input["a"] + block.input["b"])
            results.append({"type": "tool_result", "tool_use_id": block.id, "content": total})
        messages.append({"role": "user", "content": results})


async def main():
    await asyncio.gather(*[run(i) for i in range(runs)])


begun = time.perf_counter()
asyncio.run(main())
print(time.perf_counter() - begun)
