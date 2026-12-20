FROM node:22-trixie-slim AS build
WORKDIR /web
RUN npm install -g pnpm@10.34.10 --no-audit --no-fund
COPY web/package.json web/pnpm-lock.yaml ./
RUN pnpm install --frozen-lockfile
COPY web ./
ENV NEXT_TELEMETRY_DISABLED=1
RUN pnpm build

FROM node:22-trixie-slim
WORKDIR /app
ENV NODE_ENV=production NEXT_TELEMETRY_DISABLED=1 HOSTNAME=0.0.0.0 PORT=3000
COPY --from=build /web/.next/standalone ./
COPY --from=build /web/.next/static ./.next/static
USER node
EXPOSE 3000
CMD ["node", "server.js"]
