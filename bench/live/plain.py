"""A loop by hand on Anthropic's Python SDK. It runs a turn's tools side by side."""

import asyncio

from anthropic import AsyncAnthropic
from shop import find_orders, get_order, get_shipment, measure, model, system

client = AsyncAnthropic()
functions = {"find_orders": find_orders, "get_order": get_order, "get_shipment": get_shipment}
tools = [
    {
        "name": name,
        "description": function.__doc__,
        "input_schema": {"type": "object", "properties": {field: {"type": "string"}}, "required": [field]},
    }
    for (name, function), field in zip(functions.items(), ["customer", "order", "shipment"])
]


async def answer(call):
    try:
        content, is_error = await functions[call.name](**call.input), False
    except TypeError as error:
        # A model does get a field's name wrong now and then.
        content, is_error = str(error), True
    return {"type": "tool_result", "tool_use_id": call.id, "content": content, "is_error": is_error}


async def run(question):
    messages = [{"role": "user", "content": question}]
    used = [0] * 5
    while True:
        async with client.messages.stream(
            model=model, max_tokens=4000, system=system, tools=tools, messages=messages
        ) as stream:
            reply = await stream.get_final_message()
        u = reply.usage
        more = (1, u.input_tokens, u.cache_creation_input_tokens or 0, u.cache_read_input_tokens or 0, u.output_tokens)
        used = [a + b for a, b in zip(used, more)]
        messages.append({"role": "assistant", "content": reply.content})
        if reply.stop_reason != "tool_use":
            return "".join(b.text for b in reply.content if b.type == "text"), used
        calls = [b for b in reply.content if b.type == "tool_use"]
        blocks = await asyncio.gather(*[answer(c) for c in calls])
        messages.append({"role": "user", "content": blocks})


asyncio.run(measure(run))
