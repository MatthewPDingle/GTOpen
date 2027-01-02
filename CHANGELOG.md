# GTOpen change log

What changed in GTOpen, newest first, in plain words. The version you are running shows at the right end of the app's top bar.

## 1.149.0 - 2027-01-02

- On an Apple silicon Mac, solves with three players run on the Mac's own GPU too: Solve Postflop, "Other bet sizes" in Browse, reports and My Hands. On an M1 Max turns and flops take about a third of the time, for the same answers. A newer Mac can gain less, because its processor is faster.
- It covers different stacks and side pots, rake, tournament payouts, bounties, side games, locks and player models, and GTOpen picks the faster part of the chip by itself.
- My Hands checks flops that three players saw with more bet sizes on such a Mac, where its memory allows it.
- A flop with three players needs a lot of memory. One that does not fit solves on the processor as before, and BUILD TREE says so. Most rivers stay there too.
- This is in the copy you build from GitHub with `./start.sh`, and arrives the next time you start it. Nothing changes on other computers.

## 1.148.2 - 2027-01-02

- Flops with three players take a little less time to the same accuracy. On 37 random flops, 5% fewer rounds in all to 0.3% of the pot and 9% fewer to 0.2%. A round takes as long as before. Wide ranges gain most. With narrow ranges, as in a 3-bet pot, the gain is small, and a few flops take up to 16% more rounds.
- How: GTOpen now lets go of what it learned in the first rounds as fast as it has done with two players since 1.86.1. Those rounds are the worst guesses. Turns, rivers and four players solve as before. After a lock, a flop with three players takes about 4% more rounds than before.
- If you save a solve soon after a lock and open it again, it goes on about as well as if it had kept running, with two and with three players. In our tests with three players it took up to half as many rounds again before. Older saves still open.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to gag0712, whose pull request 742 this comes from.

## 1.148.1 - 2027-01-02

- Preflop Lab, games with a straddle: when everyone folds to the big blind, a player model made from hands with a straddle now plays the range it measured there. Until now GTOpen worked one out from the overall numbers, which folded far too often and had hardly any mixed hands.
- The models that come with GTOpen were made from hands without a straddle. They have no such range, and they play as before.
- This arrives the next time GTOpen is restarted (it rebuilds itself). A seat keeps the ranges it was given, so after that pick the model again on the big blind, and solve the game again.

## 1.148.0 - 2027-01-02

- Preflop Lab: a player model made from your own hands can now react to everything about a spot, not only to who raised and how big. That adds how many players limped or called, the stacks before anyone has raised, 3-bet or 4-bet, and whether the player raised before or only called.
- For example, a player who called a raise and now faces a 3-bet folds more than the player who raised. Until now both played the same range.
- The line under a seat's range says what it was moved for. None of the models that come with GTOpen has this, and they play as before.
- For whoever builds a model: docs/spot_rule.md has the format.
- This arrives the next time GTOpen is restarted (it rebuilds itself). A seat keeps the ranges it was given, so after that pick the model again on each seat that plays it, and solve the game again.

## 1.147.1 - 2027-01-02

- Preflop Lab without a graphics card: games without learned flop values now get to the accuracy you ask for. These are older saved games and games built by scripts. With deep stacks they could stop short of it: one with four players and 200 bb stayed at 0.0054 bb however long it went on, and now gets to 0.005 bb in 275 rounds.
- The processor used to skip every action that no hand took at the moment, and all the play behind it. That play stayed old, and the accuracy check found a gain in it that was not there.
- A round takes longer now, so a game that had no such trouble can take up to half as long again. New games have learned flop values and never skipped anything, and graphics cards do not either: nothing changes for them.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to gag0712, whose pull request 746 this is.

## 1.147.0 - 2027-01-02

- Preflop Lab without a graphics card: games of four and more players solve about twice as fast, to the same accuracy. On an M1 Max a five-handed game 40 bb deep with limps takes 3.5 seconds instead of 7.2, and a six-handed one 100 bb deep 3.3 minutes instead of about 8.
- Most of that time went into the pots that four and more players see. Each was worked out on 1,024 sample deals in every round. Now a round reads only some of the deals, other ones each time, as it does on a graphics card, and a pot that hardly ever comes up reads the fewest. Closer to your target a round reads more of them, and if a game gets no closer, all.
- What you read off a chart is still worked out on every deal. The accuracy on screen leaves out some deals of the rarest pots: near your target it is what it would be on every deal, to about 0.000001 bb.
- A game you solve again does not come out with the same last digits as before. Two solves to the same accuracy never did.
- Games of two and three players take as long as before, and so do all games on a graphics card.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to gag0712, whose pull request 743 this is.

## 1.146.2 - 2027-01-02

- Tournament games near the money with many players at other tables: a player who is left with almost nothing, under about a hundredth of a big blind, now gets the right prize. It was too low before, by as much as the smallest prize paid. Games with stacks typed to two decimals were right already. It mattered most for a player in the blinds typed as just over the blind, such as 1.001 bb. If you have such a game, build and solve it again.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Building and solving take as long as before.

## 1.146.1 - 2027-01-02

- Preflop Lab without a graphics card: GTOpen works out what the flops are worth a little faster, with the same answers. Solving a cash game takes 2 to 3% less time on the PC we measured. Tournament games take as long as before there.
- With a graphics card it helps where "trust the read" is below 100%, because the processor works out the flops there too: 3 to 4% less time. Other solves on a card take as long as before.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to gag0712, whose pull request 740 this comes from.

## 1.146.0 - 2027-01-02

- Preflop Lab, tournaments: you can now enter every stack at the other tables, not only their average. Type them in Their stacks under Advanced tournament settings: `35, 22, 3x18` is five players, three of them with 18 bb. One number is still the average of all. It matters most near the money, where a player about to bust at another table lets you shove more.
- A saved game shows the stacks it was built with. It showed only their average before.
- BUILD GAME is much faster for big tournaments. On a small test machine, a game near the money with eight different stacks at the table took 3 seconds instead of 12. Solving takes as long as before.
- This needs the new server part: restart GTOpen (it rebuilds itself). Thanks to gag0712, whose pull request 732 this comes from.

## 1.145.2 - 2027-01-02

- Short stacks in a tournament with three players: the Preflop Lab really plays the next three hands out now, where it estimated them before. Ranges move most in the small blind. With 6, 9 and 4 bb it shoves 67% of its hands when the button folds, not 63%. With 3, 5 and 8 bb it shoves 64%, not 74%. Building such a game takes up to about two seconds longer, and solving is as fast as before.
- This needs the new server part: restart GTOpen (it rebuilds itself), then build and solve the game again. Thanks to iseeulie, who found the difference (issue 679).

## 1.145.1 - 2027-01-02

- Tournament games in the Preflop Lab: folding before two players who are all-in is priced more exactly. GTOpen now counts which hands the two can hold together. If one has aces and the other calls with aces or kings, only one pair of aces is left but all six pairs of kings. Counting them equally made a split too likely and could make folding look worse than it is. Most spots move by less than 1%.
- Short stacks in a tournament, where the Preflop Lab looks a few hands ahead: when three or more players go out in one hand, the next hands of the last two are played out as they should be. Until now folding AA behind four all-ins could look better than calling. Such hands are rare.
- This needs the new server part: restart GTOpen (it rebuilds itself), then build and solve the game again. Thanks to iseeulie, whose pull requests 716 and 723 these are.

## 1.145.0 - 2027-01-02

- My Hands: while a flop is solved that takes a while, the line beside STOP says about how long it still takes, "about 3 min left". Hold the mouse on it to see how close the solve is and where it ends. With one hand to check, or on the last flop of many, nothing said that before. Flops of three players take minutes each.
- It is a guess from how the solve has gone so far, like the one beside a solve on Setup, and it shows from the second accuracy check on. A flop that takes seconds says nothing.
- This needs the new server part: restart GTOpen (it rebuilds itself). Thanks to gag0712, whose pull request 725 this comes from.

## 1.144.0 - 2027-01-02

- My Hands: WHY works on flops that three players saw. At each of your decisions after the flop, under the table, your play is compared with the others the solve has: a bet with a check, a raise with a call or a fold, a call with a fold. It goes by what the other two do after it: both fold, one of them stays in, or both do. For each you see how often it happens, what the two plays make then in big blinds, how often you are ahead and what the others mostly have. Where your play lost chips, the best one comes first.
- Practice shows the same after your answer when you play against a three-player solve. On a big flop it can take some seconds the first time. You can go on without waiting for it.
- After a call with a player still to act behind you, WHY shows how often that player folds or stays in, and what your call makes then. When nobody acts behind you it shows what you are up against; the price of the call is in ODDS, as before.
- A play the solve makes less than 5% of the time is left out, because what comes after it was never solved. The hand says so. If you made such a play yourself, My Hands solves on for it and does explain it.
- Three-player hands you checked before: open one and press WHY under it. That solves the flop again, which takes as long as it did the first time.
- On the first street of the very biggest spots Practice has no WHY, the same as Browse.
- This needs the new server part: restart GTOpen (it rebuilds itself). Thanks to gag0712, whose pull request 720 this comes from.

## 1.143.3 - 2027-01-02

- Two players with tournament stacks in millions of chips, such as 7,230,547 in the pot and 23,253,439 behind: nobody can raise over an all-in any more. In some of these spots Browse offered the player who faces an all-in **All-in** once more, next to **Call**. Both are the same play, so the answer was split: Call 14% and All-in 14% where it is Call 29%. What rounding leaves of a chip had counted as a stack. Spots in bb never had this, and nothing changes in them.
- Such a spot you have saved opens as it was solved, with both. Solve it again for the plain answer.
- Other bet sizes in Browse, three players, on a graphics card: faster where one of the three has folded before the decision on screen. The card does no more work for the player who is out. The answers are the same.
- Browse, two players: locking a whole range with **Least exploitable** where that player can only check no longer moves the whole solve from the graphics card to the processor. The answers were right, only slow.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to gag0712, whose pull requests 713, 714 and 721 this comes from.

## 1.143.2 - 2027-01-02

- Browse, over a slow connection such as a phone away from home: after SOLVE or UNDO under "Solve further", a quick click on the next step could show the numbers from before it. They are always the new ones now.
- Refresh the page to get this.

## 1.143.1 - 2027-01-02

- ODDS in tournament hands says why EQR can be over 100% with no betting left: when you often split the pot, half of it is worth more than half of winning it all. The numbers are as before. Refresh the page to get this.

## 1.143.0 - 2027-01-02

- Browse: stepping through a line is much faster on big flops and with three players. GTOpen keeps the decisions you have seen and works out the likely next ones while you look at the one on screen. On a big flop in our test a step took 0.2 to 0.6 seconds and now mostly takes about 0.04.
- With three players, a decision that is not ready yet shows how the hands play first. The EVs follow when they are worked out.
- A lock, a new solve or "Solve further" drops what was kept. When it was done in another window, this one sees it as soon as you stop clicking.
- Refresh the page to get this. Thanks to Thomas-MMJ, whose pull request 722 this comes from.

## 1.142.0 - 2027-01-02

- ODDS in My Hands and Practice, for tournament hands: how often a call has to win, how often a bluff has to work and how much of your range has to go on count the prizes now, bounties too. The line beside each number has the sum in chips and what the prizes add: "29% in chips, +7% for the prizes" means the call has to win 36% of the time. Until now ODDS had the sum in chips alone.
- Side games the same way: winning the pot also decides what you win or pay in the side game, and ODDS counts that.
- EQR is there in both, as a share of what the pot is worth to you. The lines add up as they do in a cash game: what you get less what you need is what the call makes more than the fold.
- The pot odds Practice shows before you answer follow the same sums.
- Hands you checked before show the sums in chips, as until now. Press ODDS under the opened hand to add the rest. It solves that hand's flop again.
- This needs the new server part: restart GTOpen (it rebuilds itself). Thanks to gag0712, whose pull request 726 this comes from.

## 1.141.0 - 2027-01-02

- Browse on a phone is one screen now. The line, the hand grid, the hand you tapped and the action buttons are all in sight, and nothing scrolls.
- Tap a hand and its numbers show right under the grid: how often it takes each action, its EV, its equity and each combo. Tap them for all the details and for WHY.
- Tap an action to go on. When the turn or river comes, the cards open by themselves. Tap a box of the line to go back.
- Everything else is behind the "⋯" button: equity graph, filters, Why, Compare, blockers, runouts, node locking, the bet size tools and Drill here.
- The bar at the top is one short row on every tab. Tap the name of the tab for the other tabs. In Browse the dot at the right opens the solve: its progress, SOLVE and STOP.
- Held sideways the grid is on the left and the rest beside it.
- On a computer and on a tablet the page is as before. Refresh the page to get this.

## 1.140.0 - 2027-01-02

- Browse: click TURN or RIVER in the line at the top and the cards open right there. Pick another one and you stay at the same decision, on the new card. Before, the click took you back to the deal and the cards were in the panel on the right.
- Under the cards are two buttons: TURN REPORT or RIVER REPORT, and one that goes to the point just before the card, as the click did until now.
- Esc, a second click or a click anywhere else closes it. The deck in the panel now marks the card of your line too.
- Refresh the page to get this. Thanks to Thomas-MMJ, whose pull request 719 the idea comes from.

## 1.139.0 - 2027-01-02

- Preflop Lab: pots that three players can win are worked out almost exactly, to about a thousandth of the pot. All three hands and the board are dealt from one deck. Until now these pots went by an estimate that was off by 1 to 3% of the pot on average, and by far more where three strong ranges meet.
- It matters most when you face an all-in and a call. When the button shoves 10 bb, the small blind calls and you have 4 bb in the big blind, you now call with 70% of hands instead of 60%.
- This is on for every new game: cash, tournaments, antes, side games, different stacks, on the processor and on graphics cards. The box "exact 3-way equity" is gone. It did the same, but the first game with it took minutes to build and rounds took several times as long.
- Without a graphics card, games with three or more players solve faster than before. With one they take about as long.
- Pots with four or more players still go by the estimate, and flops that three players see keep their learned values.
- Games you saved keep the estimate they were solved with, and RE-SOLVE goes on with it. Build the game again to get the new numbers. Only a game built with the old box goes on with the new numbers, which are practically the same as its own. The small tags under "4 · MODEL" say which a game has.
- This needs the new server part: restart GTOpen (it rebuilds itself). Thanks to gag0712, whose pull request 705 this comes from.

## 1.138.2 - 2027-01-02

- The Preflop Lab solves games with learned flop values (every new game has them) in about half the rounds, to the same accuracy. To 0.005 bb a six-handed 100 bb game with limps takes 750 rounds instead of 1,650.
- How: what a flop is worth depends on the hands that get there, and those change while the game solves. GTOpen now works the flops out again every 5 rounds and not every 50, so the solve runs after old values for less time.
- With "trust the read" below 100% on a graphics card the processor works out the flops, which takes longer. There it happens every 25 rounds.
- Solving a game again gives slightly other numbers than before, just as close to the answer.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to gag0712, whose pull request 693 this comes from.

## 1.138.1 - 2027-01-02

- Preflop Lab, tournament games: all-ins with three or more players and different stacks are now worth closer to what they really pay. When you lost the main pot and a side pot, GTOpen counted too often that the short stack had won the main pot. In truth one player often beats you both, the short stack is out first, and you get the better prize.
- This mostly changes the last player to act, after a shove and a call. In our largest example (button 10 bb, small blind 4, big blind 9, prizes 50, 30 and 20) the big blind now calls with 30% of hands instead of 18%. Counting every way the three hands can be dealt gives 31%.
- A smaller error stays in such pots, mostly because a split pot between three players still counts as part of a win. Cash games and winner-take-all payouts play as before.
- Solves take as long as before without a graphics card. With one, tournament games with different stacks take a few percent longer at most.
- Tournament games you saved open as before. Solve them again to get the new play.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to iseeulie, who found the error and sent the examples (pull request 680).

## 1.138.0 - 2027-01-02

- The lists of saved solves (SETUP) and saved games (Preflop Lab) say how much of the disk each save takes and from which day it is, the newest first. A big flop or a game with many players can take hundreds of MB.
- DELETE beside each list removes the save you picked for good, after a question. What you have open stays open. Until now you had to look for the files in the "saves" folder.
- In the Preflop Lab you now pick a saved game and press LOAD, as for saved solves. Picking one opened it at once before, so there was no way to pick one for DELETE.
- It also works with GTOpen open in two windows: a save that is being written or read is not deleted, the question is about the save as it is at that moment, and a window that still has a deleted solve open asks before it lets go of it.
- This needs the new server part: restart GTOpen (it rebuilds itself). Thanks to gag0712, whose pull request 708 this comes from.

## 1.137.2 - 2027-01-02

- Tournaments, three players on the flop: when two go out in the same hand, the one who had more chips before the blinds and antes finishes higher. GTOpen went by the chips left after them, which was wrong with a big blind ante. All-ins change by 1 to 2 points. Send the flop from the Preflop Lab again to get it.
- SEND TO POSTFLOP with three players keeps the pot and the stacks exact. They were rounded to cents, so a player with one chip left could count as out.
- A knockout game with a different bounty for every seat stays a knockout game when you refresh the page or load it. It came back as a mystery bounty game with other bounties.
- Mystery bounties: a 0 at the end of the payouts is not a paid place. It was counted as one, so bounties were on before the money.
- Preflop Lab: blockers count when two players are left and a folded player put in more than the shorter stack. It only comes up with stacks of a few big blinds at the table.
- Restart GTOpen to get this (it rebuilds itself). Thanks to iseeulie, whose pull request 694 this comes from.

## 1.137.1 - 2027-01-02

- Practice: DEAL deals from the spot or game that is open at that moment. If you had opened another one in a second window or on a phone while the Practice page was on screen, the round was named after the old one and its seats, and the hands came from the new one.
- A round from the Preflop Lab says so when another game is opened in the middle of it, as a round from a solve already did. Before, it went on with hands of the other game.
- Nothing to restart: refresh the page. Thanks to gag0712, whose pull request 695 this comes from.

## 1.137.0 - 2027-01-02

- Preflop Lab: tournament games now count the blinds to come. When somebody at the table has 12 bb or less, a new game plays the next three hands before it shares out the prizes. Before, 6 bb were worth the same to the player about to post the big blind as to the one who had just posted it.
- So a short stack shoves more hands right before its blinds. An example with nine players left: first to act with 6 bb, when everyone else has 12, it shoves 21% of hands now and 14% before.
- It switches on by itself. The tag "next 3 hands counted" under 4 · MODEL says when a game has it, and its tooltip says what it does. Games with bounties or a straddle do not have it yet, and saved games keep what they were solved with.
- BUILD GAME takes a few seconds longer for such a game. The solve takes about as long as before.
- This needs the new server part: restart GTOpen (it rebuilds itself).

## 1.136.0 - 2027-01-02

- "Other bet sizes" in Browse is solved on the GPU of an Apple silicon Mac when two players are in the spot, as Solve Postflop, reports and My Hands are. Three sizes on a big flop took 67 seconds instead of 182 on an M1 Max. A newer Mac can gain less, because its processor is faster.
- The answers are the same. Rivers and small turns stay on the processor, which is faster there, and so does what the box starts by itself when you open it.
- This is in the copy you build from GitHub with `./start.sh`, and arrives the next time you start it. Nothing changes with a graphics card or with three players. Thanks to gag0712, whose pull request 698 this comes from.

## 1.135.8 - 2027-01-02

- The model editor of the Preflop Lab says when "fold vs big raise" is not used: it needs its size in the second box and a number under "fold vs raise". Before, it was dropped without a word, also when you saved the player.
- Left empty, that box no longer shows the number for an ordinary raise. Players fold more to a bigger one, and how much more goes by its size. The tip on VS RAISE said one range is used against every open size. That was no longer so.
- "Derived" goes away under every box you type in, not only under some of them.
- Nothing to restart: refresh the page. Thanks to gag0712, whose pull request 702 this comes from.

## 1.135.7 - 2027-01-02

- Picking a board with the keyboard in Setup goes on from the card you just picked. Before, you lost your place after every card and had to press Tab all the way back to the next one.
- Escape closes the "display" menu in Browse. Before, the menu stayed open and Browse let go of the hand you had picked.
- Nothing to restart: refresh the page. Thanks to gag0712, whose pull request 703 this is.

## 1.135.6 - 2027-01-02

- My Hands counts the seven-deuce prize after the flop. When you check hands against a seven-deuce game of the Preflop Lab, flops between two players were solved as if there were no prize. So 7-2 itself got the wrong answer: on K94 the big blind was told to always fold it to a bet, and with the prize it nearly always raises. Other hands hardly change. OPEN IN BROWSE takes the prize along too.
- Flops with three players are still solved without the prize. The opened hand now says so.
- For a session you checked against such a game, press CHECK AGAIN.
- Preflop Lab, "trust the read" below 100% in a seven-deuce game: what the prize costs a player at a flop now goes by the hands that player really plays. Until now it went by the player model's hands, also where the player adapts. The EVs were off by about 0.01 bb; the play hardly changes. Only solves on the processor had this, and it needs a restart of GTOpen (it rebuilds itself).
- Thanks to gag0712, whose pull requests 691 and 692 these come from.

## 1.135.5 - 2027-01-02

- My Hands: when a check stops with an error while you look at another session, the message now names the session it is about, and that session still says it when you open it the next time. It used to show as if it were about the one on screen.
- A session that you deleted on another page (a phone, or a second window) is called that. My Hands said "This needs the newer GTOpen program: close GTOpen, start it again", which changed nothing, and the session stayed in the list. Now it goes from the list. A hand you were typing in for it is kept, and SAVE puts it into a new session.
- The time a flop takes is the average of those that were solved. Flops left out as too big for the graphics card were counted too, so a check looked faster than it was.
- Nothing to restart: refresh the page. Thanks to gag0712, whose pull request 688 this comes from.

## 1.135.4 - 2027-01-02

- Browse, two players: the note OLD SOLVE says that the numbers on screen are from before your last lock change. It now stays until you have solved again. It used to go when you refreshed the page or loaded a save, and a second window never had it, so old numbers looked like the answer to your lock. With three and four players it was right already.
- For the same time LOCKS ON / OFF is greyed and no old number stands beside a new one, also after a refresh: what your lock changed is not known yet.
- A spot that was never solved says NOT SOLVED after a lock, not OLD SOLVE. So does a spot after you move the trust level of a player model: until you solve again, every action is played equally often, and nothing said so.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to gag0712, whose pull request 690 this comes from.

## 1.135.3 - 2027-01-02

- EXPLOIT in Browse, two players: the best reply is clear again on a line the other player hardly ever takes. There it could show two actions as equally good, half and half, although one of them wins many chips more. The EVs beside them were right. With three players it was right already.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to gag0712, whose pull request 687 this is.

## 1.135.2 - 2027-01-02

- My Hands notices when you locked a decision in the Preflop Lab after a session was checked. CHECK THE NEW HANDS then checked only the new hands against the game with the lock and left the others as they were, so the totals added up two different games. Now it checks them all again, as it does for other raise sizes or another rake.
- A session checked against a game with locks says so: "locked decisions" stands beside the game's name, as "player model" does.
- A session that was checked against a game with a lock before this version is checked in full once more the next time you add hands to it.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to gag0712, whose pull request 689 this comes from.

## 1.135.1 - 2027-01-02

- Preflop Lab: games with pots of three or more players solve faster on a graphics card, most of them two to four times (measured on a rented test computer), and the answers are as accurate as before. While a solve is far from its target it reads only a few of the 1,024 sample deals, and it reads more of them in small steps as it gets closer. Until now it went from 64 straight to all of them.
- Bounty tournaments no longer get stuck short of their target: a solve that stands still reads more deals at once.
- The time left of these solves follows the steps.
- Big games on a graphics card that is short of memory are solved in parts sooner, and in fewer parts, which is 15 to 20% faster.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to Thomas-MMJ, whose pull request 678 this comes from.

## 1.135.0 - 2027-01-02

- Browse Postflop has a new switch in front of your locks: LOCKS ON / OFF. Solve, lock something and press RE-SOLVE. OFF then shows the play from before your locks, on every line, so you can see how the other player adjusts. It is instant: nothing is solved again and your locks stay. Hold L for a quick look.
- While it is ON, the percentages on the actions and the EVs beside the equity graph show the old number before the new one, like "48.8% → 83.7%".
- OFF is always the play without any lock or player model, however many you add after it. It works with two, three and four players, and a save keeps it.
- The old play takes up to half as much memory again as the solve, in main memory only. When there is no room for it, the solve runs as before and the switch says why OFF is greyed.
- A save that holds the old play does not open in an older GTOpen.
- This needs the new server part: restart GTOpen (it rebuilds itself).

## 1.134.2 - 2027-01-01

- With an NVIDIA graphics card, the first solves after an update no longer wait while the card is made ready. GTOpen now does that by itself, in the background, right after it starts. On a rented test computer with a slower card a six-handed Preflop Lab game then began in under half a second instead of 14, and a river in under a tenth of a second instead of 1.4.
- It takes one to two minutes after an update, or the first time on a new computer. Every other start is as quick as before. You can press SOLVE at any time: GTOpen then stops preparing and gives the solve the whole card.
- If you build GTOpen yourself, this needs NVIDIA's compiler 12.9 or newer, because older ones forget what they made. To get the newest, run the README's `pip install` line for it once more, with `--upgrade` at the end.
- The answers and the speed of the solves are the same. Nothing changes on AMD cards, on a Mac or without a graphics card.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to Thomas-MMJ, whose pull request 677 this comes from.

## 1.134.1 - 2027-01-01

- On an Apple silicon Mac, BUILD TREE now says when a tree is too big for the Mac's GPU: "too big for the GPU (22.3 GB free): solves on the CPU". Before, the page said "no GPU in use", and it also said so for some big trees that the GPU then solved.
- On such a Mac, a hand from My Hands that you open in Browse can now get more bet sizes, because GTOpen counts more exactly what fits the GPU.
- While the GPU gets ready for a solve, the top bar and the line under SOLVE no longer say "CPU". They name the GPU or the CPU once one of them has started. This also goes for graphics cards.
- Three players with "Solve on" set to CPU, on a computer with a graphics card: the line under SOLVE no longer says "starting GPU…" for the whole solve.
- The first two arrive the next time GTOpen is restarted (it rebuilds itself).

## 1.134.0 - 2027-01-01

- My Hands: a decision that says NOT CHECKED, because the solve hardly ever makes the bet or raise you faced, now has a CHECK IT ANYWAY button. It answers your decision against two kinds of player: a balanced one, who makes that bet with strong hands and bluffs, and one who makes it with strong hands only.
- The new ANSWER block shows what each choice earns with your cards against either player, in bb more than a fold, and says what to do: "fold either way", or "call if they bluff too, fold if they only have strong hands". Point at the name of a row to see the hands it is about, and how often your cards win against them.
- It solves the hand's flop again and then your decision twice, so it takes a few times as long as one hand of a check. It does not change what the hand counts as lost. Flops that three players saw do not have it.
- This needs the new server part: restart GTOpen (it rebuilds itself).

## 1.133.1 - 2027-01-01

- Other solvers are no longer named in GTOpen. Everything you could bring over still works, under plainer names: "Folder of ranges…" in the Preflop Lab, "Tree from another solver…" in Setup, and AGGREGATION CSV in Reports.
- Nothing to restart: refresh the page.

## 1.133.0 - 2027-01-01

- My Hands: ODDS now also shows at a decision with no bet to call, when the other player checks to you or you are first to act after the flop. It has your equity and your EQR, with the sum written out: "66% equity × 95% = 62% of the 39.5 pot: your bet earns 24.7 bb".
- EQR here is what your cards earn from the pot by the solve's best play, as a share of what their equity alone is worth. It is the same EQR as in Browse. Over 100% means the betting to come earns your cards more than their equity, under 100% means it costs them. The tooltip on EQR says so.
- A river check that ends the hand gets all of its equity, so its EQR is 100% less rake, and the line says "after rake".
- Practice shows the same two lines after your answer.
- Nothing to restart: refresh the page. A hand checked before version 1.53 gets the lines from the ODDS button under the hand.

## 1.132.6 - 2027-01-01

- My Hands: the tip on "The solve" no longer cuts off its last column. With a long action name, such as "All-in 100 (1397%)", the "Gives up" numbers ran out of the box. The tip now grows as wide as its table needs, and on a phone the action's name wraps.

## 1.132.5 - 2027-01-01

- On an NVIDIA or AMD graphics card, three-player solves and Preflop Lab solves start a few thousandths of a second sooner from the second one on, because GTOpen keeps its loaded programs on the card. You notice it at most when many small spots are solved one after the other.
- That takes up to 5 MB of the card's memory while GTOpen runs. The answers and the speed of the solves are the same.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to Thomas-MMJ, who built it (part of pull request 666).

## 1.132.4 - 2026-12-31

- Preflop Lab on a graphics card: a new game with three players or more now says about how long it still takes from its third accuracy check on, soon after the start. Before, it said nothing until its last and slowest part had begun. A six-handed 100 bb game that takes 108 seconds on a Radeon RX 9070 XT says it from second 7 on instead of second 50.
- It is a rough guess. On the games we tried it was off by about a third on average. At worst it said a third of the time that was really left, or twice as much.
- Solves take as long as before, and the answers are the same.
- This arrives the next time GTOpen is restarted (it rebuilds itself).

## 1.132.3 - 2026-12-31

- Three-player solves after the flop run faster on a graphics card. On an RTX 5090 a round of a tournament turn takes 6 milliseconds instead of 39. In cash games rivers and a big flop ran about 1.5 times as fast, and turns 1.2 to 1.5 times.
- Over 24 flops we solved with the old and the new version, the new one reached the same accuracy in about a fifth less time. On a few flops the accuracy now improves less evenly from check to check, and such a flop can need some more rounds. A solve still stops at the accuracy you set.
- Three-player tournament spots with very wide ranges used to go to the processor on AMD cards and older NVIDIA cards. They now fit on the card.
- The first solve after this update starts about two seconds later. After that it is as quick as before.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to Atatapupu, who built it (pull request 662).

## 1.132.2 - 2026-12-31

- The Preflop Lab solves big games two to three times as fast without a graphics card. On a 16-core PC a six-handed 100 bb game took 20 seconds instead of 68, and a six-handed tournament game 6 instead of 12. On a computer with four threads they took about half as long.
- The accuracy check gains as much. Small games with two to four players take about as long as before, and so do solves on a graphics card.
- The answers are the same, to the last digit, and your saves open and continue as before.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to Atatapupu, whose pull request 653 this comes from.

## 1.132.1 - 2026-12-31

- Two players on a graphics card: a big flop that does not fit on the card in one piece gets going sooner. On the card we tried, a flop with 3.7 million decision points finished its first round after 5.5 seconds instead of 7.8, and went on after STOP in 11.2 seconds instead of 13.9.
- An ordinary flop feels the same, because GTOpen already does this work in the background. The solve itself runs at the same speed as before.
- The answers are the same, to the last digit.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to Atatapupu, who built it (pull request 654).

## 1.132.0 - 2026-12-31

- Preflop Lab: new games now count the cards of players who folded. Players mostly fold low cards, so the players still to act hold high cards more often, and a late raise gets called more often than GTOpen used to think.
- It matters most for the blinds with short stacks. Example: a final table with eight players and 10 bb each, everyone folds to the small blind. It used to go all in with 80% of its hands and now does with 73%. Dealing real cards says about 70%. In a 100 bb cash game the difference is small.
- We checked it on 100 million dealt hands of an eight-player, 10 bb game. The chance that an all-in gets through was up to 4 points too high. Now it is within half a point.
- There is nothing to set. A solve on a graphics card takes about 5% longer on average, and on the processor a round takes as long as before. The tag under 4 · MODEL reads "blockers + folded cards" for a game that counts them. A saved game keeps its answers: press BUILD GAME for one with folded cards.
- What is not counted yet: the flop itself, and a spot sent to the postflop solver. Folded low cards also make high flops a little more likely.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to sietseromijn, who asked for it (issue 651).

## 1.131.0 - 2026-12-31

