# How the Magpie docs are written

Rules for every page of `docs-site/`. They come from the docs of Stripe, Supabase, Vercel, Resend, Helicone, Langfuse, LangSmith, Arize Phoenix and Braintrust, and from Mintlify's own style guide (read 2026-12-06). The goal: a reader finds the command or the field in seconds, and reads prose only when it helps.

## Page types (Diátaxis)

| Type | Job | Limit |
|---|---|---|
| Quick start | One path to a first success that the reader sees on the screen | At most 5 steps, at most 60 words of prose and 1 command per step |
| Guide | One task, done | At most 800 words of prose; a command or code block within the first 80 words |
| Concept | Why and how it works | At most 600 words, with one diagram or one table |
| Reference | Every flag, field, route | Tables or `ParamField`/`ResponseField`, never prose lists of fields; long is fine, prose is not |

A page over its limit is split. A page that covers two tasks is two pages.

## Writing

- One idea per paragraph, at most 3 sentences. Sentences under 25 words.
- Headings are tasks or questions, in sentence case ("Send your first trace"). Never skip a level.
- No intro that repeats the title. Start with what the reader does or gets.
- Options, limits and defaults go in one table per page, not in paragraphs.
- Concept text does not go in a guide: link to the concept page.
- Rare cases and long explanations go in an `Accordion` or on a reference page, not in the main path.
- Every page ends with at most 3 next steps, as `Card`s in `Columns`.
- Same language for Rust, Node and Python: `CodeGroup` or `Tabs`, never three copies of the prose.
- Vale (`vale .` in `docs-site/`) has 0 errors and 0 warnings.

## Commands

A command on a page is what a person types at their own terminal, not what a test script runs (Anurag, 2026-12-12: the old pages were "just copy pasting"). Before you write a block, ask: does the reader know why they type this, and what they see after it?

- **The shortest true way first.** An install is one line. No step may exist only because our test needs it.
- **A file is shown as a file**: a code block with its name (` ```js app.mjs `), then the command that uses it. Never `cat > file <<EOF`.
- **No script noise:** no `> /dev/null`, `2> /dev/null`, `; echo`, `sleep`, `head -c`, `set -e`, `-q`, `mkdir -p x && cd x`, no shell variables that only the page needs (`V=`, `P=`, `$REPO`). `curl` needs no `-s` at a terminal; write it only before a pipe.
- **One block, one thing.** At most 3 commands. If each has its own answer, each has its own block with its answer under it.
- **No line over 100 characters.** A long command: one flag per line with `\`. A JSON body over about 60 characters: one field per line inside the quotes. An answer: formatted JSON, cut to the fields that the text talks about.
- **Say what to wait for in words** ("A new span is searchable after about a second"), not with `sleep`.
- **Put a side road on its own page.** Checksums, a download by hand and a build from source are on [Install](/install); other pages link to it.
- **Nothing to set is the best setup.** Magpie listens on the standard OpenTelemetry ports, so an app on the same machine needs no address. Show an address or a key only where the reader needs one.
- **One form of the address.** `localhost:4318` after `curl`. `http://127.0.0.1:4318` in the browser, in code and in a setting: the server listens on `127.0.0.1`, and some clients try `::1` first for `localhost`.
- A check of the pages (a script that runs them) adds what it needs by itself. It never changes the page.

## Facts

- Every command, flag, route, field and number must come from the repo (`docs/guide/`, `crates/server/README.md`, the package READMEs) or from the current page. Never invent one. Shorter text keeps the same facts: a warning a normal user needs stays on the page.
- Write as if release 0.1.0 is published (Anurag, 2026-12-06): the main install is `cargo add magpiedb`, `npm install magpiedb`, `pip install magpiedb`, the install script of the server (`scripts/install.sh`) or the image `ghcr.io/magpiedb/magpie-server:0.1.0`; building from source is the second option. No "not published yet" notes.

## Components

| Use | Component |
|---|---|
| Quick start, ordered setup | `<Steps>` / `<Step title="...">` |
| The same thing in several languages | `<CodeGroup>` (the title after the language is the tab label) |
| Alternatives (framework, protocol) | `<Tabs>` / `<Tab title="...">` |
| Next steps, entry points | `<Columns cols={2}>` with `<Card title icon href>` |
| Rare cases, FAQ | `<AccordionGroup>` / `<Accordion title="...">` |
| Request and answer fields | `<ParamField body="name" type="..." default="...">`, `<ResponseField>`, nested ones in `<Expandable>` |
| A must-know rule | `<Warning>`; a tip: `<Tip>`; a side fact: `<Note>`. At most 2 callouts per page |
| A diagram | two images, light and dark: `<img className="block dark:hidden" src="/images/x-light.png" alt="..." />` and `<img className="hidden dark:block" src="/images/x-dark.png" alt="..." />`. At most 1 per page, 3 on a concept page |
