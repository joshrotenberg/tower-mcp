def get_context():
    """There is no ambient request context on this engine: a handler gets its
    context as a parameter. Outside a request FastMCP raises this as well."""
    raise RuntimeError("No active context found.")


__all__ = ["get_context"]