- Solves with four players after the flop can now run on an NVIDIA graphics card. GTOpen uses the card by itself where it finishes first: flops, turns, and tournament rivers that are not very small. Cash rivers stay on the processor, which does them in a moment.
- On an RTX 5090, against the faster processor code of 1.130.6 on 16 cores: turns with wide ranges run about 2 to 3.5 times as fast, tournament turns about 3 to 7 times, and a flop with a few hands per player about 5 times. An all-in-only turn gains the least, about 1.7 times. The accuracy is the same.
- In Setup, "Solve on" under Advanced lets you pick the card or the processor yourself. It only shows with an NVIDIA card.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to Atatapupu, who built it (pull request 563).

## 1.130.9 - 2026-12-31

- A three-player flop over GTOpen's size limit is now refused at once. Before, BUILD could work for 15 seconds and take 13 GB of memory before it said no.
- Three-player flops build faster and in less memory. One with a bet and a raise size on every street took 0.2 seconds instead of 1.4 on a computer with four threads, and its betting takes about 1 GB less. The largest flop we tried needed 5.9 GB while it was built, instead of 13.2.
- The solve itself takes as long as before, and the answers are the same. Saves from older versions open as usual.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to Atatapupu, who built it (pull request 640).

## 1.130.8 - 2026-12-31

- Two players: solves after the flop are faster on the processor. On a PC with 16 cores a turn takes a quarter to a half less time and a flop 10 to 20% less. On a computer with four threads, turns take a third to a half less, flops up to a fifth less, and rivers gain too.
- This helps computers without a supported graphics card, and the solves GTOpen always does on the processor. Solves on a graphics card run at the same speed as before.
- The answers are the same, to the last digit, and your saves open and continue as before.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to Atatapupu, who built it (pull request 637).

## 1.130.7 - 2026-12-31

- Three players: solves after the flop are faster without a graphics card, because the processor now shares out the betting among its cores and not only the cards still to come. Until now a river used one core. On a 16-core PC rivers were about 3 times as fast, turns 1.5 times and flops 1.1 times.
- Browse is a little quicker on a three-player turn, also when the solve ran on a graphics card.
- The answers are the same, to the last digit.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to Atatapupu, who built it (pull request 639).

## 1.130.6 - 2026-12-31

- Solves with four players after the flop are faster on the processor, cash and tournaments, because all its cores now share the bets of the street you start on. Until now a river used only one core. The accuracy checks are faster for the same reason. The answers are the same, to the last digit.
- Together with 1.130.3, on a processor with 16 cores: a cash river with wide ranges runs about 9 times as fast as before, turns about 2 to 3 times, and a flop with a few hands per player about twice.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to Atatapupu, whose pull request 638 led to it and whose test came with it.

## 1.130.5 - 2026-12-31

- Postflop Reports: the files for a spreadsheet keep two bet or raise sizes apart when they are almost the same, such as 33.3% and 33.33% of the pot. Both read "Bet 3.33 (33%)", and until now the files left one of them out or gave both the same numbers. The larger one now reads "Bet 3.33 (33%) #2".
- The numbers on the page were right, and files with other sizes are the same as before. Refresh the page to get this.

## 1.130.4 - 2026-12-31

- Preflop Lab, folder of ranges: a folder picked from inside a set of ranges could open as the wrong play. With `vs_3bet` picked by itself, the button's 4-bet showed as an open and its call as a limp. GTOpen now skips files that do not fit the name of the folder you picked.
- Some folders look the same inside a set and at its top, like `BTN`. The window then asks you to pick the bigger folder, if there is one. Picking the top folder always worked, and still does.
- It also reads a few more names, like `RFI/BTN_fold.txt`.
- Refresh the page to get this.

## 1.130.3 - 2026-12-31

- Cash solves with four players after the flop are 1.2 to 1.5 times faster on the processor. After a fold to a bet GTOpen worked out the same pot twice, and now it does so once. The answers are the same. Tournament solves and very small ranges take as long as before.
- Browse opens four-player decisions faster too. On a computer with four threads, the first decision of a wide turn takes 1.4 seconds instead of 2.5, and that of a river 0.02 instead of 0.1.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to Atatapupu, whose pull request 634 led to it.

## 1.130.2 - 2026-12-31

- Preflop Lab: solves on the graphics card are a little faster, 3 to 10% in nearly every game we timed on our older test card (Tesla T4): cash, tournaments, bounties and side games, also when a big game goes through the card in parts.
- The answers are the same, to the last digit.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to Atatapupu, who built it (pull request 635).

## 1.130.1 - 2026-12-30

- Preflop Lab: big tournament games now solve on the graphics card even when they do not fit in its memory. They go through it a part at a time. Until now such a game went to the processor, which takes many times longer. The same goes for bounties, squid, stand-up and seven-deuce games, a seat prize, players with different stacks, and games where you set how far to trust the read on a player.
- An example: an eight-handed final table with limps, 3.1 million decisions, now runs in 7 GB of card memory. A round takes about 2 seconds on our older test card (Tesla T4), against 40 to 50 on a processor with four threads.
- Tournament and side games that only just fit on the card go in parts too when that is faster. A nine-handed game took 0.5 seconds a round instead of 1.2.
- The answers are the same. Games that fit easily, and cash games with equal stacks, solve as before.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to Atatapupu, who built it (pull request 623).

## 1.130.0 - 2026-12-30

- Preflop Lab: games where nobody posts a blind and everyone pays the same ante (a boot). Set the small and the big blind to 0 and the ante to what everyone pays. The seat after the button acts first and may check, and a flop can come without a bet. For 3 to 9 players.
- The ante is paid on top of the stack, as before: for a table where everyone sits down with 100 and pays 1 of it, set the stack to 99.
- Refresh the page to get this. Thanks to AV3RG, who wrote it (PR 615).

## 1.129.0 - 2026-12-30

- Preflop Lab: open a folder of your own preflop ranges, one `.txt` file per action. Pick **Folder of ranges…** under "Ranges from", choose the folder or drop it in, check what was found, and press OPEN RANGES. Then follow the hand action by action, as with a solve.
- GTOpen reads the line of play from the names of the files and folders, in the ways players and range libraries write it: `BB_vs_BTN_call.txt`, `BTN_2.5bb_BB_Call.txt`, `UTG/Raise/BTN/3bet.txt`, `LJ2bets/HJfolds/CO_raise.txt`. A file whose name it cannot read is skipped, and the window says why.
- **copy range** takes a range to Setup with every single combo. COPY CHART FOR A PLAYER MODEL lets you paste a chart into a player's ranges.
- Your own solve stays as it was, and you can switch back to it at any time. The folder stays open until you reload the page.
- A refresh of the page is enough. Thanks to Atatapupu, who built it (pull request 627).

## 1.128.0 - 2026-12-30

- Postflop Reports: the small arrow beside FLOPS AS CSV has two more files for a spreadsheet, for two players.
- COMBOS AS CSV has a line for every exact hand of both players on each flop: how often it gets there, its EV and equity, and how often it takes each action and what each is worth. It is there at the start of the flop and after the first check. A report made before this version has to be run again for it.
- AGGREGATION CSV has a line per flop in the column order of other solvers' aggregation reports, for sheets and scripts made for those. It works at every decision on the flop, on older reports too.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to Atatapupu, who built it (pull request 628).

## 1.127.2 - 2026-12-30

- Preflop Lab: who may limp and who may cold call is now set by clicking the seats, which are always in view. A lit seat may. The tick box in front is everyone or nobody, so limps from the small blind only are one or two clicks. A dash marks a seat that has no such choice, and its tip says why.
- The two lines sit right under the raise settings. They replace the two lists at the bottom of the form.
- Your scenarios and saved games open as before. Refresh the page to get it.

## 1.127.1 - 2026-12-30

- Preflop Lab: one tidy row between the action strip and the hand grid, exactly as wide as the grid. On the left: Strategy or EV, and how far to trust the numbers. On the right: **node locking** and **copy range**.
- The yellow bar "Preview · iteration 1841 · gap …" is now a small PREVIEW tag, and the "old solve" bar is an OLD SOLVE tag with RE-SOLVE beside it. Point at a tag, or tap it, for the rest. The grid no longer moves down for them.
- NODE LOCKING is a button now, not a bar over the grid. It says when this decision is locked and which hands you picked. The box it opens is a third lower when it stands above the grid.
- Your locks have a line of their own, which is only there when you have locks or can undo one.
- Nothing else changed. A refresh of the page is enough.

## 1.127.0 - 2026-12-30

- For people who write scripts: the text commands of the command-line tool can now set single bets, in trees for two players. `add_line` gives a player a bet at one decision only, `remove_line` takes one away, and `clear_lines` starts over. The amounts are chips put in since the start. Without these commands nothing changes: the same trees, answers and saves.
- If `remove_line` finds no such bet, `build_tree` says so, so a mistyped amount does not go unnoticed.
- A save with such bets opens in the app like any other: Browse, WHY, solving on and SAVE keep them. The line under the SOLVE button says that a script set some of the bets, because SETUP cannot show them and a rebuild leaves them out. GTOpen before this version cannot open such a save.
- On a graphics card, a time limit in a script (`go 10 seconds`) now counts from when the card is ready to solve. Very short limits used to end before the first round.
- The manual is docs/upi.md. The note in the app arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to Atatapupu, who built it (pull request 617).

## 1.126.16 - 2026-12-30

- Linux with an AMD card: a copy of AMD's ROCm that you unpacked by hand now works with `HIP_PATH` alone. The start script handed it on only in part, so some copies could not be loaded and GTOpen solved on the processor, with the right answers but about five times slower. A normal install was never affected.
- When AMD's software is there but cannot be loaded, the page now says what is wrong with it. It used to say that it was not found.
- A sixth AMD card works, the first in a laptop: a Radeon RX 6800S with 8 GB.
- This arrives the next time you start GTOpen with `./start.sh`. Thanks to AV3RG, who found the cause (issue 483).

## 1.126.15 - 2026-12-30

- EXPLOIT in Browse takes half as long with three players, with the same numbers: on a small flop 0.7 seconds instead of 1.4 on a computer with four threads.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to Atatapupu, whose idea it is (PR 618).

## 1.126.14 - 2026-12-30

- Browse with two players answers about twice as fast on big flops, with exactly the same numbers. On a computer with eight threads the first decision of a big flop opens in 0.4 seconds instead of 0.8, and the list of next cards in 0.06 instead of 0.25.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to Atatapupu, who built it (pull request 611).

## 1.126.13 - 2026-12-30

- Tournament solves in the Preflop Lab are faster when players have different stacks, with the same answers: about a fifth less time on a graphics card, and a quarter to almost half less without one. Squid games gain too. Cash games take as long as before, and so do tables where everyone has the same stack and the same bounty.
- A big bubble game with different stacks opens about three times as fast.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to Atatapupu, who wrote it (PR 616).

## 1.126.12 - 2026-12-30

- Player models with two players are right again on computers without an NVIDIA card where GTOpen is the version for such cards, as the Windows app is. If you solved a spot further there before you turned a model on, the model moved the wrong hands: on one turn with a pot of 30 the first player's value came out as 3.6 instead of 1.7. If you saved such a solve, solve its spot again.
- The same could happen with a card that fails or is too full when you solve further.
- This arrives the next time GTOpen is restarted (it rebuilds itself).

## 1.126.11 - 2026-12-30

- Linux with an AMD card: `./start.sh` finds AMD's ROCm in more places, where its newest versions install it and wherever `HIP_PATH`, `ROCM_PATH` or `LD_LIBRARY_PATH` point. Until now it could miss it and build GTOpen for the processor only. The answers were right, but on the PC of the user who told us a flop took 50 seconds instead of 6.
- An AMD card works on Linux too: an RX 9070 passed all our checks there. The notes on AMD cards (docs/amd-cards.md) say how to set it up.
- This arrives the next time you start GTOpen with `./start.sh`. Thanks to juanda-097, who tried it and found the gap (issue 483).

## 1.126.10 - 2026-12-30

- On a graphics card the first solve of a flop with two players is nearly as fast again as before version 1.126.2, with the same answers. Since then it had taken 0.2 to 0.4 seconds longer on our RTX 5090 PC, because GTOpen keeps such a solve in full; now that costs less than 0.1. Solving further after that is as fast as before or faster.
- This arrives the next time GTOpen is restarted (it rebuilds itself).

## 1.126.9 - 2026-12-30

- SAVE of a solve after the flop takes about half as long and LOAD about a third less, with two and with three players. On a computer with four threads a big flop is saved in 3.4 seconds instead of 7.
- The files are the same to the last byte, so your saves open as before.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to Atatapupu, who built it (pull request 600).

## 1.126.8 - 2026-12-30

- Two players: a spot that is too big for your graphics card in full detail solves faster there, with the same accuracy. On our older test card (Tesla T4) flops took 2 to 9% less time and turns 8 to 20% less; the author saw 18 to 55% less on a newer one (RTX 5060). Spots that fit on the card are as fast as before.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to Atatapupu, who built it (pull request 597).

## 1.126.7 - 2026-12-30

- Four players: solves are faster on the processor, with the same answers to the last digit. In our tests rivers and turns took 30 to 50% less time, and tournament spots with side pots take about a third as long as before. Macs and very old PCs gain less.
- Browse reads four-player spots in about half the time.
- Four-player tournament spots with a large field open sooner.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to Atatapupu, who built it (pull request 601).

## 1.126.6 - 2026-12-30

- Three players: if the graphics card fails while its answer is copied back, you keep the solve you had. Until now that could wipe a saved solve that you had opened and were solving further, though not the save itself. We know of nobody it happened to.
- After such a failure the page no longer shows the accuracy from before it. Press SOLVE to go on, and it is measured again.
- This arrives the next time GTOpen is restarted (it rebuilds itself).

## 1.126.5 - 2026-12-30

- WHY is about two and a half times faster on flops with two players, and the chart in a hand's popup comes up sooner too. The answers are exactly the same as before.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to Atatapupu, who built it (pull request 599).

## 1.126.4 - 2026-12-30

- A spot you edit and build again is ready to solve a little sooner: on a big flop, picking up from the earlier answer takes about half as long as before (around 0.15 seconds less). Big flops on a graphics card save about as much. The answers are the same to the last digit.
- "Exact 3-way equity" in the Preflop Lab: the table that GTOpen makes once, for the first game built with it, takes about half as long to make.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to Atatapupu, who built it (pull request 598).

## 1.126.3 - 2026-12-30

- Three-player solves on a graphics card check their accuracy nearly twice as fast, with the same answers. On the older NVIDIA card we tested, turns and flops take about 5 to 12% less time in all.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to Thomas-MMJ, who built it (pull request 591).

## 1.126.2 - 2026-12-30

- Two-player solves give the right numbers with player models on. Browse could be off by up to a tenth of the pot, and by more or less depending on how closely the spot had been solved, because GTOpen rounded away what a hand hardly ever does, and a model goes by that. It now keeps such a solve in full where there is memory for it. That takes twice what Setup shows before the solve, and no more time: on the processor solves are even a little faster for it.
- Reports, size comparisons and My Hands do the same on a computer without a graphics card. With a card that takes the whole flop they already did.
- Where memory is short a solve is kept as before, and its values with models on stay rough. Fewer bet sizes or a later street help.
- A spot that you put a model on before this version: build and solve it again, then put the model on.
- This arrives the next time GTOpen is restarted (it rebuilds itself).

## 1.126.1 - 2026-12-30

- Reports: the keys of the WHY colours look like the one under Browse's hand grid now. In a flop report's WHY view and in the "kind of bet" grids of a turn or river report, each colour has a line of its own, with its name and what it means lined up in columns.
- Refresh the page to get it.

## 1.126.0 - 2026-12-30

- For people who write scripts: the text commands of the command-line tool now solve three players too. `set_players 3` switches, the seats are OOP, MID and IP, and each can have its own stack, bet sizes and locks. Saves go both ways between a script and the app.
- It uses your graphics card by itself where that is faster. The manual is docs/upi.md. The tool is not in the installers: build it as the manual says.
- Nothing in the app itself changes, so there is nothing to refresh or restart. Thanks to Atatapupu, who built it (pull request 568).

## 1.125.0 - 2026-12-30

- Browse, WHY view: the popup of a hand now has a small chart of the other player's range under its lines. It shows which hands each line is about, in the line's color: for a value bet, the hands that call it in red and the ones that fold but would have paid after a check in blue. Beside it is how much of the other player's range each line is. For spots with two players, on a computer or tablet (a phone's screen is too small for it).
- This arrives the next time GTOpen is restarted (it rebuilds itself).

## 1.124.7 - 2026-12-30

- Browse, WHY view: the key under the hand grid is easier to read. Each colour has a line of its own, with its name and what it means lined up in columns, in place of a run of text that broke wherever the line ended. On a phone it is one column.
- Refresh the page to get it.

## 1.124.6 - 2026-12-30

- Three-player solves on the processor give the right numbers with player models on. On a computer without a graphics card Browse could show values up to a third of the pot off, because GTOpen rounded away what a hand hardly ever does, and a model goes by that. It now keeps such a solve in full where there is memory for it, which takes twice what Setup shows and no more time.
- Without that much memory the solve is kept as before, and its values with models on stay rough. Fewer bet sizes, a later street or a graphics card help.
- A three-player spot that you put models on before this version: build and solve it again, then put the models on.
- This arrives the next time GTOpen is restarted (it rebuilds itself).

## 1.124.5 - 2026-12-30

- Two-player solves on a graphics card are faster, with the same answers to the last digit. On the older NVIDIA card we tested, turns take about a quarter less time (with very wide ranges about half), rivers about 15% less and most flops 5 to 20% less.
- A solve that GTOpen packs into smaller numbers, because the graphics card is short of memory, gains little.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to Atatapupu, who built it (pull request 572).

## 1.124.4 - 2026-12-30

- Three-player solves on NVIDIA graphics cards take about half the time they did, with the same answers.
- Two-player solves that GTOpen packs into smaller numbers, because the graphics card is short of memory, take about 8% less time.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to Thomas-MMJ, who built it (pull request 573).

## 1.124.3 - 2026-12-30

- Flop reports finish a little sooner: a report on eight single-raised flops took 26 seconds instead of 28 on an RTX 5090. Writing down each solved flop is 3.5 to 6 times faster with two players and 10 to 20% faster with three, but most of a report's time is solving. The answers are the same to the last digit.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to Atatapupu, who built it (pull request 580).

## 1.124.2 - 2026-12-30

- A big three-player solve on the graphics card could take up to four times the memory that Setup shows, and on a computer without that much the whole app could close and lose the solve. It now takes at most twice as much, and only where there is room. Elsewhere it solves in smaller numbers and stays at about what Setup shows.
- PCFR+ takes half as much memory again. With three players the app now says so when it does not fit, as it already does with two and four.
- This arrives the next time GTOpen is restarted (it rebuilds itself).

## 1.124.1 - 2026-12-30

- The Windows installer gets smaller again: from the next weekly release it should be about 31 MB (1.106.0 was 111 MB). NVIDIA's compiler no longer comes with it. The small programs that run on the graphics card are now made when the installer is built.
- The installed GTOpen should work with older NVIDIA drivers on every card up to the RTX 40 series: from early 2024 on, where it used to take one from 2025. An RTX 50 card needs one from 2025 as before. If your card was left out because of its driver, tell us how it goes.
- The first solve after you open the installed GTOpen starts a little sooner.
- If the installed GTOpen's files for the card are missing or damaged, it says so and what helps: installing it again.
- SHARE SOLVES works on Windows computers without an NVIDIA card. It used to leave out every flop there as too big for the card, without a word.
- Thanks to gag0712, who built it (pull request 564).

## 1.124.0 - 2026-12-30

- Preflop Lab: choose who may limp. **Limps** is now a list in place of the "allow limps" box: everyone, the small blind only, nobody, or the seats you pick. A seat that may not limp raises or folds when nobody has raised.
- **Small blind only** is for tournaments, where often no other seat limps. The game is 3 to 5 times smaller than with limps for everyone, so it needs less memory and solves faster. A 6-max 30 bb game with a big blind ante took 48 seconds on a processor instead of 220, and the small blind played almost the same.
- Your own scenarios and saved games keep limps on or off as they were. A GTOpen from before this version cannot open a saved game where only some seats may limp.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to sietseromijn for the idea (issue 567).

## 1.123.3 - 2026-12-30

- Preflop Lab: six-handed games solve 10 to 15% faster on an NVIDIA or AMD graphics card, the biggest ones gain the most. Eight-handed tournament games gain a few percent, two and three players take as long as before. The answers are the same to the last digit.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to Atatapupu, who built it (pull request 571).

## 1.123.2 - 2026-12-30

- Preflop Lab: games with six players or more solve about 10% faster on a graphics card, tournament final tables included. Games with two or three players take as long as before. The answers are the same to the last digit.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to Atatapupu, who built it (pull request 574).

## 1.123.0 - 2026-12-30

- Other bet sizes, the box in Browse that tries other sizes at the decision on screen, works with player models on in a three-player solve too: one, two or all three seats. Each model answers every size at its own price, and whoever has no model answers the models. The sizes in the solve are solved again beside the others so that the rows compare. A solve saved before this has to have its models put on again first.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to Atatapupu, who built it (pull request 569).

## 1.122.4 - 2026-12-30

- Three players: solves after the flop are faster on the processor, with the same answers to the last digit. In our tests rivers took 35 to 55% less time, turns about 30% less and flops 20 to 30% less. Macs and very old PCs gain less.
- Browse also reads three-player spots faster, whether they were solved on the graphics card or not.
- Three-player tournament spots with a large field open sooner.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to Atatapupu, who built it (pull request 570).

## 1.122.3 - 2026-12-30

- Preflop Lab: the EV view no longer holds up the rest of the Lab. A click on another decision, or SOLVE, used to wait until the EVs on screen were worked out, which takes seconds in a big game on a slower computer. Now the EVs stand back at once, and the chart works them out when you are done.
- With tournament payouts, bounties or a side game, the EV view counts from giving up the hand also where a player can check for free. The big blind after a limp used to be mostly red there, although a free check costs nothing.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to gag0712, who built it (pull request 565).

## 1.122.2 - 2026-12-30

- Solves after the flop are faster, with the same answers. On a graphics card two-player rivers take a little over half the time they did and two-player turns up to a quarter less. Three-player flops and turns take 10 to 15% less, three-player rivers 15 to 45% less. Two-player flops on the card take as long as before.
- On the processor, flops and turns take about 10% less time, for two players and for three.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to Atatapupu, who built it (pull request 560).

## 1.122.1 - 2026-12-30

- My Hands and reports no longer end early, without saying why, on a flop where neither player can do any better: rounding could make GTOpen take such a solve for a stopped one. This holds on the graphics card and on the processor.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to gag0712 for the fix.

## 1.122.0 - 2026-12-29

- Preflop Lab: choose who may cold call. The new **Cold calls** list under the scenario says everyone (as before), the big blind only, nobody, or the seats you pick. A seat that may not raises or folds against a raise it has not acted before, and the solve finds which hands raise.
- Such a seat still calls an all-in, or a raise that comes after its own limp or raise.
- Fewer callers make a smaller game that needs less memory and solves faster. With the hijack, cutoff and small blind on raise or fold, a 6-max 100 bb game without limps is a fifth of its usual size.
- **SAVE SCENARIO** keeps the choice, and so does a saved game. A GTOpen from before this version cannot open a game that uses it.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to Cardio200 for the idea (issue 558).

## 1.121.1 - 2026-12-29

- GTOpen is a much smaller download: the Windows and Mac installers should shrink to about half from the next weekly release, and a fresh copy from GitHub needs about half as much. The learned flop values of the Preflop Lab no longer carry the parts that never did anything. Every number they give is the same as before.
- Thanks to Atatapupu, who built it (pull request 557).

## 1.121.0 - 2026-12-29

- Preflop Lab: player models now fold more to a big raise than to a small one. One number used to stand for every size, so a solve against a model found that the smallest re-raise folds out just as many hands, and played little else. The numbers of a model are now for a usual size. A player with 45% in "fold to 3-bet+" who opened to 2.5 in the hijack folds 43% to a 3-bet to 8, 15% to one to 5 and 64% to one to 12.
- "Fold to 4-bet" works the same way. Its number is for a 4-bet to about 2.5 times the 3-bet, such as 20 bb over 8.
- Where a raise comes from counts too. The big blind folds less than the button to the same raise, because its call costs less. Everyone folds less to a raise from the small blind, and more to one from an early seat or over limpers. A button that opened folds more to a 3-bet than an early seat that did.
- An ante does not change how often a model folds.
- This goes for the measured types as well ("Data · Whale" and the others). They used to fold as many hands in the big blind against a small steal as anywhere else; each number is now for an ordinary raise of its sizes and moves from there.
- Hands you paint in the model editor do what you painted against every size. The other hands make up for them.
- Models and games you saved keep the answers they had. Generate a model again to give it the new ones. The counts are in docs/raise_sizes.md.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to gag0712, who built it (pull request 547).

## 1.120.0 - 2026-12-29

- Three players: flop reports work. Set up a three-player spot, open REPORTS and press RUN REPORT. The report solves the spot on many flops, in the queue like any other, and shows for each flop and each kind of flop how often every action is played and the EV and equity of all three players. You can walk the hand action by action, onto the turn and river too, and open any flop in Browse.
- Hand classes, Textures, Turn cards, In short, Compare and the CSV files work with three as well. A player who has folded shows a dash. A three-player report is compared with another three-player report.
- It uses the bet sizes from SETUP, also when each player has their own: the standard report sizes make a three-player game too big for most computers. Keep the sizes few. Three players take much longer than two, above all without a graphics card that GTOpen can use. Once the first flop is done the page says how much time is left, and STOP keeps the finished flops.
- Still for two players only: find the best bet size, player models and WHY.
- Your old reports open as before. A GTOpen from before this version cannot open a three-player report.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to gag0712, who built it (pull request 543).

## 1.119.1 - 2026-12-29

- Two-player solves after the flop take a little less memory, with the same answers. GTOpen no longer keeps numbers for a "decision" where a player can only check. A big flop needs 1 to 3% less memory and, on the processor, about 5% less time. Spots where the turn and river can only be checked shrink much more.
- Where nobody can bet on a street, Browse goes straight to the next card instead of showing Check, Check.
- Solves you saved before open and go on as they were. An older GTOpen cannot open solves saved by this version, and says so.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to loremcdmx, who built it (pull request 530).

## 1.119.0 - 2026-12-29

- Other bet sizes, the box in Browse that tries other sizes at the decision on screen, works in more spots. With three players, side pots and prizes included. After you locked hands: every lock stays as you set it, so the size a lock belongs to has to be in each menu (50+33). And with a player model on, two players only: the model answers each size at its own price, with Trust the read as you set it, and the sizes in the solve are solved again beside the others so that the rows compare. With three players, take the models off first.
- Bigger flops and turns are compared on the graphics card, which takes a fraction of the time. Small spots and rivers stay on the processor, where they are faster.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to Atatapupu, who built it (pull request 539).

## 1.118.0 - 2026-12-29

- Browse, two players: **Solve further** now says how far off the play on screen is, before you press anything. Rest at a decision or a card for a moment and the row shows it in % of the pot there: over 0.5% is rough, up to 0.3% is fine. A line that is hardly ever played can be rough in a good solve.
- SOLVE in that row now gets rare lines right. Before, it could stop short on a line that is hardly ever played, for example at 0.84% of the pot where it aims for 0.05%. It starts such a line afresh now, reaches its aim and is often faster too. Common lines go on from the solve as before.
- A triangle in the row warns when the hands on screen are leftovers, because an action on the way is taken less than 1% of the time. SOLVE finds the right play for those hands but cannot change them. Point at the triangle to read what to do instead.
- WHY says "less than 0.1%" where it said "only 0.0%".
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to gag0712, who found that rare lines stay rough and whose pull request 541 this is built on.

## 1.117.0 - 2026-12-29

- GTOpen can now solve on AMD graphics cards: two and three players after the flop, reports, My Hands and the Preflop Lab. On the two cards tried so far, a Radeon RX 9070 XT and an RX 6800 XT with Windows 11, that is 3 to 5 times as fast as the fast processor beside them.
- There is nothing to set. Before its first solve the card has to get a few small spots right. If it gets one wrong, or its driver crashes, GTOpen solves on the processor instead and says why.
- For now this is in the copy from GitHub, which finds the card and builds itself for it. The app you download solves on the processor on such a PC, as before.
- Other Radeons from the RX 5000 series on may work too. If you have one, [this page](docs/amd-cards.md) has a check to run: please tell us how it goes.
- Nothing changes with an NVIDIA card or without a card. Thanks to gag0712, who built it (pull request 498), and to switz, who tested it.

## 1.116.0 - 2026-12-29

- DRILL HERE works with three players. At a decision of a solved three-player spot in Browse, press it and PRACTICE deals you that decision again and again, each time with other cards, and the solve plays the other two. All three hands come as often as the solve brings them there, so your locks count too. As with two players, the button is missing at a decision you locked, where the solve hardly ever gets, while a solve is running, and after a change of your locks until you solve again.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to gag0712, who built it (pull request 531).

## 1.115.3 - 2026-12-29

- Preflop Lab: the two lines between the action strip and the chart are gone ("UTG to act, first to act" and the box for each seat), because the strip already shows who acts and what they face. Evidence and copy range now sit beside STRATEGY / EV, so the chart starts higher up. At the flop, and when everyone folds, that row still shows the players and the pot.

## 1.115.2 - 2026-12-29

- Setup: when undo brings back a range from before the solve you opened, a line under the grid says so. Building a tree for another number of players no longer takes that line away. It goes when you build a tree with that range.
- Refreshing the page is enough, no restart. Thanks to gag0712, who found and fixed it (pull request 525).

## 1.115.1 - 2026-12-29

- My Hands: on the river, when one of two opponents is all-in for less than the bet, the note on EQR in ODDS now explains the side pot. Before, it blamed the whole difference from 100% on rake.

## 1.115.0 - 2026-12-29

- Three players: each player can have their own bet and raise sizes after the flop. On Setup/Solve Postflop with Players on 3, tick "Separate sizes for each player" under Bet sizing: every player then gets a Bet row and a Raise row with their seat's name, as with two players. They start as a copy of the shared sizes, so you only change what differs. Leave a box empty and that player never bets, or never raises, on that street (unless "add all-in" is ticked).
- One set of sizes for all three stays the default, and gives the same tree as before. Giving a player fewer sizes makes the solve smaller.
- Max raises, the all-in threshold and "add all-in" still count for all three players.
- Your older three-player saves open as before. An older GTOpen cannot open a save where the players have different sizes.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to gag0712, who built it (pull request 499).

## 1.114.3 - 2026-12-29

- My Hands: a flop that just does not fit in memory no longer says "needs about 9 GB of memory, and 9 GB are free". The amounts are in tenths of a GB now, so you see what is missing. The same goes for flops too big for the graphics card.
- For a flop with three players the message also says what to do: close other programs, then check the flop again.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to gag0712, who found it and fixed it for three players (pull request 527).

## 1.114.2 - 2026-12-29

- Turn and river reports: take off your last lock or player model, make a report before solving again, and it now says "locks removed". Before, it looked like GTO play while it still showed the answer to the lock, and it took the place of your real GTO report in the library. The new one is kept beside it.
- Refreshing the page is enough, no restart. Thanks to gag0712, who found it and built this (pull request 524).

## 1.114.1 - 2026-12-29

- Setup after a page refresh: the page stays on the range tab you picked while it loads, and when the ranges of a table size cannot be read it says so. Before, one player was left with an empty range and nothing said why.

## 1.114.0 - 2026-12-29

- Macs with an Apple silicon chip (M1 or newer) can now solve two-player turns and flops on the chip's graphics part, which is faster. That goes for solves, reports, My Hands and WHY. GTOpen picks the faster part of the chip by itself, and there is nothing to set.
- For now this is in the copy from GitHub, started with `./start.sh`. The Mac app you download solves on the processor as before, until a few more Macs have tried it. If you have one, tell us how it goes on GitHub.
- The Preflop Lab, three and four players, and flops that do not fit in the Mac's memory are still solved on the processor.
- This arrives the next time you start GTOpen on such a Mac (it rebuilds itself). Thanks to gag0712, who built it (pull request 507).

## 1.112.0 - 2026-12-29

