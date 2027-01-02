# syntax=docker/dockerfile:1
# Build context: repository root (pnpm workspace). Node 24 runs the TypeScript directly
# (type stripping), so there is no build step.
FROM node:24.21.0-alpine
WORKDIR /repo
RUN corepack enable
COPY package.json pnpm-lock.yaml pnpm-workspace.yaml ./
COPY packages/config/package.json packages/config/
COPY apps/mocks/package.json apps/mocks/
RUN pnpm install --frozen-lockfile --prod --filter @platform/mocks
COPY apps/mocks/src apps/mocks/src
# Demo merchant feeds + product photos (WP13a URL import).
COPY fixtures/feeds/heureka-demo.xml fixtures/feeds/google-demo.xml fixtures/feeds/
COPY fixtures/images/demo fixtures/images/demo
COPY fixtures/store fixtures/store
COPY fixtures/woocommerce/rest.json fixtures/woocommerce/
COPY fixtures/search-console/test-key.pub.pem fixtures/search-console/
COPY fixtures/github/test-key.pub.pem fixtures/github/
COPY fixtures/shopify/schema.graphql fixtures/shopify/
ENV NODE_ENV=production PORT=4010
USER node
EXPOSE 4010
CMD ["node", "apps/mocks/src/server.ts"]
