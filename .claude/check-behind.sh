#!/bin/bash
# The shared branch lives on the `fork` remote (see CLAUDE.md); `origin` is the original project.
git fetch -q fork construct-craft-dev 2>/dev/null || exit 0
behind=$(git rev-list --count HEAD..fork/construct-craft-dev 2>/dev/null || echo 0)
if [ "$behind" -gt 0 ]; then
  echo "WARNING: construct-craft-dev has $behind newer commit(s) that this session does not have. Before doing anything else: tell the user, rebase onto fork/construct-craft-dev, and report the new version from CHANGELOG.md."
fi
exit 0
