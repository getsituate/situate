FROM node:24.21.0-bookworm-slim@sha256:0e0ff40c39bc087845bfb27465a0df4ea419520094bc35842ff83dd8cbe6f9b6 AS build
WORKDIR /app
# ChartDB v1.21.0 (AGPL-3.0). Keep the importer and its PostgreSQL query together.
ADD --checksum=sha256:916992dae0da62f083f7970cf893d196317a3027b5b82b56593298fe9e14a0ad https://codeload.github.com/chartdb/chartdb/tar.gz/ee95448d154cfdcf65264c45745f440c0480ef84 /chartdb.tar.gz
RUN tar xzf /chartdb.tar.gz --strip-components=1 && npm ci --no-audit --no-fund
RUN ./node_modules/.bin/esbuild src/lib/data/import-metadata/scripts/postgres-script.ts --bundle --alias:@=./src --loader:.png=empty --platform=node --outfile=query.cjs && \
    node -e 'console.log(require("./query.cjs").getPostgresQuery())' > /schema.sql
COPY snapshot.tsx src/snapshot.tsx
RUN sed -i "s/\['', 'diagrams/['diagrams/; /const routes: RouteObject\[\] = \[/a\    { path: '/', lazy: () => import('./snapshot') }," src/router.tsx && \
    VITE_DISABLE_ANALYTICS=true VITE_HIDE_CHARTDB_CLOUD=true ./node_modules/.bin/vite build

FROM scratch
COPY --from=build /schema.sql /
COPY --from=build /app/dist /web
COPY --from=build /app/LICENSE /web/ChartDB-LICENSE.txt
