# syntax=docker/dockerfile:1
FROM node:24.21.0-alpine AS build
WORKDIR /repo
RUN corepack enable
COPY package.json pnpm-lock.yaml pnpm-workspace.yaml openapi.json openapi.storefront.json ./
COPY packages/config/package.json packages/config/
COPY apps/docs/package.json apps/docs/
RUN pnpm install --frozen-lockfile --filter "@platform/docs..."
COPY packages/config packages/config
COPY --parents \
  crates/commerce/src/api_keys.rs \
  crates/commerce/src/apps/installs.rs \
  crates/commerce/src/apps/mod.rs \
  crates/commerce/src/webhooks.rs \
  crates/commerce/src/idempotency.rs \
  crates/commerce/src/media/encode.rs \
  crates/commerce/src/pickup_points.rs \
  crates/commerce/src/recommendations/collections.rs \
  crates/commerce/src/themes/archive.rs \
  crates/commerce/src/themes/revisions.rs \
  crates/api/src/auth.rs \
  crates/api/src/admin.rs \
  crates/api/src/rate_limit.rs \
  crates/api/src/lib.rs \
  crates/platform/src/error.rs \
  migrations \
  examples/app-order-notes/server.mjs \
  crates/commerce/src/components/settings.rs \
  crates/commerce/src/home/sections.rs \
  crates/commerce/src/themes/code.rs \
  crates/commerce/src/themes/files.rs \
  packages/theme-kit/src \
  apps/theme-builder/src \
  themes/conversion/tsconfig.json \
  ./
COPY apps/docs apps/docs
ARG DOCS_ORIGIN
RUN pnpm --filter @platform/docs build

FROM caddy:2.11.4-alpine
COPY apps/docs/Caddyfile /etc/caddy/Caddyfile
COPY --from=build /repo/apps/docs/dist /srv
EXPOSE 80
