# Publishing the extension on extensions.gnome.org

Read GNOME's [review guidelines](https://gjs.guide/extensions/review-guidelines/review-guidelines.html)
and [best practices](https://gjs.guide/extensions/review-guidelines/best-practices.html)
first. They change, and they decide.

## About the use of AI

This extension was written with an AI tool. GNOME allows AI as a development
tool, but not code that its author cannot explain, and the reviewers do ask.
Publishing is also a promise to maintain the extension.

So `extension.js` and `prefs.js` start with the notice that GNOME asks AI tools
to write. **Remove it by hand only after reading every file of the package and
being able to explain it.** Until then, install Splitway from this repository,
which needs no review by GNOME. If a reviewer asks how it was written, say so.

## What to read, in order

1. `extension.js`: what `enable()` creates and `disable()` destroys.
2. `lib/client.js`: the D-Bus calls, the two signals and how pending calls are
   cancelled.
3. `lib/menu.js`, with `rules.js`, `adder.js`, `problem.js` and `dialog.js`.
4. `lib/notifier.js` and `lib/format.js`.
5. `prefs.js` and `lib/prefs/`, which run in another process.

Questions a reviewer may ask: why each signal is disconnected where it is, what
happens to a call in flight when the extension is turned off, why the switches
ignore changes that they make themselves, and why the preferences run a command
(`splitway doctor` has to work when the daemon does not).

## Checklist

| Rule | How it is met |
|---|---|
| Nothing is created before `enable()` | The modules only define classes and constants |
| Everything is destroyed in `disable()` | Each class cleans up what it creates; the test turns it on and off repeatedly |
| Process isolation | GTK only under `lib/prefs/`; `client.js` and `format.js`, which are shared, import neither GTK nor St |
| No binaries in the package | The daemon is a separate program, over D-Bus |
| Clipboard declared | In the description: the Copy button writes, nothing reads |
| Only stable versions of the shell | GNOME 50, the one it is tested with |
| Compatible licence | MIT, with its text in the package |
| No unnecessary files | `scripts/build-extension.sh` copies only what runs |

## Package

```sh
scripts/test-extension.sh
scripts/build-extension.sh build/extension
cd build/extension && zip -r ../splitway.zip .
```
