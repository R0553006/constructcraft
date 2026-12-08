# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

The instructions are shared with other coding agents and live in AGENTS.md:

@AGENTS.md

# Construct Craft – session rules
Our working branch is `construct-craft-dev` (NOT main). It lives on the `fork` remote
(github.com/R0553006/constructcraft); `origin` is the original project and does not have it.

At the start of every session:
1. Run `git fetch fork` and rebase the current branch onto `fork/construct-craft-dev`.
2. Read the top entry of CHANGELOG.md and tell me which version you are working from.
3. If there are conflicts, stop and tell me before changing anything.

When a task is finished:
1. Add an entry at the top of CHANGELOG.md: new version number, date, area tag, and what changed.
2. Commit, then merge into `construct-craft-dev` and push.
3. Tell me the new version number.
