# docs-site/AGENTS.md

The docs website (Mintlify; `docs.json` is its config, each `.mdx` file is a page). Read the root `AGENTS.md` first.

- The site repeats the user facts of `docs/guide/`, `crates/server/docs/reference.md`, the package READMEs and `skills/magpie/`. A change of a command, flag, route, answer or number in one of them changes the same fact in the others in the same commit. Never add a fact here that no source in the repo has.
- Check before a commit, from this folder: `npx -y mint@4.3.137 validate && npx -y mint@4.3.137 broken-links --check-anchors`, then `vale sync && vale .` (0 errors and 0 warnings; Vale with the AiTells package flags the habits of AI-written prose; product words go in `.vale/styles/config/vocabularies/Magpie/accept.txt`).
- Mintlify makes `/llms.txt`, `/llms-full.txt`, the docs MCP server at `/mcp` and a `.md` copy of every page by itself. `/skill.md` serves the checked skill in `docs-site/.mintlify/skills/magpie/` (the real files; Mintlify does not follow a link out of `docs-site/`), not one that Mintlify writes by itself. The repo root `skills` is a link to that folder, for `npx skills add magpiedb/magpie`; where links do not work (Windows), the CLI still finds the skill by its deep search. `markdown.instructions` in `docs.json` is the text every AI tool gets with each page: keep it true.
- The setup pages are also in the program: a change of an install line, a setting or code of a setup (`agent-setup.mdx`, `crates/server/docs/reference.md`, `docs/guide/opentelemetry.md`) changes the same text in `crates/server/src/setup.rs`. Run `cargo test --release -p magpie-server --lib setup::` before the commit: a docs-only change once turned `main` red (2026-12-13).
- How to write a page (page types, length limits, components): `STYLE.md`. `.mintignore` keeps `AGENTS.md` and `STYLE.md` off the site.
- A push to `main` deploys the site. Do not run `mint deploy`.
