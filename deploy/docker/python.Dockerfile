# Shared image for the MCP server and the AI worker: --build-arg PKG=integrations/mcp or
# PKG=services/ai-worker. Dependencies come from uv.lock with their hashes.
FROM python:3.15-slim@sha256:0f67aa500f18586fe4e9bb124c4431661e28e5254fddab76027fc8b8fc751b8a AS build
ARG PKG
RUN pip install --no-cache-dir uv==0.14.0
WORKDIR /src
COPY pyproject.toml uv.lock ./
COPY integrations integrations
COPY services services
COPY sdk/python sdk/python
COPY verifier/solver-supervisor verifier/solver-supervisor
COPY scripts/release/build-constraints.txt /build-constraints.txt
ENV UV_PROJECT_ENVIRONMENT=/opt/venv UV_PYTHON_DOWNLOADS=never UV_LINK_MODE=copy UV_COMPILE_BYTECODE=1 \
    UV_BUILD_CONSTRAINT=/build-constraints.txt
RUN cd "${PKG:?set --build-arg PKG}" && uv sync --frozen --no-default-groups --no-editable --no-cache

FROM python:3.15-slim@sha256:0f67aa500f18586fe4e9bb124c4431661e28e5254fddab76027fc8b8fc751b8a
# Nothing installs packages at run time: drop pip and its bundled copy.
RUN rm -rf /usr/local/lib/python3.13/site-packages/pip* /usr/local/lib/python3.13/ensurepip /usr/local/bin/pip* \
 && useradd --system --uid 10002 app
COPY --from=build /opt/venv /opt/venv
ENV PATH=/opt/venv/bin:$PATH
USER 10002
