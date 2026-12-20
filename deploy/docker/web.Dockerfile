# ContractLens web UI image. Base images are pinned by digest (SD-12); Dependabot proposes updates.
FROM node:25-trixie-slim@sha256:aabbe39553d15ede8a97cc60c9e1a97034ff772afcf696ea42b94e7f5f2ec71b AS build
WORKDIR /web
RUN npm install -g pnpm@10.34.10 --no-audit --no-fund
COPY web/package.json web/pnpm-lock.yaml ./
RUN pnpm install --frozen-lockfile
COPY web ./
ENV NEXT_TELEMETRY_DISABLED=1
# The API proxy target is compiled into routes-manifest.json. The image keeps it as a template, and
# web-start.mjs writes the manifest for CONTRACTLENS_API_URL at container start (/tmp is writable in
# the read-only Compose and Helm deployments).
RUN pnpm build \
 && mv .next/standalone/.next/routes-manifest.json .next/standalone/routes-manifest.template.json \
 && ln -s /tmp/contractlens-routes-manifest.json .next/standalone/.next/routes-manifest.json

# Only the node binary is copied, so npm, corepack and yarn (and their advisories) are not in the image.
FROM debian:trixie-slim@sha256:353279db7fe205451ab3aaf24621c31ce51c344b72fc8a1e9e8003dc03833747
WORKDIR /app
ENV NODE_ENV=production NEXT_TELEMETRY_DISABLED=1 HOSTNAME=0.0.0.0 PORT=3000
COPY --from=build /usr/local/bin/node /usr/local/bin/node
COPY --from=build /usr/local/LICENSE /usr/share/doc/node/LICENSE
COPY --from=build /web/.next/standalone ./
COPY --from=build /web/.next/static ./.next/static
COPY deploy/docker/web-start.mjs ./
# Numeric, so that Kubernetes can check runAsNonRoot.
USER 1000
EXPOSE 3000
CMD ["node", "web-start.mjs"]
