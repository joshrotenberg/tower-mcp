def get_logger(name):
    import logging
    return logging.getLogger(f"fastmcp.{name}")
