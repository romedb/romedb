---
name: setup-romedb
description: Add RomeDB to a project. Picks the client for where the code runs, opens the database, writes the first migration and checks that a query works.
disable-model-invocation: true
---

# Set up RomeDB

Add RomeDB to the project of the user. Follow the `romedb-best-practices` skill too, if it is installed.

## 1. Look at the project

Find out, without asking, what the files can tell you:

- The runtime: `wrangler.jsonc` or `wrangler.toml` (Workers), `vercel.json` or Next.js, a server with a `Dockerfile` or `fly.toml`, Python.
- The package manager, from the lockfile. TypeScript or JavaScript. ES modules or CommonJS.
- Where the project keeps its server code and its migrations, and whether it uses a database already. If it does, ask whether RomeDB replaces it. For SQLite, use the `migrate-from-sqlite` skill.

## 2. Choose

| Project | Install | Database |
| --- | --- | --- |
| Workers, Vercel or another place without a lasting disk | `@romedb/client` | RomeDB Cloud, and `romedb serve` in development |
| A computer or server with a disk, with Node.js 22 or later, on Linux, macOS (Apple silicon) or Windows x64 | `@romedb/node` | A file |
| Alpine Linux, or a Mac with an Intel processor | `@romedb/client` | A database that runs elsewhere |

If two fit, ask the user one question: a file on the server, or a database in Cloud? RomeDB Cloud is a test release and accounts are by invitation, so say that before they choose it. Never install `@romedb/node` in a Worker.

## 3. Write one module that opens the database

Put it where the project keeps server code. The rest of the app imports it.

Embedded:

```js
import { existsSync } from 'node:fs';
import { openEmbedded } from '@romedb/node/embedded-client';

const path = process.env.ROMEDB_PATH ?? 'data/app.romedb';
export const db = await openEmbedded({ path, create: !existsSync(path) });
```

The folder must exist. Close the database when the server stops. Add `*.romedb`, `*.romedb-*`, `*.db-log` and `*.romedb.token` to `.gitignore`. In Next.js, add `serverExternalPackages: ['@romedb/node']`.

Over HTTP:

```js
import { connect } from '@romedb/client';

export const openDatabase = env => connect({ url: env.ROMEDB_URL, token: env.ROMEDB_TOKEN });
```

In a Worker, call it in `fetch`. In Next.js, start the file with `import 'server-only'` and read `process.env`.

Do not ask for the token in the chat and do not write it in a file that git tracks. Tell the user where to put it: `npx wrangler secret put ROMEDB_TOKEN`, `vercel env add ROMEDB_TOKEN`, or a local `.dev.vars` or `.env.local` that git ignores.

For development over HTTP, with the [`romedb` command](https://romedb.com/docs/installation) installed:

```sh
romedb serve dev.romedb --create
```

The URL is `http://127.0.0.1:4321/v1/database`. The token is in `dev.romedb.token`. Leave `--create` out the next time.

## 4. Write the first migration

Ask what the app stores, if the code does not show it. Make one file, `migrations/001_<name>.sql`, with only what the app needs now:

```romeql
CREATE TABLE people;
DEFINE FIELD email ON people TYPE string REQUIRED;
CREATE UNIQUE INDEX people_email ON people(email);

CREATE TABLE posts;
DEFINE FIELD title ON posts TYPE string REQUIRED;
DEFINE FIELD author ON posts TYPE record<people>;
CREATE INDEX posts_author ON posts(author);
```

`CREATE TABLE people;` without columns makes a collection of documents. Apply it to a file with `romedb --migrate ./migrations data/app.romedb`, while no other program has the file open. Over HTTP, send the statements with `writeAtomic`.

## 5. Check it

Write a small script that inserts one record, reads it back and deletes it, with parameters. Run it. If you cannot run it, because there is no token or no engine for the system, say so and give the user the command.

## 6. Report

Say which client you chose and why, which files you added, what the user must still do (a token, a secret), and whether the check ran.