- WHY works with three players. Open a decision of a solved three-player spot in Browse and press WHY: it shows what a bet earns each hand more than a check, split by what the other two do after it. Both fold, one of them stays in and you play heads-up, or both stay in. With one opponent left it is folds or stays. Facing a bet, it compares the raise with the call.
- Point at a hand for the numbers. For each way it can go you see how often it happens, what the bet makes, what a check would have made against the same hands, and what that adds. Below that it says how often you are ahead, or how often a better hand folds, and what the others mostly have. The HANDS tab shows this for every combo, and the WHY tab has one line per kind of hand.
- With three players a bet is not called value or a bluff. When one player folds and the other calls, both earned the bet its money together.
- A bet or a check that is made less than 5% of the time has no WHY with three players, because the play after it was never solved. WHY then says who hardly ever does it.
- WHY facing a bet, with two players and with three: a hand that always folds now reads "Folding is best". Before, it could read "Raising is better", because only the raise and the call were compared. And two actions are called the same only where they are close for the size of the pot.
- Turns and rivers take a second or two. A big flop can take up to a minute the first time, and coming back to it is instant. On the very biggest flops, where Browse has no EVs either, WHY works from the turn on.
- My Hands and Practice have WHY for two players only, as before. Four players have no WHY yet.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to gag0712, who built it (pull request 504).

## 1.111.2 - 2026-12-29

- Preflop Lab on Apple silicon Macs: games with two players solve a little faster, about a tenth less time on an M1. The answers are the same to the last digit.
- Games where three or more players see many pots take as long as before. Nothing changes on Windows and Linux PCs.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to gag0712, who built it (pull request 500).

## 1.111.1 - 2026-12-29

- The maniac among the player types from real hands ("Data · Maniac") is a maniac now. First in it raises 47% of hands and limps 17%; before, it raised 33% and limped 55%, so it looked much too easy to beat. Hands between two players had been read with the blinds swapped, and most of the maniacs hardly played at bigger tables.
- These player types are now counted from hands with three or more players only. The LAG limps less and the whale folds a little more; the nit, the tight-passive player, the TAG and the fish stay almost the same. READ THE PLAYER in Practice uses the new numbers too.
- A player already in a seat keeps the old numbers: pick it from the list again, then solve again. Refreshing the page is enough, no restart. Thanks to gag0712, who found the mistake and counted 8 million hands again (pull request 509).

## 1.111.0 - 2026-12-29

- Practice works with three players. Open a solved three-player spot, go to PRACTICE and under "After the flop" pick your seat, or ANY to be dealt all three. The solve plays the other two with its own cards, and after each of your decisions you see how often it makes each play with your hand and what the others give up. Hands that go to showdown with a side pot are paid out the right way.
- Every hand of a three-player solve is on the board of that solve. A new flop every hand stays for two players, and the page says so.
- A seat that plays a player model is not dealt, because there is no answer to learn in it: ANY gives you one of the others. A decision you locked is played as you locked it and is not asked.
- ODDS is there too, as in My Hands: with two opponents left it shows your equity against both, and how often both fold to a bet. MDF is left out for a bet made against two players, because no player has to defend against it alone. When one of the two is all-in there are no odds for a bluff, here and in My Hands, because no bet can win the whole pot at once. WHY and DRILL HERE are still for two players only.
- On a very big three-player flop, working out what a flop play is worth takes too long to wait for. Your flop answers are then judged by how often the solve makes the play with your cards, with no price, and the page says so. The turn and river have their prices as usual.
- On a phone held upright, the two other players at a table of three no longer cover the edges of the board.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to gag0712, who built it (pull request 503).

## 1.110.0 - 2026-12-29

- Three players: the turn report and the river report work. In Browse, go to the point where the next card is dealt and press TURN REPORT or RIVER REPORT. You see one decision on every card that can come: how often each action is played, and each of the three players' EV, equity and EQR, as a chart, hand grids, a table and a comparison of two kinds of card.
- Barrel paths with three players asks who calls the bet: one of the other two, or both. The rivers that follow are read for that case.
- A player who has folded shows as "folded".
- The report is read from the solve that is open, once it has finished or you stopped it. That takes a few seconds, on a very big flop a little longer.
- Still for two players only: why a bet is made (WHY), trying bet sizes that are not in the solve, and flop reports.
- Barrel paths, with two players too: "Every hand" can be picked again. It jumped back to one kind of hand.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to gag0712, who built it (pull request 506).

## 1.109.3 - 2026-12-29

- In two-player Practice, the other seat could occasionally take an action played less than 5% of the time and leave you a decision the solve barely studied. The 5% rule now also applies when the other seat has to use its whole range to pick a move.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to gag0712, who fixed it (pull request 508).

## 1.109.2 - 2026-12-29

- Browse: a flop three players took shows how the hand went before the flop, in the boxes left of the board ("BTN Raise 2.5 bb", "SB Call 2 bb", "BB Call 1.5 bb"). Until now only two-player spots did. It comes back after a refresh or a loaded save too, as long as the spot is one you sent from the Preflop Lab. A three-player spot you sent before this version has no line yet: send it again.
- "from Preflop Lab…" in Setup names a three-player spot by its preflop line, so two lines with the same players and pot no longer replace each other. Under the ranges it says how far the preflop solve was, as it does for two players.
- The date on a turn or river report is written like every other date in the app.
- Refresh the page to get it. Thanks to gag0712, who built it (pull request 502).

## 1.109.1 - 2026-12-29

- Three and four players: when you press STOP on a large flop, there may be no time to measure the accuracy once more. A save made then no longer comes with the accuracy from just before, which was not quite that of the play in it. It says none, and SOLVE measures it again. Thanks to gag0712, who sent this (pull request 490).
- This arrives the next time GTOpen is restarted (it rebuilds itself).

## 1.109.0 - 2026-12-29

- My Hands: a new view, OPPONENTS. It counts what everybody else at your tables did, the way a tracker does, beside your own numbers in the same hands: VPIP, PFR, raises and limps first in, 3-bets, folds to a raise, to a 3-bet and to a 4-bet, c-bets, folds on every street, and how often they fold to small, middle and big bets.
- It works as soon as a file is read, without a check. Count one session or all of them, and narrow it by date or by the seat you had. Nobody's name is kept, so it is all your opponents together, never one of them. Rows counted fewer than 50 times are grey.
- MAKE A PLAYER MODEL turns the numbers into a player for the Preflop Lab, before the flop and after it: check it in the model editor, save it, and give it to any seat. Numbers with few hands behind them stay close to an average online player's.
- Cash games and tournaments are never counted together: the session you have open says which of the two it is.
- The buttons that switch the view in My Hands say what each one shows when you point at them.
- Refresh the page to get it. Thanks to gag0712, who built it (pull request 501).

## 1.108.0 - 2026-12-29

- Players in the Preflop Lab have a new number, "fold to 4-bet %": how often they give up after a 3-bet when someone raises again. Until now they answered a 4-bet as they answer a 3-bet, so they almost never folded, and the solver had no reason to 4-bet them as a bluff.
- The built-in players come with the number, counted from real hands. At CoinPoker a 3-bettor folds to a 4-bet of the usual size a little under half the time, regulars about half, loose passive players less than a fifth. AK and the big pairs stay in, the smaller pairs and the light hands go.
- Players you saved, and players already in a seat, play as before. To give them the number, pick the player from the list again or type it in the editor, then solve again. An empty box means as before.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to Atatapupu, who built it (pull request 491).

## 1.107.1 - 2026-12-29

- If the graphics card fails while it hands over a solve and you press STOP at that moment, every turn and river card now shows the same new strategy. Before, on boards with two suits alike, some cards could keep the older one, and the accuracy shown could be that of an earlier round. This was rare: a solve that goes on after the failure was never affected.
- The same repair holds for scripts that use the text commands.
- This arrives the next time GTOpen is restarted (it rebuilds itself).

## 1.107.0 - 2026-12-29

- For people who write scripts: the solver can now be run line by line. A script sends one text command at a time (board, pot, ranges, bet sizes, solve, show a strategy or EVs, lock a decision, save) and reads the answer before it sends the next one. The command names are those study scripts already use (UPI).
- It is part of the command-line tool, solves spots for two players, and uses your NVIDIA card by itself where that is faster. A save made this way opens in the app, and the other way round. The manual, with an example in Python, is docs/upi.md. The tool is not in the installers: build it as the manual says.
- Nothing in the app itself changes, so there is nothing to refresh or restart. Thanks to Atatapupu, who built it (pull request 455).

## 1.106.0 - 2026-12-29

- GTOpen can be installed. There is one file to download for Windows and one for Mac, and nothing else is needed: no Rust, no Git, no waiting for a build. On Windows it solves on your NVIDIA card with nothing to set up.
- There is a new version to download every week. The top bar says so when it is there. Your saves are in a folder of your own, which an update does not touch.
- The installed app runs as an icon beside the clock (Windows) or in the Dock (Mac), with a menu to open GTOpen, to open the folder with your saves and to quit.
- If you built GTOpen yourself, nothing changes: you go on getting every feature as soon as it is there.
- With an NVIDIA driver that is too old GTOpen says so in plain words, and which one to get.

## 1.105.0 - 2026-12-29

- Practice: a new flop for every hand. The box "After the flop" (before: "The solve you have open") now has two more choices. "The flop": ALWAYS NEW, or the flop you have open. "The line": the spot you have open, or any line of the game in the Preflop Lab that two players take to the flop, such as "BB 3-bets, BTN calls", the most common first.
- GTOpen solves the next flop while you play the hand before, so only the first one takes a moment. Without a graphics card a flop can take minutes: you then play more hands on the same flop, and the line under the title says when the next one is ready. The bet sizes are the ones in Setup.
- A hand of a Preflop Lab line shows the whole table and how it came to the flop. At the end HOW IT WENT also says on which kind of flop most of your loss was, when there is one.
- SHOW IN BROWSE opens the flop of the hand. The flops of a round are not saved: they go when the round ends, when you open another spot, or when you have not played for 20 minutes. Any solve you start comes first.
- This arrives the next time GTOpen is restarted (it rebuilds itself).

## 1.104.0 - 2026-12-29

- Browse, three players: "Play as model". Give players a type in the Preflop Lab, such as a nit or a whale, solve, and send a flop that three players see to postflop. In Browse, press the button with the player's name, for one, two or all three of them. They then play every decision after the flop as their type does. RE-SOLVE finds how the others should play against them, and EXPLOIT shows the best reply at once.
- A model folds more while all three players are still in, as real players do: in 8 million online hands they folded to a bet of about half the pot 64 to 75% of the time then, against 44 to 54% with two players left.
- SAVE keeps the models that are on. A three-player solve saved from now on does not open in an older GTOpen; older saves open as before.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to Atatapupu, who built it (pull request 478).

## 1.103.0 - 2026-12-29

- Browse, two players: "Solve further", under the actions. Go to a turn, a river or any decision you want to study in depth and press SOLVE. Only what comes after that point is solved on, until it is very accurate. On a turn that is mostly a matter of a second, where the whole flop would take minutes.
- All play before that point stays as it is, and so do your locks. After a lock it is also the quick way to see how the rest of the line answers it. UNDO puts the old play back. RE-SOLVE goes on with the whole spot from there.
- How accurate the whole spot is does not show after it, until you press RE-SOLVE or UNDO. SAVE keeps the better play.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to Atatapupu, who built it (pull request 442).

## 1.102.1 - 2026-12-29

- Preflop Lab: games in which the players have different stacks solve faster on the graphics card: final tables and other tournament tables, bounty tournaments, and cash games with a short or a deep stack. A final table of nine took 61 seconds instead of 93 on the card we tried, other games 1.25 to 1.5 times as fast as before.
- The answers are the same to the last digit, and these solves need less graphics memory. Games with equal stacks had this already, so nothing changes for them.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to Atatapupu, who built it (pull request 438).

## 1.102.0 - 2026-12-29

- Browse has a new tab, RUNOUTS, beside WHY: one hand on every turn and river card that can still come. Pin a hand in the grid to see the tab, or click one of its tiles in HANDS.
- Each turn and river has the color of what your hand does last there, and the lines stand in words under the map. Hover a turn and river for the line, how often exactly that line is played and how much the hand puts in on average. Click it to go there.
- The line goes step by step: what the hand does most often, then the other player's most common answer. While cards are still to come it goes on as if that player does not fold, and it says so.
- It follows your locks and works while a solve runs. It is for two players, on the flop and the turn. It is not there while "Other bet sizes" shows another size.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to Atatapupu, who built it (pull request 469).

## 1.101.1 - 2026-12-29

- My Hands: without a graphics card GTOpen now also checks the big flops that three players saw. How big a flop may be goes by how many cores your processor has. It was the same for every computer, so a flop after a normal raise and two calls with 100 bb stacks was always left out as "too big for the processor".
- Such a flop takes about five to ten minutes on a fast processor and up to twenty on a slow one. It needs 7 to 11 GB of free memory, so with 100 bb stacks usually a computer with more than 16 GB. With 8 cores a flop with two cards of one suit is solved, a flop of three suits takes 9 to 12. 3-bet pots get more bet sizes than before when your processor has time for them. Every flop is saved when it is done, and STOP no longer waits for the round.
- For a hand that was left out before, press CHECK THIS FLOP under it. To leave these flops out, untick "include 3-way flops" beside CHECK.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to gag0712, who built it (pull request 453).

## 1.101.0 - 2026-12-29

- New bet size after the flop: `e`, for geometric. It bets the same share of the pot on every street that is left, so that the river bet is all-in. With 100 in the pot and 1,300 behind that is a pot-size bet three times: 100, 300 and 900.
- Type it in any box under "Bet sizing", alone or beside other sizes ("33 e"), for bets, raises and donk bets. It works with two, three and four players. GTOpen works it out from the pot and the stacks at every decision, so you no longer have to do that for each stack depth.
- `2e` does it over two streets, this one and the next. `e150` is `e` with a limit of 150% of the pot.
- With 100 big blinds `e` is about 116% of the pot in a single-raised pot, 54% in a 3-bet pot and 30% in a 4-bet pot.
- With three or four players it counts one call a street. When more players call, the next bet is a smaller share of the pot. With different stacks it counts what the deepest opponent can still call.
- A tree opened from another solver keeps its geometric sizes, such as "2e" and "3e". They used to be left out.
- "Find best size", in Browse and in the reports, compares percentages. A letter in its box, such as "e" or "a", was left out without a word. Now GTOpen says that it needs numbers there.
- Solves with this size are not shared with the data pool, which does not know it. An older GTOpen shows an error for a save that has it, and keeps the spot you have open.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to gag0712, who built it (pull request 443).

## 1.100.1 - 2026-12-29

- Macs: GTOpen asks how much memory there is, as it does on Windows and Linux. Until now it went by two fixed numbers, whatever the Mac had.
- Preflop Lab: every game over about 2.4 GB was turned down on a Mac. A game may now take up to about 5 GB on a Mac with 16 GB of memory and about 20 GB on one with 64 GB, more when a lot of it is free. It is less while a big spot after the flop is open, since that stays in memory; the other way round too.
- After the flop a tree could take up to 48 GB on any Mac, also on one with 8 GB. It may now take about half of the Mac's memory, more when a lot is free, and 48 GB at most. A tree that is too big is turned down before it is built, with the numbers.
- Nothing changes on Windows and Linux. On a Mac, close GTOpen and start it again to get this. Thanks to gag0712, who built it (pull request 440).

## 1.100.0 - 2026-12-29

- Preflop Lab: a saved game keeps its name after a refresh of the page, and has it in a second window or on your phone too. Until now it said "unsaved" there, and LOAD and BUILD GAME asked if you want to throw it away.
- It says "unsaved" as soon as the game is solved on, locked or changed, in whatever window that happens, and when its file was deleted or replaced. A page you come back to looks by itself. If its game was closed meanwhile, it says so then and not at your next click.
- The Scenario list names the scenario a game was built from, also after a refresh and when you open a saved game, your own scenarios included. Until now it said "Current game (custom settings)" there, for every one of the built-in scenarios. Some poker sites have tables with the same numbers: then it is the one you picked last.
- A game solved with older flop values says "Older flop values" before that name. Pick the scenario itself in the list to build it with the values of today.
- A game you open says "opened" and no longer "stopped". SAVE offers the name of the solved game, also when you have typed another stack into the form since.
- Browse, WHY: the words in the grid are in a narrower font, so "semi-bluff" and "eq. denial" stand there in full on a laptop too. On a phone they are still the short ones, "semi" and "denial".
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to gag0712, who built it (pull request 445).

## 1.99.0 - 2026-12-29

- Browse with nothing open now says so and has a button to Setup. It used to show an empty grid. A spot that is built or opened after that shows up by itself, also when another window built it.
- Preflop Lab: where the chart will be, the page now says what to do first, and then that it is building, loading or solving. With pre-solved GTO charts it says so when this computer has no chart files. It used to be an empty box.
- A spot that is built but not solved now says so in Browse, in yellow. Every action is played equally often there, and that could be taken for an answer.
- Preflop Lab: an empty size box now says in grey what it means: "all-in", "no raise", "no 3-bet" or "no 4-bet". It goes along with "All-in as a raise size" and "Max raises".
- My Hands and Practice now mark a solve that is far from done with a yellow tag, "rough solve". Hover it to read how far off the solve is and what to do. A preflop game gets it when its seats could still gain more than 0.05 bb a hand between them, a spot after the flop in Practice when a perfect opponent could still win more than 1% of the pot.
- A saved preflop game now keeps how accurate its solve was, and says it when you open it. A game you saved before does not know it: press RE-SOLVE, then save it again.
- My Hands: "GPU only" is gone from a GTOpen that cannot use a graphics card. With that tick no check could run there.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to gag0712, who built it (pull request 449).

## 1.98.0 - 2026-12-29

- Browse has a new box, "Other bet sizes", under "Find best size". At any decision after the flop it solves on from there with other sizes for the player to act and shows which one earns more. SHOW puts a size on the same page, with its hands, the answers to it and the streets after it. BACK TO THE SOLVE brings you back to where you were.
- On the turn and the river an open box compares 25, 33, 50, 75 and 125% of the pot by itself where that is quick. On the flop, and in bigger spots, press COMPARE. Type your own sizes, "a" for all-in, or "33+75" to give both at once.
- Both players keep the hands they bring to that decision in your solve. So it says which size does better there, and not how good the whole game would be with it: for that, "Find best size" solves the whole game once per size. Sizes too close to tell apart are called level.
- Your solve, your locks and your saves stay as they are. It is for two players, and it says so when it cannot compare: while a solve runs, where the decision or one after it is locked, with a player model on, or after an action the solve hardly ever takes.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to gag0712, who built it (pull request 444).

## 1.97.0 - 2026-12-29

- A running solve now says about how long it still takes: "about 5 min left". After the flop it stands beside the accuracy, in the line at the top and under SOLVE, with two, three and four players. In the Preflop Lab it is under the progress bar.
- It is a guess from how the solve has gone so far, so it can be wrong by a third or more. A big Preflop Lab game can be done in half the time it says, because its rounds get quicker along the way. The guess changes when your computer gets busier or a program is closed.
- It shows after the first few accuracy checks, in a big Preflop Lab game near the middle. Short solves are over before that. After a lock that you set while the solve runs it begins again.
- On a graphics card, a Preflop Lab game with three or more players says it only in the last part of the solve. The rounds get slower there, and a guess from the quick ones would be much too short.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to gag0712, who built it (pull request 446).

## 1.96.0 - 2026-12-29

- GTOpen fits on a phone and in a small window now. In Browse a phone showed the whole page small, because one row over the grid was much wider than the screen. That row now goes on in a second line, and the text in the grid is large enough to read.
- On a phone more is in reach: all views of a report (Chart to Compare), the arrow that turns the sorting around, the "display" menu, the last numbers of a hand's combos, and the words of WHY, which stand under their bars.
- In a window of about 1,000 to 1,400 px (a laptop, or half of a big screen) the right end of the top bar no longer sticks out: the solve button, a running check, SHARE SOLVES and the note to restart take two short lines there.
- The list of My Hands fits in such a window too. Your sessions stand in a row above it, and the names of the columns may take two lines.
- WHY's words in the grid are no longer cut off in a small window. Where a cell has no room for "eq. denial" it says "denial", and with less room nothing.
- Tips open on a tap: the "?" buttons, and numbers, words and column names with a tip. The next touch closes them. Until now a phone could not open most of them.
- Browse on a phone: tap a hand for its combos, and tap it again to close them. With the lock box open a tap only picks the hand.
- Preflop Lab on a phone: where a tap picks a hand for a lock, no tip lies over the chart. The line under the chart shows the exact numbers of the hand you tapped. With EV pressed it shows the EVs.
- Windows wider than 1,500 px look as before.
- Refresh the page to get this. Thanks to gag0712, who built it (pull request 448).

## 1.95.1 - 2026-12-29

- Preflop Lab, node locking: when you make a player play more hands and that player is held, because another seat is HERO or because you froze the seat, the extra hands no longer play at random later in the hand. They now play as the solve would play them. In an example with three players the button was made to open 80% while the big blind was HERO: facing a 3-bet, the button's extra hands used to 4-bet 62% of the time. Now 98% of them fold, and HERO's best answer changes with it.
- The same goes for a decision you lock as solved, or where you lock some hands, before you widen an earlier one.
- Taking a lock off a held player no longer makes that player play every hand alike, aces like 7-2 offsuit. This happened when the decision had been locked since the solve began.
- If you have such a game with HERO on, turn HERO off and on again and solve once more. With a frozen seat, unfreeze it, solve, and freeze it again.
- Share solves: after you take a lock off in the Preflop Lab, the game's ranges are shared again only once it was solved without the lock.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to gag0712, who built it (pull request 452).

## 1.95.0 - 2026-12-29

- Setup: open a tree from another solver. Paste the tree's settings, copied as text, into the range box, or pick "Tree from another solver…", the last entry of the list beside the range tabs, which also opens a .txt file. Ranges, board, pot, stacks, rake, all-in threshold and bet sizes are filled in, for two players. Tournament payouts or a side game of the spot before are switched off.
- A link under the ranges says what is not the same in GTOpen: a size it does not have ("2e" for example), a rule not to 3-bet, lines taken out by hand.
- A new bet size, "a300": all-in, but only where that is at most 300% of the pot. Trees from other solvers can have such a limit, and it is handy on its own: no shove for ten times the pot. Any number works, with two, three and four players. A solve with such a size is not sent by Share solves, and a save of it needs this version or a newer one.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to gag0712, who built it (pull request 435).

## 1.94.1 - 2026-12-29

- Setup shows the spot that is open, also when another browser or a program built it. With two players it showed the last spot of this browser and said "SETUP changed", and SOLVE then threw the open solve away and solved the other spot.
- A spot that a program built with a setting left out, or with spaces in the board, no longer says "SETUP changed" either.
- Browse: after REBUILD & SOLVE the old spot is gone at once, and the new one shows as soon as it can be read. The old one used to stay on screen until the first accuracy check, and with four players until the solve was over.
- Browse with four players: while the solve goes on, a line over the grid says that the numbers are from an earlier round.
- The page opens after you switch between this GTOpen and an older one in another folder. The browser could mix the files of both, and the page then stayed half empty.
- The page also works in a browser that is set to keep no site data. The scenario list and the cards in Setup stayed empty there, and buttons did nothing. What the page remembers then lasts until you refresh it.
- An error message is shown in full. Long ones were cut short, often just before the part that says what to do. Every message now stays up for as long as it takes to read.
- SPEED in Setup shows a number for every solve. It stayed empty for one that is done within a second, such as a river, and after a refresh of the page.
- The SPOT line and the heading of a report say "tournament payouts" (and "and bounties") or "side game" when a spot was solved with them. Such a solve looked like one of a plain cash game.
- Browse, node locking: the closed box says "K7s picked", not "K7S PICKED".
- Postflop Reports on a phone: the button that turns the sort order around was partly outside the screen and made the page wider than the phone. It is back beside the sort menu.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to gag0712, who built it (pull request 441).

## 1.94.0 - 2026-12-29

- Reports: New report warns you before you start when some of the flops are too big for your graphics card. The processor solves those, which takes many times longer, and until now nothing told you.
- The line on the form says how many of the flops. Hover it for how much memory they need, how much there is and what would help. RUN REPORT says it too and asks whether to run it anyway. When a game, another program or a solve of GTOpen's holds the memory, it says that as well.
- With "Against a player model" or "Explain the bets (WHY)" it also counts the second solve of a flop, which needs more memory than the first one. Against a player model it can count too few when the card is nearly big enough.
- Nothing changes for a report that fits, or without an NVIDIA card. Solving is as fast as before.
- On a phone or in a narrow window, what did not fit beside the New report form lay under the open report: the library, and with "Find the best bet size" ticked RUN REPORT and STOP too. Now all of it can be reached.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to gag0712, who built it (pull request 439).

## 1.93.1 - 2026-12-29

- Setup: the chart under SOLVE shows a dot for each accuracy check of the solve, from the first one on. Point at a dot (or tap it on a phone) to read its iteration and how accurate the solve was there. Until now there was only a curve, and nothing before the second check.
- The chart also has lines at 0.3%, 3% and 30% between those at 0.1%, 1% and 10%, so the usual target of 0.3% has its number beside it. The numbers are easier to read.
- Refresh the page to get this. Thanks to Thomas-MMJ, who built it (pull request 447).

## 1.93.0 - 2026-12-29

- Walk a line in Browse and in the Preflop Lab with the keys of Practice: F folds, C checks or calls, A goes all-in, R makes the one bet or raise there is, and 1, 2 and 3 choose among several. ← (or Backspace) goes back a decision, → goes forward again. In Browse each action shows its key, in the Preflop Lab the tip on it says so.
- Browse: + and − put the next higher or lower card on the turn or the river and stay at the decision you are looking at, so one press shows how the play changes with the card. Whose hands you see and the action you picked stay too. This works with two, three and four players.
- Browse: another turn or river card picked with the mouse keeps the line behind it as well. The line used to end there.
- After a click on a hand in the grid, ← and → now go along the line. To move from hand to hand, press ↑ or ↓ first: the hand gets a ring, and while it has one, all four arrows move there.
- The keys also work while Korean, Russian, Greek or other letters are turned on, in Practice and for typing in a live hand too. They did nothing there.
- Browse: a double click on the arrow of an action could go two decisions on. It is one step now.
- Browse: the FILTER tag on an action you picked no longer covers its name.
- Refresh the page to get this. Thanks to gag0712, who built it (pull request 437).

## 1.92.0 - 2026-12-29

- Reports: take a report into a spreadsheet. FLOPS AS CSV, at the top right of an open report, saves a line for each flop: both players' equity, EV and EQR, and how often each action is taken. The first line is all the flops together, as on the page.
- In the Hand classes view the button gives the hand classes instead: every kind of hand on each flop, for both players, with its share of the range, EV, equity and actions.
- You get the point of the hand you are reading and only the flops your filter shows, in the order of the table. The file also says which report it is, the actions before that point, and whether a player model played.
- With tournament payouts or a side game the columns say that the EV is not in chips, and there is no EQR, as on the page.
- It works on reports you already have. Compare, best size results and turn and river reports do not have the button.
- Refresh the page to get this. Thanks to gag0712, who built it (pull request 436).

## 1.91.1 - 2026-12-29

- Three players after the flop, solved on the processor (without an NVIDIA graphics card, or a spot too big for it): STOP ends the solve at once, also on a big flop. It used to finish the round and then measure the accuracy, which could take minutes there. Now it leaves the round where it is and measures the accuracy only if ten seconds are enough for it. Otherwise the line under SOLVE says which round the accuracy is from, as with a card: "stopped · iter 57 · 1.32% at iter 50".
- Another spot built or loaded during such a solve no longer waits for the round either.
- SOLVE goes on from where it was stopped. STOP before the first round is over leaves the spot built and not solved.
- The round count now moves with every round of such a solve. It used to stand still between two accuracy checks.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to gag0712, who built it (pull request 434).

## 1.91.0 - 2026-12-29

- Practice has a fourth choice, READ THE PLAYER, and it needs no solve. You watch a stranger for 12, 25 or 60 hands at a live table and say which of seven types they are: nit, tight-passive, TAG, fish, LAG, whale or maniac.
- You see what you would see at the table: how many hands they folded at once, where they limped, called, raised or 3-bet, what they did when they were raised, how they bet and folded after the flop, and the cards they had to show.
- The answer says how likely each type is after exactly these hands, what gave the stranger away, with numbers, and what to do against them.
- You are judged by what the hands say, not by luck. A type that fits the hands about as well is no mistake. A real mix-up has a price in bb/100, and the ones with a nit or a maniac cost the most.
- After ten players you see how many you read right, what your reads cost and which types you mix up. The round stays in the list under "Lately".
- The strangers play like the Preflop Lab's "Data" player types, which were measured on real players, and fold more to a big bet than to a small one, as those do in a solve. Only the maniac raises more and limps less than the one there, whose limps are counted too high.
- Refresh the page to get this. Thanks to gag0712, who built it (pull request 431).

## 1.90.0 - 2026-12-29

- Preflop Lab: the grid can show what each hand makes, not only how it plays. Press EV above the grid. Green is better than folding, grey is a fold, red is worse than folding.
- The numbers are in bb against folding, so a fold is 0, as in Browse. With payouts they are in ICM bb; there, and in side games, a big blind who can check for free has its EVs counted from the deal instead, and the line under the grid says so. Hover a hand to see what each action is worth and how often the hand takes it.
- It works after a lock too, before you solve again: the EVs are for the ranges as they are now.
- There are no EVs while a solve runs, on the ready-made charts, or with Trust the read under 100%. The page says why.
- In a big game the first decision can take a few seconds, later ones are instant. Solving is as fast as before.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to Atatapupu, who built it (pull request 454).

## 1.89.0 - 2026-12-28

- Preflop Lab, tournaments: flops three players see are now valued by the net trained on solved three-player flops, as in cash games since 1.56.0. Until now a game with payouts counted them as checked down to the river, so weak offsuit hands looked too good there, and strong hands and small pairs not good enough. The prizes also took too much from every hand on such a flop, as if three players put their stacks in as often as two do. That now counts half as often.
- An example with four players, 40 bb and a 1 bb ante, after a button raise and a small blind call. At the start of a tournament the big blind never folded there, not even 7-2 offsuit. Now it folds 12% of its hands (7% in the same game without payouts), and the small blind calls the raise with 11% instead of 31%. At a final table the big blind folds 61% as before, but with other hands: A-6 and K-8 offsuit now fold, 6-4 and 5-3 suited now call.
- Flops two players see and all-ins are valued as before. Saved games keep the values they were solved with, also when you build them again: pick a scenario for a game with the new ones. My Hands judges by the game that is open in the Preflop Lab. A tournament game saved with the new values cannot be opened by an older GTOpen.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to gag0712, who built it (pull request 417).

## 1.88.0 - 2026-12-28

- Setup: undo and redo for the range grid, with two new buttons beside "apply text" or with Ctrl+Z and Ctrl+Shift+Z (Cmd on a Mac). Until now a range that was gone after "clear" could not be had back.
- Each change is one step: a stroke over many hands, clear, fill 100%, applied text, or the range of a spot you opened (a loaded solve, or a spot from the Preflop Lab, a report or My Hands). Hover a button to read what it takes back.
- Each player's range has up to a hundred steps of its own, so undo never changes the range of another player. They are gone after a refresh of the page.
- When you go back to a range from before a spot you opened, a line under the grid says so. Only that range goes back, the rest of Setup stays as it is. The line is gone once you build or solve with that range.
- While you type in the range box, Ctrl+Z is for your text there. In Browse and the Preflop Lab it is for your locks, as before.
- The number of combos under the grid now also says how much of all hands that is.
- Refresh the page to get this. Thanks to gag0712, who built it (pull request 430).

## 1.87.0 - 2026-12-28

- Saved solves after the flop are 20 to 40 times smaller now, for two players and for three. A flop that took 2.7 GB takes about 120 MB. A solve with a player model gets 3 to 5 times smaller, because the model's plays are kept in full.
- A save holds how often each hand takes each action, to about a tenth of a percent. Everything works as soon as you open it: every street, EVs, EXPLOIT, WHY, reports, your locks, and a player model you trust only in part. A new player model plays on an opened save as it would on the solve itself.
- SOLVE on an opened save goes on from there. It takes about a fifth more rounds than without closing the solve.
- With two players an opened save now says how accurate the solve was, as it does with three. It used to show a dash.
- SAVE and LOAD now say so while they work, since a big flop takes some seconds. BUILD TREE and SOLVE wait until a save is open, and LOAD until a tree is built.
- Your old saves open as before and stay as they are. Open one and press SAVE to make it small. An older GTOpen cannot open the new files.
- Four-player solves are saved as before.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to gag0712, who built it (pull request 414).

