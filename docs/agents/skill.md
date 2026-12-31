# The skill for players

`skills/gtopen` teaches an AI agent to use GTOpen for a player: the local API, how
to read a reply and what an answer has to say. Matt chose it over an MCP server
(2026-12-31), which would repeat the API and need work with every new feature.
Part of the notes for agents; the rules for every change are in
[AGENTS.md](../../AGENTS.md).

- It is for players and their agents, so nothing about the code belongs in it. One
  page for a spot after the flop, one each for preflop, opponents and My Hands.
- It is installed on its own, without the repository: links out of the folder are
  full addresses.
- People keep the copy they installed. A change to an endpoint it uses should go on
  taking the old request.
- `node tools/test_skill.mjs` checks that its endpoints exist, that its preflop game
  is the one the page would build, and that its links lead somewhere. After a change
  to one of its examples run them all, in order, against a running GTOpen.
