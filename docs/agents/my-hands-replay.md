# My Hands: the opened hand

The replay, WHY, ODDS, ANSWER, which hands a WHY line means, SIZES, the layout and OPEN IN BROWSE. The check itself is in [my-hands.md](my-hands.md). Part of the notes for agents; the rules for every change are in [AGENTS.md](../../AGENTS.md).

## The replay

The open hand is a REPLAY (`web/js/hand_replay.js` the pure part,
`node tools/test_hand_replay.mjs`; the view is `replayHtml` in `my_hands.js`):
`replayFrames(hand)` is the table after each action (frame 0 the deal, one
frame for each later street's cards), and a frame of the user's own action
carries `mine`, its index in `timeline(hand)`, where the checker's decision
sits (`entries[k].d`), so the replay judges nothing itself. The seats are in
preflop order, which is clockwise, and `seatSpots` puts the user at the
bottom. Who is still in must be plain at a glance (Pan, 2026-12-17: "It's hard
to see who is the villain"): a seat still in against the user is `.mh-seat.vs`
(a lit box, bigger blue card backs), a folded one `.out` fades far back; keep
that gap when restyling the table. It opens at the deal (`S.step` null; Pan, 2026-12-17: "start these
from the beginning"), NEXT MISTAKE jumps to the next costly decision, it steps without
drawing the list again (`stepTo`), and the arrow keys work while it is on
screen. Green / yellow / red are `lossClass` of `counted(d)`, the same as the
list's numbers.

## How the hand ended

The replay's last step is HOW THE HAND ENDED (Pan, 2026-12-17, at the last
action of a river bet that was called: "Do I not get to see the outcome of my
hands?"). The reader keeps it as `hand.end` (`endOf` in `hand_history.js`):
`won` by seat from the "collected" lines, `shown` only from a "shows [..]"
line (the SUMMARY says "showed" of the user even when nobody showed, so it is
not read), `rank` the file's own words for a shown hand, `out` a CoinPoker
cash-out ("cashed out the hand for", paid by the site and not from the pot),
and `runs` for a hand run more than once (each board with its winners; the
first board stays the hand's `board`). `replayFrames` adds one frame with
`end: true`: the uncalled part of the last bet goes back, the pot is paid,
`net` is the user's stack after less before, `rake` the pot less what was
taken (null with a cash-out). `endWords` writes the panel (`endPanel` in
`my_hands.js`), the table turns the shown cards over and puts WINS on the
seat, the strip gets a RESULT dot. The result is plain ink, never green or
red: those colours mean a decision against the solve, and losing a pot is
not a mistake. A session read in before 1.48 has no `end`; the last step
then says to drop the file again, and `addFiles` puts the endings on the
hands the sessions already hold (`fillEnds`, saved without `fresh`, so no
check is lost and no session is made). Checked on Pan's own export
(16,290 hands): see the pull request. Page only.

## WHY

WHY IN THE OPENED HAND (Pan, 2026-12-17: "show the WHY for each of my
decisions in the hand review"; server level 26, `WHY_LEVEL`): while a hand's
flop is solved the worker also splits, for the user's own two cards, what the
bet or raise gains over the check or call (`why_of` in `hands.rs`: one hand
of `reasons_step` against the other player's whole range, about 0.2 s on a
flop and a few thousandths on later streets, beside a solve of many
seconds) and keeps it on the decision as `why: {base, target, river, gain,
parts, who}`. The bet explained is the user's own when they made one, else
the one the range makes most. `who` names the other player's kinds of hand on
the board AT THE DECISION (`report::classify` with the turn and river cards,
not `story_groups`, which knows the flop only). Where nothing can be said it
is `why: {none}`: "fold", "plain" (nothing to compare), "range" (the range
hardly ever checks and the user bet too: no solved check, and the worker does
not run WHY's hidden solve, which would cost a second solve per hand; the page
points to Browse) or "quiet" (the range hardly ever bets and the user did
not). The user's own hardly played action was solved on already, so it always
has its WHY. The page part is `web/js/hand_why.js` (pure, `node
tools/test_hand_why.mjs`; rows and words come from `why.js`, so they read as
Browse's popup does) and `whyBlock` in `hand_panel.js` (the answer panel of
one decision, a page part of its own), under the solve's mix in
the replay panel. EVERY CHOICE (Pan, 2026-12-18, of a call the solve folds:
"it's comparing a raise to my call, but folding is the best action... I'd
also like to see why folding is best"; server level 27, `WHY_LEVEL`): the
worker also keeps `whys`, the user's action against every other choice at
the decision (`whys_of`, `split_of`), each the same exact split. The engine
compares any two actions as long as the one explained is the LOUDER (fold,
then check or call, then bets and raises by size; `reasons_plan`), so a fold
is explained by the call it is compared with. A call ends the betting, so
the other player has no reply to it: it gets one stand-in reply that every
hand takes (`closes`), and its split has six parts, read with their own
words (`CALL_LABELS` in `why.js`: Ahead, Catches up, Bluffs later, Loses,
Loses later, and Chops for the pot it splits with the same hand, the `split`
part; kinds of call in `callType`). A fold is always "solved" (nothing follows it);
a choice the range hardly makes has no solved line and is left out, and the
hidden solve is still not run here. The page (`decisionWhys`) shows at most
three blocks: where the user's action lost chips the solve's best action
comes first with "X is best" in its heading, then the others by how often
the solve takes them with these cards. Each split costs about what `why`
does, so a decision with four actions adds about half a second on a flop. A
hand checked before level 27 has no `whys` (`lacksWhy`; before 26 no `why`
either): the page shows the one comparison it has, and a WHY button under
the hand (`whyButton`, `whyOne`) runs that one job again through
`/api/hands/run`, without its Lab export so SHARE SOLVES is not offered the
flop twice, and the new result takes the old one's place. Only a result that
is `ok` may do that (`keep_result` in `hands.rs`, level 39): an error or a
flop left out for want of room on the card goes beside the kept check as
`refresh_failed: {error, left?}`, the page says so under the hand
(`refreshNote`, `node tools/test_hand_refresh.mjs`), and the next success
takes it away. A kept split says
which rules made it (`v`, `SPLIT_RULES` in `hands.rs`, `RULES` in
`hand_why.js`; 3 since level 37, `RULES_LEVEL`): a hand with a split of older
rules gets the same WHY button (`oldRules`), and where one of its lines may
not mean what it says also a sentence under the decision (`oldNote`), since
the kept numbers cannot be split again. Browse's WHY still
explains bets and raises only; WHY for every action there is scoped, not
built.

A FLOP THAT THREE PLAYERS SAW (server level `THREE_WHY_LEVEL`) is split by what
the two others do ([why.md](why.md#three-players)), and after a fold on the way
by whether the last one folds or stays. `whys` in `hands_three.rs` keeps a split
per comparison, `{base, target, groups, hands: [the user's]}`, beside `why:
null`; everything that reads a two-player split goes by its `parts` and passes
these by. The page draws Browse's table (`waysHtml`, `waysBlock` in
`hand_panel.js`) under the same headings and verdict (`compared` in
`hand_why.js`) and names the seats itself (`threeAt` has them in the solve's
order). Two bet sizes, a raise and a fold, a call and a fold are compared like
the rest. A choice the range hardly makes is left out and the decision says
which (`leftOutNote`); the user's own was solved on (`play_sometimes`) and always
has its WHY. A decision checked before this has `players`, empty `whys` and no
`why` at all: it gets the WHY button (`lacksWhy`, `whyLevel`), which solves that
flop again.

## Odds

ODDS IN THE OPENED HAND (Pan, 2026-12-18: "see my pot odds when facing a
bet, how much equity I have, and what's my EQR. Seeing MDF would be helpful
too. Show the equations intuitively. When it recommends making a bluff, I
want to see how often that bluff needs to work"; server level 28,
`ODDS_LEVEL`; `web/js/hand_odds.js`, pure, `node tools/test_hand_odds.mjs`;
`oddsBlock` in `hand_panel.js`, on top of the WHY blocks): one block of rows at
a decision after the flop, each a name with a tooltip, the number, a bar with
a line at the number it is read against, and the sum written out in the
hand's own amounts. The amounts come from the played hand (`moneyAt`, off
`replayFrames`; a bet bigger than the user can call counts as far as they
can call it), the values from the decision. Facing a bet: pot odds = call ÷
(pot + call); equity = `d.eq`, the cards' showdown equity against the range
the other player brings to the decision (`HandView::eq`, kept by the worker);
with chip EV the call is worth `got × (pot +
call) − call`, so `got = (EV call − EV fold + call) ÷ (pot + call)` and EQR =
`got ÷ equity`, and the net row's "you get less you need" times the pot is
exactly the gap between call and fold in the list above it. This is NOT
Browse's EQR (`rangeStats`: EV ÷ (equity × pot), which is 0 for a hand that
is indifferent between calling and folding): the hand review's is the one
that answers "is my equity enough for these pot odds". After a river or
all-in call nothing is left to come, so it is 100% less rake (the worker's
test holds that). The row says so there (Matt, 2026-12-28, of a 97% facing a
river shove: "Keep it called EQR, just make the description clarify that in
spots like these it's less than 100% due to rake"): with rake in the hand's
spot and under 100% the sum reads "40% equity × 97% after rake = 39% of the
pot", and the tip says no betting is left and about how many bb of the pot
the rake takes ((1 − EQR) × the pot with the call in it). With payouts or a
side game all of it counts them (below). MDF = pot before the bet ÷ (that pot + the bet), beside
`1 − freqs[fold]`, what the solve continues of the user's RANGE. A bluff:
for the user's own bet or raise, and for each one the solve makes with their
cards (the best action, or 5% of the mix), when its WHY split against the
quieter action is a bluff or semi-bluff (`betType`, read off `d.why` /
`d.whys`; a size with no split of its own takes the kind of the user's own
bet): folds needed = risk ÷ (risk + pot), beside `d.folds[a]`, how often the
other player folds to action `a` as the solve replies to someone holding the
user's two cards (`folds_of` in `hands.rs`, `Solver::action_shares`, which
leaves out the hands those cards block; null for a bet the range hardly
makes that the user did not make). A value bet gets no bluff row. A hand
checked before level 28 has no `eq` and no `folds` (`lacksOdds`): the sums
that need neither show at once, and the button under the hand (it reads ODDS
when the hand has its WHY already) runs the one job again as WHY's does.
Colours: the bars are grey-blue on purpose; green, yellow and red mean a
decision against the solve in this panel. Not before the flop (no equity is
kept there). WITH THREE PLAYERS IN there is no MDF, nor against a bet made into
two of which one has folded since (`moneyAt(...).into`: the two defend together,
so the sum says nothing about one range), the equity is against
both ranges and the row names both, a bluff has to get two folds and
`d.folds[a]` is how often both do, a hand with no pair counts as a bluff
under a third of the equity, and EQR claims "no betting left" only on the
river with nobody behind (`moneyAt(...).behind`) and no opponent all-in for
less (`sidePot`): equity against both players does not price the side pot,
so EQR is over 100% before rake and has a tip of its own (`TIPS.eqrSide`).
Before the river the betting to come stays the reason given.

ODDS WITH NO BET TO CALL (Matt, 2027-01-01, of a turn where the other
player checked to him and the block was missing: "show what my equity and EQR
are when I'm facing a decision point like this"; `freeOdds` in
`hand_odds.js`, page only). Checked to, or first to act, the block has two
rows: Equity (`d.eq`, against what the other player checks with, or every
hand they have when the user acts first) and EQR = EV ÷ (equity × pot), with
the EV of the solve's best action for the cards (the user's own action when
the solve takes it with them too, `inTheMix`). That is Browse's EQR for one
hand, and the call's EQR above with nothing to call, so the two never
disagree; the tooltip says both. The bar is the share of the pot the cards
get, the line on it their equity. The heading says who checked ("SB checks to
you, pot 39.5") and stays when a bluff row follows. A river check that ends
the hand (`moneyAt(...).last`, and the solve checks the cards) is 100% less
rake and says "after rake" as the river call does. A tree with no bet for the
user (no donk size) has the check alone and still gets the rows. Practice
gets the same rows through `oddsOf`. A hand checked before level 28 has no `eq`: no block, and the note
under the decision points at the ODDS button.

ODDS WITH PAYOUTS OR A SIDE GAME (`evMode` of the spot that priced the hand, in
a saved check too). The values count the prizes or the side game and the pot is
chips, so sums in chips do not close. The worker keeps with each decision what
chips are worth there (`prices`, server level 95, `PRICES_LEVEL`;
`Solver::prices` and `multiway::query::prices`, read off the tree, no solve
needed): for the chips of each action what they cost when they are lost and what
winning the pot they are in is worth over giving it up, in `faced` the same for
the bet faced, to the player who made it (with three players only where it was
the last action), and in `pot` what the pot is worth with nothing to call. What
a call or a bluff has to win is the first over the second, MDF is 1 less that of
the bet faced, a call gets back (gain + cost) ÷ worth, and EQR with nothing to
call is EV ÷ (equity × `pot`). In chips cost and worth are the call and the pot,
so the rows close here as they do there, and EQR means the same. Only a split pot
differs: equity counts a tie as half, and half the pot is worth more than half of
winning it (less where the winner takes a bounty), so with no betting left EQR
can be off 100% and the row says why. A bounty is in
the worth of a pot that busts somebody: it takes the price of a call down, not
that of a bluff nobody calls. The row of the call reads "Call needs", and the
line of each sum ends with what it is in chips and what the prizes make of it
(`inChips`; tournament players call that the risk premium). Where a bet the
solve hardly makes ended the check the cut keeps them (`cut.prices`). In a hand
checked before level 95, at the other decisions without a solve and with a prize
for 7-2 (what it adds hangs on the cards that win) the sums stay in chips and
say so, with no line at the number they would be read against and no EQR
(`chipBenchmarks`). The ODDS button under the hand adds what an old check lacks
(`lacksOdds`, `oddsLevel`).

ODDS ON A DECISION THAT WAS NOT CHECKED (Matt, 2026-12-24, of a fold to an
all-in the solve makes 0% of the time: "I still would have liked to see my
odds here to make this all-in call"; `bareOdds` in `hand_odds.js`, server
level 40, `CUT_EQ_LEVEL`). The price of a bet needs no solve, so every
unchecked decision after the flop that faces one gets the block: pot odds
always, MDF against a bet into the user alone (the sum alone: there is no solve to set
beside it). The equity is shown ONLY where the walk was cut at the very bet
faced (`cut.who == "other"`; `rowsOf` puts the cut on the first unchecked
entry of that street, `e.cut`): no solved range makes that bet, so the worker
keeps the user's cards against the WHOLE range the other player had before
it (`cut.eq`, read off the node view where that player acts), and the row
says so in its visible words, not only in the tooltip. Do not present it as
the equity against the betting range, and do not add EQR or "call − fold"
there: both need solved play after the bet. A hand cut before level 40 has
no `eq` in its cut (`lacksCutEq`): the ODDS button under the hand runs its
job again. What to do against the bet is ANSWER, the next part.

## An answer where nothing was checked

ANSWER (Matt, 2027-01-01, of a fold to a raise the solve makes 4% of the
time: "is there any way I could check it from here?", and "How would you go
about deciding which hands BTN decides to raise some of the time?"; the
pick was "Build it with two answers"; server level 87, `ANSWER_LEVEL`). CHECK IT
ANYWAY under such a decision runs the hand's job again with `answer: true`,
and the worker (`crates/server/src/hands_answer.rs`, its `cargo test -p
server answer::tests`) solves the decision against two players, in the cut as
`cut.answer` (`balanced`, `strong`): one who makes the bet with 12% of their
hands, which the solve picks (a least-exploitable fit), and one who makes it
with their strongest 12% by equity and never bluffs. Two players and not
several frequencies: tried on 28 real hands, 5%, 12% and 25% gave the same
answer except where it was close anyway, while the two players often differ.
Each is a spot of its own that starts at THAT STREET with the ranges the flop
solve brings to the bet and holds what was played before it, so the accuracy
is the decision's (the flop's own solve hardly visits the line, and the values
it has behind such a bet were wrong by 10 bb and more). The ranges must be the
same for hands that differ by suit alone (`alike`): a card's rounding noise
would cost the next solve the flop's suit symmetry. A flop goes to the card, a
turn or river to the processor (well under a second). The page part is
`web/js/hand_answer.js` (pure, `node tools/test_hand_answer.mjs`) and
`answerBlock` in `hand_panel.js`: per player what each choice earns more than
a fold, and on the row's name which hands they bet. It never counts as lost
bb, and the decisions after it stay not checked. A rerun of the hand (WHY,
ODDS) keeps its answer (`solveOne` sends the flag again). Only bets and raises
of a flop of two: not a rare check or call, not three players.

## Sizes as a share of the pot

EVERY BET AND RAISE SAYS ITS SHARE OF THE POT (Matt, 2026-12-24, of an
opened hand that read "Raise 28.72" and "HJ bets 9 into 15": "show what
percentage of the pot bets/raises are? Fit it in neatly"; and the same
evening, of a 4-bet before the flop that still read "SB raises to 24.2":
"I want to see how much of a raise this is in %"). It is written the way
the solver's own label writes a bet, in brackets after the amount in bb
("Bet 6.11 (33%)"), so nothing new had to be laid out: "Raise 28.72 (60%)",
"All-in 64.63 (91%)", "HJ bets 9 into 15 (60%)", "CO raises to 21.5 (50%)",
"Raise to 7.5 (58%)", and before the flop "SB raises to 24.2 (79%)".
`potShare` in `hand_words.js` is the one sum (`node
tools/test_hand_words.mjs`): a bet against the pot it goes into, a raise by
what it adds over the call against the pot with that call in it, which is
how the tree sizes a raise (`BetSize::PotPct` in `tree.rs`), so the solve's
60% raise reads 60%. The played hand's own actions get it from the hand's
amounts (`share` on a frame of `replayFrames`, on the steps `told` writes,
`share` of `moneyAt`); the solve's choices through `sizedDecision(d, e)`.
After the flop that reads the decision (the tree's pot and amounts, and the
entry's `putNow` for the user's chips on the street, which the decision
does not keep). Before the flop it reads the entry alone (`potNow`,
`facing`, `putNow`): the money that was on the table, antes and dead blinds
too, because the Preflop Lab game the hand is checked against can have
other blinds and sizes than the hand and the percent should fit what the
replay shows. `sizedDecision` returns a copy and the panel reads labels only
through it (`decision`, `decisionTip`): what the check keeps is never
changed, and an action's kind is still told by its `kind`, not its label. A
bet for more than the user can call is sized as it was made ("(114%, 76
effective)"). Before the flop bb stays the size and the percent only
follows it in brackets (Pan, 2026-11-18: one unit, the other in brackets),
and a limp or a call has none. The badge on a seat stays the amount alone.
`plain` on a timeline entry is `before` without the shares, for Practice's
"BB bets 20.3 into 30.7". Practice's own buttons still tag a raise with its
multiple of the bet, and Browse's raise labels are the solver's. Page only.

## Which hands a WHY line means

WHICH HANDS A WHY LINE MEANS (Pan, 2026-12-21, of "Value: called by second
pair, third pair and weaker top pair": "I'd like a more detailed breakdown
of which of those are calling me. Any second pair? Just third pairs with a
flush draw or backdoors? ... tooltips showing a mini hand grid with which
hands are being referenced, and what percentage of their range it makes
up"; server level 32, `WHO_LEVEL`; `web/js/hand_who.js`, pure, `node
tools/test_hand_who.mjs`; `whoTip` in `hand_panel.js`). The worker gets a
hand's split with `Solver::reasons_one`: the same single walk as
`reasons_step` for one hand, the same numbers, and beside them one `Against`
per holding of the other player (its share of the range as the user's cards
meet it, whether the user is ahead of it, and per reply the part it went to,
the amount and how often the holding gives the reply). A PIECE (a holding
with its suit twins) stays the unit of the split: with shared card branches
only the twins' sum is the hand's value against them, so a piece's amount is
shared among its holdings by weight, never read per twin (the test
`one_hand_at_a_time...` in `tests/reasons.rs` fails on a suit-symmetric
board otherwise). `hands.rs` keeps that compactly, as flat lists of whole
numbers, because a session holds thousands of decisions and the page reads
the whole results file: `opp` on the decision (`opp_of`: per kind of hand,
`8 * made + draw` of `report::classify`, the share of the range the user is
ahead of and behind; per chart cell, `chart_cell`, its share) and `from` on
each split of `whys` (`from_of`: per part, per kind an amount in thousandths
of a bb and the share of the range that is hands of that kind GIVING THE
REPLY, and that share per chart cell). Shares are hundredths of a percent.
A holding level with the user's cards is the kind `SAME_HAND` ("The same
hand" in the tip), on no side. A RAISE can feed a line named for a call (a
weaker hand's raise is value): it counts like a call and the line then
reads "call or raise" (`raises` in `from`); in a line about folds (the
river bluff of raising back) its amount counts and its share does not.
`why` (the one comparison older pages read) does not carry `from` a second
time. The page: a WHY line is one tip target (`.wr`, `display: contents`,
so `tooltip.js` takes its children's boxes; `data-tip-click` opens it on a
tap), and its tip shows a 13 x 13 chart of the other player's range (a
block as tall as the hand's weight in the range, its left part in the
line's colour as wide as the share of that hand in the line; a cost has no
colour of its own, its bar is grey, so its hands are lit in one blue,
`WHO_COST`: a lighter grey on the range's grey could not be told apart,
Matt, 2026-12-23) and a table:
the kinds of hand that bring most (`WHO_ROWS`, the small ones as one last
row), each with its amount, its share of the range and how many of that
kind give the reply, counted against the hands of that kind on the line's
side of the user's hand (weaker top pair against the top pair the user
beats). A kind that comes with and without a draw gets a row for each
(`EXTRAS`: flush draw, open-ender, gutshot, backdoor flush draw on the
flop, no draw), which is what answers "only the third pairs with a flush
draw?". A call against a fold has no reply to count, so that column is
left out. The box is the chart with the table beside it and nothing else,
at every place on the screen (Matt, 2026-12-23, twice: "look at all the
empty space"): `#tip` has `width: max-content`, because a fixed box left to
the browser is only as wide as the room right of its `left` and came out
narrower at the window's edge than `position()` had measured it, and the
room is the window LESS its scroll bar (`clientWidth`, not `innerWidth`: a
bar takes 15 px on Windows and none in headless Chromium, so test tips with
`--hide-scrollbars` off). Under 860 px of window the table goes under the
chart. A hand checked before level 32 has no `from` (`lacksWho`): its
lines say so in their tip and a WHICH HANDS button under the hand runs the
one job again, as WHY's and ODDS's do. Browse's WHY does not have this yet.

## Sizes on the river

SIZES IN THE OPENED HAND (Matt, 2026-12-28, of a checked river that lost
11.6 bb: "Is there anything that could be added here to help identify the
best bet size that I should make, especially on rivers?"; of the four ideas
he took "1&2. Also interested in 3", saw them drawn and tapped "Build it like
this" over a version that also counts a wrong size as lost bb: SIZES never
changes the list; server level 49, `SIZES_LEVEL`). At every river decision
where the user could bet (a check is among the choices, more than one size
fits the stack) the worker keeps `sizes` (`river_sizes::compare`,
`crates/server/src/river_sizes.rs`, its `cargo test -p server river_sizes`),
the page draws it (`web/js/hand_sizes.js`, pure, `node
tools/test_hand_sizes.mjs`; `sizesBlock` in `hand_panel.js`).

How the numbers come about, and why so:

- The check's own solve has one or two sizes a street, so it prices those
  only: a full house that bet 30% was "as the solve" while all-in earned
  2.1 bb more. The river is solved again ALONE, once per size, to 0.02% of the
  pot, from both ranges AT THE DECISION. About 0.1 to 1 s for all of it on 4
  threads, always on the processor, so a check is no slower, and `gpu_only`
  does not leave it out.
- Not from the start of the river: the other player's checking range then
  moves with the user's sizes, and the same hand's value jumped by 8 bb
  between sizes. So the other player, when they act first, has no river bet
  in this tree and their range is the one that checked.
- One size per solve, not all in one: a size the range hardly makes has an
  untrained reply. A size it hardly makes even alone is `rare` (the column's
  tip says so) and keeps the price of that solve. Do NOT price it as the check
  prices the user's own rare play, with every hand made to bet it half the
  time (`play_sometimes`): tried on 28 Dec, the other player then called a
  range full of air and all-in for ten times the pot "earned" a straight 30 bb
  more than a check. As solved, no size the range leaves out beats the ones it
  uses, since the range would use it.
- One more solve with every size gives the chart ("which hands like which
  size") and the value of the check. A bet's `ev` is that value plus what the
  bet earns over a check IN ITS OWN solve: for a user who acts first a check's
  value depends on which bets the range could have made instead, and moved by
  0.8 bb in a pot of 9 between two sizes that both earned nothing more.
- Rake, payouts, bounties, side games and the seven-deuce prize carry over;
  with payouts `behind` loses the chips that went in since the flop.
- On a flop that three players saw it is there once two of them are left on the
  river (January 2027; server level 99, `THREE_SIZES_LEVEL`). `two_left` in
  `hands_three.rs` makes that river a spot of two: the money of the one who
  folded is in the pot, and their stack and the bounty on them are among those
  outside the hand. They also took two cards along that nobody else can have. A
  solve of two has no place for that, so each hand counts by how much of the
  folded range is left beside it. With all three in `sizes` is null.
- The columns are 25, 50, 75, 100, 150% and all-in (a size over 85% of the
  stack is left out). The user's own size takes the nearest one's place, or
  a column of its own when it is far off the menu.

Every size within 0.75% of the pot of the best reads BEST (0.15% for the whole
range): often the size hardly matters, and one winner by 0.05 bb would say the
opposite. The heading says what it comes to ("just bet: the size barely matters
here", "go bigger: all-in earns 2.1 bb more than your 30%"). At most eight
kinds of the other player's hands get a row, picked by their share of the range
or of what stays in, so the few hands that call are never the ones dropped. The
block is as tall as two or three WHY blocks, which share the column beside it
(`.mh-whys .col`). A hand checked before level 49 has no `sizes` (`null` is a
decision with no bet to make): a SIZES button under the hand runs its job
again, as WHY's does (`lacksSizes`). On a flop of three a check from before
level 99 kept `null` everywhere. A newer one never keeps it on a river of two
with a bet to make, so a `null` there brings the same button.
Practice shows the block with YOU on the
answer given there (`placeOf`), or on none when that size has no column. Not built: sizes of a raise over a river
bet, flop and turn sizes, and the user's sizing habits over a session.

## Layout

THE OPENED HAND'S LAYOUT (Pan, 2026-12-19, of ODDS and WHY in one long
column beside the table: "it seems suboptimally arranged. The Odds & Why
headers blend in a bit too much", then "I wonder if the odds and why
sections would be better as collapsible sections"): `replayPanel` returns a
step in two parts. `say` goes beside the table (the action with its verdict
on the same line, the solve's mix, ODDS, the notes); `under` goes under the
table across the whole width (`.mh-under`): the WHY blocks two side by
side (`.mh-whys`), on the river WHY beside SIZES. The top and the WHY blocks use ONE grid template
(`--mh-cols` on `.mh-replay`: two columns of one width, one column under
954 px of room), so the table stands over the first WHY block and the
words and ODDS over the second, edge on edge (Pan, the same day: "align
the top sections ... with the why boxes below"); keep the two on that one
template, and the table no wider than its column. The arrows and street
dots (`.mh-strip`) sit right under the table, inside its column
(`.mh-left`), over the WHY blocks (Pan, the same day: "directly below the
table, above the WHY sections ... I don't think it'll move"): nothing over
them changes height, so they are in one place at every step of every
hand. That line is ALWAYS one line (Pan, the same day: "Fit that all into
a single line"): `.mh-left` is a size container, and a column under 780 px
(his own is about 715 to 760) closes the gaps and shows the short street
names (PRE, END; `STRIP_NAME`'s `.c` and `.s` parts), one under 640 px the
first letters; after that the dots shrink (never wrap it). The table is
300 px tall (Pan, the same day: "make the table less vertically tall so
that the navigation line ... doesn't extend below the Odds box"): table
plus arrows end at 341 px, ODDS when facing a bet at 344; 300 is the least
that holds two seats with cards and badges, the board, the pot line and
two rows of chips (`ry: 32.3` and `chip` of the 'wide' shape in
`hand_table.js` go with that height, change them together). Only the step on screen is drawn
(`.mh-say`, `.mh-under`); no room is kept for longer steps, so the table of
streets comes right under what the step shows (Pan, the same day: "move
the hand history section at the bottom up ... No need to leave blank space
when Odds/Why aren't shown"). The arrows do not need that room, they are
over it. One thing must hold: a shorter step makes the page shorter, and
with the page scrolled further than it is then long the browser would
slide the arrows down under the pointer; `drawOpen` keeps that much empty
room at the very END of the page (a bottom margin on the panel, never
inside the hand) and gives it back when it can. Step and fold through
`drawOpen`, not `cell.innerHTML`. A
block is `blockHtml`: a band (`.bh`, a button) with the name on a lit tag
and what the block is about in plain ink, the rows under it. The band must
not be called `.hd`: `.mh-open .hd` is the street table's header and its
small spaced capitals were what made the headers blend in. A click on a
band folds ODDS, SIZES, ANSWER or every WHY block to the band alone with the block's
main numbers on it (`S.fold`, `readFold`, kept in the browser under
`gtopen-hands-fold`; open by default). Not tooltips: too much to read in
a box that goes away, and two WHY blocks could not be compared. In ODDS a
line (`.sep`) parts the call's rows, MDF and the bluffs. The user's own
bluff bet counts the chips they put in (`moneyAt`'s `did`), not the tree's
nearest size for it (a bet of 36.4% of the pot is solved as 36%, so a
raise to 7.5 over it was 7.42 in the tree). Page only.

## Open in Browse

OPEN IN BROWSE in an open hand (`browse` in `my_hands.js`, `openHandSpot` in
`app.js`) puts the hand's flop into Setup, builds, solves and opens Browse at
the user's decision with their cards picked. Its Bet sizing is WIDER than the
check's (Pan, 2026-12-17: the fields should match the hand "but also
include/enable other common bet sizes and lines"): `browseMenus(hand)` gives
`BROWSE_MENUS`, a ladder from 33 / 75 / 125 on every street with turn and
river leads down to the flop's two sizes alone, each with the hand's real
sizes on it (`handTree(…, wide)`: a real bet within 15% of a menu size takes
its place, `SAME_BET`, any other is added; a real raise is added beside the
menu's 60). The page builds them widest first and keeps the first one with
room (`roomFor`: the tree solves whole on the graphics card as it is now,
`vram_mb <= gpu_cap_mb`, or with no card has at most `CPU_ROOM` decision
points); a build the server refuses for memory is passed over without an
error (`buildTree({ quiet })`), and with room for none the check's own spot
is built as before. This is automatic on purpose, with no setting (Pan wants
none): a single-raised pot 100 bb deep with the whole top rung is over 70 GB
on a card, a 3-bet pot 16 GB, and each build takes under a second. The tree
is then not the check's, so a decision's stored `path` (action indices in the
check's tree) is not used: `browsePath` walks the job's own steps down the
tree that was built (an action by kind, a bet or raise by the nearest amount,
as `pick_action` does). The check itself keeps its small menus: it solves a
session's worth of flops.