## 1.86.1 - 2026-12-28

- Postflop solves with two players get to the same accuracy in fewer rounds, on the graphics card and on the CPU. In single-raised pots with deep stacks it is about a fifth fewer on the turn and a little less on the flop. In 3-bet and 4-bet pots and with short stacks it is less than a tenth, and some spots take a little more. Rivers and spots with three or four players are as before.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to gag0712, who built it (pull request 409).

## 1.86.0 - 2026-12-28

- Player models fold more to a big bet than to a small one after the flop. Until now one number per street stood for every bet, raise and all-in. A model that folds 45% to a flop bet now folds 40% to a third of the pot, 67% to a pot-size bet and 75% to an all-in of three times the pot.
- So the answers to a model shove far less often. A model paid off a huge bet as often as a small one, and the best answer was to make huge bets.
- They fold less to an all-in than to another bet of that size, and much less to a raise of their own bet. How often they raise follows the hands they do not fold.
- The three "fold vs bet" numbers of a model are now for the usual bet: 40% of the pot on the flop, 55% on the turn, half the pot on the river. How the other sizes follow was counted in 8.1 million hands of 25 and 50NL, the usual flop bet in 2.7 million decisions on CoinPoker in 2025 (docs/bet_sizes.md).
- New in the model editor: "fold vs pot-size bet %". Leave it empty for a player who minds the size like most, or enter what you have seen. The same number as in the boxes beside it makes a player who does not look at the size.
- The measured types from HandHQ ("Data · Nit", "Data · TAG" and so on) have a lower number for the flop, because the flop bets they were counted on in 2009 were bigger. A player you made from one of them keeps the old number and folds too much on the flop: pick the type again.
- The models you saved play differently too, from the next time you put one on a spot or run a report against it. A solve that has a model on it keeps it as it was, also after you load it.
- Needs GTOpen restarted. Thanks to gag0712, who counted the hands and built this (pull request 412).

## 1.85.1 - 2026-12-28

- Preflop Lab: games with three or more players solve 3 to 10 times as fast on the processor, which is what GTOpen uses without an NVIDIA card. On a Mac with an M1 Max a round of a six-handed 100bb game with limps went from about 20 seconds to 3, and one of an eight-handed game with a straddle from 9 seconds to 1. On an Intel processor with four cores such games were about 5 times as fast, and games with three or four players 3 to 4 times. The accuracy checks got faster by as much.
- The solves are as accurate as before, round for round. A hand that is a close call can come out mixed a little differently.
- This arrives the next time GTOpen is restarted (it rebuilds itself).

## 1.85.0 - 2026-12-28

- After the flop, Browse now opens by itself as soon as a solve is close enough to read, at about 1.5% of the pot. The solve goes on to your target underneath and ends with the same result as before. This works for two and for three players, not for four yet.
- It opens once per solve, and only from Setup/Solve Postflop. If you are on another tab, you stay there. If you are typing, have changed the setup or have just clicked or scrolled, it waits.
- While the solve runs, a line over the grid says how accurate the numbers you see are, and that how often a hand bets can still change a lot. They refresh by themselves as the solve gets better. Your line, the hand you picked, your filters and your place on the page stay as they are.
- With two players you can set locks meanwhile, and the solve starts again with them. WHY and the turn and river reports wait for the end of the solve and say so.
- With a graphics card, the first numbers of a big flop now wait until they say something, and much better ones follow sooner. Before, the first ones could stay on screen for a long time.
- Without a graphics card, Browse now answers while a two-player solve runs. Before, a decision could stay empty until the solve was over.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to gag0712, who built it (pull request 405).

## 1.84.0 - 2026-12-28

- Practice one decision from Browse. DRILL HERE, under the actions, opens PRACTICE at the decision you are looking at: you play the player to act, get one hand after another there, and play each on to its end against the solve. Your answers are graded as in any other round.
- The cards you get are the ones the solve brings to that decision, as often as it brings them. If "Your hands" in Practice is on CLOSE ONES, that counts here too.
- The button shows for solved spots with two players, and not after an action the solve hardly ever takes: nobody has learned how to play on from there. It is not there either at a decision you locked, for a seat that plays a player model, or after a lock change until you solve again.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to gag0712, who built it (pull request 411).

## 1.83.3 - 2026-12-28

- Three players after the flop with tournament prizes solve several times faster on the processor. A round used to take six to thirteen times as long as for chips alone and now takes a third to a half longer. Cash games with a side game gain too, and the answers stay the same. Solves on a graphics card take as long as before.
- Browse opens such spots faster too, wherever they were solved, and shows EVs on the first street of spots up to three times as big as before, the same limit as for chips.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to gag0712, who built it (pull request 401).

## 1.83.2 - 2026-12-28

- Two-player solves after the flop are about a fifth faster when they run on the processor: on a computer without an NVIDIA card, or for a spot that does not fit on the card. The results are the same to the last digit, and so are saved solves. Solves on a graphics card are as fast as before. Thanks to gag0712 (pull request 400).
- Needs GTOpen restarted.

## 1.83.1 - 2026-12-28

- Three players: a save keeps its name in any alphabet. Letters outside a to z became dashes, so two Korean or Greek names of the same length were one save, and the second replaced the first without asking.
- Three players in big tournament chips: with stacks of about ten million and more GTOpen could close when you built the spot, or a player who was all in was asked to raise once more by a tiny part of a chip. Such a spot is now the same as in smaller numbers. Saves from before open as they were.
- A save, a Preflop Lab game or a report that was deleted while it was still in your list: opening it said "No such file or directory (os error 2)". It now says that it is not there any more, and the list lets go of it.
- Preflop Lab: "Frozen (as solved)" on the seat that HERO is on holds that seat as the table was solved. It was held at HERO's best answer to the others instead, or refused right after you chose HERO. Where only HERO was solved, because every other seat follows a player model, it keeps what HERO plays.
- Practice: a hand dealt before you opened another spot could go on in the new one. It now always says that another spot was opened.
- SAVE asks before it replaces a save whose name differs only in upper and lower case, such as "BTN vs BB" and "btn vs bb": Windows and macOS keep the two as one file, and the first was gone without a question. This goes for solves, the Preflop Lab and reports; a session in My Hands gets a number.
- The question before SAVE is there after a refresh of the page, the rest the next time GTOpen is restarted (it rebuilds itself). Thanks to gag0712, who found and repaired all six (pull request 402).

## 1.83.0 - 2026-12-28

- Setup: paste ranges from other tools as they are. The range box now also reads one weight for several hands, "[50]AA,KK[/50]", a space after the colon, "KcQc: 0.56", and a percent sign, "AKs:75%". "AA:0.5,AKs:1" and "22+,A2s+,KTo+" worked already.
- A number between square brackets is always a percentage: "[0.5]" is half a percent, "[50]" is half the time.
- When a part of the text cannot be read, the message names it and your range stays as it was.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to gag0712, who built it (pull request 410).

## 1.82.0 - 2026-12-28

- Browse and the Preflop Lab: "copy range", above the hand grid, copies hands as text, in the way Setup's range box writes them (`AKs,AKo:0.537,KK:0.704`): every hand that gets to the decision on the screen, or the hands that take one of its actions.
- For an action you choose what to copy. "range" is what is left of each hand after it, "strategy" how often a hand takes it: 55 that is opened 43% of the time and then calls 70% of the time is 0.3 in the calling range and 0.7 in the strategy.
- In Browse your filters count, so you can copy only the flush draws that bet. In EXPLOIT it copies the best reply that the grid shows.
- Refresh the page to get this. Thanks to gag0712, who built it (pull request 415), and mainpok, who asked for it.

## 1.81.1 - 2026-12-28

- My Hands loses no hands any more in two cases. With a session open in two windows, on the computer and on the phone for example, typing in or deleting a hand in one of them threw away what you had typed in the other. And of two files dropped one right after the other, of the same stakes and the same day, only the second one's hands were kept.
- My Hands: look at another session while a check runs, come back, and you see what the check has found so far. Nothing of it was shown there until the check had ended. When you open a session, the list on the left also catches up with a check that ended while GTOpen was not open in any window.
- Turn and river reports: when you go on to another decision while READ THE RIVERS or the reasons for a bet are still being worked out, the numbers of the two decisions no longer mix. The reading stops there, and what was read is kept: READ THE RIVERS again reads only the rest.
- Turn and river reports: a click on a card opens Browse only while the report's own spot is open, and the page says so otherwise. It showed the same line in whatever spot was there. SHOW IN BROWSE in Practice does the same.
- FIND BEST SIZE in a turn or river report: the saved report has the pot in its name, so the same card after another line no longer replaces it.
- Practice: when another spot is opened during a round, the round says so and stops. It went on with hands of the new spot under the old players and board. Ending a round while a hand was being dealt no longer leaves the next one at "Dealing…", and TRY IT AGAIN no longer costs your first answer its WHY in the list at the end.
- Practice: MDF against a raise counts the whole raise, as ODDS does. When you bet 5 into 10 and are raised to 20 it is 43%, not 57%.
- Preflop Lab: SAVE PLAYER in the model editor says that the player was saved, or what is missing: a name, or a solved game. It looked as if nothing had happened. The editor also opens as it should while a size in the form cannot be read, "2.5x" for example.
- Setup: when a range of the spot you open cannot be read, the page says so and leaves the ranges empty. The ones of the spot before stayed under the new pot and board. OPEN IN BROWSE from My Hands also says when something fails on the way, with a RETRY.
- Reports: a double click on RUN REPORT runs one report, not two. A report without a name is named after the time on your own clock, not London's. Compare names a different all-in threshold or "add all-in" instead of calling the two spots the same.
- Small ones: the table of a turn or river report is no longer empty after you sorted it by an action the next decision does not have, a report you left while it was still being read is not in the list, a hand that lost 6.35 bb reads −6.4 in My Hands' list too, and after OPEN IN BROWSE the range tab that is lit is the one on show.
- Refresh the page to get this. Thanks to gag0712, who found and repaired all of it (pull request 416).

## 1.81.0 - 2026-12-28

- My Hands checks flops that three players saw. Each one gets its own solve with the three ranges that reach it, the real pot and stacks and the bet sizes really used, and your decisions after the flop are graded: the solve's play with your cards, what you lost, and ODDS.
- These flops come after all the two-player ones, because they take longer: about one to four minutes each on an RTX 5090. Each one is saved when it is done, so you can stop at any time. Beside CHECK you can untick "include 3-way flops" to leave them out. Each such hand also has its own button, CHECK THIS FLOP, that solves just that one.
- For a session you checked before, open the same Preflop Lab game and press CHECK THE REST, or the button on one hand.
- ODDS with three players in: your equity is against both other players, a bluff has to make both of them fold, and there is no MDF. OPEN IN BROWSE works for these hands too.
- A three-way solve is less exact than a two-player one, so trust the big mistakes and take small losses as close calls. WHY is not there for these hands yet, and flops with four or more players are still checked before the flop only.
- This arrives the next time GTOpen is restarted (it rebuilds itself).

## 1.80.4 - 2026-12-28

- Preflop Lab: the measured player types from HandHQ ("Data · Nit", "Data · TAG" and so on) called far too often when someone had raised and another player had called in front of them. They were using the number of players who had already limped in. A nit went on with 59% of all hands there and now does with 9%, a TAG with 16% instead of 53%, a loose-passive fish with 29% instead of 61%. All 19 types were measured again over the same 8 million hands.
- The types from CoinPoker and Ignition were right and stay as they are.
- A player model you made from one of these types, and a seat you already gave one, keep the old numbers. Pick the type again and solve again, or change "fold vs squeeze %" yourself: 91 for a nit, 84 for a TAG, 71 for a loose-passive fish.
- Refresh the page to get this.

## 1.80.3 - 2026-12-28

- Solving on the processor is faster on Macs with Apple silicon and on other processors with one thread per core: GTOpen now uses every core there. It used to run on half of them. On an M1 Max (10 cores) 40 rounds of a flop took 31 to 32 seconds instead of 47, with the same result.
- Processors with two threads per core, such as most Ryzen desktops, use one thread per core as before.
- Needs GTOpen restarted.

## 1.80.2 - 2026-12-28

- Turn and river reports: a report of the same cards no longer takes the place of one from another spot. Until now a report made after you locked a play, or in a 3-bet pot on the same flop, silently replaced the one you had. Only the same spot solved the same way still does.
- Such a report says what it was read from: the pot is named in the library and over the report, with "locked play" or "player model" beside it when you had settled one of the two. Point at the word to see which play or which model.
- Refresh the page to get this.

## 1.80.1 - 2026-12-28

- Setup: SOLVE solves two-player spots again. Since 1.79.0 it built the tree and then did nothing, the line at the top stayed at "not built", and a report could not be started from an open spot.
- Refresh the page to get it.

## 1.80.0 - 2026-12-28

- My Hands: on the river, wherever you could bet, the opened hand has a new block, SIZES. It compares a check, 25, 50, 75, 100 and 150% of the pot, all-in and your own bet, and shows:
  - how much more each size earns with your cards than a check, and what your choice gave up against the best one. Sizes that earn about the same all read BEST.
  - what the other player folds, calls and raises against each size, by kind of hand.
  - what each size earns as the one size of your whole range, and a chart of which of your hands like which size.
- The list of mistakes counts as before: a size that earns less does not add to what a hand lost.
- Hands you check from now on have it. A hand you checked before gets a SIZES button that solves its flop again.
- Needs GTOpen restarted.

## 1.79.1 - 2026-12-28

- My Hands and Practice, ODDS: when you face a bet on the river or an all-in, no betting is left after your call, so EQR is under 100% only because of rake. The EQR line now says so ("40% equity × 97% after rake = 39% of the pot") and the tip on EQR says about how many bb of the pot the rake takes.
- Refresh the page to get it.

## 1.79.0 - 2026-12-28

- Four players after the flop (beta). Setup/Solve Postflop has a 4 beside 2 and 3 under "Players": one range and one stack for each seat, side pots, rake, and tournament payouts with or without bounties.
- It runs on the processor and is made for turns and rivers. A river takes seconds, a turn seconds to minutes. A flop needs far more memory and time, so keep it to short stacks and one bet size. Setup says how much memory the spot needs before you solve, and when it is too big for your computer.
- Browse Postflop shows all four ranges with strategy, EV and equity, and EXPLOIT for each seat against the other three. NODE LOCKING takes percentages for the whole range or single hands you pick. Find best size, WHY, the reports and Practice are not there for four players yet.
- Saving a four-player solve keeps its locks. Such a save does not open in an older GTOpen.
- Two- and three-player spots give the same results as before.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to Atatapupu, who built it (pull requests 379 and 389).

## 1.78.2 - 2026-12-28

- A loaded solve could say "SETUP changed" though nobody had touched it, and the button then built the spot anew: the solution, the locks and the player model were gone. It happened when a range held a hand at less than 0.05%, as ranges copied in from elsewhere can, and with solves saved by the command-line tool. Refreshing the page had the same effect. Now such a solve goes on with RE-SOLVE like any other, for two players and for three.
- Loading a solve, or solving again, at the very moment WHY finishes its work no longer leaves WHY's copy of the old solve in memory.
- Thanks to Atatapupu, who found both (pull request 385). The first one works after a refresh of the page, the second the next time GTOpen is restarted.

## 1.78.1 - 2026-12-28

- With tournament payouts or a side game, folding now reads 0.00 after the flop, as it always has in a cash game. Every other EV says how much better or worse than folding it is. Before, the numbers were off by the same amount for every action: too high with payouts, by up to several bb near the final table, and too low in side games. A losing call could look like a winning one.
- This covers Browse with two and three players, EXPLOIT, the runouts, the reports and the trust readout, for payouts, bounties, stand-up, squid and seven-deuce.
- EQR and the share of the pot no longer show for these spots, there and in the ODDS of My Hands and Practice. Winning the pot is not worth the chips in it there, so they misled.
- How to play is the same as before: the solves were right, so there is no need to solve a spot again. Reports made before keep their old EVs until you make them again.
- Cash games without a side game show the same numbers as before.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to Atatapupu, who found it and built it (issue 346, pull request 390).

## 1.78.0 - 2026-12-28

- Seven-deuce after the flop, for two players. A flop you send to Setup/Solve Postflop from a seven-deuce game in the Preflop Lab is now solved with the prize: 7-2 bluffs far more often, and the other player calls a little more.
- Setup says what winning with 7-2 pays, with a box to solve the flop without it. The spot's line at the top of the postflop pages shows the prize, the bb values include it, and saving, locks, reports and WHY work with it.
- A flop for three players is still solved without the prize, and the page says so. My Hands checks do not include it either.
- A save with the prize does not open in an older GTOpen. Flops without it give the same results as before, at the same speed.
- This arrives the next time GTOpen is restarted (it rebuilds itself).

## 1.77.0 - 2026-12-28

- Seven-deuce in the Preflop Lab. Pick "Seven-deuce" under "Side game", type what each player pays, and say whether suited 7-2 counts and who pays: everyone dealt in, or only the players who did not fold before the flop.
- The solve pays the prize in every pot: when everyone folds, when the players are all in, and after the flop. With a prize to win, 7-2 bluffs its way to far more pots than its cards deserve, and GTOpen has learned from solved flops how many.
- Setup/Solve Postflop does not have it: a flop you send there is solved without the prize, and the page says so.
- Not for tournaments. Games without it give the same results as before, at the same speed.
- This arrives the next time GTOpen is restarted (it rebuilds itself).

## 1.76.0 - 2026-12-28

- Node locking for three players after the flop. The NODE LOCKING box in Browse Postflop now works in three-player spots as it does with two: type how often a player takes each action, or click hands in the grid and lock only those. Then EXPLOIT shows how each of the other two should answer, and RE-SOLVE lets everybody adjust.
- Scale, Least EV loss, LOCK AS SOLVED, "also keep the earlier decision", Undo and Redo, and the list of locks are all there. Least exploitable is for two players only for now, and so are Find best size, WHY and the reports.
- It works on the graphics card and on the processor, in cash games and with tournament payouts. Saving a three-player solve keeps its locks. A save that holds locks does not open in an older GTOpen.
- Solving again after a lock goes on from the last answer, so it usually takes less time than a new solve.
- Three-player spots without locks give the same results as before.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to Atatapupu, who built it (pull request 376).

## 1.75.1 - 2026-12-28

- Preflop Lab, on the graphics card: tournament games and side games where everyone has the same stack check their accuracy faster. On a small NVIDIA card (a T4) a check of an eight-player bubble game at 20 bb takes 9 seconds instead of 13, and the solve holds about 1.2 GB less of the card's memory. Rounds take about as long as before.
- The answers are the same to the last digit. Games with different stacks solve as before.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to Atatapupu, who suggested it (issue 353).

## 1.75.0 - 2026-12-28

- Node locking in the Preflop Lab. Follow the strip to any decision, open NODE LOCKING and type how often that player folds, calls and raises. RE-SOLVE then shows how everyone else adjusts.
  - Lock the whole range, or click hands in the chart and lock only those. "Freeze" keeps the decision exactly as it is played now.
  - For a whole range you choose which hands move: "Least EV loss" (the hands that lose least by it) or "Scale" (every hand in proportion).
  - After RE-SOLVE the strip shows each percentage before and after the lock.
  - Your locks are listed above the chart. Click one to go there, × to take it off, or use undo, redo and clear all. A saved game keeps them.
  - OLD SOLVE shows while the numbers on screen are from before your last change.
- The box is beside the chart in a wide window. In a narrower one it is a single line above the chart, so the chart keeps its size. GTOpen remembers if you fold or open it.
- If GTOpen was restarted while the Preflop Lab was open, the page now says so and keeps the form as you filled it in. SOLVE builds the game again.
- "How to study this line" now starts with NODE LOCKING. The steps with a player model are still there, folded under it.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to Atatapupu, who built it (pull request 377), and to mainpok, who asked for it (issue 312).

## 1.74.3 - 2026-12-28

- A saved solve keeps its "trust the read" level, after the flop and in the Preflop Lab. It used to come back at 100%: the strategy on show was still the one for your level, but the next RE-SOLVE moved it to the full exploit without a word. Now it comes back as you left it, and RE-SOLVE goes on from there.
- Browse shows the trust level and its slider for every solve with a player model on, also when you open the save in another browser or on your phone.
- A solve you saved below 100% with an older version still opens at 100%, because the level is not in the file. Set it again and press RE-SOLVE.
- A solve saved below 100% from now on does not open in an older GTOpen.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to Atatapupu, who found it (issue 348).

## 1.74.2 - 2026-12-28

- Three players after the flop with different stacks:
  - A bet close to the biggest stack that can still call it is now an all-in, as the "All-in threshold %" says. A player who covered both others was measured on their whole stack, so with 100 against 20 and 20 a bet of 19.5 stayed a bet of its own. Such spots get smaller and solve faster.
  - An all-in for less than a full raise no longer lets a player who has already bet or called raise again, as at the table. They can call or fold.
- Spots with equal stacks are the same as before. Saved solves open as they were solved; build a spot again to get the new rules.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to Atatapupu, who found both (issue 347).

## 1.74.1 - 2026-12-28

- Tournament games in the Preflop Lab price split pots right. When two players are all-in and split, nobody busts, and with payouts that is worth more than half a win and half a loss. GTOpen counted this in games with bounties, but not in games with payouts alone.
- The solved play changes little. At a final table of eight with 10 bb, each player's jams and calls move by a point at most, and a few hands on the edge change sides. It matters most on the bubble: with three players left and two places paid, the button jams 30% of hands and no longer 40%.
- The players who folded gain when somebody busts, and a split pot no longer counts as half of that.
- Bounty games, cash games and winner-take-all give the same results as before, and a solve takes as long as before. With three or more players all-in, a split still counts as a part of a win.
- A tournament solve you saved earlier opens as before. Solve it again to get the new play.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to loremcdmx, who built it (pull request 378), and to Atatapupu, who found it (issue 345).

## 1.74.0 - 2026-12-27

- Side games. The Preflop Lab's form has a new choice, "Side game", for cash tables that play one on top of the pots:
  - Stand-up (also called the nit game): win a pot and sit down, and the last player standing pays everyone. Type what the loser pays and click who is still standing.
  - Squid: every pot wins a squid, and whoever ends the round without one pays the others. Type what a squid pays and how many each player holds. Rounds of a fixed length and a higher price for several squids are under "More squid rules".
  - Prize for one seat: money only that seat can win, by winning the pot, such as a prize for the small blind.
- GTOpen works out what winning the pot is worth to each player as the round stands, shows it on the form, and counts it in every pot of the solve. It works with rake, antes, straddles and different stacks, on the graphics card and on the processor.
- A flop you send to Setup/Solve Postflop takes the side game along, for two and three players. A box there solves the flop without it.
- With a big side game the weakest hands of a range are close to break-even, and GTOpen's flop values are a little too kind to them. Read the bottom of those ranges as somewhat too loose.
- One simplification: every player is taken to win the later pots of the round equally often. Not for tournaments, and the seven-deuce game is not in it yet.
- Games without a side game give the same results as before, at the same speed.
- This arrives the next time GTOpen is restarted (it rebuilds itself).

## 1.73.12 - 2026-12-27

- Tournament games in the Preflop Lab solve much faster. On a small NVIDIA graphics card (a T4) a round of an eight-player final table with bounties at 20 bb takes half the time, and of a mystery bounty game a quarter. On the processor it takes about an eighth less. The answers stay the same.
- Preflop Lab: games with "exact 3-way equity" switched on solve four to thirteen times faster on that card, with the same answers.
- Three players after the flop with tournament payouts: a round on the processor takes about a sixth less time on the turn, and a quarter less on the river.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to Atatapupu, who found and built it (pull request 366).

## 1.73.11 - 2026-12-27

- After the flop, two-player spots solved on the processor are about a tenth faster, or about a twentieth with rake. The answers are the same to the last digit.
- On a graphics card, two-player flops too big for its memory solve about 4% faster (measured on a Tesla T4), with the same answers. Spots that fit take as long as before.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to Atatapupu (pull request 360).

## 1.73.10 - 2026-12-27

- Preflop Lab: a player whose whole stack is exactly one big blind (or one straddle) can call all-in when limps are switched off. That player could only fold, aces included. Build such a game again: one saved before this version does not open.
- Preflop Lab: "What this flop is worth (estimate)" counts blockers, as the solve does. On most flops it moves by a few hundredths of a big blind, in big raised pots by up to a few percent of the pot.
- Browse, three players: a hand that needs a card on the turn or river shows no equity and no EV.
- Postflop: a bet that leaves less than a millionth of a chip behind is an all-in. It could add streets of play with nothing left to bet.
- Preflop Lab: raise sizes set for each position work with the general raise sizes left empty.
- A damaged save gets a plain message before the open solve is closed.
- For programs that use GTOpen's API and for solve-cli: settings that cannot be solved, such as a pot of nothing, get a plain message. `solve-cli resume` answers locks that changed since the last round, a mistyped number is an error where it was ignored, and a single spot on the graphics card waits for its turn like the others.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to Atatapupu (pull request 352).

## 1.73.9 - 2026-12-27

- Reports: a report asked for while My Hands checks your hands waits in the queue and starts when the check ends. It was refused, and when a report of that name was there already, it also lost its flops' lines.
- Preflop Lab: a setup with a mistake in it, or a save that is not there, no longer stops the solve that is running.
- WHY and Practice know the position names of a spot you have just built, or whose names you have just changed. They had them only after the spot was saved and opened again.
- Share Solves: solves that wait to be sent go out under the name you have now. After a change of name they still carried the one before, and the pool refused them for good.
- With the extra pool solve of Share Solves switched on, starting a preflop solve or a My Hands check could leave the page without an answer for up to 20 seconds.
- Names Windows keeps for itself, such as CON or NUL, are refused for everything you save, and new names have 100 characters at most. What you saved under a longer name opens as before.
- Three players: opening a save that needs more memory than there is no longer closes the solve that is open.
- After an error inside one part of GTOpen the other parts still answer. Until now each of them could fail until a restart.
- What is in the page works after a refresh, the rest arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to Atatapupu, who found and fixed these (pull request 354).

## 1.73.8 - 2026-12-27

- This version puts right what went wrong in earlier ones. What could lose your work or show a wrong number comes first.
- My Hands keeps what you saved. Two windows that saved one session at the same moment lost it. A file dropped while GTOpen did not answer replaced a session you had checked, and a session begun with a typed hand replaced the one another device began that evening. With a full disk, CHECK ALL AGAIN also lost the results of the check before. And a hand typed in on your phone while your PC checked that session was gone when the check ended.
- My Hands: a check no longer mixes two preflop games. It did when another game was opened in the Preflop Lab while the check ran, and when CHECK THE NEW HAND found a game there with as many seats and chips but other raise sizes or another rake. CHECK THE REST and WHY work on the session as it is now, also when another window changed it.
- My Hands: a note you write during a check stays on the page, a session you open during a check shows its own flops and notes, and hands PokerStars dealt before ten in the morning keep their time of day.
- STOP no longer leaves the whole page without an answer. While the last accuracy check of a wide flop ran, 15 seconds and more, a few clicks in Browse were enough for that. SOLVE during a SAVE of a big solve did the same.
- A lock set right before STOP, or in the last round of a solve on an NVIDIA graphics card, counts for the accuracy on show. One solve said 1.96% of the pot and was at 2.48%.
- Three players on an NVIDIA graphics card: STOP measures the accuracy once more wherever ten seconds are enough for it. Where a round takes a second or longer it mostly did not, and the page showed the accuracy of an earlier round, or none.
- Practice no longer deals you the seat of a player model, or a decision you locked yourself. It called that play right even when it lost a lot.
- Three players: opening a save that was cut off no longer closes the solve that is open. A hand that cannot be there, because the others' ranges need its cards, shows no EV. An all-in is called one at any amount; some were shown as "Bet 97.50 (488%)".
- Preflop Lab: after HERO is switched off, the EVs on the chart are the table's again at once. Until the next solve they were up to 0.4 bb off.
- A player model or a scenario saved over an older one is no longer lost when the disk is full.
- Reports: equity and EQR show "—" where a report keeps none, not 0%. A turn or river report no longer keeps cards of another solve that was opened while it was being read. A report in the queue that failed says so and why, instead of "done". Deleting one size's report no longer ends the size run that writes it, a report saved over a size run replaces all of it, and two reports whose names differ only in capital letters no longer replace each other.
- Find best size shows its answer as soon as its own run is done, and only at the decision and in the solve it was asked for. Its STOP no longer stops the report behind it.
- Browse: a save shows as soon as it is open, and the boxes above the grid are always those of the solve that is open.
- Setup: the line at the top keeps the position names of the open spot while you prepare another one, and SPEED no longer shows the number of the solve before. The right mouse button no longer paints in the range grid. SOLVE works in a browser whose storage is full.
- Another website can no longer stop a solve or throw your locks away through your browser.
- Linux: `start.sh` finds an NVIDIA card's driver also on a computer with a long list of libraries and without `nvidia-smi`. It could say that there is none and build GTOpen without the card.
- What is in the page works after a refresh, the rest arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to gag0712, who found and fixed all but one of these (pull request 339).

## 1.73.7 - 2026-12-27

- Three-player spots after the flop take a little less graphics card memory on boards where some suits are interchangeable, such as those with two or more cards of one suit. K♠9♠4♠ with 20 bb in the pot and 90 behind needs at least 1.1 GB instead of 1.4, K♠9♠4♣ 1.7 instead of 1.8, and at full precision they take 5% and 1% less. That matters on cards with little memory, where a spot that just missed can now fit. Unpaired flops of three suits need what they did.
- Speed stays the same.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to Thomas-MMJ, who found and built it (pull request 338).

## 1.73.6 - 2026-12-27

- On Windows, GTOpen now sees how much graphics card memory is really free. The figure it used left out what your browser, the desktop and other programs hold, so a big solve could be planned too large and spill into normal memory, where it crawls. Such a solve now runs in the memory there is: in smaller numbers, or a part at a time. Closing other programs before you press SOLVE gives it more room.
- Reports, My Hands and size comparisons do the same when a flop does not fit the card whole. They used to go to the processor.
- When NVIDIA's NVRTC library is not installed, solves run on the processor and the Preflop Lab says what is missing. They used to stop with an error.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to Atatapupu, who found and built most of this (pull request 342).

## 1.73.5 - 2026-12-27

- Three players after the flop solve about ten times faster on the processor. This is for three-player spots that are not solved on an NVIDIA card, because there is none or the spot does not fit on it. On an M1 Max a turn went from 40 seconds to 3.4 for 30 rounds, a flop from four minutes to 24 seconds for one round and its accuracy check, and river spots are done almost at once. On four threads of an Intel server rivers took a thirteenth of the time, turns an eighth and a flop a seventh.
- A solve takes as many rounds as before to the same accuracy.
- With tournament prizes such a spot is about twice as fast, not ten times.
- Reading EV and equity of a three-player spot in Browse is faster too, also after a solve on the card. So flops up to three times as big as before show them on the flop (with tournament prizes the limit stays). Above that the first street has no EVs, as before.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to gag0712, who found and built it (pull request 341).

## 1.73.4 - 2026-12-27

- After the flop, playing against a player model: the model keeps its strong hands. A type that folds a lot could fold even top set on the river, because the app reached the fold percentage by giving hands that never fold in the solve the same mix as all the others. That made such players look easier to beat than they are. Lock such a player again and solve to get the new answer.
- The price: where a player's hands all have one clear play, the model can miss its percentage by some points. The line that appears when you put the model on names the worst miss, as before.
- "Scale" in Node locking after the flop works the same way: hands the solve always plays one way stay as they are.
- On deep stacks, a player model now also covers river spots that are rarely reached. Those used to be left to the solver.
- Preflop Lab: in games where both blinds post the same (such as $2/$2), the generated player types gave up their blinds far too often against a raise. They now defend like a player with a full blind in the pot. In games with limping, how often a type folds to a 3-bet is closer to the percentage you set.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to Atatapupu, who found and fixed all of this (pull request 349).

## 1.73.3 - 2026-12-27

