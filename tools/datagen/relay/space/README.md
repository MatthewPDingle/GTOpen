---
title: GTOpen solve relay
emoji: 🃏
colorFrom: green
colorTo: gray
sdk: docker
app_port: 7860
pinned: false
license: apache-2.0
short_description: Takes shared solves from the GTOpen app
---

# GTOpen solve relay

The [GTOpen](https://github.com/MatthewPDingle/GTOpen) poker solver has a switch,
SHARE SOLVES, that gives the flops a user studies to the public training data
[GTOpen/gtopen-leaf-values](https://huggingface.co/datasets/GTOpen/gtopen-leaf-values).
This service is where the app sends them, so that sharing needs no account.

For every upload it checks that the file is a file of shared solves and nothing
else, and opens a pull request on the dataset that adds it. It cannot merge:
the pool's validator solves a sample of every file again before it is added.

Nothing here is for people to use. The code is `tools/datagen/relay/` in the
GTOpen repository, and what is sent is described in
[docs/contribute-compute.md](https://github.com/MatthewPDingle/GTOpen/blob/master/docs/contribute-compute.md).
