"""HTTPS test client with real hostname SNI and isolated loopback transport."""
import http.client
import socket
import ssl


class LoopbackHTTPSConnection(http.client.HTTPSConnection):
    def __init__(self, host, port, **kwargs):
        # Self-signed fixture certificates; preserve SNI without using DNS.
        super().__init__(host, port, context=ssl._create_unverified_context(), **kwargs)
        self._create_connection = self._connect_loopback

    @staticmethod
    def _connect_loopback(address, timeout, source_address):
        return socket.create_connection(
            ("127.0.0.1", address[1]), timeout, source_address
        )