- Preflop Lab: solving again after you change a seat's model starts with fresh flop values. It used to begin with the ones from the game before. Putting a modeled big blind back to Solver took 850 rounds in place of 1,050 in a three-seat game, and gives the answer a new game gives.
- After HERO is switched on or off, the next accuracy check works out the flop values again for the ranges as they are now.
- A game saved with HERO on shows the "trust the read" dial as soon as it is loaded.
- For programs that use GTOpen's API: a locked preflop spot can have its own mix of raise sizes for every hand, there is a list of the locks, and one call removes them all. A solve that is continued no longer starts its averages again because of a lock it has already answered, and the table does so after hero mode when it has not. The page has no control for preflop locks yet.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to Atatapupu (pull request 344).

## 1.73.2 - 2026-12-27

- Three-player pots in tournaments: when two players went out in the same hand, each could get the other's prize. The player who started the hand with more chips finishes higher, and is now always paid that way. In a test on 400 spots with payouts and no bounties about one in five was touched, the worst by many big blinds. Solve such a spot again to get the right play.
- Turn and river reports: the best bet size on one card, in a spot with payouts, counted the chips both players had on the flop. It counts what they have left on that card now.
- A flop with payouts from the Preflop Lab could be refused when a stack had many decimals, such as 14.3333 big blinds. It solves now, and pays the bounty when that stack is all-in.
- With payouts on, the shorter player's chips behind and the effective stack must be the same. If you change only one of them, GTOpen now tells you, where it used to solve a game in which nobody could go out.
- Thanks to Atatapupu, who found and repaired most of this (pull request 343).

## 1.73.1 - 2026-12-27

