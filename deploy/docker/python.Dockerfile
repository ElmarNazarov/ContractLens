# Shared image for the MCP server and the AI worker (selected with --build-arg PKG).
FROM python:3.13-slim
ARG PKG
COPY ${PKG} /pkg
RUN pip install --no-cache-dir /pkg && useradd --system --uid 10002 app
USER 10002
