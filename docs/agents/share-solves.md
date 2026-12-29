# Share solves

What is sent to the public pool, and the promises made to the user about it. Part of the notes for agents; the rules for every change are in [AGENTS.md](../../AGENTS.md).

## The promises

SHARE SOLVES, the opt-in gift of studied flops to the public pool (top bar
item and panel `web/js/share.js`, `node tools/test_share.mjs`; server
`crates/server/src/share.rs`, `cargo test --release -p server share`; file
format and matching `crates/solver/src/share.rs`; relay
`tools/datagen/relay/`; user guide: docs/contribute-compute.md, "Sharing
solves from the app"). It is OFF until the user turns it on, and the user
agreed to exactly this (2026-12-11): every upload passes the pool's
validator; shared solves stay apart from the training mix (`user/` in the
dataset) and are picked by kind with `tools/leafnet/catalog.py`; no hand
history, none of the user's cards and no screen name is ever sent, and the
panel says beside the switch what is; no account of any kind and no name are
needed (anonymous is the default, the name an optional box). Keep all of
that true in any change, and when a change sends anything more, say it in
the panel's two lines first.

## The user's own solve

What is shared is the user's OWN SOLVE as it finished, with its bet sizes
(the user, 2026-12-11: "I just don't want users to have to be double-solving
everything if they select to share their solves", and a pool with varying
bet sizes is worth having beside the pool's one menu). `offer_solved` takes
a finished solver from three hooks: a postflop solve that ends "done" on a
flop, each flop a plain report solved (`solve_board`, never a sweep or one
with a villain), and each flop My Hands solved (`run_job`, before the walk).
`own_example` keeps it only when it is a plain solve (no locks, profile
locks, trust dial, fits or ICM), its sizes are kinds the pool's check knows
(`OwnTree::check`; no geometric `e`, no `a300`), it is accurate to 1% of the pot
(`OWN_MAX_EXPLOIT`), and its ranges are a kept Lab situation's: the server
keeps what `/api/preflop/export` handed out while the switch is on
(`note_export`, `PreflopSolver::share_situation`: a plain Lab solve only, 50
rounds or more; `is_plain_solve`: no lock, and none taken off since it was last
solved) and matches class weights, pot and stack
(`Situation::matches`), so typed, pasted or edited ranges and the charts
never match, which is how the dataset's promise (no outside ranges) holds.
My Hands names its Lab export in `job.lab` (set by CHECK; `nameLab` in
my_hands.js names it for sessions checked before the switch) and shares the
export's two ranges on the flop that was played with the hand's own pot and
stacks (`Situation::same_ranges`; the user chose the real flop on a card). A
hand whose cards were added to a range is not class-uniform and is left
out. That solve's bet sizes hold the sizes bet in the hand, and the panel
says so. The example is `menu: "own"` with a `tree` (`OwnTree`: the sizing
only), ranges as solved (no tokens), values from `datagen::values_of`, a job
number made from all of it. Nothing is solved again.

## The extra pool solve, files and relay

One option (`Settings::pool`, a tick under Set up, off by default) brings
the first version back ON TOP: the SITUATION is also solved once more on the
pool's menu (`offer`, `offer_hand` on a new random flop, `pool_solve`) by
the worker, only while nothing else wants the solver (`busy`), eight quiet
seconds after it; every job entry point calls `share.stand_down()`, which
ends such a solve at once. A new kind of job must call it too and be added
to `busy`, and calls it with NO lock held that `busy` takes (status, report,
preflop, hands): the worker asks `busy` before it lets go, so each would wait
for the other. With a GPU build it uses the GPU only (takes `gpu_turn`), without
one only small trees. Unticked, whatever waited is forgotten (`drop_queue`).
Hooks write small files into `saves/share/inbox/` (`.ex` a finished example,
`.json` flops for the pool solve); the one program holding `worker.lock`
takes them in (each solve once, `seen.txt`), seals files of up to 200
examples (25 when nothing more is coming; while a hands check or a report
runs the file fills up) and sends them to the relay with the system's
`curl`; a refused file moves to `saves/share/refused/`, anything else is
retried. The first line of a file that waited gets the name of now
(`under_name`): the relay refuses for good what names another sender, and a
name the user took back is not to be published. Everything is in `saves/share/` (gitignored). The top-bar item
reads SHARE SOLVES on and off (the user's wording) and says on every tab
when a pool solve is on the solver (the lesson of "my gpu is pegged"). The
relay (Render's free plan, `render.yaml` at the root, deployed by hand
there; Hugging Face Spaces stopped being free in July 2026) checks the
format strictly (`space/check.py`, versions 1 and 2) and opens the pull
request with a token that can do only that. The app reads the relay's
address from `tools/datagen/relay/address.json` on master before it sends
(`relay_now`, `relay_address`: a plain https host only; `""` pauses
sharing), so the relay moves without a rebuild, and asks its `/health`
whether it reads this build's file version (`relay_reads`), so an old relay
makes files wait instead of refusing them for good; `RELAY_URL` is the
fallback, `GTOPEN_SHARE_RELAY` names one outright for tests. A free relay
sleeps: a page that is not its JSON answer is never a taken file. The
validator (`validate.py`: `USER_PATH_RE`, `check_user`, size caps on every
file) and `solve-cli datagen verify` (`verify_user`: exact fields,
`OwnTree::check` before any tree is built, a node budget, a sample the
sender cannot predict, an own solve solved again on its stored sizes) treat
every file as a stranger's data. A format change needs all three updated:
validator first, then the relay, then apps. Hugging Face cannot be reached
from the cloud machines: uploads are tested on the maintainer's desktop.
