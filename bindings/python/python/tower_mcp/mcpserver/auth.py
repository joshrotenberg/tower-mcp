"""`mcp.server.auth.provider` of the official SDK, as far as servers import from it."""


class AccessToken:
    """A verified bearer token: what a token verifier returns."""

    def __init__(self, token, client_id, scopes=(), expires_at=None, resource=None, **claims):
        self.token, self.client_id, self.scopes = token, client_id, list(scopes)
        self.expires_at, self.resource = expires_at, resource
        self.__dict__.update(claims)


__all__ = ["AccessToken"]
