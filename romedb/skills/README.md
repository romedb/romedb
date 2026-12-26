# RomeDB skills

Agent skills for [RomeDB](https://romedb.com). They teach Claude Code, Cursor, Codex and other coding agents to write correct RomeQL and to use the RomeDB clients well.

Tested with RomeDB 0.2.42.

## Install

```sh
npx skills add romedb/skills
```

Start a new session of your agent afterwards. To install one skill, add its name:

```sh
npx skills add romedb/skills --skill romedb-best-practices
```

## Skills

| Skill | What it does | When it runs |
| --- | --- | --- |
| [`romedb-best-practices`](./romedb-best-practices/SKILL.md) | Teaches RomeQL, record IDs, parameters, value types, transactions and errors | By itself, when the agent works with RomeDB |
| [`setup-romedb`](./setup-romedb/SKILL.md) | Adds RomeDB to a project: picks the client, opens the database, writes the first migration | When you ask for it |
| [`add-search`](./add-search/SKILL.md) | Adds full-text, vector or map search to a collection, with the index and the query | When you ask for it |
| [`migrate-from-sqlite`](./migrate-from-sqlite/SKILL.md) | Checks and imports a SQLite database, then changes the code that used it | When you ask for it |

In Claude Code, start the last three by name:

```text
/setup-romedb
/add-search posts by title and body
/migrate-from-sqlite app.sqlite
```

In another agent, write "use the setup-romedb skill".

## What is in them

Instructions and examples only. The skills run no scripts and ask for no keys. A skill is text that your agent follows, so read it before you install it.

## Changes

The source is in [`romedb/skills`](https://github.com/romedb/romedb/tree/main/romedb/skills) of the RomeDB repository, where each RomeQL example runs on the engine. Send issues and pull requests there. This repository is a copy.

MIT license.
