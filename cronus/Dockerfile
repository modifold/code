FROM oven/bun:1.4.5-alpine

WORKDIR /app

ENV NODE_ENV=production

COPY package.json bun.lock ./
RUN bun install --frozen-lockfile --production

COPY . .

RUN apk add --no-cache unzip && mkdir -p /app/tmp/downloads /app/tmp/queue /app/tmp/uploads

EXPOSE 4000

CMD ["bun", "index.js"]