- Three players: a save somebody else gave you can no longer run hidden code in the page. The code could sit in a seat's name, and ran as soon as Browse showed it. Seat names now lose the characters `< > & " '` and the backtick, as the names of two players already did.
- Reports: the progress of a new run shows also on a slow connection. A late reply from the moment before RUN REPORT could keep it off the page until a refresh.
- Preflop Lab: on the pre-solved charts, a line you clicked right after opening the page stays. It jumped back to the start when the game from before was read in.
- Browse, three players: EXPLOIT for a player who has folded no longer fills the grid with 0.00.
- What is in the page works after a refresh, the rest arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to Atatapupu, who found and fixed these (pull request 351).

## 1.73.0 - 2026-12-27

- My Hands now reads the hand history files of more poker sites, just as the site writes them: Winamax, Betclic, Ignition, Bovada, Bodog, 888poker, partypoker, ACR and the other rooms of its network, and the iPoker rooms. Cash games and tournaments both work, and you no longer need a converter. PokerStars, GGPoker and CoinPoker files are read as before.
- You can drop files of several sites at once. iPoker's files end in .xml, and the file picker shows those now too. Betclic sends your hands as a .zip: unpack it and drop the .txt files in it.
- GTOpen counts the chips of every hand from these sites: what each player put in, and what the winners took. When that does not fit the file, the hand is listed but not checked, and its note says "the amounts do not add up". A wrong pot would give you a wrong answer.
- Only no-limit hold'em with up to nine players is read. Omaha and other games are counted and left out. Hands with a straddle or an extra blind are listed but not checked, as before.
- Ignition, Bovada and Bodog files show everybody's cards. My Hands keeps yours, and those of players who were still in at the showdown. Nobody's name is kept, from any site.
- In knockout tournaments of these sites the bounties of the game you have open are used, because the files do not say what a bounty was at the start. Betclic is the exception: from its files it can be worked out, so each player's own bounty is used.
- When the big blind was all-in with less than a full blind, calling the blind was counted too small, and so the result of the hand was off. That is right now for hands of every site you add from now on. These hands are listed but not checked, as before.
- Tried on almost 12,000 real hands from these sites. Only a few of them were from ACR's files since 2019, and none from the newest iPoker programs. Betclic's were nearly all Spin & Rush, with a few from cash tables and one Smash Knockout. If a file of yours is not read right, please tell us.
- This works after a refresh of the page. Thanks to gag0712, who built it (pull request 340).

## 1.72.5 - 2026-12-27

- My Hands and Practice: your call or raise is now compared with folding every time. Where the solve's whole range folds less than 5% of the time, the fold was left out, so a call that was worse than folding could show as no loss at all.
- Hands you checked before get the corrected grade too, with nothing solved again. Refresh the page.
- Folding where the solve hardly ever folds no longer sets off an extra solve of the flop. And where a rare bet of yours does, WHY keeps the comparison with a check or a bet the range makes 5% to 10% of the time; it used to drop out.
- The replay's pot, stacks and result are right where the big blind alone pays the ante and where a player posts a dead blind, in files you drop from now on. A hand where the all-in was cashed out and the file names no winner shows your result.
- Hand histories with amounts such as "€1,50" are read, and so are those whose first line starts with a name such as "PokerStars.es".
- The solver part of this arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to Atatapupu, who found and fixed all but the second point (pull request 350).

## 1.72.4 - 2026-12-26

- Three-player flops of middle size solve faster on your graphics card. The quick first pass, which plays a much smaller version of the spot first and starts the real solve from what that learned, now helps these too. Until now only the biggest three-player flops got it.
- Measured on an RTX 5090, to 0.3% of the pot: K♠9♠4♣ with 20 bb in the pot and 90 behind went from 24.3 to 22.5 seconds, T♦9♦6♥ from 24.2 to 22.2, and K♠9♦4♣ with 30 bb in the pot and 85 behind from 40.4 to 34.5. Smaller flops are solved as before.
- As with the big flops, no accuracy is shown while the first pass runs, here about 6 seconds.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to Thomas-MMJ, who proposed it (pull request 322).

## 1.72.3 - 2026-12-26

- After the flop, three players: STOP gives the graphics card back within seconds, also on a card where one round of a big flop takes a long time. It used to finish the round, then measure the accuracy, which could take more than a minute there. Now it leaves the round where it is, and measures only where that is done within ten seconds.
- Where there was no time for that measurement, the line under SOLVE says which round the accuracy is from: "stopped · iter 57 · 1.32% at iter 50". STOP before the first round is over leaves the spot built and not solved.
- The round count of a three-player solve now moves every round. It used to stand still for ten, so a slow solve looked stuck at 0.
- A Preflop Lab solve started while a postflop solve is still stopping waits for the graphics card, and says so. It could find the card full before, and solve on the processor instead. The same goes for a postflop solve started while the Preflop Lab is stopping.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to Atatapupu for the report (issue 326).

## 1.72.2 - 2026-12-26

- Preflop Lab: after a spot is locked or unlocked (possible through the API so far), solving again reaches the new answer in a quarter to a third of the rounds. The old answer used to stay in the average for a long time. After a change so small that the old answer still holds, the solve goes on from it as before.
- A game with a locked spot now stops when it reaches its target. What the locked player loses by the lock used to count as "not solved yet", so such a solve always ran to its last round.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to Alergenic, who found and built the restart (pull request 328).

## 1.72.1 - 2026-12-26

- Three-player spots after the flop solve faster on your graphics card. Working out who wins at the end of a hand took most of the time, and that step now skips cards nobody can hold and looks up less. A round of a big flop takes about a third less time, measured on a rented NVIDIA L4 card.
- The answers stay the same.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to Thomas-MMJ, who found and built it (pull request 321).

## 1.72.0 - 2026-12-26

- My Hands: you can put a color tag and a note on a hand. Point at a hand in the list and click the small ring in front of its number: a box opens with five colors and room to write, without opening the hand. On a phone, open the hand and tap the ring beside your seat. It saves by itself.
- The ring becomes a dot in the tag's color, or a small page when there is a note. Point at it to read the note. In an opened hand the note is beside the table; click it to change it.
- Once a hand has a tag or a note there is a new filter, **Tag**: only the tags you pick, or only the hands with a note. Like the other filters it also narrows the leaks, your numbers and the charts.
- Tags and notes stay when you check the hands again and when you change a hand you typed in, and what you mark on your phone is on your PC too. They are kept with your hands on this computer and are never shared. Deleting a session deletes them too.
- Green, yellow and red are not among the tags: in My Hands those colors say how a decision compares with the solve.
- This arrives the next time GTOpen is restarted (it rebuilds itself). Thanks to gag0712, who built the first version.

## 1.71.3 - 2026-12-26

- Browse, node locking: a "Least EV loss" lock now lands on the frequencies you ask for. With three or more actions it could stop a little short of them, and in a spot that was hardly solved yet by several points. Two actions were always right.
- It is also worked out much quicker, from about a tenth of a second to a few thousandths with four actions. On one click you will not notice; programs that set many of these locks through the API will.
- This arrives the next time GTOpen is restarted (it rebuilds itself).

## 1.71.2 - 2026-12-25

- Windows: Preflop Lab solves on the graphics card no longer stop with "solve crashed" right at the start. It happened to copies of GTOpen downloaded with Git's usual Windows settings.

## 1.71.1 - 2026-12-24

- My Hands: raises before the flop now say how much of the pot they are too, in brackets after the amount: "SB raises to 24.2 (79%)", "Raise to 9 (83%)". After the flop this was added in 1.70.2. It is in the hand's story, the step's headline and the solve's list of actions.
- It is counted the same way as after the flop: what the raise adds on top of the call, as a share of the pot with the call in it. Blinds, antes and any other money in the pot count. Sizes stay in bb, the percent only follows them.
- This works on hands you checked before, after a refresh.

## 1.71.0 - 2026-12-24

- My Hands: a decision that is "not checked" still shows ODDS when you face a bet. It used to show nothing, for example when the other player went all-in where the solve hardly ever does. The pot odds, the same price as betting odds, and MDF need no solve, so they are there for every such decision after the flop, on hands you checked before too.
- Where the check stopped at that very bet, ODDS also shows your equity. The solve cannot say which hands make a bet it hardly makes, so this is your two cards against every hand the other player has at that point, not only the ones that bet. The line says so. Against a player who only bets like this with strong hands you have less.
- There is no EQR and no "call − fold" there: those need a solve of what comes after the bet.
- The equity arrives the next time GTOpen is restarted (it rebuilds itself). A hand checked before that gets an ODDS button under it, which solves its flop again.

## 1.70.2 - 2026-12-24

- My Hands: in an opened hand every bet and raise after the flop now says how much of the pot it is, in brackets after the amount: "Raise 28.72 (60%)", "HJ bets 9 into 15 (60%)", "CO raises to 21.5 (50%)". Bets the solve offers had this already. Now raises and all-ins have it too, and so do the other players' bets and your own raises, in the hand's story, in ODDS and in the WHY headings.
- A raise is counted the usual way: what it adds on top of the call, as a share of the pot with the call in it. The tip on the solve's list of actions says so.
- Before the flop sizes stay in bb alone. This works on hands you checked before, after a refresh.

## 1.70.1 - 2026-12-24

- My Hands: a hand you checked before keeps its result when solving it again does not work. The WHY button under an older hand solves its flop again, and if that failed, or the flop did not fit on the graphics card, the error took the place of the finished check. Now only a solve that succeeds replaces it.
- When it does not work, a line under the hand says so and why, and the button stays there to try again.
- This arrives the next time GTOpen is restarted (it rebuilds itself).

## 1.70.0 - 2026-12-24

- Preflop Lab: new tournament games, with and without bounties, value flops better. Leafnet learned from flops played for chips, and a fixed rule turned its answer into prize money. A second small net now corrects that rule. It learned from 8,160 flops of 136 tournament games, each solved once for chips and once for prize money, with knockout, progressive and mystery bounties and without.
- Measured on eight bounty games the net never saw, 768 flops: the step from chips to prize money is now off by 0.4% of the pot for a whole range (1.4% before) and by 0.7% for one hand (2.2% before). All eight got better. The start of a progressive tournament gained least: 1.0% for a range, 1.9% before.
- How play changes, in two progressive games with 20 bb: the big blind folds more to an open (28% to 34% with 100 players left, 37% to 39% at the final table), and openers fold more to a 3-bet (1 to 2 points with 100 left, 4 to 6 at the final table). At the start of a progressive tournament with 30 bb both go the other way: the big blind folds 17% instead of 19%, and most openers fold 2 to 5 points less to a 3-bet. Opening ranges hardly move; the small blind opens 2 to 3 points less. Solves take as long as before.
- Saved games keep the values they were solved with. To use the new ones, build the game again. Games for chips are the same as before.

## 1.69.0 - 2026-12-23

- After the flop: solves that start on the flop finish sooner on your graphics card. GTOpen first plays a much smaller version of the spot, in which similar turn cards and similar river cards count as one. The real solve then starts from what that taught it instead of from nothing. There is nothing to set: GTOpen does this by itself where it saves time.
- Measured on an RTX 5090, to 0.3% of the pot: 22 flops against one opponent took 11% less time together (the best went from 4.9 to 3.7 seconds, a few gained nothing), four with very many bet sizes 5% less. Three players gain most on big flops: one went from 236 to 183 seconds, another from 129 to 92.
- The answers are as good as before. The real solve still plays every turn and river card, and the accuracy you see is always its own. The last digits can differ from an older version's.
- For the first moments of such a solve no accuracy is shown yet. With two players that is a second or two longer than before, with big three-player spots about 20 seconds.
- Small spots, solves that start on the turn or the river, spots with a locked decision, a fitted player or Trust the read, and solves on the processor go as before. So do Reports and My Hands.
- Every new solve on the card also starts a little sooner, because GTOpen no longer copies empty memory to it. With three players that saves a second or more.
- Thanks to Thomas-MMJ: the idea and the method come from pull request 291.
- This arrives the next time GTOpen is restarted (it rebuilds itself).

## 1.68.0 - 2026-12-23

- WHY (Browse and My Hands) no longer names hands a line cannot be true of. A bet with A4 on T55 read "Improves: called by top pair, quads and better ace high, with a bigger pot for when it improves", and ace high never catches up with quads. "Improves" now names only hands it can catch up with. Hands that call and then fold to a later bet are "Bluffs later", and hands it merely loses less to are "Loses less".
- WHY says how much of a kind of hand does what: "folds out half the top pair", "called by better: some top pair". Where a worse hand raises instead of calling it says so, and "Gets raised" says whether your hand has to fold.
- The last line of WHY now tells you something: "Betting is better. They fold 47%, call 50% and raise 3%. You are ahead of 22% of the hands that stay in."
- WHY is shorter where it was long. It shows the five or six biggest reasons and puts what is left in "The rest", so the lines add up to the total. A raise compared with a fold has all the folds in one line, "Wins the pot".
- "Equity denial" is no longer used where there is no equity to deny: on the river it is "Stops bluffs". A fold by the same hand as yours is "Takes the chop", no longer a bluff.
- These rules were tried on 2,200 WHY explanations from 100 solved flops. 43 in 100 of the old ones named at least one hand that did not belong there; now it is fewer than 2 in 100.
- Hands you checked earlier keep their old WHY, with more careful words. Press WHY under the hand to work it out again.
- This arrives the next time GTOpen is restarted (it rebuilds itself).

## 1.67.4 - 2026-12-23

- My Hands: the box that shows which hands a WHY line means is now packed the same way for every line, wherever it opens. Near the right edge of the window the table could still drop under the chart, which left half the box empty and pushed its end off the bottom of the screen.
- On a phone that box now fits the screen: the chart on top, the table under it with every number in view.
- No tooltip in the app slides under the window's scroll bar any more.

## 1.67.3 - 2026-12-23

- My Hands: the Pot odds line of an opened hand now ends with the same price as betting odds, the pot to your call. A bet of 5.5 into 16.6 reads 20% and 4:1.

## 1.67.2 - 2026-12-23

- My Hands: the box that shows which hands a WHY line means no longer has an empty half. On lines like Value, where the last column reads CALLS OR RAISES, the table dropped under the small chart; now it sits beside it, as it does for the other lines.
- In that box, the hands of a cost line (Gets raised, Loses action, Pays off) are now blue on the chart. They were light grey on the range's own grey and could hardly be told apart.

## 1.67.1 - 2026-12-23

- After the flop: spots too big for your graphics card now solve faster, and more of them stay on the card. When a spot does not fit, GTOpen keeps its numbers in a smaller form. There is nothing to set.
- Two players: a flop that had to be solved a part at a time now takes about a quarter less time per round (RTX 5090).
- Spots with a locked decision, a fitted player or Trust the read cannot be solved a part at a time, so the big ones went to the processor. Now they stay on the card if the smaller form fits, where a round takes a small fraction of the time.
- Three players: more flops stay on the card. One that needed at least 3.5 GB of graphics memory now gets by with 2 GB.
- Spots that fit your card are solved as before, with the same answers at the same speed. This matters most on cards with little memory, or while other programs fill the card.
- In the smaller form the last digits of an answer can differ. The accuracy target is the same. To 0.3% of the pot a solve takes as many rounds as before; to 0.1% some boards take up to half as many again.
- Thanks to Thomas-MMJ, whose pull request 289 this is built on.
- This arrives the next time GTOpen is restarted (it rebuilds itself).

## 1.67.0 - 2026-12-23

- Preflop Lab: bounty tournaments. With tournament payouts on, choose **Bounties**: knockout (the bounty is paid in full), progressive (half is paid, half goes on your own head) or mystery (counted at its average prize, once everyone left is in the money). Before this, GTOpen could only solve such a tournament as if knocking a player out paid nothing.
- What to expect: calls of an all-in get wider when you have the shover's stack covered, and most of all early in the tournament. At 12 bb with 100 of 1,000 players left, the big blind calls a button shove with 28% of hands in a progressive tournament and 19% without bounties; at the final table 21% against 15%.
- Each stage fills in the usual bounties. If you know a player's bounty, type it under **Stacks and bounties by seat**, counted in starting bounties: 3 is three times what everyone started with. After BUILD GAME, the advanced settings say what each knockout pays in big blinds.
- There is a new stage, **Start of the tournament**, where bounties weigh the most.
- After the flop bounties count too, for two and three players. A flop you send from a bounty game takes them along, and Setup/Solve Postflop has the same **Bounties** choice under its payouts. Whoever wins the pot with a player's last chips is paid their bounty.
- My Hands checks knockout hands against such a game. Where the file has each player's bounty (PokerStars writes them), the hand is checked with those, before and after the flop, and the replay shows them at the seats: "KO 3x" is three starting bounties. A file without them, such as GGPoker's, is checked with the game's bounties, and a note under the hand says so.
- A knockout hand is left out when its stacks or bounties make an all-in's price too different from the game's, and the grey tag says by how much. A hand without bounties, typed in or from a file, is not checked in a bounty game, and a knockout hand is not checked in a game without them. Knockout files you dropped before were listed only: drop them again to check them.
- How good are opens and calls that see a flop? The Preflop Lab estimates what a flop is worth instead of playing it out. We checked that against 384 really solved flops from eight bounty tournaments: the estimate is off by about 1.3% of the pot, against 0.7% in the same games without bounties. It is weakest for mystery bounties (2.4%), so read close calls there with care. Shoves and calls of a shove do not depend on it.
- This arrives the next time GTOpen is restarted (it rebuilds itself).

## 1.66.1 - 2026-12-23

- Postflop solves that start on the flop or the turn reach the same accuracy in about 10% fewer rounds, so they finish about 10% sooner. The strategy you see is an average over all rounds of a solve, and the later, better rounds now count for more in it.
- Measured on an RTX 5090, to 0.3% of the pot: flops against one opponent need about 10% fewer rounds, turns 7%, flops with three players 11%. Trust the read gains too, most at full trust. A flop that took 4.5 seconds now takes 4.0. Some solves gain nothing or take longer, most often small ones with only a few kinds of hands in each range. Solves that start on the river are as before.
- The accuracy targets have not changed, and the answers are as good as before. The last digits can differ from an older version's. Saved solves open as they are and can be solved further.
- The Preflop Lab's own solves are not affected.
- This arrives the next time GTOpen is restarted (it rebuilds itself).

## 1.66.0 - 2026-12-23

- Preflop Lab: games with tournament payouts now count blockers, as every other game has since November. The cards in your hand make some of the other players' hands less likely, so an offsuit ace gets a shove through more often than 54s does.
- What changes: in 10 bb shove-or-fold games at a final table and on the bubble, each seat shoves about as often as before, but with other hands. Offsuit aces and kings go in, small suited connectors and small pairs come out. That is 3 to 11% of a seat's hands.
- There is nothing to set. The tag under 4 · MODEL says "blockers". A tournament game you saved earlier keeps the solve it has; BUILD GAME starts one with blockers.
- Solve times on an RTX 5090: a final table takes as long as before. An 8-player bubble game took 94 to 101 seconds instead of 83, because working out the blockers costs a little time in every round.
- This arrives the next time GTOpen is restarted (it rebuilds itself).

## 1.65.2 - 2026-12-23

- My Hands: in a game with tournament payouts, a tournament hand is now checked only when the prizes weigh about the same at both tables. 1.65.0 compared the stacks you could win or lose and nothing else, so 10 bb beside stacks of 100 and 12 was checked in a game with 10, 56 and 56. The same 10 bb is at stake, but your all-in has to win 69% of the time at one table and 54% at the other, and right folds were called mistakes.
- The hand's grey tag says so: "with these stacks an all-in against SB has to win 69% of the time, in the game 54%". Give the seats in the Preflop Lab stacks closer to the hand's and check again to see it.
- This matters near the money and at a final table. Far from it, and in a game without payouts, the same hands are checked as before.
- If you checked tournament hands in a game with payouts on 1.65.0 or 1.65.1, check them again.

## 1.65.1 - 2026-12-23

- Preflop Lab: all-in equities are now exact. GTOpen looked up how often one hand beats another in a table made from 20,000 random deals per matchup, which was a quarter of a point off on average and 1.2 points at worst: 33 against A2o read 67.6% and is 68.8%. The new table counts every possible board.
- Expect small changes. At 100 bb the ranges barely move. With short stacks a few borderline hands can switch, such as 76s on the button between a small raise and a shove at 15 bb. In the games we compared, playing the old answers cost less than 0.1 bb per 100 hands.
- Games you saved keep their strategies. Their EVs can differ in the last digits, because they are worked out with the new table.
- Pots with three or more players all-in are priced another way and do not change.
- Thanks to adihebbalae for the report (issue 123).
- This arrives the next time GTOpen is restarted (it rebuilds itself).

## 1.65.0 - 2026-12-23

- My Hands checks tournament hands. Drop a tournament file and open a game in the Preflop Lab with about the same stacks, with tournament payouts on if they matter: hands within a quarter of that depth are checked, with your payouts counted before and after the flop. The others stay in the list, and their grey tag says why ("you had 12 bb, the game has 20 bb"). Open a game for the other depth and check again to see those.
- What counts is the stack you could win or lose: yours against the biggest other one, and against each player who put money in. A game that takes rake does not check tournament hands.
- After the flop, prizes are worked out from the stacks the hand was really played with. In a game with payouts this used the game's stacks, and a hand played deeper than the game could not be checked past the flop at all.
- OPEN IN BROWSE in My Hands works again. Since 1.60.0 the button did nothing.
- A hand or a report flop from a game with tournament payouts now keeps them when it opens in Browse. It was solved for chips there.
- Knockout tournaments are listed but not checked, because GTOpen does not count bounties. Tournaments where the big blind pays the ante for everyone are not checked yet either.
- To check a tournament file you added before, drop it again.

## 1.64.2 - 2026-12-23

- My Hands: a hand you typed in can now be checked against a Preflop Lab game with a big blind ante, the usual ante in live tournaments. CHECK THIS HAND stayed grey and said the antes did not match. Type each player's share in the Ante box: $1,000 at 8 seats is $125.
- The same button also refused a hand with a straddle when the game had that very straddle. It works now. A small blind far from the game's is told before you check, not after.
- If a hand's ante is not the game's, the note under the opened hand now says when the game's is paid by the big blind alone.

## 1.64.1 - 2026-12-22

- Solves on a graphics card finish 5 to 29% sooner, with the same answers. A solve stops now and then to check how accurate it is, and to copy the unfinished strategies over so you can browse them. It did both more often than was useful. It now works out from its last checks when the target can be reached and leaves out the checks before that, and it copies less often when a copy is slow.
- Measured on an RTX 5090, before and after. Flops against one opponent: 6.5 to 5.5 seconds, 4.7 to 3.9, and a 3-bet pot 2.0 to 1.4; to a target of 0.1%, 11.4 to 8.5. A three-player flop: 485 to 441. Preflop Lab games: six players 208 to 195, two short stacks 11.1 to 10.5, a final table 58 to 51, eight players 153 to 144. A turn spot takes a tenth of a second, as it did.
- The accuracy targets have not changed. All ten solves stopped at the same round as before, nine of them with exactly the same strategies. The tenth is the three-player flop, which on a graphics card never came out the same twice to the last digit, before this change either.
- The convergence chart has fewer points, because there are fewer checks. The Solve panel's "check every" box is gone: GTOpen decides this by itself.
- This arrives the next time GTOpen is restarted (it rebuilds itself).

## 1.64.0 - 2026-12-22

- Preflop Lab: big games that only just fit your graphics card solve much faster. GTOpen solved such a game in one piece with barely enough room, and then it could not use the faster way of learning that other games have had since 1.45.0. It now solves the game a part at a time instead. An 8-player game with 2.9 million decisions did its first 300 rounds in 96 seconds on an RTX 5090, where it took 759. A 9-player game with 875,000 decisions, with the card held to the memory of an 8 GB one, did 400 rounds in 57 seconds instead of 476. The last stretch to a very exact answer gains less, 1.5 to 2 times.
- Games too big for the card in one piece are faster as well, because working a part at a time got quicker: the biggest game we tried (11.5 million decisions) does a round in 1.2 seconds instead of 1.75, with exactly the same answer.
- Smaller games gain too when the card is nearly full.
- GTOpen picks the fastest way by itself, from the size of the game and the free memory on your card. There is nothing to set. Games with plenty of room solve exactly as before.
- The answers are as good as before. Where a game is now solved another way, the last digits can differ from an older version's.
- This arrives the next time GTOpen is restarted (it rebuilds itself).

## 1.63.0 - 2026-12-22

- Preflop Lab: games too big for the graphics card in one piece solve faster. Every 50 rounds a solve works out its flop values again with the learned nets, and in these games that was still done on the processor while the graphics card waited. It now runs on the graphics card, one part of the game at a time. In the biggest game we tried, 8 players at 150 bb with limps and two open sizes (11.5 million decisions, RTX 5090), that step went from 42 seconds to under 1, and the first 150 rounds of the solve from 466 seconds to 355.
- Games that fit the card in one piece get some of this too, because the values of flops three players see are now worked out there as well: an 8-player 150 bb game went from 161 to 142 seconds to the usual target.
- The answers are as good as before. The last digits can differ from an older version's because the graphics card rounds a little differently; no seat's EV moved by more than 0.0003 bb in a finished solve.
- This arrives the next time GTOpen is restarted (it rebuilds itself).

## 1.62.0 - 2026-12-22

- Solving again after you lock a decision takes about half the time. The solve now goes on from the answer you had without letting that old answer slow it down. Measured on an RTX 5090, 15 locks on three flops: 71 seconds before, 34 now, and none of them slower.
- Putting a player model on a solved spot and solving again takes under 3 seconds on a flop where it took about 29. The answer is also closer to the best one: the EVs are 4 to 11 times nearer to a very long solve.
- Reports against a player model are more than twice as fast (8 flops: 106 seconds before, 44 now), and they are now right. Until now such a report stopped before your best answer to that player was found. On our 8 test flops it showed your EV 4 to 8% of the pot too low, and some bets too rarely (Ks7h2d: 66% where the full answer is 77%). Run saved reports against a player model again if you use them. Plain reports and reports with "Trust the read" below 100% were not affected.
- Change a spot you have solved and BUILD it again: the new solve starts from the one before when the two are close, that is the same board, similar ranges and stacks, any bet sizes. That saved about a third of the time over 33 edits on three flops, and the answers were as close to a very long solve as those of a solve from nothing.
- WHY for range bets works its check out in fewer rounds, for the same reason.
- After solving again, the iteration count starts over instead of adding to the old one.
- This arrives the next time GTOpen is restarted (it rebuilds itself).

## 1.61.0 - 2026-12-22

- Preflop Lab: games with tournament payouts, games with unequal stacks and games too big for the graphics card in one piece now solve about twice as fast on a graphics card. They get the method other games have had since 1.45.0: while a solve is still rough, a learning round uses 64 of the 1,024 sample deals that price pots with three or more players, a different set every time. Once the accuracy check shows the solve is close, it goes back to all 1,024.
- Measured on an RTX 5090, to the usual target: an 8-player final table went from 101 to 58 seconds, the bubble of a big tournament from 173 to 105, a six-player table with two short stacks from 26 to 12, and an 8-player 150 bb game solved in parts from about 740 to 377. To a gap of 0.01 bb they are 2.5 to 5.6 times faster.
- The biggest game we tried, 8 players at 150 bb with limps and two open sizes (11.5 million decisions), did its first 100 rounds in 5 minutes instead of about 27.
- The answers are as good as before: against much longer solves of the same games the new strategies are as close as the old ones, and no seat's EV moved by more than 0.0004 bb. Every accuracy check still uses all 1,024 deals. The numbers are no longer the same to the last digit as an older version's.
- Solves with the trust dial work as before.
- This arrives the next time GTOpen is restarted (it rebuilds itself).

## 1.60.2 - 2026-12-22

- Three-player postflop solves on the graphics card are faster on every flop where suits can be swapped: two-tone, one-suit, paired and three of a kind. On K♠9♠4♣ nothing changes when hearts and diamonds swap, so a heart turn and a diamond turn are the same game, and GTOpen now solves only one of them. Two-player solves and three-player solves on the processor already did this.
- Measured on an RTX 5090: 1.5 to 1.7 times faster on most two-tone and paired flops, 3.3 times on three of a kind and 3.6 times on one-suit flops. A round of a big K♠9♠4♣ solve went from 1.27 to 0.75 seconds, and one of K♠9♠4♠ from 1.26 to 0.35. They also need less of the card's memory (27 GB became 17 and 8), so spots that were a tight fit have more room.
- Flops with three different suits and no pair, about 3 in 10, take as long as before: no two suits are alike there.
- The strategies are the same. Browse and saved solves still hold every turn and river card.
- The pool's three-player solves gain too, once a contributor updates.
- This arrives the next time GTOpen is restarted (it rebuilds itself).

## 1.60.1 - 2026-12-22

- Reports and My Hands finish sooner when the graphics card solves them, with exactly the same answers. The card used to wait while the last flop was written down and the next one was made ready. Now those happen beside it: the next flop is set up and the last one is read while the card solves the one between. Making the card ready for a flop is also quicker.
- Measured on an RTX 5090: a report over 8 flops went from 55 to 33 seconds, one with WHY over 4 flops from 48 to 32, and a check of 24 hands from 52 to 36. A report against a player model gains little (60 to 56 seconds), because nearly all of its time is the solve itself. Every number in them is the same to the last digit.
- Without a graphics card nothing changes: the solve already uses the whole processor.
- This arrives the next time GTOpen is restarted (it rebuilds itself).

## 1.60.0 - 2026-12-22

- New tab, 5 · PRACTICE: you see the table and act, and the solve's answer comes after you do. It is the same answer an opened hand in My Hands shows: what the solve does with your cards, what each action gives up, ODDS and WHY.
- Your leaks: hands you played are dealt again at one decision, up to 20 in a round. A round is one of your leaks or a mix of them all, and the hands that cost you are mixed with ones you got right. After each answer it says what you did when you played the hand. Your hands are already checked, so nothing has to be solved.
- The solve you have open: whole hands from the flop, turn or river on. You play one seat and the solve plays the other, up to a fold or the showdown.
- Before the flop: one decision a hand from the game open in the Preflop Lab. Pick your seat and the spot: first in, facing an open or facing a 3-bet.
- CLOSE ONES leaves out the easy hands: you get cards whose two best plays are worth nearly the same.
- At the end of a round: how many you played as the solve, what the misses cost next to what they cost when you played them for real, and each miss with its WHY. PRACTICE THESE AGAIN deals only those. Your last rounds are listed under LATELY.
- On a phone each hand is a full screen with the buttons in reach of your thumb. At the desk the keys work too: F, C, R, A, the numbers for the bet sizes, and space for the next hand.
- The six tab names at the top now stay on one line in a window down to about 1,500 pixels wide, also while a solve runs, and on a phone the top bar no longer makes the page slide sideways.
- My Hands: the note that the solve mixes several actions, "so none of them is a mistake", no longer shows under an action that was a mistake.
- This arrives the next time GTOpen is restarted (it rebuilds itself).

## 1.59.0 - 2026-12-22

- My Hands: type in a hand you played at a real table. ENTER A LIVE HAND, beside the place for a hand history file, opens a table you click. Pick your seat and your two cards, then say what each player did: fold, check, call, one of the usual sizes, or any amount. Click a seat further round and everyone before it folds. The flop, turn and river come from a deck you click or from the keyboard. Amounts are in dollars or in big blinds.
- Change anything later: click a step in THE HAND SO FAR to change it (what came after stays if it still fits), a stack to correct it, or UNDO to take back the last click. Blinds, seats, an ante and a straddle from UTG or the button are set once per session, and the button moves on by itself for the next hand.
- CHECK THIS HAND checks it against the game open in the Preflop Lab, like the hands of a file, and opens it with the replay, ODDS and WHY. SAVE, NEXT HAND keeps it for later: CHECK THE NEW HANDS then checks only the ones you added. A hand you typed in can be changed or deleted from its replay.
- My Hands on a phone: the live hand is a full screen with an upright table and big buttons at the bottom, so a hand can go in between two deals. The list of hands and the replay now fit a phone's width too, and the tabs at the top stay on one line.
- A hand with a straddle is checked only against a Preflop Lab game with the same straddle. Before, the straddle was not looked at.

## 1.58.0 - 2026-12-21

- Preflop Lab: built-in scenarios for the tables of five more poker sites, the biggest by cash players besides CoinPoker: GGPoker, PokerStars, WPT Global, iPoker and Winamax. There is one per stake, NL2 to NL1000 where the site runs it, each with the site's own rake and cap as its rake page lists them this month. The raise sizes and limps are the ones the CoinPoker scenarios use.
- GGPoker has CoinPoker's rake and caps and rakes a 3-bet pot that ends before the flop, but its six-seat tables have no ante. PokerStars, iPoker and Winamax take no rake before the flop. PokerStars is the ordinary tables; Zoom charges a little less at NL2 to NL10.
- WPT Global is its usual table, not a six-seat one: eight seats, a 2 bb straddle from the first seat and an ante of one small blind from everyone, 4% rake. Its scenarios are 100 bb deep like the others, which is a choice: the site lets you sit with 100 to 1,000 bb, and limps are off, because eight seats with limps make a game of about 5 GB. Tick "allow limps" if your computer has the room.
- The Scenario list now shows each site's tables under the site's name.

## 1.57.0 - 2026-12-21

- My Hands: point at a line of WHY in an opened hand, or tap it, to see which of the other player's hands the line means. A small chart shows their range with the hands of that line lit. Beside it is each kind of hand with what it brings, how much of their range it is, and how many of that kind call, fold or raise. Hands with a draw are listed apart from those without, so "called by third pair" now says whether that is every third pair or only the ones with a flush draw or a gutshot.
- Hands checked before this version get a WHICH HANDS button under the opened hand. It solves that one flop again and adds the hands to its WHY lines.
- This arrives the next time GTOpen is restarted (it rebuilds itself).

## 1.56.3 - 2026-12-21

- My Hands: when a player shoves for more than you have left, the opened hand now shows one pot and one price everywhere. With 69.3 bb behind against a raise to 94.1, the line over the solve said "pot 160 bb · 80.9 bb to call" while ODDS worked with 149 and 69.3. ODDS was right: you can only call 69.3, and the 11.6 bb above your stack go back to the raiser whatever you do. The line now reads "pot 149 bb · 69.3 bb to call · 11.6 bb of CO's raise goes back", the table's pot says the same, and ODDS names the raise as it was made: "CO raises to 94.1 (82.5 effective)".
- Nothing needs checking again: open the hand and the amounts are right.

## 1.56.2 - 2026-12-21

- WHY: on the river, the Bluff line no longer counts a better hand's raise as a fold. A hand that bets, is raised by a better hand and folds can still do better than after a check, because the bet it loses is smaller than the bet it would have called after checking. That gain was listed under Bluff as "folds out" those hands, so a top pair that bet half pot could read "folds out straights, sets and better top pair" when the straights and sets had raised it. It now sits in the Block line, which on the river reads "loses less to ... than after a check", and Bluff keeps only hands that really fold, to the bet or to a raise back. The total of a hand does not change. This is the same in Browse, in reports and in My Hands.
- My Hands: a hand checked before this version that shows a Bluff line on the river gets a WHY button under it. It solves that hand's flop again and works WHY out again.
- This arrives the next time GTOpen is restarted (it rebuilds itself).

## 1.56.1 - 2026-12-21

- WHY no longer calls the same hand a better one. With A K on a jack-high flop, a call's WHY said "Catches up: behind better ace high now, wins often enough later", and a raise's said it "folds out better ace high". There is no better ace high than A K: those were the other player's A K, which splits the pot. WHY now names them "the same hand", in Browse, in reports and in My Hands, and a call compared with a fold has its own line for them: "Chops: splits the pot with the same hand".
- My Hands: a hand checked before this keeps its old words. Where they may be wrong, a WHY button under the opened hand solves its flop again and puts them right.
- This arrives the next time GTOpen is restarted (it rebuilds itself).

## 1.56.0 - 2026-12-21

- Preflop Lab: flops three players see are now valued by a second learned net, trained on solved three-player flops, instead of as if everyone checked to showdown. Checking down gave every hand its full share of the pot, so calls into three-way pots looked too good: in a button, small blind and big blind game the big blind called an open and a call 67% of the time, and now 22%. Against exact solves of real three-way flops the old values were off by 10 to 16% of the pot for a hand, the net by about 5%.
- New games use it by themselves, except games with tournament payouts. Saved games keep the values they were solved with, so RE-SOLVE continues them as before. Flops four or more players see are still valued as a check-down.
- This arrives the next time GTOpen is restarted (it rebuilds itself). A game saved with the new values cannot be opened by an older GTOpen.

## 1.55.4 - 2026-12-20

- Preflop Lab: games with the Leafnet model solve faster on a graphics card. Every 50 rounds the learned flop values are now worked out on the card itself, in about a hundredth of a second, instead of copying the whole solve to the processor and running the model there for about 2 seconds. On our test desktop (RTX 5090) a six-player 100 bb game took 117 seconds to reach its accuracy target instead of 202, at the same round, and every seat's EV came out the same to within 0.0001 bb. It uses about 40 MB more of the card's memory. Games the card has no room for this, and the trust dial, work as before.
- This arrives the next time GTOpen is restarted (it rebuilds itself).

## 1.55.3 - 2026-12-20

- Postflop solves on a graphics card work out showdowns faster. On our test desktop (RTX 5090) the showdown step took 0.62 thousandths of a second a round instead of 1.00, a report over eight flops took 50 seconds instead of 61, and a trust sweep 54 seconds instead of 63. The answers are the same, apart from rounding in the last digits, and it uses no extra card memory.
- This arrives the next time GTOpen is restarted (it rebuilds itself).

## 1.55.2 - 2026-12-20

- Reports, size comparisons and My Hands keep each flop's solve in full precision when it runs on a graphics card and the computer has the memory for it. Reports against a player model, with or without the trust dial, are then faster and their numbers no longer drift (by up to 0.2 bb in a 5.5 bb pot in our tests). When memory is short, or the flop is solved on the processor, they keep the smaller form as before, so nothing gets slower.
- This arrives the next time GTOpen is restarted (it rebuilds itself).

## 1.55.1 - 2026-12-19

- Reports are a little faster on a graphics card. Between flops GTOpen now keeps its link to the card and its working memory instead of setting both up again, reads back only what the report shows, and keeps the solve on the card while the hero adapts to a player model. On our test desktop (RTX 5090) a report over eight flops took 51 seconds instead of 55, the same report against a player model 154 seconds instead of 162, and with the trust dial at 50% 150 seconds instead of 181.
- A plain report gives the same numbers as before. A report against a player model can differ in the third decimal of a big blind (at most 0.002 bb on those eight flops): the solve used to be rounded on its way off the card and back before the hero adapted, and now it stays on the card as it is.
- Preflop Lab: solves with three or more players in a pot are a little faster on a graphics card, with the same results to the last digit. On that desktop a learning round of a six-player 100 bb game took 40 thousandths of a second instead of 45 and an accuracy check 0.32 seconds instead of 0.39. With the Leafnet model, whose refreshes take as long as before, 300 rounds took 22.7 seconds instead of 23.9.
- After its first postflop solve on a graphics card GTOpen now keeps a few hundred MB of the card's memory and up to 256 MB of the computer's memory until it is closed. That is what saves the set-up time.
- The speed-up arrives the next time GTOpen is restarted (it rebuilds itself).

## 1.55.0 - 2026-12-19

- My Hands: the list of hands has a new column, RESULT, BB: what you won or lost in each hand, in big blinds (what you took from the pot less what you put in). Click the heading to sort by it, biggest loss first; click again for the biggest win first.
- A session read in before version 1.48 shows a dash there. Drop the same hand history file again and the results are added; nothing is checked again.

## 1.54.3 - 2026-12-19

- My Hands: the table of streets under an opened hand comes right under what the step shows. No empty room is kept any more for steps with ODDS and WHY when the step you are on has neither. The arrows stay where they are while you step through the hand.

## 1.54.2 - 2026-12-19

- My Hands: the table of an opened hand is less tall. The line with the arrows and street dots under it now ends about level with the ODDS box beside it when you face a bet, so the WHY blocks start right under both and the hand takes less room. Each seat's chips sit in the free row over the board or under the pot, where they no longer run into the board in a narrow window.

## 1.54.1 - 2026-12-19

- My Hands: the line with the back and forward arrows, NEXT MISTAKE and the street dots sits right under the table of an opened hand, above the WHY blocks. Nothing over it changes height, so it is in the same place at every step and in every hand. It is always a single line: where the room is short the streets read PRE, FLOP, TURN, RIVER, END, and in a very long hand the dots get smaller.

## 1.54.0 - 2026-12-19

- My Hands: the opened hand is laid out tighter, in two columns of one width. The table is on the left with the first WHY block under it; your action, the solve's mix and ODDS are on the right with the second WHY block under them, edge on edge. Before, everything was in one long column beside the table. The hand takes about a fifth less room.
- ODDS and WHY each have a header that stands out: the name on a lit tag and what the block is about in plain words. The verdict (AS THE SOLVE, MISTAKE) sits on the line of your action.
- A click on a header folds that block to one line with its main numbers (pot odds, equity, EQR, MDF, what a bluff needs; for WHY the net and the kind of bet). It stays folded while you step through hands, until you click it again.
- In ODDS a line now parts the three sums: the call, MDF and the bluffs.
- Fixed: "Bluff needs" for your own bet or raise wrote the solve's nearest size instead of the chips you put in (a raise to 7.5 read "7.4 ÷ (7.4 + 7.5 pot)"). It now counts your own chips. The percent was right to within a point.

## 1.53.0 - 2026-12-18

- My Hands: an opened hand now shows the ODDS of each decision after the flop, with the sums written out in the hand's own amounts.
- Facing a bet or a raise: your **pot odds** (the call ÷ the pot with your call in it), your **equity** against the hands the solve bets with there, and your **EQR**, the share of that equity the call really gets you once the betting still to come is counted. The three close: what you get less what you need, as a share of the pot, is exactly what the call earns more than the fold.
- **MDF** against the bet (the pot ÷ the pot plus the bet), beside how much of your range the solve really continues with.
- A bet or raise that is a bluff with your cards, your own or one the solve makes: **how often it has to get a fold** to break even (the bet ÷ the bet plus the pot), beside how often the solve's other player folds to it when you hold those cards.
- Every row has a small bar with a line at the number it has to reach, and its name explains itself when you point at it.
- Hands checked before this version show the pot odds, MDF and the folds a bluff needs right away. Their equity, EQR and the other player's folds were not kept: the ODDS button under an opened hand solves its flop again and adds them (the WHY button does too).
- After the flop and two players only, like WHY.
- Equity, EQR and the other player's folds arrive the next time GTOpen is restarted (it rebuilds itself). Until then the app asks for that restart.

## 1.52.1 - 2026-12-18

- My Hands: the forward and back arrows of an opened hand stay where they are while you step through it. Before, a step with WHY under it was taller than the others, so the arrows and the table of streets below them jumped down under the mouse. The space beside the table is now as tall as the hand's longest step from the start.
- A WHY line in the opened hand uses the room on its right before it goes onto a second line.

## 1.52.0 - 2026-12-18

- My Hands: an opened hand now says why the solve's best action beats yours, folds included. Before, WHY only compared a bet with a check or a raise with a call, so after a call that should have been a fold it explained the raise and said nothing about the fold.
- At each decision after the flop WHY now compares your action with every other choice the solve has there: a call with a fold, a bet with a check, a raise with a call, one bet size with another. Where your action lost chips, the solve's best action comes first and its heading says so, such as "Fold is best: your call compared with a fold".
- A call compared with a fold has its own four lines: **Ahead** (the hands you beat), **Catches up** (hands that are ahead now, where calling still earns), **Loses** (the hands you lose to) and **Loses later** (hands you are ahead of now and lose to by the river). A call that earns its keep is named a bluff-catcher, a value call, a drawing call, a float or a call to improve.
- When you folded, the same lines show what a call would have won and lost, so you can see whether the fold was right.
- The numbers are exact, as before: the lines of a comparison add up to the difference between the two actions' EVs with your cards.
- WHY in Browse and in the hand review: where a better hand calls and the bet still gains, the line read "Draw" for every hand without a pair. For a hand with no real draw, such as ace high that can pair up, it now reads **Improves**. "Draw" is kept for flush and straight draws.
- Hands checked before this version keep the one comparison they had. The WHY button under an opened hand solves its flop again and adds the rest.
- A choice the solve hardly ever makes at that spot is left out, because the solve never learned what follows it. After the flop and two players only, as before.
- The new comparisons arrive the next time GTOpen is restarted (it rebuilds itself). Until then the app asks for that restart.

## 1.51.0 - 2026-12-18

- Finding the best bet size is faster. The comparison solves the same flop once for each candidate size, and those solves end close to each other. Each size now starts from what the solve of the nearest size learned instead of from nothing, and reaches the same accuracy in about half the rounds. This is the Best size report, FIND BEST SIZE in Browse and in a street report.
- On our test desktop (RTX 5090), comparing five sizes plus the fine search on eight single-raised flops took about 4 minutes instead of 4 minutes 50. Four flops for the first player to act took 2 minutes 10 instead of 2 minutes 36, and four 3-bet pot flops 37 seconds instead of 47. The seconds fall less than the rounds because on a graphics card about 2 seconds of every solve are setting up and reading the result back, which this does not touch.
- On a computer without a graphics card the gain is bigger, because there the rounds are nearly all of the time: in a processor test on turn spots, the solves that had a neighbour to start from took 10 seconds instead of 17.
- The results are the same within the accuracy of the solves. In 82 pairs of solves on the desktop every EV agreed between the two ways. The best size was the same on 13 of 16 flops; on the other 3 the sizes tie, and the one named best changed inside the same tie band. One tie band came out one size wider.
- There is nothing to set. A size more than twice or less than half the nearest solved one still starts from nothing, because a start from that far away does not help.
- GTOpen is now built for the processor of your own computer instead of for any 64-bit processor. The results are identical to the last digit; the parts of a solve that run on the processor are faster. On the test desktop (Ryzen 5950X) 60 rounds of a deep flop on the processor took 31 seconds instead of 37. Solves on the graphics card change little.
- Both arrive the next time GTOpen is restarted. That start rebuilds everything once, which takes about 4 minutes.

## 1.50.0 - 2026-12-18

- Postflop solves are smaller and faster on flops with a pair in two suits and a third card in another suit (7♣7♦A♥, about 1 flop in 12), and on three-of-a-kind flops. On 7♣7♦A♥ nothing changes when clubs and diamonds swap, so the two halves of the game are the same and GTOpen now solves one of them. It did this for two-tone and one-suit flops already, but missed it when the suits to swap were on the board.
- On our test desktop (RTX 5090) 200 rounds of a deep single-raised pot took 3.4 seconds instead of 5.0 on 7♣7♦A♥, with a fifth less card memory, and 2.0 seconds instead of 5.3 on 7♣7♦7♥, with a third less. Turn boards with two pairs gain the same way. Every other board solves exactly as before.
- The results are the same, within the accuracy of the solve. There is nothing to set.
- On these flops a lock on single combos now has to treat twin combos alike (A♣K♣ and A♦K♦ on 7♣7♦A♥), as it already did on two-tone flops. The lock editor names the twin that is missing.
- A solve of such a flop that an older version saved with locks loads and runs as it always did. Where its locks treat twins differently, GTOpen keeps solving it the old way instead of reading it wrong.
- Thanks to soray42, who found and built the speed-up (pull request 213).
- The speed-up arrives the next time GTOpen is restarted (it rebuilds itself).

## 1.49.1 - 2026-12-18

- A solve's progress no longer freezes just after it starts. If you started a solve right after building, editing a lock, stopping or loading, a late status reply from before the solve could stop the progress line, the iteration count and the chart from updating while the solve went on. In the postflop solver it could also show "solve done" at once, and then miss the real end of the solve and the Browse refresh. Fixed in the Preflop Lab and the postflop solver. A refresh of the page is enough.
- Thanks to Eric Hauser, who found and fixed this (pull request 218).

## 1.49.0 - 2026-12-17

- My Hands: an opened hand now shows WHY at each of your decisions after the flop. Under the solve's mix for your cards it lists what your bet gains (value, equity denial, bluff) and what it costs (pays off, gets raised, loses action), in big blinds, with the kinds of hand each comes from, and how they net out against a check. It is the same split as WHY in Browse, for your own two cards.
- When you checked or called, WHY is about the bet or raise the solve makes most there, so you see what you passed up.
- The check works WHY out while it has the hand's flop solved. On our test machine that added 0.2 seconds to a flop whose solve took a minute.
- A hand that was checked before this version has no WHY stored. A WHY button under the opened hand solves that one flop again and adds it.
- No WHY before the flop, for a fold, or in pots with three or more players. Where the solve bets its whole range and you bet too, the hand says so and Browse's WHY covers it.
- This version needs GTOpen restarted (it rebuilds itself): the header shows "restart GTOpen" until then.

## 1.48.6 - 2026-12-17

- My Hands: OPEN IN BROWSE in an opened hand now has dark text on its green, like SOLVE and the app's other green buttons. Its text was yellow, which was hard to read.
- The step buttons above it (back, on, NEXT MISTAKE) had the same stray yellow text and now read like the app's other buttons.
- A refresh of the page is enough to get this.

## 1.48.5 - 2026-12-17

- Browse, HANDS: the tip on a color block of a hand card now looks like the app's other tips: the action with its color, the hand, and how often and EV lined up in a small table. It was one plain line of text.
- A refresh of the page is enough to get this.

## 1.48.4 - 2026-12-17

- My Hands: the text in the YOU column now has the color of the action you took, the same colors as the charts: a fold is blue, a check or call green, a bet or raise red, and a bet or raise all-in purple. This holds in the hands list and in the opened hand.
- In the opened hand the row of your costliest decision keeps its red edge and tint. Its YOU text no longer turns red for that, so red there always means a bet or raise.
- A refresh of the page is enough to get this.

## 1.48.3 - 2026-12-17

- My Hands: the green line round an opened hand now goes all the way round. The hand's row in the list had no line on top, a double line on its left and none on its right.
- A refresh of the page is enough to get this.

## 1.48.2 - 2026-12-17

- Preflop Lab: the ante in the built-in CoinPoker scenarios from NL25 up is now 0.24 bb from every seat, not 0.16. CoinPoker's NL25 tables charge $0.06 today; the 0.16 came from hands played in the spring, when it was $0.04.
- Only NL25 is confirmed at the table. NL50, NL100, NL200 and NL500 use the same 0.24 bb as our best estimate, so check the lobby if you play those.

## 1.48.1 - 2026-12-17

- Preflop Lab: the built-in CoinPoker scenarios from NL25 up now have the ante those tables play with: 0.16 bb from every seat ($0.04 at $0.10/$0.25, $0.08 at $0.25/$0.50). NL2, NL5 and NL10 have no ante, as before.
- The NL25 and NL50 ante is read from real hands played there. For NL100, NL200 and NL500 we assumed the same 0.16 bb and have not confirmed it, so check the lobby if you play those.
- The small blind is now 0.4 bb in the NL5, NL25 and NL500 scenarios, because those tables are $0.02/$0.05, $0.10/$0.25 and $2/$5. It was 0.5 bb.

## 1.48.0 - 2026-12-17

- My Hands: the replay of a hand now ends with how the hand ended. One more step after the last action, RESULT, shows who took the pot and how much, the cards the other players turned over at the showdown, and what the hand did to your stack ("YOUR RESULT · −30.4 BB").
- A player who mucked reads "did not show". A hand run twice lists each board with who won it. A cash-out of an all-in is shown as what it paid.
- Hands you read in before this version do not have their ending stored. Drop the same hand history file on My Hands again: the hands you already have get their ending, no new session is made and nothing is checked again. Until then the last step of a replay says so.
- A refresh of the page is enough to get this.

## 1.47.2 - 2026-12-17

- My Hands: in a hand's replay it is now plain who you are up against. A player still in the hand has a lit seat and blue card backs, and a seat that folded fades further into the table. Before, the two looked almost alike.
- A refresh of the page is enough to get this.

## 1.47.1 - 2026-12-17

- My Hands: an opened hand now replays from the beginning, at the deal. Before, it opened at your costliest decision. NEXT MISTAKE still jumps straight to the mistakes.
- A refresh of the page is enough to get this.

## 1.47.0 - 2026-12-17

- My Hands: OPEN IN BROWSE now fills Bet sizing with more than the hand's own sizes. The sizes the hand was played with are still there, and the common ones come beside them: a small bet (33%), a big one (75%) and an overbet (125%) on every street, the usual raise, and a lead on the turn and river into the player who bet last.
- A real size that is about the same as a common one takes its place (a 67% bet stands where 75% would be). Any other real size is added (a 188% shove sits beside 125%), and a real raise is added beside the usual one. Before, a real size always replaced the nearest one, and a real raise was the only raise.
- How many of the common sizes you get depends on room. A 3-bet pot fits with all of them. A single-raised pot 100 bb deep with every size on every street is too big for any graphics card, so GTOpen tries the widest set first and steps down until the solve fits your card as it is at that moment: the flop overbet and the leads go first, then turn sizes, then river sizes. With no room for any of it you get what you had before. Without a graphics card the same is done by the size of the tree.
- Browse still opens at your decision with your hand picked. The solve has more sizes than the check had, so it takes longer than before and its numbers can differ a little from the ones in the list.
- A refresh of the page is enough to get this.

## 1.46.0 - 2026-12-17

- My Hands: a hand that is already in one of your sessions is no longer read in twice. Drop a newer export of the same tables and the new session holds only the hands you did not have yet, so no flop is solved a second time.
- Under the drop area it says how many hands were skipped and which session has them. If the file holds nothing new, no session is made.
- Sessions you already have are not changed. To read a file in from the start, delete its session first.
- A refresh of the page is enough to get this.

## 1.45.1 - 2026-12-17

- Preflop Lab: eight new built-in scenarios for CoinPoker's six-max cash tables, one per stake from NL2 to NL500. They differ only in the rake cap: 5% rake at every stake, capped at 10 bb (NL2, NL5, NL10), 8 bb (NL25, NL50), 5 bb (NL100), 3 bb (NL200) and 1.6 bb (NL500).
- The rest is the same in all eight: 100 bb stacks, opens of 2 bb, 3-bets and later raises of 3 times the raise in position and 3.5 times out of position with the callers' money added, up to 4 raises, all-in as a raise size, a jam once a raise commits over 33% of the stack, and limps allowed.
- Their rake type is GG Network, because CoinPoker uses the same rule: a pot that ends before the flop is raked only after a 3-bet.
- The caps are the ones for five or more players dealt in, as listed by rake trackers in October 2026. Check the lobby if a cap matters to you.

## 1.45.0 - 2026-12-17

- Preflop Lab: solves with three or more players in a pot are about two and a half times faster on a graphics card. On our test desktop (RTX 5090) 200 rounds of a six-player 100 bb game took 19 seconds instead of 50.
- How: pots with three or more players are priced on 1,024 sample deals. While a solve is still rough, a learning round now uses 64 of them, a different set every time, so every deal is still used equally often. Once the accuracy check shows the solve is close (a total gap under 0.01 bb), it goes back to all 1,024, because the last digits need them. So the gain is largest early: about 3 times faster to a gap of 0.02 bb, 2 times to 0.01 and 1.5 times to 0.005 on the games we timed.
- Every accuracy check uses all 1,024 as before, so the accuracy shown is measured exactly as it was.
- A solve's numbers are no longer the same to the last digit as an older version's. Solving the same game the same way twice still gives the same answer.
- Games with tournament payouts (ICM), the trust dial, side pots from unequal stacks, and games too big for the card in one piece are solved as before for now.
- The speed-up arrives the next time GTOpen is restarted (it rebuilds itself).

## 1.44.3 - 2026-12-17

- Preflop Lab: solves with three or more players in a pot are faster on a graphics card, with the same results to the last digit. On our test desktop (RTX 5090) 200 rounds of a six-player 100 bb game took 42 seconds instead of 53.
- The card used to start eight small jobs for every range it might need in a pass, and most of them had nothing to do. It now starts one.
- Leafnet games: preparing what the net reads at each refresh takes a little over half the time (0.4 seconds instead of 0.7 per refresh on that game).
- The speed-up arrives the next time GTOpen is restarted (it rebuilds itself).

## 1.44.2 - 2026-12-17

- Browse and Reports: WHY is worked out much faster. It used to go through the other player's range one hand at a time and replay the whole spot for each; it now follows each of your hands down only the lines that hand actually plays. The answers are the same as before.
- On our test machine (4 processor threads) WHY on a wide single-raised flop took 3 seconds instead of 3 minutes. A report with WHY switched on saves that time on every flop.
- A bet the whole range makes (a range bet) still takes a while the first time: GTOpen has to work out what a check would have earned first, and that part is a solve of its own.
- The speed-up arrives the next time GTOpen is restarted (it rebuilds itself).

## 1.44.1 - 2026-12-17

- Preflop Lab: solving with the Leafnet model is faster. Most of the model's file turned out to be dead weight that does nothing except slow the processor down, and GTOpen now skips it. The results are exactly the same as before, to the last digit.
- How much it saves depends on the game. On our test PC a six-player 100 bb cash game solved about a fifth faster (200 rounds in 60 seconds instead of 75). A game with few two-player flops, such as a short-stacked tournament table, hardly changes.
- The speed-up arrives the next time GTOpen is restarted (it rebuilds itself).

## 1.44.0 - 2026-12-16

- Preflop Lab: games with tournament payouts (ICM) now use the Leafnet model for two-player flops, like every other game. Until now they used a simpler estimate. GTOpen turns Leafnet's answer into prize money and counts the risk to the stacks still behind.
- We checked it on 24 two-player flop pots from four tournament stages (final tables, the bubble and 10% left), each solved on 8 flops with the payouts on. What a whole range is worth was off by 1.5% of the pot on average, against 2.7% with the simpler estimate. Single hands are still rougher than that, so treat close decisions as approximate.
- These games take about twice as long to solve as before. They are still solved without blockers.
- A saved tournament game keeps the flop values it was solved with. Press BUILD GAME and solve again to get the new ones.
- This version needs GTOpen restarted (it rebuilds itself): the header shows "restart GTOpen" until then.

## 1.43.0 - 2026-12-16

- Preflop Lab: a player model built from real hands can now answer a raise differently depending on which seat raised and how big the raise is. Until now it had one answer per situation, with only a few size steps. The models that ship with GTOpen do not have this data and play as before; docs/raise_corrections.md says how to add it to a model of your own.
- Such a model also answers big raises itself when you put it on a seat. Other models still leave a raise of 25% of the stack or more to the solver. "Adaptive responses from % of stack" in the model editor changes this for either kind.
- This version needs GTOpen restarted (it rebuilds itself): the header shows "restart GTOpen" until then.

## 1.42.1 - 2026-12-16

- Fixed a rare wrong EV. When a hand's own cards block nearly everything the other player can hold, so it is only up against a tiny sliver of their range, the EV shown for it could be off by several big blinds (a fold could show +7 bb instead of 0). Those hands now show the right EV, whether the solve ran on the CPU or the graphics card.
- Solving speed is unchanged.
- Thanks to Tomasz Boguslawski, who found and fixed this (pull request 219).
- This version needs GTOpen restarted (it rebuilds itself): the header shows "restart GTOpen" until then.

## 1.42.0 - 2026-12-12

- Postflop solves too big for your graphics card's memory now still run on the graphics card, a part at a time, instead of dropping to the much slower CPU. Trees about one and a half to two times bigger than before fit this way. There is nothing to set: GTOpen picks it by itself.
- A solve that fits the card runs exactly as before, with the same results at the same speed. A part-at-a-time solve gives the same results too; each step takes about a quarter longer than a normal GPU solve, or more when the card is very tight.
- Before a solve, the memory line says "fits the GPU a part at a time" for such a tree. Solves with node locks, least-exploitable fitting or Trust the Read are not covered yet: when too big they go to the CPU as before.
- Thanks to soray42, who built this (pull request 115).
- This version needs GTOpen restarted (it rebuilds itself): the header shows "restart GTOpen" until then.

## 1.41.0 - 2026-12-12

- Preflop Lab: a new "Rake type" choice decides which pots the rake is charged on. "No Flop, No Drop" (the default) only rakes pots that reach the flop; "Full" rakes every pot, including one that ends before the flop; "GG Network" rakes a preflop pot once there has been a 3-bet.
- The choice belongs to the game you build, so saved scenarios and saved games keep theirs. Older scenarios and saves stay No Flop, No Drop.
- Update and refresh the page. GG Network needs the program rebuilt and restarted (close and reopen GTOpen); the header says when a restart is waiting.

## 1.40.2 - 2026-12-11

- Bold zeros are easier to read. In small bold numbers (the WHY tables in Browse and every other bold number in the app) the zero no longer has a dot in the middle, so it cannot be mistaken for an 8 or a 9. Numbers that are not bold look as before, and nothing moved or changed size. A refresh of the page is enough.

## 1.40.1 - 2026-12-11

- My Hands: the CHECK THE REST button now says how many hands it is for ("CHECK THE REST · 258 HANDS"). When some of them were left out before as too big for the graphics card, a note beside the button says how many, and what happens to them this time with and without GPU only. A refresh of the page is enough.

## 1.40.0 - 2026-12-11

- **My Hands: OVER TIME.** A fifth view. One bar per sitting, week or month shows the big blinds per 100 hands your mistakes cost, so you can see whether the number is coming down. Point at a bar for its hands and loss; click it to see those hands.
- Below it, your biggest leaks then and now: what each cost per 100 hands in your first third of the hands and in your last third, a small line of the time between, and a plain verdict: getting fixed, getting worse, no change, or too few to tell.
- A verdict is only given when the number of mistakes moved more than chance would move it. Click a leak to see its hands.
- A sitting ends with a break of more than an hour. The filters above narrow it: pick a seat to see that seat over time.
- Nothing has to be checked again, and a refresh of the page is enough.

## 1.39.0 - 2026-12-11

- **My Hands: PREFLOP CHART.** A fourth view. Pick a seat and a spot (folded to you, against an open, your open was 3-bet and so on) and see two charts side by side: what you did with each hand, and what the solve does with the very same cards.
- Hands where you made the same mistake again and again are framed in yellow. Point at a hand for the numbers; click it to see its hands in the list.
- WHERE YOU DIFFER adds the mistakes up in words ("You fold, the solve raises"), with the hands, how often and what it cost. Click one to see those hands.
- Against an open you can pick the seat that opened: the big blind against a button open is a chart of its own.
- A hand you were not dealt in the spot is dark in both charts. The filters above (date and the rest) narrow the charts too.
- Nothing has to be checked again, and a refresh of the page is enough.

## 1.38.0 - 2026-12-11

- **My Hands: YOU VS THE SOLVE.** A third view beside HANDS and LEAKS. It lists the numbers a tracker shows (VPIP, PFR, raise first in, 3-bet, fold to a 3-bet, big blind defence, c-bet, fold to a c-bet, and the turn and river bets, folds and raises), each beside how often the solve does the same thing with the very cards you were dealt in the very same spots.
- So the yardstick is not a "healthy range" taken from other players: it is the solve of your own hands. A dot and a tick on one line show the gap, and numbers close to the solve are dimmed.
- Each line also shows the mistakes that moved the number and the big blinds they cost. Click a line to see those hands in the list, each opened at that decision.
- The filters above narrow it: pick a seat to see your numbers from that seat only.
- Nothing has to be checked again, and a refresh of the page is enough.

## 1.37.0 - 2026-12-11

- **My Hands: LEAKS.** A new view beside the list of hands (the HANDS / LEAKS switch under the four tiles). It adds your mistakes up by habit, costliest first: "BB against a BTN open: you fold too often".
- Each line shows how often you were in the spot, how often you took the action and how often the solve takes it with the very cards you were dealt, how many times it was a mistake, the big blinds it cost, and the cost per 100 hands. A dot and a tick on one line show you against the solve at a glance.
- When you take an action no more often than the solve but with other hands, the line says "the wrong hands" instead of "too often". A bet or raise of the wrong size is a line of its own.
- GROUP BY puts the same mistakes together by spot, by street, by the line you took to get there ("River, after you bet the flop and checked the turn"), or by what you held (top pair, a flush draw, a pocket pair).
- Click a leak to see its hands in the list. Each opens with the replay at that very decision. The filters above (date, seat, spot and the rest) narrow the leaks too.
- Nothing has to be checked again: the leaks are counted from the hands already checked.

## 1.36.0 - 2026-12-11

- **Share solves: your own solve is shared, and nothing is solved twice.** With SHARE SOLVES on, each flop you solve with ranges from a Preflop Lab solve now goes to the public pool just as you solved it, with your bet sizes. Before, GTOpen solved every shared spot a second time on the pool's bet sizes. The pool gets solves with many different bet sizes this way, each labelled with its sizes so it can be picked or skipped for training.
- The panel says what is sent: the flop, both ranges, pot, stacks, rake, the bet sizes of your solve and the solved values. From My Hands the flop you played is sent with its pot and stacks, and the bet sizes of that solve include the sizes that were bet in the hand; your cards, the turn and river cards, names and dates are never sent. Untick My Hands under Set up to keep those to yourself.
- Only a plain, finished solve is shared: none with a lock, a player model or tournament payouts, and none stopped before it was accurate to 1% of the pot.
- Solving each spot once more on the pool's bet sizes is now an option under Set up, off unless you tick it. Flops that were waiting for that second solve are dropped from the list.
- The top bar item reads SHARE SOLVES whether it is on or off; the light beside it shows which.
- GTOpen has to be closed and started again for this one.

## 1.35.3 - 2026-12-11

- My Hands, with two GTOpen programs open on one PC: when both were asked to check hands at the very same moment, both could start, and on the same session one could write over the other's results. Now only one can start, whatever the timing; the other says "Hands are being checked already." If GTOpen is closed or crashes in the middle of a check, nothing is left behind to clear. GTOpen has to be closed and started again for this one.

## 1.35.2 - 2026-12-11

- **Share solves: My Hands sessions checked before the switch now share too.** With SHARE SOLVES on, CHECK THE REST first finds the Preflop Lab spot behind each waiting flop again (the same game has to be open in the Lab), and each flop it then solves puts that spot on the sharing list. They show as waiting while the check runs and are solved for the pool once it has ended. A refresh of the page is enough.

## 1.35.1 - 2026-12-11

- **Share solves: the relay has a new home.** The small service that takes shared solves moved to another host, and GTOpen now looks its address up before it sends, so a later move needs no update. Solves waiting to be sent are kept. GTOpen has to be closed and started again for this one.

## 1.35.0 - 2026-12-11

- **My Hands: filters for the list.** A line of six buttons over the list: Date, Spot, Seat, Worst street, Hole cards and Lost. Each opens a small box of picks, and the line says how many hands are left and what they lost. Picks inside one filter are alternatives (CO or BTN), and the filters narrow each other (CO or BTN, in 3-bet pots, in the last 7 days).
- Spot has three parts: the pot before the flop (limped, single-raised, 3-bet, 4-bet or more), your part in it (you made the last raise, you called or checked, you folded) and the players on the flop (two, three or more, or no flop for you). Hole cards is a grid of all 169 hands with buttons for pairs, suited, offsuit, broadway, suited aces and suited connectors. Date takes two days or the session's last day, 7 days or 30 days.
- A refresh of the page is enough for this one.

## 1.34.1 - 2026-12-11

- My Hands: the progress bar of a check now fills with the number of flops solved, so it agrees with "flop 216 of 1,395" beside it. With the quickest first it went by the size of the flops and stood near empty for a long time. The time left still goes by size, and pointing at it says why. A refresh of the page is enough for this one.
- My Hands: the pace of a check says what it is. "2.1 s a flop now" is how fast the flops went over about the last minute; before, it was the average since the check began, which says little once the quick flops are done. Pointing at it gives that average too. Also a refresh only.
- My Hands, GPU only: a flop that would fit the graphics card but not the memory other programs leave free on it right now is left out and marked, like one too big for the whole card. Before, it ended the check. The check still stops with a note when the card has no room at all or stops answering. GTOpen has to be closed and started again for this one.

## 1.34.0 - 2026-12-11

- **Share your solves with the public pool (off unless you turn it on).** A new switch at the right of the top bar, SHARE SOLVES. With it on, each flop you solve with ranges from a Preflop Lab solve is solved once more on the pool's bet sizes, while nothing else is solving, and added to the public training data behind the Preflop Lab's flop values. It stops the moment you solve something yourself.
- No account and no setup are needed, and sharing is anonymous unless you give a name. The panel says what is sent (the flop, both ranges, pot, stacks, rake and the solved values) and what never is (hand histories, your cards, anything anyone did, screen names), and "see what was sent" shows the files exactly as they left your PC.
- Postflop solves, reports and My Hands can each be left out. My Hands shares the kind of spot on a new random flop, never the hand you played. Flops with ranges you typed, pasted or edited, or from the Pre-solved GTO charts, are never sent.
- GTOpen has to be closed and started again for this one.

## 1.33.0 - 2026-12-11

- **My Hands: choose the order the flops are solved in.** QUICKEST FIRST (the new default) sizes every flop up and solves the small ones first, so most hands are checked early and the long solves come last. FILE ORDER solves them as they are in your file. With the quickest first, the time left is worked out from the flops' sizes, not their number.
- **My Hands: GPU only.** Tick it and no flop is solved on the processor. A flop too big for the graphics card is left out and marked in its row, and CHECK THE REST tries it again. If the card cannot be used at all (other programs fill it, or its driver stopped), the check stops and says so instead of crawling on the processor for hours.
- GTOpen has to be closed and started again for this one.

## 1.32.3 - 2026-12-11

- **My Hands: the list shows each hand's number and date.** The number is the hand's place in your file, the date is the day it was played; point at either for the site's own hand number and the time. Both columns sort, and in those two orders every hand keeps its place, the unchecked ones too.

## 1.32.2 - 2026-12-10

- **My Hands: a running check shows in every GTOpen on the PC.** With two GTOpen programs open at once (say one for the desk and one for the phone), a check started in one now shows in the other too, with its progress and a working STOP, and the other can no longer start a second check on top of it. GTOpen has to be closed and started again for this one.

## 1.32.1 - 2026-12-10

- **My Hands says clearly when a check is running.** The top bar shows "checking hands · flop 13 of 2,104" on every tab, also after a refresh, and a click on it opens My Hands. Solving the flops is what keeps the GPU busy.
- The progress line beside STOP now shows the hand whose flop is being solved, how long a flop takes and about how long is left. The session list marks the session being checked, and another session's page says which one is running, with a button to go there.

## 1.32.0 - 2026-12-10

- **My Hands: a hand replayer.** Click a hand and a table plays it back, starting at your costliest decision. Step back and on with the two arrow buttons or the arrow keys, or jump with NEXT MISTAKE. Your seat and your action are marked green where you played as the solve, yellow for a small loss and red for a mistake.
- Beside the table, at each of your decisions: what the solve does with your exact cards and what each action gives up. Under the table there is one dot per step of the hand, your decisions as the bigger dots in the same three colours. A click on a dot, or on a line of the list below, jumps there.

## 1.31.1 - 2026-12-10

- **My Hands now reads CoinPoker's own hand history files.** A file exported from CoinPoker was read as "not no-limit hold'em" from the first hand to the last, so CHECK ran for a second and checked nothing. It is read properly now, all-ins, straddles and hands run twice included. A file read by the older version has to be dropped on the tab once more: delete the old session, drop the file, press CHECK.
- Bomb pots and Omaha hands in a file are left out, and the tab says how many. A hand with a straddle, an extra blind or a splash pot is listed and not checked, and so is a hand whose ante or small blind is far from the game's in the Preflop Lab (the grey tag says which).
- A session is named by the stakes most of its hands were played at and by its first and last day.

## 1.31.0 - 2026-12-10

- **Browse: a COMPARE tab puts the two ranges side by side.** It sits with HANDS, FILTERS and the other tabs under the actions. One row each for combos, EV, equity and EQR, with one player's number on the left, the other's on the right and a bar for each growing out from the middle. Under them, the equity buckets: how much of each range has 90 to 100% equity, 80 to 90, and so on down to 0 to 25, so you can see at a glance who holds more of the strong hands and who holds more of the weak ones. The larger number of each row is the brighter one.
- The equity rows work like the rows of FILTERS: point at one and the grid shows those hands of the player it is on, click to keep the filter. The numbers stay those of the whole ranges. Three-player spots get the same rows with a column per player.

## 1.30.0 - 2026-12-07

- **New tab: 4 · MY HANDS. Load the hands you played and see where your play cost the most against the solve, worst first.** Drop a hand history file (the text a poker site writes) on the tab and press CHECK. Every hand is checked before the flop against the game open in the Preflop Lab, and every hand that two players took to the flop gets its own flop solve, with the two ranges that reach it and the bet sizes really used.
- **The list is one line per hand:** your cards, your seat, the spot, your costliest decision, what the solve does there with your exact cards, and the big blinds it cost. Click a column to sort. On top, in words: what you gave up in all, per 100 hands, the one mistake that costs most if there is one, and the loss street by street.
- **Click a hand to see it street by street,** with every decision you made, the solve's mix for your cards as a bar, and what you lost. Point at a bar for each action: how often the solve takes it with your hand and with all hands, and what it gives up. OPEN IN BROWSE solves that flop again and opens it at your decision with your hand picked.
- **Only solved play is judged.** A hand with three or more players on the flop is checked before the flop only, and a hand that leaves what the solve covers (a limp in a game solved without limps, a play the solve never makes) is checked up to there. A grey tag in the row says which, and why.
- The hands stay on your computer, in GTOpen's saves folder. Nobody's name is kept. Checking the flops uses the same solver as the reports, so the two take turns. Typing in a live hand is not in yet.
- This version needs GTOpen restarted (it rebuilds itself): the header shows "restart GTOpen" until then.

## 1.29.1 - 2026-12-07

- **WHY: a reason that is true of only some combos now says which.** On A♠7♠6♠ the popup for Q8s read "Value: called by flush draws and top pair", but only Q♠8♠, the flush, bets for value; the other three combos are bluffs. Such a line now starts with the combos it is about ("Only Q♠8♠: called by top pair and flush draws", or "Only with a ♠:" for an offsuit hand), and the heading names the odd combos' kind of bet: "Q8s · Bluff and equity denial (Q♠8♠: value bet)". A reason most of the hand's combos share reads as before.

## 1.29.0 - 2026-12-06

- **Turn and river reports: strong hands and draws are listed one by one.** The filters beside the grids used to pool every strong hand into "Two pair or better" and every draw into "Draws". They now list straight flush, quads, full house, flush, straight, set, trips and two pair apart, and combo draw, flush draw nuts, flush draw, OESD and gutshot apart, under the same names as Browse. The rare ones show too, with their share of the range. The same finer kinds are in the Follow menu of Barrel paths, the rows of Best size and the menu of Compare. A river read made before this is read again once.
- **Grids: a filter for a rare kind of hand lights its cells.** With a filter on, a cell went dark when the hands left in it were under 1% of its combos, so a filter such as "Flush" could show a number over a grid with no cell lit. Under a filter the cut now follows the fullest cell of the grid.

## 1.28.3 - 2026-12-06

- **Best size: the card to try sizes on is picked from a box of cards in the four suit colours.** The old menu was drawn by the phone itself, which ignores the app's colours (diamonds came out red, clubs black). The button now opens the app's own box: one row per suit, ace to two, each card in its suit colour. Sizes already typed beside it are kept when a card is picked.

## 1.28.2 - 2026-12-06

- **Turn and river reports: a read no longer fails on one bad reply.** Reading the rivers is about a thousand replies, and on a phone over the tunnel one of them can be dropped or cut short, which stopped the whole read with "200 — invalid JSON response". A reply that fails like that is now asked for again, up to four times. If the connection really is gone, the message says so in plain words beside the button, and pressing READ THE RIVERS again reads only the rivers that are still missing.

## 1.28.1 - 2026-12-06

- **Turn and river reports by rank: a rank is no longer called a "Flush card" when only one of its cards brings the flush.** On a flop with two of a suit, every rank row read "Flush card", named after its one card of that suit. A rank now says what its cards are (overcard, blank, straight card, pairs the board) and names the flush card beside it, for example "Overcard · A♠ flush". This shows in the Grids list and grid headings, Barrel paths and the tooltips. Grouping by KIND OF CARD is unchanged: there the flush cards are their own group.

## 1.28.0 - 2026-12-06

- **Barrel paths: pick the hand to follow from a grid, down to the exact combo.** The text box is replaced by a "one hand" button. It opens the 13 by 13 grid with the hands the player holds lit; click one to follow it, and the combos it is made of appear under the grid (A♣3♣, A♥3♥ and so on) so you can follow just one of them. For one exact combo the rivers are read again once per visit (seconds).

## 1.27.1 - 2026-12-06

- **Best size: cleaner rows.** The two columns of words to the right of the bars are gone (the size in words and the average size). Point at a row for a formatted box with the share of each bet size. The number left of a bar is now headed "bets, any size": how often the player bets at all there; the bar splits those bets by size.

## 1.27.0 - 2026-12-06

- **Turn and river reports, Barrel paths: follow one hand.** A box beside Follow takes a hand (55, A5s, KQo, or AK for the suited and the offsuit hand together) and the three columns then show that hand alone: how often it bet the flop, what it does on each kind of turn card, rank or suit, and on the rivers after a bet and a call. Rivers read before this version are read again once (seconds).

## 1.26.0 - 2026-12-06

- **Turn and river reports, Barrel paths by rank: slim rows.** With a row per rank, each row is now one line (the rank, its bar and the number side by side), so all thirteen fit in about half the height. The river column does the same when it lists ranks.
- **Barrel paths: both lists sort.** A "Sort by" line over the turn list and the river list sorts by rank (or kind of card, or suit) or by any one action: each bet size, the check, or all bets together. Click again to turn the order round. Sorted by an action, the number on each row is that action's share.
- **An all-in shows its size as a share of the pot**, like the other bets ("All-in 81.37 (215%)"), everywhere in the turn and river reports.

## 1.25.0 - 2026-12-06

- **Turn and river reports: tooltips laid out like the rest of the app, and at the pointer.** Pointing at a column of the Chart (a card, a group heading or a TOTALS bar) now shows a formatted box beside the pointer, not a line of text under the chart: the card, one row per action with its colour, and EV, equity and EQR for both seats. The hands in Grids get the same kind of box in every view (STRATEGY, CHANGE FROM AVERAGE, KIND OF BET, EV).
- **Chart: EV, EQUITY and EQR bars are shaded** like Browse's EV view, red at the lowest card (or group) through yellow to green at the highest, with a key under the chart.

## 1.24.1 - 2026-12-06

- **Turn and river reports: progress shows where you pressed.** READ THE RIVERS on Barrel paths, WORK OUT WHY on Compare and KIND OF BET on Grids now show their count and a progress bar in place of the button (or beside the switch), not in a line at the top of the page.

## 1.24.0 - 2026-12-06

- **Turn and river reports, Grids: a FILTERS panel in place of the long row of hand types.** The kinds of hand now sit in a panel beside the grids, built like the FILTERS tab of Browse: each row shows the hand's share of the range and a bar of how it plays over all the cards. Point at a row and the grids show those hands only; click to keep it on. Several can be on at once, INCLUDE / EXCLUDE turns the choice round, and clear takes them all off. "As held on the flop / turn" is in the panel too.
- With the panel beside them the grids keep their size: four to a row when the library panel is hidden or the window is wide, three otherwise.

## 1.23.1 - 2026-12-06

- **Turn and river reports, Chart: TOTALS.** A new switch beside the grouping shows one bar per group (each kind of card, rank or suit, its cards added up) in place of a column for every card. Works with STRATEGY, EV, EQUITY and EQR. A click on a bar opens the hand grid for those cards.
- **Grids, ONE AT A TIME: the list sorts by column.** Click a heading (rank, kind of card, or the number) to sort by it; click again to turn the order round.
- **In short folds away.** It now shows a small arrow; click the line to close or open it. Reports remember how you left it.

## 1.23.0 - 2026-12-06

Edits to the turn and river reports from testing.

- **Grids: every grid is the same size, four to a row.** The size no longer changes with the text above a grid, with what the grids show (KIND OF BET used to rearrange them) or with how many there are. A narrower window gets fewer grids on a row instead of smaller ones.
- **Grids: ONE AT A TIME.** A new switch beside ALL GRIDS shows a list with one row per rank, suit or kind of card, each with its bar and number, and one bigger grid beside it. Point at a row to see its grid; click to keep it.
- **Barrel paths by rank or suit.** The turn column and the river column can be grouped by KIND OF CARD, RANK or SUIT. Rivers read before this version are read again once.
- **Cards in their suit colours** in the card menu of Best size and in report names such as "Best size As7h2dQs BTN", in the library and on top of the report.
- **The library panel can be hidden.** A small arrow on the panel puts it away so the report gets the full width; a LIBRARY tab at the left edge brings it back. The choice is remembered.
- **The RUNOUTS REPORT is gone from Browse's card picker.** The TURN REPORT and RIVER REPORT replace it.
- Compare can also set one suit against another.

## 1.22.1 - 2026-12-06

- **Turn and river reports, Chart: columns no longer overlap.** In a window that was not very wide, the EV, EQUITY and EQR views ran the columns of one group into the next. Every card now gets a column of the same width that shrinks to fit the page, and the numbers over the columns stand on end when there is no room to lay them flat.
- **Chart and Grids: group the cards by KIND OF CARD, RANK or SUIT.** A new switch on the Chart (and one more choice on the Grids) shows the cards rank by rank, ace to deuce, or suit by suit, without the grouping by what the card does to the board.

## 1.22.0 - 2026-12-05

- **Turn reports and river reports.** Where Browse asks you to pick the next card, a new **TURN REPORT** (or **RIVER REPORT**) button opens Postflop Reports with that decision on every card that can come: which hands bet which cards, with what size, who keeps barreling and who gives up, and why. It is read from the solve you have open in a few seconds; nothing is solved again. The report sits in the library beside your flop reports.
- **In short** says the main points in words, and the ribbon on top steps through the street: the check, each bet, and the reply to it.
- **Chart**: one bar per card, in groups by what the card does to the board (high card, blank, straight card, flush card, pairs the board, overcard). Also as EV, equity and EQR.
- **Grids**: one hand grid per kind of card, or per rank, side by side. Chips on top keep one kind of hand ("low pairs (66 to 33)"), as held before the card or with it. Three more ways to colour the grids: CHANGE FROM AVERAGE (which hands bet more or less on these cards), KIND OF BET (the WHY colours: value, bluff, equity denial, draw) and EV.
- **Barrel paths**: one kind of hand street by street. How often it bet the flop, how often it bets again on each kind of turn card, and, after a click, how often it fires a third time on each kind of river.
- **Best size**: which size is picked on each card and by which hands, from the sizes in the solve. **Try sizes that are not in the solve** takes one card, solves that street once per size in the background and names the best size with what each earns.
- **Compare**: two kinds of card for one kind of hand, with **why here and not there**: only the reasons that change between the two.
- **Table**: every card with both players' EV, equity and EQR. Click a row, or a bar of the chart, to open that card in Browse.
- These reports are kept in the browser you made them in. The parts that are read when you first open them (another step of the street, KIND OF BET, the rivers, other sizes) need the same solve to be open still.

## 1.21.0 - 2026-12-05

- **WHY is right on range bets, with nothing extra to press.** The SOLVE THE CHECK button is gone, and so is the lock it put on your solve. Where a player bets nearly their whole range, WHY now works out by itself what a check would earn, on a hidden copy of the solve. Your solve, its strategy and its locks stay exactly as they are. The first WHY at such a decision takes about as long as a solve, and the line under the grid says what it is doing. After that, other bet sizes at the same decision come quickly.
- **Every hand that bets gets a kind of bet**: value bet, equity denial, bluff, semi-bluff or block bet. It shows in the popup, in the WHY tab and in the grid. The exact split of the money stays underneath.
  - A **semi-bluff** makes better hands fold, and can still get there when they call.
  - A **block bet** is a made hand that better hands call, and that still loses less than it would after a check. On a flop this is rare; it is mostly a turn and river thing.
- **Names.** "Denial" is now "Equity denial". The old "Draw" covered every gain from a better hand that calls: it now reads "Draw" for a hand that is drawing and "Block" for a made hand, and on the river, where nothing is left to draw to.
- **Range bet.** Where a player hardly ever checks, the WHY tab says so in one line on top, with how many of the hands earn more by betting than by checking. Each hand still has its own reason below it.
- **Balance.** A hand that both bets and checks earns the same either way. Its popup now says that balance sets how often it bets.
- **No more unexplained grey grid.** While WHY is working, or where it has nothing to show, pointing at a hand says why, over the hand's strategy. Where a player hardly ever bets, WHY says there is no bet to explain; click a bet's tile to see what that bet would gain and cost.
- **Reports.** The Why view now includes the flops where the range bets nearly always, worked out the same hidden way, and names the kind of bet for each kind of hand. A report made before this version still leaves those flops out: run it again to have them in.

Needs GTOpen rebuilt and restarted.

## 1.20.0 - 2026-12-05

- **WHY no longer guesses on range bets.** Where a player bets nearly their whole range (checks under 5% of the time), the solve never learned what a check earns, and the reasons WHY read off it could be plain wrong: on an ace-high flop KK showed a big "draw" gain against aces, when betting into aces really costs it money. On such a decision WHY now shows no reasons. It says so and offers one button, **SOLVE THE CHECK**: every hand is made to check 10% of the time and the spot is solved again, so both players learn the play after a check, and WHY then shows the true reasons. The lock shows in NODE LOCKING; undo it there and solve again to get the first solve back. The same goes for a bet size that is hardly used (**SOLVE THE BET**).
- **Reports.** The Why view leaves such flops out and says how many, instead of adding their guesses to the rest.

Nothing to restart: refresh the page.

## 1.19.0 - 2026-12-04

The WHY view was checked against solves made for the purpose, and three things changed:

- **Combo by combo.** Point at a hand in the WHY view and the popup now also lists each of its combos on a line of its own: how often it bets, what the bet gains it, what it costs it, and what is left (bet minus check). A combo that always bets shows its own gain instead of being averaged with the combos that mix. With the HANDS tab open, each combo of the hand you point at (or click) gets its own reasons in words. The popup also shows the hand's own total, bet minus check, as a number.
- **A hand that always bets no longer looks better than it is.** WHY compares the bet with what the hand would earn by checking instead. For a hand that never checks, that used the hand's own play after a check, which the solve hardly worked on, so the gain came out too big. Now the hand plays its best after either action. Hands that mix read as before.
- **Range bets are marked as rough.** Where a player checks less than 5% of the time, nobody's play after a check was solved. The numbers are then about right for the range as a whole and rough hand by hand, and WHY says so; the **!** beside it gives the steps to get exact numbers.

The second and third need GTOpen restarted.

## 1.18.0 - 2026-12-03

Postflop Reports got a round of work:

- **In short.** A block on top of every report says its main points in words: how often the player bets and with which size, on which kinds of flop the big bet and the check are used most, which hands they come from, where the player does best, and the flops that play unlike the rest. It follows the action line, so it also reads the reply to a bet, or the turn. Click a kind of flop to see those flops, or a flop to pick it. It works on the reports you already have.
- **Seat names.** Reports name the two players by seat (BB, BTN) when the spot knows the seats, instead of OOP and IP.
- **The queue.** While a report runs, the button reads ADD TO QUEUE and the new report starts by itself when its turn comes. Waiting reports are listed under the running one, each with a × to take it out. The queue is forgotten when GTOpen is closed.
- **Time.** The New report form names the spot it will run and says about how long it will take, going by your last report of that spot (or, marked as rough, by your last report of any spot).
- **Turn cards.** A new view reads a turn decision by what the turn card did to the flop (overcard, pairs the top card, pairs a lower card, flush card, straight card, blank), over all flops of the report. Reports run before this version need a new run to show it.
- **Why.** Tick "Explain the bets (WHY)" in New report and the report also works out why each kind of hand bets on every flop, as in Browse's WHY, added up by kind of flop and by kind of hand. It adds time to each flop.
- The chart names the flop groups under its bars (A-high, K-high and so on) when it is sorted by board rank. The flop you pick shows its cards in suit colors, with both players' numbers side by side.
- A report opened while its first flop is still solving no longer shows an error, and an open report fills in while it runs. The report you had open comes back after a page refresh.
- Plainer words in the New report form: "Find the best bet size" and "Against a player model".
- In short, seat names and the chart work after a page refresh. The queue, the time estimate, Turn cards and Why need a restart of GTOpen (it rebuilds itself).

## 1.17.1 - 2026-12-03

- Browse Postflop, WHY tab: every line is now a filter, as in the FILTERS tab. Point at a kind of hand (Sets, Top pair, Gutshots) and the grid shows those hands only; click to keep it on, click again to take it off. It works in every view (STRAT, EV, EQ, WHY) and with the filters of the FILTERS tab, and the lock box can lock just those hands.
- A kind of hand here counts each hand once: under its made hand, or under its draw when it has nothing else. So "Gutshots" in WHY is the gutshots with no pair, while "Gutshot" in FILTERS is every hand with a gutshot. Page only: no restart needed.

## 1.17.0 - 2026-12-03

- Browse Postflop: a new **WHY** view, after EXPLOIT. It shows why each hand bets: what the bet gains over a check, split into **value** (worse hands put money in), **bluff** (better hands fold), **denial** (worse hands fold instead of seeing a free card) and **draw** (a bigger pot for when it hits).
- In the grid, the colored part of a hand is how often it bets, colored by those reasons, with the main one written on it. Hover a hand for its gains and its costs in chips, and which of the other player's hands each comes from: "called by top pair", "raised by sets", "folds out air, which pay more after a check".
- A new **WHY** tab beside HANDS, SUMMARY, FILTERS and BLOCKERS tells the story one line per kind of hand (sets, overpairs, top pair, draws, ace high and so on), with a bar on top for all the bets together.
- The numbers are exact, not an estimate: for every hand the gains and costs add up to the difference between its bet EV and its check EV, later streets included.
- With several bet sizes, WHY explains the one used most; click another size's tile to explain that one. Facing a bet it explains the raise compared with the call.
- Worth knowing: a flop takes a minute or two to work out (a bar shows how far it is), turns and rivers take seconds, and coming back to a spot is instant. It works on two-player spots, once the solve has stopped or finished.
- Needs a restart of GTOpen after you update (it rebuilds itself). Until then the header shows "restart GTOpen".

## 1.16.2 - 2026-12-03

- Browse Postflop: the equity graph now has a line on its top, bottom, left and right edges, in the same style as the lines at 25, 50 and 75.
- Page only: update and refresh the page, no restart needed for this change.

## 1.16.1 - 2026-12-03

- The page is slightly more compact: the dark gaps between the parts of each tab (the top strip, the action boxes, the hand grid and the panels beside it) are a little smaller, on all four tabs. Nothing else about the look changed.
- Page only: update and refresh the page, no restart needed for this change.

## 1.16.0 - 2026-12-03

- Preflop Lab: **splash pots**. A new **Splash (bb)** box under the rake sets money the card room adds to the pot before the cards are dealt. Nobody pays it and whoever wins the hand takes it, also when everyone folds before the flop.
- Everything else about the hand is as usual: the same blinds, stacks and raise sizes. Ranges widen because there is more to win. You may want bigger open sizes for a big splash; the sizes stay the ones you set.
- The splash is raked like the rest of the pot. A flop you send on to the postflop solver starts with the splash in its pot.
- No splash pot together with tournament payouts: the box is greyed while they are on.
- Games without a splash are built and solved exactly as before, at the same speed. Your saved games and scenarios still load.
- Worth knowing: the learned flop values were trained on pots as big as betting makes them. A small splash stays inside that; with a large one (well over 10 bb) read the results as rough.
- A game with a splash saves in a new format that an older GTOpen refuses to open.
- Needs a restart of GTOpen after you update (it rebuilds itself). Until then the header shows "restart GTOpen".

## 1.15.2 - 2026-12-03

- GTOpen now **always opens on the Preflop Lab**. Before, if it was holding a finished postflop solve, the page jumped to Browse Postflop a moment after it opened.
- Refreshing the page keeps you on the tab you were on, so a refresh in Browse stays in Browse.
- Page only: update and refresh the page, no restart needed for this change.

## 1.15.1 - 2026-12-01

- Postflop Reports, best size report: the boards in the **FLOPS** list now show each card in its suit's color (spades white, hearts red, diamonds blue, clubs green), the same colors as the SPOT line at the top. Before, every card was white.
- Page only: update and refresh the page, no restart needed for this change.

## 1.15.0 - 2026-12-01

- Preflop Lab: **more straddle types**. The UTG straddle tick box is now a **Straddle** list: none, UTG, a double or triple straddle from UTG, the button with the small blind acting first (the Mississippi straddle), the button with UTG acting first, or another seat. It takes the same space in the scenario form as before.
- The line under the list says who posts what, who acts first and the smallest legal open, for example "BTN posts 2 bb · SB acts first · BTN acts last · minimum open 4 bb". Click it to change who posts, who acts first, or each amount (for a double or triple that is not plain doubles, such as 2, 5).
- In a double or triple straddle each one is at least double the one before, and the first straddler has to call, raise or fold like anyone else. The last straddler acts last and can check or raise. After the flop every seat acts in its usual place.
- **Button · UTG acts first**: the button is passed over the first time round and acts after the big blind, and keeps that place for the whole preflop round. Card rooms that put the button back in its normal turn once somebody raises are not covered.
- Every straddling seat reads "(str)" in the results, and the action ribbon starts with each straddle.
- Games you could already set up, with or without a UTG straddle, are built and solved exactly as before, at the same speed. Your saved games and scenarios still load.
- Worth knowing: the learned flop values were trained on pots as big as one straddle makes. A double straddle goes somewhat past that and a triple well past it, so read triple-straddle results as rough. The pre-solved charts cover only the 2 bb UTG straddle.
- A game with one of the new straddles saves in a new format that an older GTOpen refuses to open.
- Needs a restart of GTOpen after you update (it rebuilds itself). Until then the header shows "restart GTOpen".

## 1.14.6 - 2026-12-01

- Browse, Find best size: a **progress bar** now runs under the box while the sizes solve, and the minutes beside it count up all the time (before, they only moved when the next size started). The bar fills one share per size, with up to three extra solves between the best size's neighbours at the end. Those extra solves are skipped when the best size is the smallest or largest one you gave, so the result can appear while the bar is a little past half.
- Find best size now names the players **by their seats** (BB, BTN) instead of OOP and IP, when the hand knows them: in "BB's bet here", in "EV of BB in % pot", in the saved report's name and in that report's page in Reports. A spot with no seat names still says OOP and IP.
- Page only: update and refresh the page, no restart needed for this change.

## 1.14.5 - 2026-12-01

- On a tablet or an unfolded foldable phone (a Galaxy Z Fold, for one) GTOpen now shows **the same page as on a desktop**, shrunk to fit the screen: the top bar on one line and the side panels beside the hand grid, on every tab. Before, such a screen got the narrow-window page, with the tabs folded onto two lines and the panels pushed under a very large grid.
- The text is small at that size. Pinch to zoom in on a part of the page, as on any web page.
- A normal phone, a foldable's cover screen and every desktop browser show what they showed before.
- Page only: update and refresh the page, no restart needed for this change.

## 1.14.4 - 2026-12-01

- Preflop Lab: in a game with a straddle, the straddling seat now reads **UTG (str)** in the action ribbon, in the line under it ("UTG (str) to act") and in the seat chips, so it is clear why that seat acts last. The preflop boxes at the left of Browse's action ribbon show it too.
- The seat just before HJ is now called **LJ** instead of MP, at 7 and 8 players. With 6 players that seat is UTG and stays UTG. With 9 players nothing changes: LJ was already there and MP is the seat before it.
- Games you saved earlier and your saved scenarios show LJ as well, and settings you typed for MP under "Sizes by seat" or "Stacks by seat" now sit under LJ. Nothing in the saved files changes.
- Page only: update and refresh the page, no restart needed for this change.

## 1.14.3 - 2026-11-29

- Browse now **remembers the Preflop Lab hand** a spot came from. The preflop boxes at the left of the action ribbon and the **PLAY AS MODEL** button used to vanish after a page refresh, a GTOpen restart or loading a saved solve, and came back only when the flop was sent from the Preflop Lab again. Now they are there whenever the spot on screen is one you sent from the Preflop Lab.
- A player model that was on before a page refresh still shows as its chip in LOCKS, with its name and the trust level, and still opens trust the read. Before, the refreshed page showed a chip without the model's name.
- The page finds the hand among the last 20 flops sent with SEND TO POSTFLOP in this browser, by ranges, pot and stack. A spot whose ranges, pot or stack you changed in Setup is a different spot and gets no preflop boxes, as before.
- Page only: update and refresh the page, no restart needed for this change.

## 1.14.2 - 2026-11-29

- Browse: the controls above the hand grid take one line in place of three, so the grid sits higher on the page.
- The **LOCKS** list moved onto the HANDS OF line. Same chips as before: click one to go to that decision, × to remove it. With more locks than fit, they run onto a second line.
- A player model that is on is now the first chip in LOCKS, for example "CO = Maniac Alt · trust 0%". It replaces the PLAY AS MODEL button while the model is on, and its × turns the model off. With the model off, the PLAY AS MODEL button is where it was.
- **Trust the read** opens from that chip. Click the chip and the slider, SWEEP, the numbers and the sweep curve drop down over the grid, with the curve drawn larger. The box stays open while you re-solve or sweep. Close it with the chip, its × or Esc. Closed, it takes no room, and the chip still shows the trust level, or the sweep's progress.
- While there are locks, the whole HANDS OF line stays in view when you scroll down, as the LOCKS list did.
- Page only: update and refresh the page, no restart needed for this change.

## 1.14.1 - 2026-11-29

- Hand grids: the hand names and the numbers in the cells are now plain **black or white**, whichever is easier to read on the colour behind them. The dark outline round the letters is gone. In practice: white on the action colours and on the dark cell, black on the bright yellows and greens of EV and EQ.
- Where a name or a number sits half on a bright bar and half on the dark cell, its letters change colour where the bar ends, so every part of it stays readable.
- The combo tiles in the hover pop-up and under HANDS follow the same rule in EV and EQ: black letters on a bright tile, white on the others, no outline.
- This goes for Browse (three players too), the Preflop Lab grid, the player editor's grid and the range editor.
- Page only: update and refresh the page, no restart needed for this change.

## 1.14.0 - 2026-11-29

- Player models bet a real size after the flop. In the player editor, **usual bet, % of pot** replaces the old min / max choice: the model bets and raises with the nearest size on your menu. A maniac set to 75 now bets 75% of the pot and only shoves when all-in is the nearest size.
- **Lead %** and **stab %** replace the single donk / stab number. Lead is betting first into the player who made the last bet or raise. Stab is betting once that player has checked, or when nobody raised.
- With a usual bet set, the hands that bet are the ones the solve bets most at any size, not only at that one size.
- The built-in types (Whale, Nit, Calling station, LAG, Maniac, TAG) have their own numbers for all three. They lead rarely and stab more often, and none of them always takes the largest size any more.
- A model you saved before today plays exactly as it did until you edit it: its lead and stab boxes show the old single number, and the empty size box says "smallest" or "largest".
- These numbers are used by **Play as model** in Browse and by vs-villain reports.
- Needs a restart of GTOpen after you update (it rebuilds itself). Until then the header shows "restart GTOpen".

## 1.13.3 - 2026-11-29

- The tabs at the top have new names: **0 · Preflop Lab**, **1 · Setup/Solve Postflop**, **2 · Browse Postflop**, **3 · Postflop Reports**. The pages themselves are unchanged.
- On windows narrower than 1600 pixels the tab names sit a little closer together, so the longer names still fit on one line.
- Page only: update and refresh the page, no restart needed for this change.

## 1.13.2 - 2026-11-29

- Browse: the **Node locking** box under the action tiles now folds away, and it starts closed. Click its heading to open or close it. Your choice is remembered after a refresh.
- Closed, the heading still tells you what matters: what is locked at this decision, "unlock this decision", Undo and Redo, and a small "picked" mark when hands are picked in the grid for the box.
- The action tiles above it and Find best size below it are as before, always in view.
- Page only: update and refresh the page, no restart needed for this change.

## 1.13.1 - 2026-11-29

- Postflop setup & solve, "All-in threshold %": a new setup now starts on **67** in place of 85. A bet or raise that puts in two thirds or more of the stack you had when the street began is offered as all-in. It is a common setting among solver users.
- The page remembers the setup you built last, so a threshold you typed before stays as it is until you change it. Saved solves keep the value they were made with.
- Page only: update and refresh the page, no restart needed for this change.

## 1.13.0 - 2026-11-29

- Player editor, "The ranges this player plays": two shortcuts for giving many hands their own mix. Painting itself works as before.
- **Mouse wheel over a hand** shifts that hand 10% at a time, with no click. Up gives it more of the brush's biggest action, down gives it less. With a brush of two actions (say raise 90% and call 10%) the wheel trades those two, so a hand goes between raise and call. With a brush that does one thing (a click on RAISE) it trades with whatever else that hand does most. A share such as 37% lands on 40% or 30%. On a hand that has the keyboard focus, + and - do the same.
- **Recent mixes**: under the brush, the mixes you painted last show as small swatches, up to eight. Click one to paint with that mix again. They are still there after a refresh.
- Undo takes back a whole run of wheel turns on one hand in one step. While the wheel is scrolling the page it keeps scrolling when the chart comes under the pointer; move the pointer off the chart to scroll past it.
- Page only: update and refresh the page, no restart needed for this change.

## 1.12.0 - 2026-11-29

- Player editor, "The ranges this player plays": two new small buttons beside undo and clear, **copy** and **paste**. Copy takes the chart on show. Open another tab (VS LIMPS, VS RAISE and so on) or another player and press paste: that chart becomes the copied one, ready to edit from there.
- Every hand keeps how often it raises, goes all-in and calls. A call is a limp in UNOPENED and VS LIMPS. Where checking is free (a blind facing limps), the folding share checks. The raise size of the tab you paste into stays as it was.
- Undo takes a paste back in one step, and the copied chart stays ready until you copy another one or reload the page. Paste does not show on a grid that cannot be painted.
- Page only: update and refresh the page, no restart needed for this change.

## 1.11.3 - 2026-11-29

- Browse: the pop-up you get when you hover a hand in the grid now stays inside the grid. It never lies over the panels on the right (the action tiles, node locking, HANDS) any more.
- The pop-up never covers the hand it is about. Where the hands beside it are outside the range, it sits over those, so nothing of the range is hidden. In a full part of the grid something has to be covered: there it stays on the right of the hand as before (on the left near the right edge), and moves only when another side hides clearly fewer hands.
- Preflop Lab: the tooltip of a hand in the grid follows the same rule and stays inside the grid's panel.
- Page only: update and refresh the page, no restart needed.

## 1.11.2 - 2026-11-29

- Browse grid: a hand you press for the lock box now gets its yellow box at once. Before, the hand pressed last had a thick green box instead, so of two picked hands one was yellow and one green.
- No green box stays behind on the last hand pressed after you press it again to let it go, or after Esc. That leftover box was also thinner on its right and bottom sides.
- The boxes in short: thin green is the hand under the pointer, yellow is a hand picked for the lock box, thick green is the hand pinned in HANDS when the grid shows the other player's hands. The thick green box also still follows the arrow keys.
- Page only: update and refresh the page, no restart needed for this change.

## 1.11.1 - 2026-11-29

- Browse, FILTERS tab: while you point at a row (Flush, Top pair, a suit button and so on), the hands of that group now show only their matching combos in the grid. The colours and the number of a hand are for those combos alone, in STRAT, EV, EQ and EXPLOIT. Before, a hand such as AKs kept the colours of all its combos, so it could look mostly check while its flushes mostly bet. The other hands stay dimmed as before.
- Clicking a row keeps the filter on and already showed the matching combos only. The row's tooltip now says so.
- The dimming no longer stays on the grid after a click on a row.
- Page only: update and refresh the page, no restart needed for this change.

## 1.11.0 - 2026-11-29

- Browse now names the two players by their positions (BB, BTN and so on) instead of OOP and IP: in the action ribbon, the "Hands of" switch and everywhere else a player is named.
- A spot sent from the Preflop Lab knows its positions already. For a spot you set up by hand, Setup & Solve has two new boxes under Pot & stack, "OOP position" and "IP position". Type the names there at any time, also on a solve that is already done; nothing is rebuilt or solved again. Leave them empty and the players stay OOP and IP.
- The positions now stay with the spot: they are still there after a page refresh, and a saved solve keeps them. Solves saved before this version have no positions yet: load one, type them in, and save it again.
- Needs a restart of GTOpen after updating.

## 1.10.3 - 2026-11-29

- Browse: the pop-up on a hand and the HANDS tiles now show what the grid shows. In EQ each combo is a block in its equity colour with its equity. In EV each combo is in its EV colour with its EV, and for the player to act also what each action is worth. STRAT and EXPLOIT are as before.
- Page only: update and refresh the page, no restart needed.

## 1.10.2 - 2026-11-29

- Three-player solves on the graphics card now also start on 20-series cards (RTX 2060 to 2080) when the ranges are wide. Before, such a solve stopped at once with "showdown kernel needs ... bytes of shared memory".
- Needs a restart of GTOpen after updating.

## 1.10.1 - 2026-11-25

- Hand grids: the hand names and the numbers in the cells now have a dark edge round the letters, so they stay easy to read on bright green, yellow and orange cells. This covers every view in Browse (STRAT, EV, EQ, EXPLOIT), the Preflop Lab grid and the range editors.
- Hands that are not in the range show in a slightly lighter grey.
- Page only: update and refresh the page, no restart needed.

## 1.10.0 - 2026-11-25

- Three-player postflop spots now live on the Postflop Setup & Solve and Browse pages. The separate Beta 3-Way tab is gone.
- Setup & Solve has a new switch at the top right: Players 2 or 3. On 2 the page is as it was. On 3 you get a third range tab with the seat names, one stack per player, a Max raises box, and one Bet row and one Raise row that all three players use. "Solve on" (Auto, GPU, CPU) and the algorithm sit under "Advanced" in step 05. Click a seat name beside a stack to rename it.
- Three-player ranges are painted with the same editor as two-player ones, and the board picker and the progress chart work for them too.
- Browse shows a three-player spot like any other: the line on top, HANDS OF with three names, STRAT and EV, the hand tiles, SUMMARY, FILTERS and BLOCKERS. New for three players: EQ (with the equity chart and one range card per player) and EXPLOIT, the best reply of one player to the other two as they play now.
- Node locking, find best size, the runouts report and Reports are for two players only for now. On a three-player spot they stay in view, greyed, with a tooltip.
- One list of saved solves holds both kinds; three-player ones are marked "3 players". Loading one fills in the form, seat names included for solves saved from now on.
- Preflop Lab's SEND for a three-player flop lands on Setup & Solve with Players on 3.
- Only one postflop spot is loaded at a time. Building or loading a three-player spot replaces a two-player one and the other way round, with the usual question about an unsaved solve.
- Browse can be opened while a three-player solve runs on the CPU. Before, it waited for the solve to finish.
- Rebuild and restart GTOpen for this one, then refresh the page.

## 1.9.1 - 2026-11-25

- Preflop Lab: the two "Ranges from" choices have clearer names. "GTOpen's solver (Leafnet model)" solves your exact game, with the Leafnet model supplying the flop values. "Pre-solved GTO charts" are the ready-made charts for a few standard games.
- "Pre-solved GTO charts" replaces "Canonical GTO charts" everywhere in the app.
- Update and refresh the page. Two notes that come from the program itself show the new name after a rebuild and restart.

## 1.9.0 - 2026-11-25

- Player models: the brush in "The ranges this player plays" can now mix actions. CALL, RAISE and JAM each have their own percent box, so a hand can call 60% and raise 40%. Whatever is left folds. Clicking a name still gives a brush that only does that.
- Right-click a hand to copy its mix into the brush. Undo now takes back a whole drag at once. The colour key under the grid shows what the grid adds up to.
- Page only: update and refresh the page, no restart needed.

## 1.8.0 - 2026-11-25

- Preflop Lab: new games use a new set of learned flop values (leaf net v4). It was trained to value the hands just outside a range properly. Older nets priced those hands too low, which kept some of them out of calling ranges. On six test games the net never saw, that error is about half what it was, and the hands a range does play are valued as accurately as before.
- What changes in solves: the big blind defends a little more against opens, and openers call 3-bets a little more (14% against 12% in a six-max test game; the canonical GTO charts say 19%). Calls from the seats between the opener and the button are still well under the charts.
- Two known costs. Against a small 3-bet from the blinds the opener can call a few points too often (29% in one test spot, where exact flop solves support about 23 to 26%). And in a game without rake the small blind limps more than it should (about 56%, where a reference solution has 49%). Solves also need about a quarter more iterations to settle.
- Games you solved before keep the values they were solved with. Rebuild and restart GTOpen to get the new net.

## 1.7.1 - 2026-11-22

- Preflop: two players holding the same hand class now split all-in equity exactly equally, including when an older cached table is loaded. Other matchups keep their existing estimates. Rebuild and restart to use the correction.

## 1.7.0 - 2026-11-19

- Preflop Lab: the raise settings now sit together. Max raises, "All-in as a raise size" (the old "all-in option", unchanged) and a new box: "Jam if a raise commits over 30 % of stack".
- The new box turns any raise that would put in more than that share of the stack into an all-in. It used to be fixed at 85%. New games and the built-in scenarios use 30; leave it empty to switch it off. Scenarios you saved before keep 85 until you change it.
- Why it matters: the last raise that Max raises allows can never be re-raised, so solves used it for hands that should just call. In an 8-max test game with max raises 3 the opener called 3-bets 4% of the time; with one more raise allowed, as an all-in, 11% (the canonical GTO charts say 18%). To study 4-bets, set Max raises to 4. With the 30% rule that extra raise is an all-in, which keeps the game from growing as much as it used to. How much it grows depends on your sizes: 6% in the built-in 8-max $2/5 scenario, about five times in a test game where a 4-bet to 36 bb stays a normal raise.
- Page only: update and refresh the page, no restart needed.

## 1.6.3 - 2026-11-19

- Preflop Lab: new solves call raises more often, mostly from the big blind. Since blockers were added, the learned flop values were read slightly wrong, which made calling look worse than it is. In an 8-max test game a UTG open is now called 4.0% of the time instead of 2.5% (the canonical GTO chart says 7.1%), and the big blind's reply to a button open is close to the chart.
- Calls from the seats between the opener and the button are still well under the charts. That is a separate piece of work.
- Games you solved before keep their ranges. Solve them again to get the fix.

## 1.6.2 - 2026-11-19

- Postflop: after you load a saved solve and then refresh the page, the setup form still shows that solve's spot. It used to fall back to the last tree you built, so the page said "SETUP changed" and offered REBUILD & SOLVE for a solve you had not touched.
- While a tree is building, SOLVE is dimmed and keeps its wording, and the speed readout is cleared for a tree that has not been solved yet.

## 1.6.1 - 2026-11-19

- Beta 3-Way: the hand detail beside the grid shows again. The grid had grown across the whole panel and covered it. Hover a hand to see each combo's play and EV on the right.

## 1.6.0 - 2026-11-19

- The Solve page is now part of the Setup page. The tab is called "01 · Postflop Setup & Solve": set the spot up in steps 01 to 04, then build and solve it in step 05 on the same page, with the progress numbers, the chart and your saved solves beside it. On a wide window everything fits on one screen.
- SOLVE builds the tree for you, so BUILD TREE is now optional. STOP takes SOLVE's place while a solve runs, as in the Preflop Lab. A new BROWSE button under them opens the tree as soon as it is built.
- The amber "SETUP changed" bar across the top of the page is gone. The line under the buttons says it instead, BUILD TREE turns amber, and hovering the line explains it.
- The other tabs are renumbered: 02 · Browse and 03 · Reports. The 3-way tab is now called "Beta 3-Way" and stays last.
- Nothing was removed. The RE-SOLVE and STOP buttons in the top bar work as before, from any page.

## 1.5.4 - 2026-11-19

- The Browse tab now says, right at the grid, when what it shows is older than your locks. After a lock change an amber line above the grid reads OLD SOLVE and names the two ways on: RE-SOLVE to solve with the locks, or EXPLOIT to see the best reply at once. The action tiles carry the same OLD SOLVE tag, and both buttons turn amber until you use one. It used to be a small note at the far end of the LOCKS row.
- The two buttons that lock a player to a saved player model now sit under the caption PLAY AS MODEL and read "BB = My Response". They lock every decision of that player after the flop, which is separate from the lock box (one decision). Nothing is locked until you press one, and a model that is on shows in LOCKS.

## 1.5.3 - 2026-11-19

- The "learned flop values" tick box is gone from the Preflop Lab. Every new cash game uses learned flop values, and games with tournament payouts use the simpler estimate, as before.
- The small tag under 4 · MODEL still says which one a game used. Hover it to read what the leaf net is and where the simpler estimate applies.
- A cash game you saved with the box unticked loads as it was solved, and RE-SOLVE continues it. BUILD GAME starts a new game with learned flop values.

## 1.5.2 - 2026-11-19

- The logo in the top left has room to breathe: the bottom of the "p" in "GTOpen" no longer drops into "open-source solver" under it.

## 1.5.1 - 2026-11-19

- Tournament payouts are now a tick box in the Preflop Lab's scenario form, right under the rake boxes, so you can see and switch them without opening anything. Ticking it shows one more choice: the stage of the tournament.
- The rest (players at other tables, their stack, stack-off rate, your own payout list and the prize-pool read-out) sits under "Advanced tournament settings", closed until you open it. Nothing was removed. Choosing the Custom stage opens it for you.
- With tournament payouts on, the two rake boxes are greyed out at 0 and their tooltip says why: a tournament game has no rake. The cramped "ICM · 0" labels are gone. Your own rake numbers come back when you turn tournament payouts off.
- The explanation of tournament payouts moved into a small "?" beside the tick box.
- The Setup and 3-Way tabs got the same tick box and greyed rake boxes.

## 1.5.0 - 2026-11-19

- Preflop Lab has a big blind ante. A new "Paid by" choice beside the Ante box says who pays it: each seat, as before, or the big blind for the whole table, as in most tournaments.
- The ante is paid on top of the stack either way, so every seat still plays the stack you set. To make the big blind shorter by its ante, give it its own stack under Stacks by seat.
- A 1 bb ante from the big blind makes the same pot over the same stacks as 0.125 bb from each of 8 seats, so the ranges come out close to the same. The results per seat differ, because the big blind paid for everyone.
- Scenarios and games you saved are unchanged: their ante is still paid by each seat.
- Close GTOpen and start it again after updating. Until then the header shows "restart GTOpen" and a game with a big blind ante will not build.

## 1.4.3 - 2026-11-19

- The BEST REPLY button is gone from the list of locks in the Browse tab. It did the same as EXPLOIT: pick whose hands to show under HANDS OF, then press EXPLOIT.

## 1.4.2 - 2026-11-19

- The small hand tiles in the Browse tab (HANDS, lower right) now say how often each action is taken. Each action has its own row: name, "how often" in bold, then EV, with the two column names right above the numbers.
- The popup that shows when you hover a hand in the grid has the same two columns, and it is now as wide as it needs to be, so a raise no longer gets its name cut off.
- A tile grows when a spot has many actions, so no row is hidden.

## 1.4.1 - 2026-11-19

- The three ways to shift a whole range in the Browse lock box are called Scale, Least EV loss and Least exploitable again. Hover one to read what it does in plain words.

## 1.4.0 - 2026-11-19

- Node locking in the Browse tab is reworked to take a few clicks. Nothing it could do before is gone.
- One lock box. Click the hands you want in the grid (drag to pick several), type how often they take each action, and press LOCK. With no hand picked, the lock is for the whole range. What you typed stays when you change anything else in the box, and "always" sets an action to 100%. The three ways to shift a whole range now read "every hand a little", "the cheapest hands" and "hardest to punish".
- Lock by hand group or by suit: set FILTERS (top pair, flush draws, one suit) and choose "the hands your filters show".
- A list of locks sits above the grid. Each says who, where and what ("BTN · after Check · 9 hands set · 59% Check, 41% All-in"). Click one to go there, the x removes it, and "clear all" removes them all (Undo brings them back). After a lock, the list offers the two next steps: BEST REPLY shows at once how the other player should answer, and RE-SOLVE lets both players adjust.
- EXPLOIT shows every hand in the player's range, also the hands the solve rarely takes down this line (they are faded). The small hand tiles show the best reply too, with what each action is worth. When it is the other player's turn the grid says so, and hands with nothing to gain are grey, not red.
- Each action tile has an arrow that follows that action. A click on the rest of the tile still only filters the grid.
- Fixed: on a spot with tournament payouts the app always said Setup had changed and offered only REBUILD & SOLVE, which threw the locks away. It now offers RE-SOLVE and keeps them. Building a new tree also says how many locks it would throw away.
- Changed: "keep earlier decisions as solved" now holds only the locked player's own earlier decisions on the line, so the other player stays free to answer the lock. It used to hold both players'.
- Close GTOpen and start it again after updating. Until then the header shows "restart GTOpen", the list of locks has no click-to-go or remove buttons, and "keep earlier decisions" works the old way.

## 1.3.1 - 2026-11-18

- Preflop Lab now shows every size in bb. Raises used to read as multiples ("3-bet 2.75x") beside calls in bb ("Call 3 bb"). A raise now shows the total it goes to, and a re-raise adds its multiple in brackets: "Raise 4 bb", "3-bet 11 bb (2.75x)", "Call 3 bb". A call still shows what you add.
- When a re-raise adds the callers' money, the brackets say so: "3-bet 15 bb (3x + callers)".
- The same wording is used in the action strip, the spot title, the colour key under the grid and the hand tooltips.

## 1.3.0 - 2026-11-18

- Bigger Preflop Lab games can solve on the GPU. A game too big for the GPU all at once used to go to the CPU. Now the GPU takes it a part at a time ("large-game mode"), which needs roughly 40% less GPU memory, so games up to about 1.7 times as big fit. The answer is the same.
- Tested on an RTX 5090: an 8-max 150bb game with two open sizes, limps and the all-in option took about 7 minutes a step on the CPU and now takes about 7 seconds on the GPU.
- Games that already fit the GPU solve exactly as before, at the same speed. Large-game mode is used only when the normal solve has no room, and the "Solves on" line says when it is.
- Not covered yet, so these still go to the CPU when too big: tournament payouts, the trust dial, unequal stacks and the exact 3-way table.

## 1.2.0 - 2026-11-18

- Preflop Lab can size raises the way players do. Three new settings sit beside the sizes they change: an extra amount per limper when raising over limps, a tick box that adds the callers' money to a 3-bet or 4-bet (3 times an open of 3 is 9, and over two callers it becomes 15), and separate 3-bet and 4-bet sizes out of position. Out of position means acting before the raiser on the flop.
- The built-in scenarios use these sizes: 1 bb more per limper, callers' money added, and 3-bets of 3 times the raise in position and 4 times out of position. The three 8-max scenarios had two 3-bet sizes to choose from and now have one for each position, which makes them about a third to a half smaller.
- Scenarios and games you saved are unchanged: the new settings stay off in them until you fill them in. The game does not get bigger when you turn them on, because each spot keeps the same number of raise sizes.
- "Sizes by position" is now called "Sizes by seat", so that "position" only means in or out of position.
- The bigger squeezes make some flop pots larger than the leaf net was trained on. It values them the same as the same spot in smaller chips (checked: its values move about 0.2% of the pot), so the learned flop values hold there too.
- Close GTOpen and start it again after updating: until then the header shows "restart GTOpen" and the new sizes cannot be built.

## 1.1.5 - 2026-11-18

- STOP answers at once. The button turns to "STOPPING…" and the progress line says "stopping" from the click until the solve has really ended, in the Preflop Lab and in the postflop Solve tab. Before, nothing changed for a few seconds and the click looked lost.
- A stopped Preflop Lab solve says how accurate it is. It ends with one last accuracy check, so the line under SOLVE reads "stopped · iter 110" and "gap 0.5712 → 0.0050": the gap of the strategy on screen, next to the target. Before, a stopped solve showed no gap at all.
- That last check is why STOP takes a few seconds on a big game. The progress line says "checking final accuracy…" while it runs. Pressing STOP during an accuracy check no longer throws that check away and repeats the work.
- A stopped postflop solve also measures its accuracy once more, so the exploitability it shows belongs to the iteration it stopped at, not to an earlier check.

## 1.1.4 - 2026-11-18

- The "?" beside the Preflop Lab title now names the leaf net: a neural net trained on real flop solves that values each hand on a two-player flop. It also says that other pots, and games without learned flop values, use a simpler estimate.
- Sizes by position explains itself. Each empty box shows in grey the main size that seat will use, a line on top says what to type (for example 4 or 4,6), and each column heading has a tooltip.

## 1.1.3 - 2026-11-18

- Preflop Lab's memory lines say "GPU" and "CPU" plainly, and "GPU memory" for what the game needs on the card. The last line now says what a solve uses: a GPU solve uses both the RAM and the GPU memory, a CPU solve uses the RAM only.

## 1.1.2 - 2026-11-18

- Preflop Lab's memory lines are clearer. RAM and the graphics card each get their own line, with what the game needs and what is there: "RAM: needs about 18.8 GB, fits" and "Graphics card: needs 31.5 GB, has 31.4 GB, too big". Before, "18.8 GB of RAM fits" sat next to "too big for the graphics card" and read like a contradiction.
- The "?" beside those lines now says why a game needs more memory on the graphics card than in RAM.
- The "Show early strategy previews" checkbox under SOLVE is gone. Previews are always on; the gold line above the hand grid already says when you are looking at one.

## 1.1.1 - 2026-11-18

- Preflop Lab's tooltips and help text are shorter and in plain words, and the ones that had gone out of date are fixed. The "?" beside the panel title now says what the screen does in three sentences, and the title reads "Preflop game · 2 to 9 players".
- The help no longer says only two-player flops can be sent to the postflop solver. Three-player flops can be sent too, and the SEND box now says so.
- The small labels under MODEL say "learned flop values", "3+ players · estimate" and "blockers" instead of internal names.
- Tournament payouts: an empty stack-off rate showed "off" but used 0.4. It now shows 0.4.

## 1.1.0 - 2026-11-18

- Preflop Lab: a spot that is not solved now has a **How to study this line** button beside its title. It lists the steps for that exact action: which player type to give the seat, where to check or change its hands, and to solve again. "Show me" points at each control. The old advice mentioned a lock, which Preflop Lab has no control for; that is gone.

## 1.0.4 - 2026-11-18

- If you update GTOpen's files without restarting it, the page now says so: a "restart GTOpen" note shows at the top right until you close GTOpen and start it again. Before, parts of the page could just go blank, such as Preflop Lab's memory line.
- Preflop Lab's memory line never goes blank. If it cannot work something out, it says what is missing and why.

## 1.0.3 - 2026-11-18

- The ready-made preflop charts are now called "Canonical GTO charts" everywhere in the app.
- "Ranges from" in the Preflop Lab says what each choice is: GTOpen's solver works out the ranges for your exact game, the canonical GTO charts are ready-made for a few standard games with nothing to solve. A line under the choice says the same.
- When the charts fold a seat for you, that seat now reads "no chart" and "Auto-fold" instead of "Fold 100%". Hover it to see why: the charts only cover the common lines.
- The second chart under a solved hand grid is gone.

## 1.0.2 - 2026-11-18

- Preflop Lab now says in plain words how much memory a game needs, in RAM and on the graphics card, and whether it will solve on the graphics card (GPU) or the processor (CPU), before you build it. When it will be the processor it says why, and the "?" beside it explains how to make the game fit the card. The words "CPU arenas" are gone.
- The bubbles under SOLVE no longer repeat the progress bar. While a solve runs you see only GPU or CPU there; when it ends you see how it ended and its gap, once.

## 1.0.1 - 2026-11-18

- Preflop Lab's results area carries fewer messages. The "Target reached" line is gone. "Not solved from here on" is now a small warning icon before the spot's title, and Evidence is a small link at the end of that row. Hover or click either one to read the same text as before.

## 1.0.0 - 2026-11-18

The first numbered version. From here on, every change to the app gets a version number and a line in this file.

- The app shows its version and release date at the right end of the top bar. Click it to open this change log.

## Before version numbers

GTOpen had no version numbers before 18 November 2026. This is a short history of what shipped up to then.

### November 2026

Preflop Lab

- **Learned flop values.** Preflop solutions now value each hand by how it plays after the flop, using a neural net trained on many thousands of exact flop solves, and they count rake on the final pot. This is the default for new games. The current net (v3) also covers common live and online games: higher rake, bigger opens, straddles and deeper stacks.
- **Blockers.** The solver accounts for the cards in your hand making some of your opponents' hands less likely. On for every new game.
- **Unequal stacks and side pots.** Each seat can have its own stack.
- **Tournament payouts (ICM).** Enter the payouts and the stacks at the other tables, from a final table to a 1,000-player bubble.
- **Trust the read.** With a hero seat chosen, a slider sets how far to trust your read on the other players, from fully exploiting them to playing it safe.
- **Lines the solution never plays are marked "not solved"**, so you don't read a strategy off a spot the solver never worked on.
- Blinds are entered in big blinds like every other amount, and the build progress bar only moves forward.

Postflop

- **3-way postflop solving** in its own tab, from the flop to the river.
- **Tournament payouts (ICM)** in heads-up and 3-way postflop solves. A flop sent over from a tournament game in the Preflop Lab keeps its payouts.
- **Trust the read** in Browse and in reports: choose how much the solution leans on a player model, and see what it costs if the read is wrong.
- **Least-exploitable locking.** Lock a spot to an overall frequency ("bet a quarter of the time here") and let the solver pick which hands, in the way that gives up the least.
- **Best bet size.** A report that finds the best single size for a flop bet on every board, and **Find best size** in Browse for the board you are on.

The app

- A strip under the top bar shows the loaded spot and whether it is built or solved. Errors show in one bar with a retry button, and the screens carry less explanatory text.
- **Contribute compute.** Anyone with an NVIDIA graphics card can help make the training data behind learned flop values. [How to contribute](docs/contribute-compute.md).

### October 2026

- **Compare two reports** side by side, and **undo and redo for lock edits** in Browse (Ctrl+Z, Ctrl+Shift+Z).
- **Canonical GTO charts in the Preflop Lab.** If you have the chart files on your computer, the Preflop Lab can show them in place of a solve. The charts themselves are not part of GTOpen.
- Fixes for the all-in option: the all-in threshold is read correctly, and CPU solves with all-in sizes converge again.

### Earlier

The app as it stood by September 2026:

- **Heads-up postflop solver** for the flop, turn and river, on the CPU or an NVIDIA graphics card, with any bet sizes, rake, and locks on a hand or a whole range.
- **Preflop Lab** for 2 to 9 players, with limps, your own raise sizes for each position, rake, antes and a UTG straddle.
- **Player models** built from real online hands (Ignition and CoinPoker), to solve against how people actually play.
- **Reports** that solve one setup across up to 1,755 flops and compare the results by board, high card, hand class or texture.
- A Windows launcher that builds the app, starts it and opens the browser.
