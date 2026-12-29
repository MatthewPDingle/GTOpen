# The website, gtopen.org

One page for people who do not have GTOpen yet: what it does, what is exact and
what is not, and how to get it. Part of the notes for agents; the rules for
every change are in [AGENTS.md](../../AGENTS.md).

Everything is in `site/`. There is no build step.

| File | What it is |
| --- | --- |
| `public/` | The site as visitors get it: `index.html`, `style.css`, `site.js`, `404.html`, pictures, fonts |
| `public/demo.json` | The solved spot on the first screen, written by `make_demo.mjs` |
| `public/_headers` | What Cloudflare sends along: only our own files may load |
| `wrangler.jsonc` | Tells Cloudflare what to serve and at which address |

## Rules

- Readers are serious poker players. Plain, exact sentences; no comparison with
  other programs, no claim the README does not make. A limit of the solver that
  changes in the README changes under "What is exact, and what is not" too.
- It looks like the app: the colors, the lettering and the action colors come
  from `web/css/app.css` and `browse.js`.
- It loads nothing from other websites and counts no visitors. The fonts are cut
  down to the letters the page uses (Archivo, IBM Plex Sans and IBM Plex Mono, SIL
  Open Font License 1.1, in `fonts/OFL.txt`): a new letter outside plain English
  needs a new cut.
- The download buttons use GitHub's addresses for the newest release, so a new
  release needs no change here. What to click the first time is the README's
  "Get started": change both together.
- It is public: made-up hands only, no names, no file paths of a real computer.

## Look at it

```sh
cd site && npx wrangler dev
```

## Put it live

This repository is connected in the owner's Cloudflare account (Workers & Pages,
project `gtopen-site`, root directory `site`). A merge into master that changes
`site/` puts the page live; nothing has to be done by hand.
`npx wrangler deploy --dry-run` in `site/` checks the settings.

## The demo and the pictures

The demo and the Browse, WHY and node locking pictures are one spot: button
against big blind, 100 bb, 5% rake with a cap of 3 bb, Qs Th 6h, from the Preflop
Lab's six-max game (open 2.5 bb, no limps, at most 4 raises). Solve it, keep it
open and run `node site/make_demo.mjs`. The preflop picture is that game too: the
button after a 3-bet from the big blind. Node locking shows the big blind after
the button is locked to bet 33% with every hand, solved again. All are from 1.103;
only `leaks.webp` is cut from the README's 1.50 picture, because that view has not
changed. They leave out the app's top bar, so they show no version and get old
more slowly.

A hand grid shrunk by the browser loses the thin lines between its hands and turns
into flat blocks of color. So a picture with a grid is taken near the size the page
shows it at (1238 CSS pixels for a wide one, 787 beside text), saved at exactly
twice that, and looked at with the screen scaled to 100%, 125% and 150%. On a
screen with two device pixels per CSS pixel the app draws those lines half a pixel
thin: give `web/js/pixel_grid.js` a `devicePixelRatio` of 1 while taking it.
