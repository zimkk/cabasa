"""A server made with the official Python SDK, for tests/sdk.rs. Works with versions 1 and 2 of it."""

import sys

try:
    from mcp.server import MCPServer as Server
except ImportError:
    from mcp.server.fastmcp import FastMCP as Server

# Port 0 means standard input and output.
port = int(sys.argv[1])
try:
    server = Server("test", port=port)
    options = {}
except TypeError:
    server = Server("test")
    options = {"port": port}


@server.tool()
def add(a: int, b: int) -> int:
    """Adds two numbers."""
    return a + b


@server.tool()
def fail(why: str) -> str:
    """Fails."""
    raise ValueError(why)


@server.tool()
def greet(name: str) -> str:
    """Greets."""
    return f"Grüezi {name}"


if port:
    server.run(transport="streamable-http", **options)
else:
    server.run(transport="stdio")
