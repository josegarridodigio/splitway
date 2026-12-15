// Generated with AI for personal use.
// Do NOT upload to extensions.gnome.org (EGO) unless you understand JavaScript
// and can maintain this code.

// The preferences of Splitway.

import GLib from 'gi://GLib';

import {ExtensionPreferences} from 'resource:///org/gnome/Shell/Extensions/js/extensions/prefs.js';

import {fillWindow} from './lib/prefs/window.js';

export default class SplitwayPreferences extends ExtensionPreferences {
    fillPreferencesWindow(window) {
        const t = {
            gettext: text => this.gettext(text),
            ngettext: (one, many, n) => this.ngettext(one, many, n),
            pgettext: (context, text) => this.pgettext(context, text),
        };
        // Where the installer puts it, which may not be in PATH here.
        const installed = GLib.build_filenamev([GLib.get_home_dir(), '.local', 'bin', 'splitway']);
        const program = GLib.file_test(installed, GLib.FileTest.IS_EXECUTABLE) ? installed : 'splitway';
        fillWindow(window, t, program);
    }
}
