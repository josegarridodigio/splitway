# Releasing

1. Check that `[Unreleased]` in `CHANGELOG.md` tells users what changes for them.
2. Run `scripts/test-extension.sh`. GitHub has no GNOME 50 to do it.
3. `scripts/release.sh X.Y.Z` on `main` sets the version everywhere, runs every
   gate, commits and makes the tag. It publishes nothing.
4. Push what it says. The tag starts the release workflow.

## What the workflow does

1. Checks that the tag, the program, the extension, the plugin and the changelog
   agree, and runs the tests.
2. Builds a static program for x86_64 and aarch64, each on its own architecture,
   then installs the package in an imaginary home and runs it.
3. Adds the extension on its own, the installer and `SHA256SUMS`, and signs where
   every file comes from.
4. Publishes all of it at once, and installs it again from the public address.

Any change to this path runs steps 1 to 3 in its pull request, and *Run workflow*
does it at any time. Only a tag publishes.

## If something goes wrong

- Before publishing: delete the tag, fix it and tag again.
- Afterwards: never replace the files of a release. Fix it and release the next
  version. `SPLITWAY_VERSION=vX.Y.Z` installs an older one meanwhile.
