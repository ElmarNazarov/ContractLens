# CI gate image for deploy/ci/gitlab-ci.yml: the contractlens CLI and pinned Z3 from the server
# image, plus git (the gate fetches the default branch to diff schemas). Build the server image
# first, e.g. `docker build -f deploy/docker/server.Dockerfile -t contractlens/server .`, then
# `docker build -f deploy/docker/ci.Dockerfile -t contractlens/ci .`.
ARG SERVER_IMAGE=contractlens/server
FROM ${SERVER_IMAGE}
USER root
RUN apt-get update && apt-get install -y --no-install-recommends git && rm -rf /var/lib/apt/lists/*
USER 10001
ENTRYPOINT []
CMD ["contractlens", "--version"]
